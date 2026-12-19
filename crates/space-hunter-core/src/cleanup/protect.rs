//! Protected Paths and the index that answers "may this be deleted?".
//!
//! An entry is protected when the nearest marked ancestor-or-self carrying
//! a [`Protect::Subtree`] or [`Protect::Allow`] mark is `Subtree`, or when it
//! is exactly a [`Protect::SelfOnly`] path. A Volume root is always
//! protected.

use std::cmp::Ordering;

use super::Scope;
use super::category::{CategoryAction, builtin_categories};
use super::env::Environment;
use super::path::{fold, normalize, segments};

/// What built-in Categories clean under `{windir}`.
const WINDIR_ALLOW: [&str; 7] = [
    "Temp",
    r"SoftwareDistribution\Download",
    r"SoftwareDistribution\DeliveryOptimization",
    r"ServiceProfiles\NetworkService\AppData\Local\Microsoft\Windows\DeliveryOptimization\Cache",
    "Minidump",
    "LiveKernelReports",
    "MEMORY.DMP",
];

/// What built-in Categories clean under `{programdata}`.
const PROGRAMDATA_ALLOW: [&str; 2] = [
    r"Microsoft\Windows\WER\ReportArchive",
    r"Microsoft\Windows\WER\ReportQueue",
];

/// System entries at the Volume root.
const VOLUME_SUBTREES: [&str; 13] = [
    "System Volume Information",
    "$Recycle.Bin",
    "$Extend",
    "Boot",
    "EFI",
    "Recovery",
    "$WinREAgent",
    "$SysReset",
    "pagefile.sys",
    "hiberfil.sys",
    "swapfile.sys",
    "bootmgr",
    "BOOTNXT",
];

/// Folders in each profile that are kept, though their contents are not.
const PROFILE_SELF_ONLY: [&str; 11] = [
    "AppData",
    r"AppData\Local",
    r"AppData\LocalLow",
    r"AppData\Roaming",
    "Desktop",
    "Documents",
    "Downloads",
    "Pictures",
    "Music",
    "Videos",
    "Favorites",
];

/// `base\rel` normalized (`rel` may be empty), or `None` if that fails.
fn join(base: &[u16], rel: &str) -> Option<Vec<u16>> {
    let mut p = base.to_vec();
    p.push(u16::from(b'\\'));
    p.extend(rel.encode_utf16());
    normalize(&p).ok()
}

/// How a Protected Path entry protects.
#[derive(Copy, Clone, Eq, PartialEq, Debug)]
pub enum Protect {
    /// The path and everything below it.
    Subtree,
    /// The path itself; what is inside may be deleted.
    SelfOnly,
    /// Carves a deletable subtree out of a `Subtree`.
    Allow,
}

/// The list of Protected Path entries an index is built from.
#[derive(Default, Clone)]
pub struct ProtectedPaths {
    entries: Vec<(Vec<u16>, Protect)>,
}

impl ProtectedPaths {
    /// Adds an entry. The caller passes a normalized path.
    pub fn add(&mut self, path: &[u16], how: Protect) {
        self.entries.push((path.to_vec(), how));
    }

    pub fn entries(&self) -> &[(Vec<u16>, Protect)] {
        &self.entries
    }

    fn add_joined(&mut self, base: &[u16], rel: &str, how: Protect) {
        if let Some(p) = join(base, rel) {
            self.add(&p, how);
        }
    }

    /// The Protected Paths every Cleanup respects.
    ///
    /// `Subtree`: Windows, Program Files, ProgramData, the Volume's system
    /// files, cloud sync roots (R22) and the app's own files, with `Allow`
    /// holes for the folders built-in Categories clean. `SelfOnly`: the
    /// Volume root, `Users`, each profile and its well-known folders, and
    /// every folder a built-in Category empties (`scope = "contents"`).
    pub fn builtin(env: &Environment) -> Self {
        let mut p = ProtectedPaths::default();
        if let Some(windir) = &env.windir {
            p.add_joined(windir, "", Protect::Subtree);
            for rel in WINDIR_ALLOW {
                p.add_joined(windir, rel, Protect::Allow);
            }
        }
        for pf in &env.program_files {
            p.add_joined(pf, "", Protect::Subtree);
        }
        if let Some(pd) = &env.program_data {
            p.add_joined(pd, "", Protect::Subtree);
            for rel in PROGRAMDATA_ALLOW {
                p.add_joined(pd, rel, Protect::Allow);
            }
        }
        if !env.volume_root.is_empty() {
            for rel in VOLUME_SUBTREES {
                p.add_joined(&env.volume_root, rel, Protect::Subtree);
            }
            p.add_joined(&env.volume_root, "", Protect::SelfOnly);
            p.add_joined(&env.volume_root, "Users", Protect::SelfOnly);
        }
        for path in env.sync_roots.iter().chain(&env.app_files) {
            p.add_joined(path, "", Protect::Subtree);
        }
        for user in &env.users {
            p.add_joined(&user.path, "", Protect::SelfOnly);
            for rel in PROFILE_SELF_ONLY {
                p.add_joined(&user.path, rel, Protect::SelfOnly);
            }
        }
        // Folders a built-in Category empties survive even a Custom Rule
        // that targets them whole. A template with a glob in it cannot go
        // in the trie; its folders rely on the Category's `contents` scope.
        for cat in builtin_categories() {
            let CategoryAction::Paths(rule) = &cat.action else {
                continue;
            };
            if rule.scope != Scope::Contents {
                continue;
            }
            for template in &rule.paths {
                for path in env.expand(template).unwrap_or_default() {
                    if path.contains(['*', '?', '{', '}']) {
                        continue;
                    }
                    let units: Vec<u16> = path.encode_utf16().collect();
                    if let Ok(n) = normalize(&units) {
                        p.add(&n, Protect::SelfOnly);
                    }
                }
            }
        }
        p
    }
}

