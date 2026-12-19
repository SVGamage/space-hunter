//! Protected Paths and the index that answers "may this be deleted?".
//!
//! An entry is protected when the nearest marked ancestor-or-self carrying
//! a [`Protect::Subtree`] or [`Protect::Allow`] mark is `Subtree`, or when it
//! is exactly a [`Protect::SelfOnly`] path. A Volume root is always
//! protected.

use std::cmp::Ordering;

use super::path::{fold, normalize, segments};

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
