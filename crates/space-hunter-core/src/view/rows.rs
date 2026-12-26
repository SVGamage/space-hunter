//! The visible rows of a tree whose folders open and close.

use std::cmp::Ordering;
use std::collections::HashSet;
use std::hash::Hash;

use crate::cleanup::path::fold;
use crate::snapshot::{ChangeId, Comparison};
use crate::tree::{NodeId, Tree};

/// Something with folders that [`Rows`] can show.
pub trait Unfold {
    type Id: Copy + Eq + Hash;
    /// What it can be sorted by.
    type Key: Copy + Eq;
    /// The order that `children` come in, and whether it is descending.
    const ORDER: (Self::Key, bool);

    fn children(&self, folder: Self::Id) -> impl ExactSizeIterator<Item = Self::Id>;
    fn compare(&self, a: Self::Id, b: Self::Id, key: Self::Key) -> Ordering;
    /// Whether it comes after all others in any order.
    fn is_last(&self, _: Self::Id) -> bool {
        false
    }
}

#[derive(Copy, Clone, Eq, PartialEq, Debug)]
pub enum SortKey {
    Name,
    Allocated,
    Logical,
    Files,
    Modified,
}

impl Unfold for Tree {
    type Id = NodeId;
    type Key = SortKey;
    const ORDER: (SortKey, bool) = (SortKey::Allocated, true);

    fn children(&self, folder: NodeId) -> impl ExactSizeIterator<Item = NodeId> {
        self.children(folder)
    }

    fn compare(&self, a: NodeId, b: NodeId, key: SortKey) -> Ordering {
        match key {
            SortKey::Name => compare_names(self.name_utf16(a), self.name_utf16(b)),
            SortKey::Allocated => self.sizes(a).allocated.cmp(&self.sizes(b).allocated),
            SortKey::Logical => self.sizes(a).logical.cmp(&self.sizes(b).logical),
            SortKey::Files => self.file_count(a).cmp(&self.file_count(b)),
            SortKey::Modified => self.modified(a).cmp(&self.modified(b)),
        }
    }
}

/// A row of a [`Comparison`].
#[derive(Copy, Clone, Eq, PartialEq, Hash, Debug)]
pub enum ChangeRow {
    Entry(ChangeId),
    /// What is too small to be listed in this folder, together.
    Rest(ChangeId),
}

#[derive(Copy, Clone, Eq, PartialEq, Debug)]
pub enum ChangeKey {
    Name,
    Change,
    Now,
    Before,
}

impl Unfold for Comparison {
    type Id = ChangeRow;
    type Key = ChangeKey;
    const ORDER: (ChangeKey, bool) = (ChangeKey::Change, true);

    /// A folder in which only small things changed has none.
    fn children(&self, folder: ChangeRow) -> impl ExactSizeIterator<Item = ChangeRow> {
        let mut rows = Vec::new();
        if let ChangeRow::Entry(id) = folder {
            rows.extend(self.children(id).map(ChangeRow::Entry));
            if !rows.is_empty() && self.rest(id) != 0 {
                rows.push(ChangeRow::Rest(id));
            }
        }
        rows.into_iter()
    }

    fn compare(&self, a: ChangeRow, b: ChangeRow, key: ChangeKey) -> Ordering {
        let (ChangeRow::Entry(a), ChangeRow::Entry(b)) = (a, b) else {
            return Ordering::Equal;
        };
        let (x, y) = (self.get(a), self.get(b));
        match key {
            ChangeKey::Name => compare_names(self.name(a), self.name(b)),
            ChangeKey::Change => x.change.cmp(&y.change),
            ChangeKey::Now => x.now.cmp(&y.now),
            ChangeKey::Before => x.before.cmp(&y.before),
        }
    }

    fn is_last(&self, id: ChangeRow) -> bool {
        matches!(id, ChangeRow::Rest(_))
    }
}