/// One trie node. Several marks may land on one path (say a built-in
/// `Allow` and a user `Subtree`), so each kind is its own bit.
#[derive(Default)]
struct TrieNode {
    /// Folded segment → child index, sorted by key.
    children: Vec<(Box<[u16]>, u32)>,
    subtree: bool,
    self_only: bool,
    allow: bool,
    /// Some `Subtree` or `SelfOnly` mark lies strictly below.
    marks_below: bool,
}

fn cmp_folded(key: &[u16], segment: &[u16]) -> Ordering {
    key.iter().copied().cmp(segment.iter().map(|&u| fold(u)))
}

/// A trie of folded segments built from [`ProtectedPaths`].
pub struct ProtectionIndex {
    /// `nodes[0]` is the root above all drives.
    nodes: Vec<TrieNode>,
}

impl ProtectionIndex {
    pub fn new(paths: &ProtectedPaths) -> Self {
        let mut nodes = vec![TrieNode::default()];
        for (path, how) in paths.entries() {
            let mut chain = vec![0usize];
            for seg in segments(path) {
                let cur = *chain.last().expect("chain starts with the root");
                let next = match nodes[cur]
                    .children
                    .binary_search_by(|(k, _)| cmp_folded(k, seg))
                {
                    Ok(i) => nodes[cur].children[i].1 as usize,
                    Err(i) => {
                        let id = nodes.len();
                        nodes.push(TrieNode::default());
                        let key = seg.iter().map(|&u| fold(u)).collect();
                        let id32 = u32::try_from(id).expect("fewer than 2^32 trie nodes");
                        nodes[cur].children.insert(i, (key, id32));
                        id
                    }
                };
                chain.push(next);
            }
            let leaf = *chain.last().expect("chain starts with the root");
            let node = &mut nodes[leaf];
            match how {
                Protect::Subtree => node.subtree = true,
                Protect::SelfOnly => node.self_only = true,
                Protect::Allow => node.allow = true,
            }
            if matches!(how, Protect::Subtree | Protect::SelfOnly) {
                for &above in &chain[..chain.len() - 1] {
                    nodes[above].marks_below = true;
                }
            }
        }
        ProtectionIndex { nodes }
    }

    fn cursor_at(&self, path: &[u16]) -> Option<Cursor<'_>> {
        let path = normalize(path).ok()?;
        let mut c = self.cursor();
        for seg in segments(&path) {
            c = c.child(seg);
        }
        Some(c)
    }

    /// May this entry itself be removed? Anything that does not normalize
    /// (relative, UNC, device) is refused.
    pub fn may_delete(&self, path: &[u16]) -> bool {
        self.cursor_at(path).is_some_and(|c| c.may_delete())
    }

    /// May this entry and everything below it be removed?
    pub fn may_delete_subtree(&self, path: &[u16]) -> bool {
        self.cursor_at(path).is_some_and(|c| c.may_delete_subtree())
    }

    /// A cursor above all drives, to descend segment by segment during a walk.
    pub(crate) fn cursor(&self) -> Cursor<'_> {
        Cursor {
            index: self,
            node: Some(0),
            protected: false,
            depth: 0,
        }
    }
}

/// A position in a [`ProtectionIndex`] reached by descending segments.
#[derive(Copy, Clone)]
pub(crate) struct Cursor<'a> {
    index: &'a ProtectionIndex,
    /// The trie node for this exact path, if there is one.
    node: Option<usize>,
    /// The state inherited from the nearest `Subtree`/`Allow` mark.
    protected: bool,
    /// Segments descended; 1 is a Volume root.
    depth: usize,
}

