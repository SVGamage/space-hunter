//! Protected Paths and the index that answers "may this be deleted?".
//!
//! An entry is protected when any ancestor-or-self carries a
//! [`Protect::Hard`] mark, when the nearest marked ancestor-or-self carrying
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
    /// Carves a deletable subtree out of a `Subtree`, never out of a `Hard`.
    Allow,
    /// The path and everything below it, and no `Allow` below lifts it:
    /// the user's own Protected Paths, cloud sync roots and the app's files.
    Hard,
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

    /// Adds an entry and, on Windows, the final path it resolves to when
    /// that exists and differs (a junction or symlink anywhere in it), with
    /// the same kind, since run-time checks compare final paths. The caller
    /// passes a normalized path.
    pub fn add_resolved(&mut self, path: &[u16], how: Protect) {
        self.add(path, how);
        #[cfg(windows)]
        if how != Protect::Allow {
            if let Some(f) = resolve_final(path) {
                if !super::path::eq_ignore_case(&f, path) {
                    self.add(&f, how);
                }
            }
        }
    }

    fn add_joined(&mut self, base: &[u16], rel: &str, how: Protect) {
        if let Some(p) = join(base, rel) {
            self.add_resolved(&p, how);
        }
    }

    /// The Protected Paths every Cleanup respects.
    ///
    /// `Subtree`: Windows, Program Files, ProgramData and the Volume's system
    /// files, with `Allow` holes for the folders built-in Categories clean.
    /// `Hard`: cloud sync roots (R22) and the app's own files. `SelfOnly`: the
    /// Volume root, `Users`, each profile and its well-known folders, and
    /// every folder a built-in Category empties (`scope = "contents"`).
    /// On Windows each existing entry but the `Allow` holes is also added
    /// at its final path (see [`ProtectedPaths::add_resolved`]).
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
            p.add_joined(path, "", Protect::Hard);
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
                        p.add_resolved(&n, Protect::SelfOnly);
                    }
                }
            }
        }
        p
    }
}

/// The final path of `path`, following every link in it. What isn't there
/// yet is where it would be: the final path of the nearest folder above that
/// exists, and the rest. `None` when none of them can be opened. A bare
/// drive resolves to itself and is not opened (`\\?\C:` names the volume
/// device).
#[cfg(windows)]
fn resolve_final(path: &[u16]) -> Option<Vec<u16>> {
    use windows_sys::Win32::Storage::FileSystem::FILE_READ_ATTRIBUTES;
    let mut end = path.len();
    while segments(&path[..end]).count() >= 2 {
        let there = crate::fs::open_following(&path[..end], FILE_READ_ATTRIBUTES)
            .and_then(|h| crate::fs::final_path(&h));
        if let Ok(mut found) = there {
            found.extend_from_slice(&path[end..]);
            return Some(found);
        }
        end = path[..end].iter().rposition(|&u| u == u16::from(b'\\'))?;
    }
    None
}