#[derive(Copy, Clone, Eq, PartialEq, Debug)]
pub struct Row<N = NodeId> {
    pub node: N,
    /// 0 for the root's children.
    pub depth: u16,
    pub expanded: bool,
}

/// Every visible row in order, so that drawing any one of them is a lookup.
/// The root itself is not a row.
#[derive(Clone)]
pub struct Rows<N = NodeId, K = SortKey> {
    root: N,
    rows: Vec<Row<N>>,
    key: K,
    descending: bool,
}

impl<N: Copy + Eq + Hash, K: Copy + Eq> Rows<N, K> {
    /// The children of `root` in the order they come in, all closed. For a
    /// Tree that is the largest Allocated Size first.
    pub fn new<T: Unfold<Id = N, Key = K>>(tree: &T, root: N) -> Self {
        let (key, descending) = T::ORDER;
        let mut rows = Rows {
            root,
            rows: Vec::new(),
            key,
            descending,
        };
        rows.rows = rows.below(tree, root, 0);
        rows
    }

    pub fn root(&self) -> N {
        self.root
    }

    /// The order the rows are in, and whether it is descending.
    pub fn order(&self) -> (K, bool) {
        (self.key, self.descending)
    }

    pub fn len(&self) -> usize {
        self.rows.len()
    }

    pub fn is_empty(&self) -> bool {
        self.rows.is_empty()
    }

    pub fn get(&self, row: usize) -> Option<Row<N>> {
        self.rows.get(row).copied()
    }

    /// The row that shows `node`.
    pub fn position(&self, node: N) -> Option<usize> {
        self.rows.iter().position(|r| r.node == node)
    }

    /// The row of the folder that this row is in, unless that is the root.
    pub fn folder_of(&self, row: usize) -> Option<usize> {
        let depth = self.rows.get(row)?.depth;
        self.rows[..row].iter().rposition(|r| r.depth < depth)
    }

    /// Opens or closes a folder. Closing one also closes those inside it.
    /// What has no children stays as it is.
    pub fn toggle<T: Unfold<Id = N, Key = K>>(&mut self, tree: &T, row: usize) {
        let Some(&Row {
            node,
            depth,
            expanded,
        }) = self.rows.get(row)
        else {
            return;
        };
        let next = row + 1;
        if expanded {
            let inside = self.rows[next..].iter().take_while(|r| r.depth > depth);
            let end = next + inside.count();
            self.rows.drain(next..end);
            self.rows[row].expanded = false;
        } else if tree.children(node).len() > 0 {
            let below = self.below(tree, node, depth.saturating_add(1));
            self.rows.splice(next..next, below);
            self.rows[row].expanded = true;
        }
    }

    /// Sorts each folder's children; open folders stay open. Equal ones keep
    /// the order they come in. Slow with very many rows.
    pub fn sort<T: Unfold<Id = N, Key = K>>(&mut self, tree: &T, key: K, descending: bool) {
        let open: HashSet<N> = self
            .rows
            .iter()
            .filter(|r| r.expanded)
            .map(|r| r.node)
            .collect();
        (self.key, self.descending) = (key, descending);
        let mut rows = Vec::with_capacity(self.rows.len());
        // The open folders on the way down, each with what is left of it.
        let mut path = vec![self.below(tree, self.root, 0).into_iter()];
        while let Some(folder) = path.last_mut() {
            let Some(mut row) = folder.next() else {
                path.pop();
                continue;
            };
            row.expanded = open.contains(&row.node);
            rows.push(row);
            if row.expanded {
                let below = self.below(tree, row.node, row.depth.saturating_add(1));
                path.push(below.into_iter());
            }
        }
        self.rows = rows;
    }

    /// The children of `folder` as closed rows, in the current order.
    fn below<T: Unfold<Id = N, Key = K>>(&self, tree: &T, folder: N, depth: u16) -> Vec<Row<N>> {
        children_in_order(tree, folder, (self.key, self.descending))
            .into_iter()
            .map(|node| Row {
                node,
                depth,
                expanded: false,
            })
            .collect()
    }
}