impl<'a> Cursor<'a> {
    /// The cursor for the child named `segment`.
    pub(crate) fn child(&self, segment: &[u16]) -> Cursor<'a> {
        let node = self.node.and_then(|n| {
            let children = &self.index.nodes[n].children;
            children
                .binary_search_by(|(k, _)| cmp_folded(k, segment))
                .ok()
                .map(|i| children[i].1 as usize)
        });
        let mut protected = self.protected;
        if let Some(n) = node {
            let t = &self.index.nodes[n];
            if t.subtree {
                protected = true;
            } else if t.allow {
                protected = false;
            }
        }
        Cursor {
            index: self.index,
            node,
            protected,
            depth: self.depth + 1,
        }
    }

    /// May the entry at this position itself be removed?
    pub(crate) fn may_delete(&self) -> bool {
        self.depth > 1
            && !self.protected
            && !self.node.is_some_and(|n| self.index.nodes[n].self_only)
    }

    /// May the entry here and everything below it be removed?
    pub(crate) fn may_delete_subtree(&self) -> bool {
        self.may_delete() && !self.node.is_some_and(|n| self.index.nodes[n].marks_below)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn u(s: &str) -> Vec<u16> {
        s.encode_utf16().collect()
    }

    fn index(marks: &[(&str, Protect)]) -> ProtectionIndex {
        let mut p = ProtectedPaths::default();
        for (path, how) in marks {
            p.add(&u(path), *how);
        }
        ProtectionIndex::new(&p)
    }

    #[test]
    fn index_subtree_protects_descendants() {
        let i = index(&[(r"C:\Windows", Protect::Subtree)]);
        assert!(!i.may_delete(&u(r"C:\Windows\System32\x")));
        assert!(!i.may_delete(&u(r"C:\Windows")));
        assert!(i.may_delete(&u(r"C:\Windows2")));
        assert!(i.may_delete_subtree(&u(r"C:\Users")));
    }

    #[test]
    fn index_allow_carves_out() {
        let i = index(&[
            (r"C:\Windows", Protect::Subtree),
            (r"C:\Windows\Temp", Protect::Allow),
        ]);
        assert!(i.may_delete(&u(r"C:\Windows\Temp\x")));
        assert!(i.may_delete(&u(r"C:\Windows\Temp")));
        assert!(i.may_delete_subtree(&u(r"C:\Windows\Temp")));
        assert!(!i.may_delete_subtree(&u(r"C:\Windows")));
        assert!(!i.may_delete(&u(r"C:\Windows\Tempx")));
    }

    #[test]
    fn index_self_only_keeps_folder_not_contents() {
        let i = index(&[(r"C:\Users\a\Downloads", Protect::SelfOnly)]);
        assert!(!i.may_delete(&u(r"C:\Users\a\Downloads")));
        assert!(i.may_delete(&u(r"C:\Users\a\Downloads\x.exe")));
        assert!(i.may_delete_subtree(&u(r"C:\Users\a\Downloads\sub")));
    }

    #[test]
    fn index_subtree_check_sees_marks_below() {
        let i = index(&[(r"C:\Users\a", Protect::SelfOnly)]);
        assert!(i.may_delete(&u(r"C:\Users")));
        assert!(!i.may_delete_subtree(&u(r"C:\Users")));
        // An Allow mark below takes nothing away.
        let i = index(&[(r"C:\data\x", Protect::Allow)]);
        assert!(i.may_delete_subtree(&u(r"C:\data")));
    }

    #[test]
    fn index_volume_root_is_never_deletable() {
        let i = index(&[]);
        assert!(!i.may_delete(&u("C:")));
        assert!(!i.may_delete(&u(r"D:\")));
        assert!(!i.may_delete_subtree(&u("C:")));
        assert!(i.may_delete(&u(r"C:\x")));
        let i = index(&[(r"C:\", Protect::Allow)]);
        assert!(!i.may_delete(&u("C:")));
    }

    #[test]
    fn index_is_case_and_slash_insensitive() {
        let i = index(&[(r"C:\Windows\System32", Protect::Subtree)]);
        assert!(!i.may_delete(&u("c:/windows/system32")));
        assert!(!i.may_delete(&u(r"\\?\c:\WINDOWS\system32\drivers")));
        assert!(!i.may_delete(&u(r"C:\Temp\..\Windows\System32")));
        assert!(!i.may_delete(&u(r"relative\path")));
    }

    #[test]
    fn index_strongest_mark_wins_on_one_path() {
        let i = index(&[
            (r"C:\Windows", Protect::Subtree),
            (r"C:\Windows\Temp", Protect::Allow),
            (r"C:\Windows\Temp", Protect::Subtree),
        ]);
        assert!(!i.may_delete(&u(r"C:\Windows\Temp\x")));
        let i = index(&[
            (r"C:\Windows", Protect::Subtree),
            (r"C:\Windows\Temp", Protect::Allow),
            (r"C:\Windows\Temp", Protect::SelfOnly),
        ]);
        assert!(!i.may_delete(&u(r"C:\Windows\Temp")));
        assert!(i.may_delete(&u(r"C:\Windows\Temp\x")));
    }

    #[test]
    fn cursor_agrees_with_may_delete() {
        let i = index(&[
            (r"C:\Windows", Protect::Subtree),
            (r"C:\Windows\Temp", Protect::Allow),
            (r"C:\Users\a", Protect::SelfOnly),
        ]);
        for p in [
            "C:",
            r"C:\Windows",
            r"C:\Windows\Temp",
            r"C:\Windows\Temp\x",
            r"C:\Users",
            r"C:\Users\a",
            r"C:\Users\a\b",
            r"C:\other",
        ] {
            let p = u(p);
            let mut c = i.cursor();
            for seg in crate::cleanup::path::segments(&p) {
                c = c.child(seg);
            }
            assert_eq!(c.may_delete(), i.may_delete(&p));
            assert_eq!(c.may_delete_subtree(), i.may_delete_subtree(&p));
        }
    }
}

#[cfg(test)]
mod builtin_tests {
    use super::*;
    use crate::cleanup::env::tests::full_env;

    fn u(s: &str) -> Vec<u16> {
        s.encode_utf16().collect()
    }

    fn builtin() -> ProtectionIndex {
        ProtectionIndex::new(&ProtectedPaths::builtin(&full_env()))
    }

    #[test]
    fn builtin_protects_system32_but_allows_windows_temp() {
        let i = builtin();
        assert!(!i.may_delete(&u(r"C:\Windows\System32\kernel32.dll")));
        assert!(!i.may_delete(&u(r"C:\Windows")));
        assert!(i.may_delete(&u(r"C:\Windows\Temp\x.tmp")));
        assert!(!i.may_delete(&u(r"C:\Windows\Temp")));
        assert!(i.may_delete(&u(r"C:\Windows\MEMORY.DMP")));
        assert!(i.may_delete(&u(r"C:\Windows\SoftwareDistribution\Download\a")));
        assert!(!i.may_delete(&u(r"C:\Windows\SoftwareDistribution\DataStore\a")));
        assert!(!i.may_delete(&u(r"C:\Program Files\App\a.dll")));
        assert!(!i.may_delete(&u(r"C:\ProgramData\x")));
        assert!(i.may_delete(&u(r"C:\ProgramData\Microsoft\Windows\WER\ReportQueue\r")));
        assert!(!i.may_delete(&u(r"C:\pagefile.sys")));
        assert!(!i.may_delete(&u(r"C:\$Recycle.Bin\S-1\x")));
        assert!(!i.may_delete(&u("C:")));
    }

    #[test]
    fn builtin_protects_sync_roots_and_app_files() {
        let i = builtin();
        assert!(!i.may_delete(&u(r"C:\Users\alice\OneDrive\node_modules")));
        assert!(!i.may_delete(&u(r"C:\Users\alice\OneDrive")));
        assert!(!i.may_delete(&u(r"C:\Tools\space-hunter.exe")));
        assert!(i.may_delete(&u(r"C:\Tools\other.exe")));
        assert!(!i.may_delete_subtree(&u(r"C:\Tools")));
    }

    #[test]
    fn builtin_keeps_profile_folders_but_not_contents() {
        let i = builtin();
        assert!(!i.may_delete(&u(r"C:\Users")));
        assert!(!i.may_delete(&u(r"C:\Users\bob")));
        assert!(!i.may_delete(&u(r"C:\Users\alice\Downloads")));
        assert!(i.may_delete(&u(r"C:\Users\alice\Downloads\setup.exe")));
        assert!(!i.may_delete(&u(r"C:\Users\bob\AppData\Roaming")));
        assert!(i.may_delete(&u(r"C:\Users\bob\AppData\Roaming\app")));
    }

    #[test]
    fn builtin_contents_folders_survive() {
        let i = builtin();
        assert!(!i.may_delete(&u(r"C:\Users\alice\AppData\Local\Temp")));
        assert!(i.may_delete(&u(r"C:\Users\alice\AppData\Local\Temp\a.tmp")));
        assert!(!i.may_delete(&u(r"C:\Users\bob\.gradle\caches")));
        assert!(i.may_delete_subtree(&u(r"C:\Users\bob\.gradle\caches\x")));
        assert!(!i.may_delete(&u(r"C:\Windows\Minidump")));
        assert!(i.may_delete(&u(r"C:\Windows\Minidump\1.dmp")));
    }
}