/// One trie node. Several marks may land on one path (say a built-in
/// `Allow` and a user `Hard`), so each kind is its own bit.
#[derive(Default)]
struct TrieNode {
    /// Folded segment → child index, sorted by key.
    children: Vec<(Box<[u16]>, u32)>,
    subtree: bool,
    self_only: bool,
    allow: bool,
    hard: bool,
    /// Some `Subtree`, `Hard` or `SelfOnly` mark lies strictly below.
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
                Protect::Hard => node.hard = true,
            }
            if matches!(how, Protect::Subtree | Protect::SelfOnly | Protect::Hard) {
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
            hard: false,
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
    /// Some ancestor-or-self carries a `Hard` mark.
    hard: bool,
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
        let mut hard = self.hard;
        if let Some(n) = node {
            let t = &self.index.nodes[n];
            hard |= t.hard;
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
            hard,
            depth: self.depth + 1,
        }
    }

    /// Is this inside a Protected Path, or one itself, with what is in it?
    pub(crate) fn is_protected(&self) -> bool {
        self.protected || self.hard
    }

    /// May the entry at this position itself be removed?
    pub(crate) fn may_delete(&self) -> bool {
        self.depth > 1
            && !self.protected
            && !self.hard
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
    fn index_user_subtree_beats_deeper_allow() {
        let download = r"C:\Windows\SoftwareDistribution\Download";
        let inside = r"C:\Windows\SoftwareDistribution\Download\x";
        for user in [
            r"C:\Windows\SoftwareDistribution",
            "C:",
            r"C:\Windows",
            download,
        ] {
            let i = index(&[
                (r"C:\Windows", Protect::Subtree),
                (download, Protect::Allow),
                (user, Protect::Hard),
            ]);
            assert!(!i.may_delete(&u(inside)), "{user}");
            assert!(!i.may_delete_subtree(&u(download)), "{user}");
        }
        // Without the Hard mark the hole is open.
        let i = index(&[
            (r"C:\Windows", Protect::Subtree),
            (download, Protect::Allow),
        ]);
        assert!(i.may_delete(&u(inside)));
    }

    #[test]
    fn index_hard_mark_below_blocks_subtree_delete() {
        let i = index(&[(r"C:\data\keep", Protect::Hard)]);
        assert!(i.may_delete(&u(r"C:\data")));
        assert!(!i.may_delete_subtree(&u(r"C:\data")));
        assert!(!i.may_delete(&u(r"C:\data\keep")));
        assert!(!i.may_delete_subtree(&u(r"C:\data\keep\x")));
        assert!(i.may_delete_subtree(&u(r"C:\data\other")));
    }

    #[test]
    fn cursor_agrees_with_may_delete() {
        let i = index(&[
            (r"C:\Windows", Protect::Subtree),
            (r"C:\Windows\Temp", Protect::Allow),
            (r"C:\Users\a", Protect::SelfOnly),
            (r"C:\Windows\Temp\sync", Protect::Hard),
            (r"C:\Windows\Temp\sync\hole", Protect::Allow),
        ]);
        for p in [
            r"C:\Windows\Temp\sync",
            r"C:\Windows\Temp\sync\hole",
            r"C:\Windows\Temp\sync\hole\x",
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
    fn builtin_sync_root_inside_allow_hole_stays_protected() {
        let mut env = full_env();
        env.sync_roots = vec![
            // Inside a hole.
            u(r"C:\Windows\Temp\Sync"),
            // Around holes.
            u(r"C:\ProgramData\Microsoft\Windows"),
        ];
        env.app_files = vec![u(r"C:\Windows\SoftwareDistribution")];
        let i = ProtectionIndex::new(&ProtectedPaths::builtin(&env));
        assert!(!i.may_delete(&u(r"C:\Windows\Temp\Sync\x")));
        assert!(!i.may_delete(&u(r"C:\ProgramData\Microsoft\Windows\WER\ReportQueue\r")));
        assert!(!i.may_delete(&u(r"C:\Windows\SoftwareDistribution\Download\a")));
        // The other holes stay open.
        assert!(i.may_delete(&u(r"C:\Windows\Temp\other.tmp")));
        assert!(i.may_delete(&u(r"C:\Windows\Minidump\1.dmp")));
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

#[cfg(all(test, windows))]
mod resolve_tests {
    use super::*;
    use crate::cleanup::delete::tests::{Fixture, norm};

    #[test]
    fn protected_junction_protects_its_target() {
        let mut f = Fixture::new("protect-junction");
        let real = f.mkdir("real");
        f.file(r"real\x", 1);
        assert!(f.mklink("/J", "link", &real), "mklink /J failed");
        let link = norm(&f.path("link"));
        let inside = norm(&f.path(r"real\x"));

        // Unresolved, only the link's own name is protected.
        let mut plain = ProtectedPaths::default();
        plain.add(&link, Protect::Hard);
        assert!(ProtectionIndex::new(&plain).may_delete_subtree(&inside));

        let mut p = ProtectedPaths::default();
        p.add_resolved(&link, Protect::Hard);
        let i = ProtectionIndex::new(&p);
        assert!(!i.may_delete_subtree(&inside));
        assert!(!i.may_delete(&norm(&real)));
        assert!(!i.may_delete_subtree(&link));
        assert_eq!(p.entries().len(), 2);

        // A path that is not a link adds nothing more; nor does a missing one.
        let mut p = ProtectedPaths::default();
        p.add_resolved(&norm(&real), Protect::Hard);
        p.add_resolved(&norm(&f.path("missing")), Protect::Hard);
        assert_eq!(p.entries().len(), 2);
    }
}
