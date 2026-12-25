//! Folders with nothing in them but empty folders, as far as the Scan could
//! look.

use super::run::{Best, Bits, CANCEL_EVERY, Found, Query, inside};
use crate::cleanup::ProtectionIndex;
use crate::scan::CancelToken;
use crate::tree::{NodeFlags, NodeId, NodeKind, Tree};
use crate::view::rows::SortKey;

/// What makes an entry something, although the Scan saw nothing in it.
const NOT_NOTHING: NodeFlags = NodeFlags::REPARSE
    .union(NodeFlags::CLOUD)
    .union(NodeFlags::ACCESS_DENIED)
    .union(NodeFlags::SPECIAL);

/// Whether an entry alone keeps the folder it is in from being empty.
fn is_something(tree: &Tree, node: NodeId) -> bool {
    tree.kind(node) == NodeKind::File || tree.flags(node).intersects(NOT_NOTHING)
}

/// Whether there is nothing in it but empty folders, as far as the Scan
/// knows.
pub fn is_empty_folder(tree: &Tree, node: NodeId) -> bool {
    // Only a shortcut: further hard links and denied folders don't count.
    if tree.file_count(node) > 0 {
        return false;
    }
    let mut folders = vec![node];
    while let Some(folder) = folders.pop() {
        if is_something(tree, folder) || tree.flags(folder).contains(NodeFlags::SYNTHETIC) {
            return false;
        }
        folders.extend(tree.children(folder));
    }
    true
}