/// The children of `folder`. Equal ones keep the order they come in.
pub(crate) fn children_in_order<T: Unfold>(
    tree: &T,
    folder: T::Id,
    order: (T::Key, bool),
) -> Vec<T::Id>
where
    T::Id: Copy,
    T::Key: Copy + Eq,
{
    let mut nodes: Vec<T::Id> = tree.children(folder).collect();
    let (key, descending) = order;
    if order != T::ORDER {
        nodes.sort_by(|&a, &b| {
            let (x, y) = if descending { (b, a) } else { (a, b) };
            let last = tree.is_last(a).cmp(&tree.is_last(b));
            last.then_with(|| tree.compare(x, y, key))
        });
    }
    nodes
}

impl Rows {
    /// Opens every folder above `node` and gives its row; `None` when it is
    /// not below the root.
    pub fn reveal(&mut self, tree: &Tree, node: NodeId) -> Option<usize> {
        let mut path = vec![node];
        loop {
            let parent = tree.parent(*path.last()?)?;
            if parent == self.root {
                break;
            }
            path.push(parent);
        }
        // Each one is somewhere after the one above it.
        let mut row = 0;
        while let Some(n) = path.pop() {
            row += self.rows[row..].iter().position(|r| r.node == n)?;
            if !path.is_empty() && !self.rows[row].expanded {
                self.toggle(tree, row);
            }
        }
        Some(row)
    }
}