/// The topmost empty folders that may go. A protected one is counted in
/// `left_out`, and those inside it are looked at instead. Kind and size of
/// the query don't apply.
pub(super) fn empty_folders(
    tree: &Tree,
    query: &Query,
    order: (SortKey, bool),
    limit: usize,
    protection: &ProtectionIndex,
    cancel: &CancelToken,
) -> Option<Found> {
    let mut something = Bits::new(tree.len());
    for n in tree.ids(1..tree.len()).rev() {
        if n.index() % CANCEL_EVERY == 0 && cancel.is_cancelled() {
            return None;
        }
        if something.has(n.index()) || is_something(tree, n) {
            something.set(n.index());
            if let Some(p) = tree.parent(n) {
                something.set(p.index());
            }
        }
    }

    let below = inside(tree, query.under, cancel)?;
    // Inside a folder that is listed, or was left out by text or age; or
    // among the lost entries, whose paths are not real.
    let mut settled = Bits::new(tree.len());
    let mut best = Best::new(tree, order, limit);
    let mut found = Found::none(order);
    for n in tree.ids(1..tree.len()) {
        let i = n.index();
        if i % CANCEL_EVERY == 0 && cancel.is_cancelled() {
            return None;
        }
        if tree.flags(n).contains(NodeFlags::SYNTHETIC)
            || tree.parent(n).is_some_and(|p| settled.has(p.index()))
        {
            settled.set(i);
            continue;
        }
        if something.has(i) || !below.has(i) {
            continue;
        }
        let wanted = query.text.matches(tree.name_utf16(n)) && query.changed.fits(tree.modified(n));
        if !protection.may_delete_subtree(&tree.path_utf16(n)) {
            found.left_out += u64::from(wanted);
            continue;
        }
        settled.set(i);
        if wanted {
            found.count += 1;
            found.allocated += tree.sizes(n).allocated;
            best.add(n);
        }
    }
    found.rows = best.finish();
    Some(found)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cleanup::{Protect, ProtectedPaths};
    use crate::search::testing::{everything, wild_tree};
    use crate::search::{Changed, LIMIT, Text, What, search};
    use crate::tree::{Sizes, TreeBuilder};
    use crate::view::testing::{Rng, node, tree, u};

    const BY_NAME: (SortKey, bool) = (SortKey::Name, false);

    fn protection(paths: &[(&str, Protect)]) -> ProtectionIndex {
        let mut p = ProtectedPaths::default();
        for &(path, how) in paths {
            p.add(&u(path), how);
        }
        ProtectionIndex::new(&p)
    }

    fn wanted(t: &Tree) -> Query {
        Query {
            what: What::EmptyFolders,
            ..everything(t)
        }
    }

    fn find(t: &Tree, q: &Query, protection: &ProtectionIndex) -> Found {
        let cancel = CancelToken::default();
        search(t, q, BY_NAME, LIMIT, Some(protection), &cancel).unwrap()
    }

    fn paths(t: &Tree, f: &Found) -> Vec<String> {
        let path = |&n| String::from_utf16(&t.path_utf16(n)).unwrap();
        f.rows.iter().map(path).collect()
    }

    fn listed(t: &Tree) -> Vec<String> {
        paths(t, &find(t, &wanted(t), &protection(&[])))
    }

    /// `C:\\a\\b\\c` with what `last` puts into `c`, and an empty `d` in `a`.
    fn with_inside(last: impl FnOnce(&mut TreeBuilder)) -> Tree {
        let mut b = TreeBuilder::new(0, &u("C:"));
        for (key, parent, name) in [(1, 0, "a"), (2, 1, "b"), (3, 2, "c"), (4, 1, "d")] {
            b.push_dir(key, parent, &u(name), 1, NodeFlags::empty());
        }
        last(&mut b);
        b.build()
    }

    #[test]
    fn nested_empty_folders_are_listed_once() {
        let t = tree(&[
            (r"top\in\deep\", 0),
            (r"top\in2\", 0),
            (r"used\hole\", 0),
            (r"used\file", 1),
        ]);
        assert_eq!(listed(&t), [r"C:\used\hole", r"C:\top"]);
    }

    #[test]
    fn denied_link_and_cloud_are_not_empty() {
        assert_eq!(listed(&with_inside(|_| ())), [r"C:\a"]);
        for flags in [
            NodeFlags::ACCESS_DENIED,
            NodeFlags::REPARSE,
            NodeFlags::CLOUD,
            NodeFlags::SPECIAL,
        ] {
            let t = with_inside(|b| b.push_dir(9, 3, &u("x"), 1, flags));
            assert_eq!(listed(&t), [r"C:\a\d"], "{flags:?}");
            assert!(!is_empty_folder(&t, node(&t, r"a\b\c\x")), "{flags:?}");
        }
    }

    #[test]
    fn a_folder_with_only_further_links_is_not_empty() {
        let mut b = TreeBuilder::new(0, &u("C:"));
        b.push_dir(1, 0, &u("a"), 1, NodeFlags::empty());
        b.push_dir(2, 0, &u("b"), 1, NodeFlags::empty());
        for parent in [1, 2] {
            let flags = NodeFlags::empty();
            b.push_file(parent, &u("f"), Sizes::default(), 1, flags, Some(5));
        }
        let t = b.build();
        assert_eq!(t.file_count(node(&t, "b")), 0);
        assert!(!is_empty_folder(&t, node(&t, "b")));
        assert_eq!(listed(&t), [""; 0]);
    }

    #[test]
    fn an_empty_file_makes_it_not_empty() {
        let t = with_inside(|b| {
            let flags = NodeFlags::empty();
            b.push_file(3, &u("empty"), Sizes::default(), 1, flags, None)
        });
        assert_eq!(listed(&t), [r"C:\a\d"]);
    }

    #[test]
    fn protected_ones_are_left_out_and_counted() {
        let t = tree(&[(r"Windows\x\", 0), (r"Users\", 0), (r"free\", 0)]);
        let p = protection(&[
            (r"C:\Windows", Protect::Subtree),
            (r"C:\Users", Protect::SelfOnly),
        ]);
        let f = find(&t, &wanted(&t), &p);
        assert_eq!(paths(&t, &f), [r"C:\free"]);
        assert_eq!((f.count, f.left_out), (1, 3));
        // Only those that were asked for.
        let mut q = wanted(&t);
        q.text = Text::new("win");
        let f = find(&t, &q, &p);
        assert_eq!((f.count, f.left_out), (0, 1));
    }

    #[test]
    fn inside_a_kept_folder_they_are_offered() {
        let t = tree(&[(r"Documents\old\older\", 0), (r"up\mid\kept\", 0)]);
        let p = protection(&[
            (r"C:\Documents", Protect::SelfOnly),
            (r"C:\up\mid\kept", Protect::Hard),
        ]);
        let f = find(&t, &wanted(&t), &p);
        assert_eq!(paths(&t, &f), [r"C:\Documents\old"]);
        // `up` and `mid` can't go because of what is in them.
        assert_eq!(f.left_out, 4);
    }

    #[test]
    fn text_and_age_narrow_the_topmost() {
        let mut b = TreeBuilder::new(0, &u("C:"));
        b.push_dir(1, 0, &u("new"), 90, NodeFlags::empty());
        b.push_dir(2, 1, &u("old inside"), 10, NodeFlags::empty());
        b.push_dir(3, 0, &u("old"), 10, NodeFlags::empty());
        let t = b.build();
        let mut q = wanted(&t);
        q.text = Text::new("old");
        let all = protection(&[]);
        assert_eq!(paths(&t, &find(&t, &q, &all)), [r"C:\old"]);
        q.text = Text::default();
        q.changed = Changed::Since(50);
        assert_eq!(paths(&t, &find(&t, &q, &all)), [r"C:\new"]);
    }

    #[test]
    fn lost_entries_are_never_listed() {
        let mut b = TreeBuilder::new(0, &u("C:"));
        b.push_dir(1, 99, &u("lost"), 1, NodeFlags::empty());
        b.push_dir(2, 1, &u("inside"), 1, NodeFlags::empty());
        let t = b.build();
        assert_eq!(t.len(), 4);
        assert_eq!(listed(&t), [""; 0]);
    }

    #[test]
    fn without_protection_nothing_is_listed() {
        let t = tree(&[(r"a\", 0)]);
        let cancel = CancelToken::default();
        let found = search(&t, &wanted(&t), BY_NAME, LIMIT, None, &cancel);
        assert_eq!(found, None);
    }

    #[test]
    fn deep_tree_does_not_overflow() {
        let mut b = TreeBuilder::new(0, &u("C:"));
        for i in 1..=50_000 {
            b.push_dir(i, i - 1, &u("d"), 1, NodeFlags::empty());
        }
        let t = b.build();
        assert_eq!(listed(&t), [r"C:\d"]);
        assert!(is_empty_folder(&t, node(&t, "d")));
    }

    #[test]
    fn both_ways_agree() {
        let mut rng = Rng(21);
        for _ in 0..300 {
            let t = wild_tree(&mut rng, 40);
            let f = find(&t, &wanted(&t), &protection(&[]));
            // Listed is every empty folder that is in no other one.
            let mut expected: Vec<NodeId> = t
                .ids(1..t.len())
                .filter(|&n| t.kind(n) == NodeKind::Dir && is_empty_folder(&t, n))
                .filter(|&n| {
                    let p = t.parent(n).unwrap();
                    p == t.root() || !is_empty_folder(&t, p)
                })
                .collect();
            let mut rows = f.rows;
            rows.sort();
            expected.sort();
            assert_eq!(rows, expected);
        }
    }
}