fn compare_names(a: &[u16], b: &[u16]) -> Ordering {
    let a = a.iter().map(|&u| fold(u));
    a.cmp(b.iter().map(|&u| fold(u)))
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use super::*;
    use crate::tree::{NodeFlags, NodeKind, Sizes, TreeBuilder};
    use crate::view::testing::{Rng, node, random_tree, tree, u};

    fn sample() -> Tree {
        tree(&[
            (r"big\inner\deep.bin", 50),
            (r"big\B.txt", 30),
            (r"big\a.txt", 40),
            (r"small\x", 10),
            ("file", 60),
            (r"empty\", 0),
        ])
    }

    fn shown(t: &Tree, r: &Rows) -> Vec<String> {
        (0..r.len())
            .map(|i| {
                let row = r.get(i).unwrap();
                let open = if row.expanded { "-" } else { "" };
                let indent = " ".repeat(row.depth.into());
                format!("{indent}{open}{}", t.name_lossy(row.node))
            })
            .collect()
    }

    fn toggle(t: &Tree, r: &mut Rows, path: &str) {
        let row = r.position(node(t, path)).unwrap();
        r.toggle(t, row);
    }

    #[test]
    fn toggle_twice_is_where_we_started() {
        let t = sample();
        let mut r = Rows::new(&t, t.root());
        let before = shown(&t, &r);
        assert_eq!(before, ["big", "file", "small", "empty"]);
        toggle(&t, &mut r, "big");
        assert_eq!(
            shown(&t, &r),
            [
                "-big", " inner", " a.txt", " B.txt", "file", "small", "empty"
            ]
        );
        toggle(&t, &mut r, "big");
        assert_eq!(shown(&t, &r), before);
        // Nothing to open, and no such row.
        for path in ["file", "empty"] {
            toggle(&t, &mut r, path);
        }
        r.toggle(&t, 99);
        assert_eq!(shown(&t, &r), before);
    }

    #[test]
    fn collapse_removes_nested_rows() {
        let t = sample();
        let mut r = Rows::new(&t, t.root());
        toggle(&t, &mut r, "big");
        toggle(&t, &mut r, r"big\inner");
        assert_eq!(r.len(), 8);
        toggle(&t, &mut r, "big");
        assert_eq!(shown(&t, &r), ["big", "file", "small", "empty"]);
    }

    #[test]
    fn sort_keeps_expanded_folders() {
        let t = sample();
        let mut r = Rows::new(&t, t.root());
        toggle(&t, &mut r, "big");
        r.sort(&t, SortKey::Name, false);
        assert_eq!(
            shown(&t, &r),
            [
                "-big", " a.txt", " B.txt", " inner", "empty", "file", "small"
            ]
        );
        toggle(&t, &mut r, r"big\inner");
        r.sort(&t, SortKey::Allocated, false);
        assert_eq!(
            shown(&t, &r),
            [
                "empty",
                "small",
                "file",
                "-big",
                " B.txt",
                " a.txt",
                " -inner",
                "  deep.bin"
            ]
        );
    }

    #[test]
    fn reveal_expands_all_parents() {
        let t = sample();
        let mut r = Rows::new(&t, t.root());
        let deep = node(&t, r"big\inner\deep.bin");
        let row = r.reveal(&t, deep).unwrap();
        assert_eq!(r.get(row).unwrap().node, deep);
        assert_eq!(r.reveal(&t, deep), Some(row));
        assert_eq!(shown(&t, &r)[..3], ["-big", " -inner", "  deep.bin"]);
        // The root has no row, and neither has what is outside it.
        assert_eq!(r.reveal(&t, t.root()), None);
        let mut inner = Rows::new(&t, node(&t, "big"));
        assert_eq!(inner.reveal(&t, node(&t, "file")), None);
        assert!(inner.reveal(&t, deep).is_some());
    }

    #[test]
    fn what_is_too_small_comes_last_in_any_order() {
        use crate::scan::{CancelToken, ScanMethod};
        use crate::snapshot::{Snapshot, SnapshotInfo, VolumeId, compare};
        const MIB: u64 = 1 << 20;
        let before = tree(&[(r"in\b", 9 * MIB), (r"in\small", 1000), ("only", MIB)]);
        let now = tree(&[
            (r"in\b", 4 * MIB),
            (r"in\c", 7 * MIB),
            (r"in\small", 3000),
            (r"many\x", MIB - 1),
            (r"many\y", MIB - 1),
        ]);
        let info = SnapshotInfo {
            volume: VolumeId {
                serial: 1,
                file_system: "NTFS".into(),
            },
            root: String::new(),
            label: String::new(),
            taken: 0,
            method: ScanMethod::Walk,
            used_bytes: 0,
            total_bytes: 0,
            allocated: 0,
            unaccounted: 0,
            parts: Vec::new(),
        };
        let c = compare(&Snapshot::of(&before, info), &now, &CancelToken::default()).unwrap();
        let shown = |r: &Rows<ChangeRow, ChangeKey>| -> Vec<String> {
            let row = |i| {
                let row = r.get(i).unwrap();
                let name = match row.node {
                    ChangeRow::Entry(id) => String::from_utf16_lossy(c.name(id)),
                    ChangeRow::Rest(_) => "...".into(),
                };
                format!("{}{name}", " ".repeat(row.depth.into()))
            };
            (0..r.len()).map(row).collect()
        };
        let mut r = Rows::new(&c, ChangeRow::Entry(c.root()));
        assert_eq!(shown(&r), ["in", "many", "only"]);
        r.toggle(&c, 0);
        assert_eq!(shown(&r), ["in", " c", " b", " ...", "many", "only"]);
        assert_eq!((r.folder_of(3), r.folder_of(4)), (Some(0), None));
        // Only small things are in it.
        r.toggle(&c, 4);
        assert_eq!(r.len(), 6);
        r.sort(&c, ChangeKey::Change, false);
        assert_eq!(shown(&r), ["only", "many", "in", " b", " c", " ..."]);
        r.sort(&c, ChangeKey::Name, true);
        assert_eq!(shown(&r), ["only", "many", "in", " c", " b", " ..."]);
        r.sort(&c, ChangeKey::Before, true);
        assert_eq!(shown(&r), ["in", " b", " c", " ...", "only", "many"]);
    }

    #[test]
    fn expanding_a_huge_folder_is_quick() {
        let mut b = TreeBuilder::new(0, &u("C:"));
        b.push_dir(1, 0, &u("huge"), 0, NodeFlags::empty());
        for i in 0..300_000 {
            let sizes = Sizes::default();
            b.push_file(1, &u(&i.to_string()), sizes, 0, NodeFlags::empty(), None);
        }
        let t = b.build();
        let mut r = Rows::new(&t, t.root());
        let started = Instant::now();
        r.toggle(&t, 0);
        assert_eq!(r.len(), 300_001);
        r.toggle(&t, 0);
        // Anything worse than linear takes minutes.
        assert!(started.elapsed() < Duration::from_secs(5));
    }

    /// The simple version: open folders in a set, rows by recursion.
    fn model(
        t: &Tree,
        folder: NodeId,
        depth: u16,
        open: &HashSet<NodeId>,
        order: (SortKey, bool),
        out: &mut Vec<Row>,
    ) {
        let mut kids: Vec<NodeId> = t.children(folder).collect();
        let number = |n: NodeId| match order.0 {
            SortKey::Name => 0,
            SortKey::Allocated => t.sizes(n).allocated as i64,
            SortKey::Logical => t.sizes(n).logical as i64,
            SortKey::Files => t.file_count(n) as i64,
            SortKey::Modified => t.modified(n),
        };
        kids.sort_by_key(|&n| (if order.1 { -number(n) } else { number(n) }, n));
        if order.0 == SortKey::Name {
            kids.sort_by_key(|&n| t.name_lossy(n).to_uppercase());
            if order.1 {
                kids.reverse();
            }
        }
        for node in kids {
            let expanded = open.contains(&node);
            out.push(Row {
                node,
                depth,
                expanded,
            });
            if expanded {
                model(t, node, depth + 1, open, order, out);
            }
        }
    }

    #[test]
    fn rows_match_a_simple_version() {
        const KEYS: [SortKey; 5] = [
            SortKey::Name,
            SortKey::Allocated,
            SortKey::Logical,
            SortKey::Files,
            SortKey::Modified,
        ];
        let mut rng = Rng(5);
        for _ in 0..20 {
            let t = random_tree(&mut rng, 200);
            let nodes: Vec<NodeId> = {
                let mut all = vec![t.root()];
                let mut i = 0;
                while i < all.len() {
                    all.extend(t.children(all[i]));
                    i += 1;
                }
                all
            };
            let mut r = Rows::new(&t, t.root());
            let mut open: HashSet<NodeId> = HashSet::new();
            for _ in 0..60 {
                match rng.below(8) {
                    0 => {
                        let key = KEYS[rng.below(5) as usize];
                        r.sort(&t, key, rng.below(2) == 0);
                    }
                    1 => {
                        let n = nodes[1 + rng.below(nodes.len() as u64 - 1) as usize];
                        r.reveal(&t, n).unwrap();
                        let mut up = t.parent(n);
                        while let Some(p) = up.filter(|&p| p != t.root()) {
                            open.insert(p);
                            up = t.parent(p);
                        }
                    }
                    _ => {
                        let row = rng.below(r.len() as u64) as usize;
                        let n = r.get(row).unwrap().node;
                        r.toggle(&t, row);
                        if open.remove(&n) {
                            // Closing closes what is inside.
                            open.retain(|&o| {
                                let mut up = Some(o);
                                while let Some(p) = up.filter(|&p| p != n) {
                                    up = t.parent(p);
                                }
                                up.is_none()
                            });
                        } else if t.kind(n) == NodeKind::Dir && t.children(n).len() > 0 {
                            open.insert(n);
                        }
                    }
                }
                let mut want = Vec::new();
                model(&t, t.root(), 0, &open, r.order(), &mut want);
                assert_eq!(r.rows, want);
            }
        }
    }
}
