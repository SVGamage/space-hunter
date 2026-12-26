//! Any-order construction of a [`Tree`]: entries may arrive before their
//! parents; `build` resolves parents, orphans, and exclusions without recursion.

use super::{KIND_DIR, KIND_FILE, NO_PARENT, Node, NodeFlags, Sizes, Tree};
use std::collections::{HashMap, HashSet};

/// Name of the synthetic folder that collects entries whose parent never arrived.
pub const ORPHANED_NAME: &str = "<Orphaned files>";

const MISSING: u32 = u32::MAX;
const DROPPED: u32 = u32::MAX - 1;

struct Entry {
    key: u64,
    parent_key: u64,
    name_start: u32,
    name_len: u16,
    kind: u8,
    flags: NodeFlags,
    sizes: Sizes,
    modified: i64,
}

/// A file pushed with a link id; `entry` indexes `TreeBuilder::entries`.
struct Link {
    id_hi: u64,
    id_lo: u64,
    entry: u32,
}

pub struct TreeBuilder {
    entries: Vec<Entry>,
    names: Vec<u16>,
    excluded: HashSet<u64>,
    links: Vec<Link>,
}

/// What was left out of the Tree with an excluded folder.
#[derive(Default)]
pub(crate) struct Dropped {
    /// Each folder below an excluded one, with the topmost one it is in,
    /// which can be itself.
    pub folders: HashMap<u64, u64>,
    /// Allocated Size of the files below each of those topmost folders, and
    /// of those directly in the excluded one under its own key. A file with
    /// several links counts once, and not at all if the Tree has it.
    pub files: HashMap<u64, u64>,
}

impl TreeBuilder {
    pub fn new(root_key: u64, root_name: &[u16]) -> Self {
        Self::with_capacity(root_key, root_name, 0, 0)
    }

    pub fn with_capacity(
        root_key: u64,
        root_name: &[u16],
        entries: usize,
        name_units: usize,
    ) -> Self {
        let mut b = Self {
            entries: Vec::with_capacity(entries.saturating_add(1)),
            names: Vec::with_capacity(name_units.saturating_add(root_name.len())),
            excluded: HashSet::new(),
            links: Vec::new(),
        };
        b.push(
            root_key,
            0,
            KIND_DIR,
            root_name,
            Sizes::default(),
            0,
            NodeFlags::empty(),
        );
        b
    }

    #[allow(clippy::too_many_arguments)]
    fn push(
        &mut self,
        key: u64,
        parent_key: u64,
        kind: u8,
        name: &[u16],
        sizes: Sizes,
        modified: i64,
        flags: NodeFlags,
    ) {
        // Names longer than u16::MAX units are truncated (NTFS caps names at 255).
        let name = &name[..name.len().min(usize::from(u16::MAX))];
        let name_start = self.names.len() as u32;
        self.names.extend_from_slice(name);
        self.entries.push(Entry {
            key,
            parent_key,
            name_start,
            name_len: name.len() as u16,
            kind,
            flags,
            sizes,
            modified,
        });
    }

    /// A folder's own size is ignored; its `Sizes` is the sum of its children.
    pub fn push_dir(
        &mut self,
        key: u64,
        parent_key: u64,
        name: &[u16],
        modified: i64,
        flags: NodeFlags,
    ) {
        self.push(
            key,
            parent_key,
            KIND_DIR,
            name,
            Sizes::default(),
            modified,
            flags,
        );
    }

    /// `link_id` identifies the underlying file when it may have several
    /// hard links (MFT record number, file id). Of the files sharing an id,
    /// the one whose path sorts first is counted and every other one gets
    /// `EXTRA_LINK`; `None` is never grouped.
    pub fn push_file(
        &mut self,
        parent_key: u64,
        name: &[u16],
        sizes: Sizes,
        modified: i64,
        flags: NodeFlags,
        link_id: Option<u128>,
    ) {
        if let Some(id) = link_id {
            self.links.push(Link {
                id_hi: (id >> 64) as u64,
                id_lo: id as u64,
                entry: self.entries.len() as u32,
            });
        }
        self.push(0, parent_key, KIND_FILE, name, sizes, modified, flags);
    }

    /// An excluded key is never a node; entries whose parent chain reaches it
    /// are dropped (neither orphaned nor counted).
    pub fn push_excluded_dir(&mut self, key: u64) {
        self.excluded.insert(key);
    }

    pub fn build(self) -> Tree {
        self.build_with_dropped().0
    }

    pub(crate) fn build_with_dropped(mut self) -> (Tree, Dropped) {
        let n = self.entries.len();

        // 1. Resolve each entry's parent to an index.
        let mut dirs: HashMap<u64, u32> = HashMap::with_capacity(n);
        for (i, e) in self.entries.iter().enumerate() {
            if e.kind == KIND_DIR && !self.excluded.contains(&e.key) {
                dirs.entry(e.key).or_insert(i as u32);
            }
        }
        let mut parent: Vec<u32> = Vec::with_capacity(n + 1);
        parent.push(MISSING); // root
        for e in &self.entries[1..] {
            let own_excluded = e.kind == KIND_DIR && self.excluded.contains(&e.key);
            parent.push(if own_excluded || self.excluded.contains(&e.parent_key) {
                DROPPED
            } else {
                dirs.get(&e.parent_key).copied().unwrap_or(MISSING)
            });
        }
        drop(dirs);

        // 2. Classify: 1 = reachable from the root, 2 = dropped, 0 = orphan.
        let (start, list) = csr(&parent, n);
        let mut state = vec![0u8; n];
        let mut stack: Vec<u32> = Vec::new();
        let mark = |top: u32, value: u8, state: &mut [u8], stack: &mut Vec<u32>| {
            state[top as usize] = value;
            stack.push(top);
            while let Some(d) = stack.pop() {
                for &c in &list[start[d as usize] as usize..start[d as usize + 1] as usize] {
                    if state[c as usize] == 0 {
                        state[c as usize] = value;
                        stack.push(c);
                    }
                }
            }
        };
        mark(0, 1, &mut state, &mut stack);
        for i in 1..n {
            if parent[i] == DROPPED && state[i] == 0 {
                mark(i as u32, 2, &mut state, &mut stack);
            }
        }
        // Orphans: parent never arrived, then whatever is left (cycles).
        let mut orphan_tops: Vec<u32> = Vec::new();
        for i in 1..n {
            if parent[i] == MISSING && state[i] == 0 {
                orphan_tops.push(i as u32);
                mark(i as u32, 1, &mut state, &mut stack);
            }
        }
        for i in 1..n {
            if state[i] == 0 {
                orphan_tops.push(i as u32);
                mark(i as u32, 1, &mut state, &mut stack);
            }
        }
        let dropped = self.dropped(&parent, &state, (&start, &list));
        drop((start, list));

        // 3. Synthetic orphan node, attached under the root.
        let mut total = n;
        if !orphan_tops.is_empty() {
            let name: Vec<u16> = ORPHANED_NAME.encode_utf16().collect();
            let name_start = self.names.len() as u32;
            self.names.extend_from_slice(&name);
            self.entries.push(Entry {
                key: 0,
                parent_key: 0,
                name_start,
                name_len: name.len() as u16,
                kind: KIND_DIR,
                flags: NodeFlags::SYNTHETIC,
                sizes: Sizes::default(),
                modified: 0,
            });
            parent.push(0);
            state.push(1);
            for &t in &orphan_tops {
                parent[t as usize] = n as u32;
            }
            total = n + 1;
        }
        // Entries not reachable from the root are dropped; give them no parent.
        for i in 0..total {
            if state[i] != 1 {
                parent[i] = DROPPED;
            }
        }

        // Which hard link is counted: needs the final parents, before sums.
        mark_extra_links(
            &mut self.entries,
            &self.names,
            &parent,
            std::mem::take(&mut self.links),
        );

        // 4. Final child lists, from the corrected parents.
        let (start, mut list) = csr(&parent, total);

        // Subtree sums: reverse discovery order visits children before parents.
        let mut order: Vec<u32> = vec![0];
        let mut head = 0;
        while head < order.len() {
            let d = order[head] as usize;
            head += 1;
            order.extend_from_slice(&list[start[d] as usize..start[d + 1] as usize]);
        }
        let mut allocated = vec![0u64; total];
        let mut logical = vec![0u64; total];
        let mut files = vec![0u32; total];
        let mut modified: Vec<i64> = self.entries.iter().map(|e| e.modified).collect();
        for &i in order.iter().rev() {
            let i = i as usize;
            let e = &self.entries[i];
            if e.kind == KIND_FILE && !e.flags.contains(NodeFlags::EXTRA_LINK) {
                allocated[i] = e.sizes.allocated;
                logical[i] = e.sizes.logical;
                files[i] = 1;
            }
            if i != 0 {
                let p = parent[i] as usize;
                allocated[p] = allocated[p].saturating_add(allocated[i]);
                logical[p] = logical[p].saturating_add(logical[i]);
                files[p] += files[i];
                modified[p] = modified[p].max(modified[i]);
            }
        }
        drop(order);

        // Sort every child list: allocated desc, then name.
        for d in 0..total {
            let names = &self.names;
            let entries = &self.entries;
            let name_of = |i: u32| {
                let e = &entries[i as usize];
                &names[e.name_start as usize..e.name_start as usize + usize::from(e.name_len)]
            };
            list[start[d] as usize..start[d + 1] as usize].sort_unstable_by(|&a, &b| {
                let (sa, sb) = (
                    display_allocated(entries, &allocated, a),
                    display_allocated(entries, &allocated, b),
                );
                sb.cmp(&sa).then_with(|| name_of(a).cmp(name_of(b)))
            });
        }

        // 5. Lay out breadth-first so each folder's children are contiguous.
        let mut new_id = vec![0u32; total];
        let mut order: Vec<u32> = vec![0];
        let mut nodes: Vec<Node> = Vec::with_capacity(total);
        let mut head = 0;
        while head < order.len() {
            let d = order[head] as usize;
            let kids = &list[start[d] as usize..start[d + 1] as usize];
            let first_child = order.len() as u32;
            for &k in kids {
                new_id[k as usize] = order.len() as u32;
                order.push(k);
            }
            let e = &self.entries[d];
            nodes.push(Node {
                parent: if d == 0 {
                    NO_PARENT
                } else {
                    new_id[parent[d] as usize]
                },
                first_child,
                child_count: kids.len() as u32,
                name_start: e.name_start,
                file_count: files[d],
                allocated: display_allocated(&self.entries, &allocated, d as u32),
                logical: display_logical(&self.entries, &logical, d as u32),
                modified: modified[d],
                name_len: e.name_len,
                flags: e.flags.bits(),
                kind: e.kind,
            });
            head += 1;
        }

        let tree = Tree {
            nodes,
            names: self.names,
        };
        (tree, dropped)
    }

    /// `state` 1 is in the Tree, 2 is dropped; `parent` and the child lists
    /// still have the folders as they arrived.
    fn dropped(&self, parent: &[u32], state: &[u8], (start, list): (&[u32], &[u32])) -> Dropped {
        let mut dropped = Dropped::default();
        if self.excluded.is_empty() {
            return dropped;
        }
        let is_dropped = |l: &&Link| state[l.entry as usize] == 2;
        let mut counted: HashMap<(u64, u64), bool> = self
            .links
            .iter()
            .filter(is_dropped)
            .map(|l| ((l.id_hi, l.id_lo), false))
            .collect();
        let mut ids: HashMap<u32, (u64, u64)> = HashMap::new();
        if !counted.is_empty() {
            for l in &self.links {
                let id = (l.id_hi, l.id_lo);
                if let Some(counted) = counted.get_mut(&id) {
                    *counted |= state[l.entry as usize] == 1;
                    ids.insert(l.entry, id);
                }
            }
        }
        let mut stack: Vec<(u32, u64)> = Vec::new();
        for i in 1..parent.len() {
            let e = &self.entries[i];
            if parent[i] == DROPPED && state[i] == 2 {
                let top = if e.kind == KIND_DIR {
                    e.key
                } else {
                    e.parent_key
                };
                stack.push((i as u32, top));
            }
            while let Some((i, top)) = stack.pop() {
                let e = &self.entries[i as usize];
                if e.kind == KIND_DIR {
                    dropped.folders.insert(e.key, top);
                    let kids = &list[start[i as usize] as usize..start[i as usize + 1] as usize];
                    stack.extend(kids.iter().map(|&k| (k, top)));
                    continue;
                }
                let counted = ids.get(&i).and_then(|id| counted.get_mut(id));
                if counted.is_none_or(|c| !std::mem::replace(c, true)) {
                    let sum = dropped.files.entry(top).or_default();
                    *sum = sum.saturating_add(e.sizes.allocated);
                }
            }
        }
        dropped
    }
}

/// For every link id pushed more than once, keeps the in-tree entry whose
/// path (compared component by component, in UTF-16 code-unit order) sorts
/// first as the counted one and flags the others `EXTRA_LINK`. Entries that
/// were dropped (parent `DROPPED`) take no part.
fn mark_extra_links(entries: &mut [Entry], names: &[u16], parent: &[u32], mut links: Vec<Link>) {
    links.sort_unstable_by_key(|l| (l.id_hi, l.id_lo, l.entry));
    let name_of = |i: u32| {
        let e = &entries[i as usize];
        &names[e.name_start as usize..e.name_start as usize + usize::from(e.name_len)]
    };
    let path_of = |mut i: u32| {
        let mut comps: Vec<&[u16]> = Vec::new();
        while i != 0 && (i as usize) < parent.len() {
            comps.push(name_of(i));
            i = parent[i as usize];
        }
        comps.reverse();
        comps
    };
    let mut flagged: Vec<(u32, bool)> = Vec::new();
    for group in links.chunk_by(|a, b| (a.id_hi, a.id_lo) == (b.id_hi, b.id_lo)) {
        if group.len() < 2 {
            continue;
        }
        let live: Vec<u32> = group
            .iter()
            .map(|l| l.entry)
            .filter(|&e| parent[e as usize] != DROPPED)
            .collect();
        let Some(&first) = live.iter().min_by(|&&a, &&b| path_of(a).cmp(&path_of(b))) else {
            continue;
        };
        flagged.extend(live.iter().map(|&e| (e, e != first)));
    }
    for (e, extra) in flagged {
        entries[e as usize].flags.set(NodeFlags::EXTRA_LINK, extra);
    }
}

/// An extra link shows its own sizes; everything else shows its rolled-up total.
fn display_allocated(entries: &[Entry], allocated: &[u64], i: u32) -> u64 {
    let e = &entries[i as usize];
    if e.kind == KIND_FILE && e.flags.contains(NodeFlags::EXTRA_LINK) {
        e.sizes.allocated
    } else {
        allocated[i as usize]
    }
}

fn display_logical(entries: &[Entry], logical: &[u64], i: u32) -> u64 {
    let e = &entries[i as usize];
    if e.kind == KIND_FILE && e.flags.contains(NodeFlags::EXTRA_LINK) {
        e.sizes.logical
    } else {
        logical[i as usize]
    }
}

/// Children lists in compressed form: `start[d]..start[d + 1]` indexes `list`.
/// Entries whose parent is a sentinel (>= `count`) appear in no list.
fn csr(parent: &[u32], count: usize) -> (Vec<u32>, Vec<u32>) {
    let mut start = vec![0u32; count + 1];
    for (i, &p) in parent.iter().enumerate().take(count) {
        if i != 0 && (p as usize) < count {
            start[p as usize + 1] += 1;
        }
    }
    for d in 0..count {
        start[d + 1] += start[d];
    }
    let mut fill = start.clone();
    let mut list = vec![0u32; start[count] as usize];
    for (i, &p) in parent.iter().enumerate().take(count) {
        if i != 0 && (p as usize) < count {
            list[fill[p as usize] as usize] = i as u32;
            fill[p as usize] += 1;
        }
    }
    (start, list)
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use super::super::*;

    fn u(s: &str) -> Vec<u16> {
        s.encode_utf16().collect()
    }

    fn sz(allocated: u64, logical: u64) -> Sizes {
        Sizes { allocated, logical }
    }

    fn names(t: &Tree, id: NodeId) -> Vec<String> {
        t.children(id).map(|c| t.name_lossy(c)).collect()
    }

    fn find(t: &Tree, id: NodeId, name: &str) -> NodeId {
        t.children(id)
            .find(|&c| t.name_lossy(c) == name)
            .unwrap_or_else(|| panic!("no child {name}"))
    }

    const NONE: NodeFlags = NodeFlags::empty();

    #[test]
    fn node_is_at_most_64_bytes() {
        assert!(size_of::<Node>() <= 64);
    }

    #[test]
    fn children_sorted_by_allocated_desc() {
        let mut b = TreeBuilder::new(1, &u("C:"));
        b.push_file(1, &u("a"), sz(10, 10), 0, NONE, None);
        b.push_file(1, &u("b"), sz(30, 30), 0, NONE, None);
        b.push_file(1, &u("c"), sz(20, 20), 0, NONE, None);
        let t = b.build();
        assert_eq!(names(&t, t.root()), ["b", "c", "a"]);
        assert_eq!(t.parent(t.root()), None);
        assert_eq!(t.name_lossy(t.root()), "C:");
    }

    #[test]
    fn entries_with_flags_are_counted() {
        let (denied, link) = (NodeFlags::ACCESS_DENIED, NodeFlags::REPARSE);
        let mut b = TreeBuilder::new(1, &u("C:"));
        b.push_dir(2, 1, &u("a"), 0, denied);
        b.push_dir(3, 2, &u("b"), 0, denied | link);
        b.push_file(1, &u("c"), sz(1, 1), 0, link, None);
        let t = b.build();
        assert_eq!(t.count_with(denied), 2);
        assert_eq!(t.count_with(denied | link), 1);
        assert_eq!(t.count_with(NodeFlags::CLOUD), 0);
    }

    #[test]
    fn equal_allocated_sorted_by_name() {
        let mut b = TreeBuilder::new(1, &u("C:"));
        b.push_file(1, &u("z"), sz(5, 5), 0, NONE, None);
        b.push_file(1, &u("m"), sz(5, 5), 0, NONE, None);
        let t = b.build();
        assert_eq!(names(&t, t.root()), ["m", "z"]);
    }

    #[test]
    fn parents_may_arrive_after_children() {
        let mut b = TreeBuilder::new(1, &u("C:"));
        b.push_file(7, &u("f"), sz(5, 5), 0, NONE, None);
        b.push_dir(7, 1, &u("d"), 0, NONE);
        let t = b.build();
        let d = find(&t, t.root(), "d");
        assert_eq!(t.kind(d), NodeKind::Dir);
        assert_eq!(names(&t, d), ["f"]);
        assert_eq!(t.sizes(t.root()).allocated, 5);
        assert_eq!(t.len(), 3);
    }

    #[test]
    fn folder_sizes_are_subtree_sums() {
        let mut b = TreeBuilder::new(1, &u("C:"));
        b.push_dir(2, 1, &u("d1"), 0, NONE);
        b.push_dir(3, 2, &u("d2"), 0, NONE);
        b.push_file(3, &u("f"), sz(4096, 100), 0, NONE, None);
        b.push_file(1, &u("g"), sz(8192, 9000), 0, NONE, None);
        let t = b.build();
        assert_eq!(t.sizes(t.root()), sz(12288, 9100));
        assert_eq!(t.file_count(t.root()), 2);
        let d1 = find(&t, t.root(), "d1");
        assert_eq!(t.sizes(d1), sz(4096, 100));
        assert_eq!(t.file_count(d1), 1);
    }

    #[test]
    fn extra_links_shown_but_not_counted() {
        let mut b = TreeBuilder::new(1, &u("C:"));
        b.push_file(1, &u("x"), sz(100, 100), 0, NONE, None);
        b.push_file(1, &u("x2"), sz(100, 100), 0, NodeFlags::EXTRA_LINK, None);
        let t = b.build();
        assert_eq!(t.sizes(t.root()).allocated, 100);
        assert_eq!(t.file_count(t.root()), 1);
        assert_eq!(t.children(t.root()).len(), 2);
        let x2 = find(&t, t.root(), "x2");
        assert!(t.flags(x2).contains(NodeFlags::EXTRA_LINK));
    }

    /// Flags of the file at `path` (folders by name from the root).
    fn flags_at(t: &Tree, path: &[&str]) -> NodeFlags {
        let mut id = t.root();
        for p in path {
            id = find(t, id, p);
        }
        t.flags(id)
    }

    #[test]
    fn counted_link_is_the_first_path_whatever_the_push_order() {
        for reversed in [false, true] {
            let mut b = TreeBuilder::new(1, &u("C:"));
            b.push_dir(2, 1, &u("a"), 0, NONE);
            b.push_dir(3, 1, &u("a b"), 0, NONE);
            let mut files = vec![(3u64, "x"), (2u64, "x")];
            if reversed {
                files.reverse();
            }
            for (parent, name) in files {
                b.push_file(parent, &u(name), sz(100, 90), 0, NONE, Some(7));
            }
            let t = b.build();
            // Component order: "a" sorts before "a b" (a plain string
            // compare would put "a b\x" first: a space sorts before \).
            assert!(!flags_at(&t, &["a", "x"]).contains(NodeFlags::EXTRA_LINK));
            assert!(flags_at(&t, &["a b", "x"]).contains(NodeFlags::EXTRA_LINK));
            assert_eq!(t.sizes(t.root()), sz(100, 90));
            assert_eq!(t.file_count(t.root()), 1);
            let ab = find(&t, t.root(), "a b");
            assert_eq!(t.sizes(ab), sz(0, 0));
            assert_eq!(t.sizes(find(&t, ab, "x")), sz(100, 90));
        }
    }

    #[test]
    fn three_links_across_folders_count_once() {
        let mut b = TreeBuilder::new(1, &u("C:"));
        b.push_file(4, &u("m"), sz(10, 10), 0, NONE, Some(1 << 100));
        b.push_dir(2, 1, &u("z"), 0, NONE);
        b.push_file(2, &u("a"), sz(10, 10), 0, NONE, Some(1 << 100));
        b.push_dir(4, 3, &u("deep"), 0, NONE);
        b.push_dir(3, 1, &u("b"), 0, NONE);
        b.push_file(1, &u("q"), sz(10, 10), 0, NONE, Some(1 << 100));
        // Unrelated id: its own group of one, always counted.
        b.push_file(2, &u("solo"), sz(5, 5), 0, NONE, Some(2));
        let t = b.build();
        assert!(!flags_at(&t, &["b", "deep", "m"]).contains(NodeFlags::EXTRA_LINK));
        assert!(flags_at(&t, &["q"]).contains(NodeFlags::EXTRA_LINK));
        assert!(flags_at(&t, &["z", "a"]).contains(NodeFlags::EXTRA_LINK));
        assert!(!flags_at(&t, &["z", "solo"]).contains(NodeFlags::EXTRA_LINK));
        assert_eq!(t.sizes(t.root()).allocated, 15);
        assert_eq!(t.file_count(t.root()), 2);
        assert_eq!(t.sizes(find(&t, t.root(), "b")).allocated, 10);
        assert_eq!(t.sizes(find(&t, t.root(), "z")).allocated, 5);
    }

    #[test]
    fn files_without_link_ids_are_never_grouped() {
        let mut b = TreeBuilder::new(1, &u("C:"));
        b.push_file(1, &u("a"), sz(10, 10), 0, NONE, None);
        b.push_file(1, &u("b"), sz(10, 10), 0, NONE, None);
        let t = b.build();
        assert_eq!(t.sizes(t.root()).allocated, 20);
        assert_eq!(t.file_count(t.root()), 2);
        assert!(t.children(t.root()).all(|c| t.flags(c).is_empty()));
    }

    #[test]
    fn dropped_links_do_not_win() {
        // The link under an excluded folder is not in the tree, so the
        // remaining one is counted even though "$x" sorts first.
        let mut b = TreeBuilder::new(1, &u("C:"));
        b.push_excluded_dir(9);
        b.push_dir(9, 1, &u("$x"), 0, NONE);
        b.push_file(9, &u("f"), sz(10, 10), 0, NONE, Some(3));
        b.push_file(1, &u("g"), sz(10, 10), 0, NONE, Some(3));
        let t = b.build();
        assert!(!flags_at(&t, &["g"]).contains(NodeFlags::EXTRA_LINK));
        assert_eq!(t.sizes(t.root()).allocated, 10);
    }

    #[test]
    fn orphans_go_under_orphaned_node() {
        let mut b = TreeBuilder::new(1, &u("C:"));
        b.push_file(999, &u("lost"), sz(40, 40), 0, NONE, None);
        let t = b.build();
        let o = find(&t, t.root(), ORPHANED_NAME);
        assert!(t.flags(o).contains(NodeFlags::SYNTHETIC));
        assert_eq!(t.kind(o), NodeKind::Dir);
        assert_eq!(names(&t, o), ["lost"]);
        assert_eq!(t.sizes(t.root()).allocated, 40);

        let mut b = TreeBuilder::new(1, &u("C:"));
        b.push_file(1, &u("ok"), sz(1, 1), 0, NONE, None);
        let t = b.build();
        assert_eq!(names(&t, t.root()), ["ok"]);
    }

    #[test]
    fn excluded_subtrees_are_dropped() {
        let mut b = TreeBuilder::new(1, &u("C:"));
        b.push_excluded_dir(11);
        b.push_dir(20, 11, &u("sub"), 0, NONE);
        b.push_file(20, &u("x"), sz(50, 50), 0, NONE, None);
        b.push_file(11, &u("y"), sz(7, 7), 0, NONE, None);
        let t = b.build();
        assert_eq!(t.sizes(t.root()).allocated, 0);
        assert_eq!(t.len(), 1);
    }

    #[test]
    fn dropped_files_are_added_up_by_top_folder() {
        let none = NodeFlags::empty();
        let mut b = TreeBuilder::new(0, &u("C:"));
        b.push_excluded_dir(11);
        b.push_file(3, &u("deep"), sz(100, 1), 0, none, None);
        b.push_dir(3, 2, &u("in"), 0, none);
        b.push_file(2, &u("a"), sz(20, 1), 0, none, None);
        b.push_dir(2, 11, &u("top"), 0, none);
        b.push_dir(4, 11, &u("empty"), 0, none);
        b.push_file(11, &u("own"), sz(3, 1), 0, none, None);
        b.push_file(0, &u("kept"), sz(1000, 1), 0, none, None);
        let (t, dropped) = b.build_with_dropped();
        assert_eq!(names(&t, t.root()), ["kept"]);
        assert_eq!(dropped.folders, HashMap::from([(2, 2), (3, 2), (4, 4)]));
        assert_eq!(dropped.files, HashMap::from([(2, 120), (11, 3)]));
    }

    #[test]
    fn a_dropped_hard_link_counts_once() {
        let none = NodeFlags::empty();
        let mut b = TreeBuilder::new(0, &u("C:"));
        b.push_excluded_dir(11);
        // Both links dropped, and one of them in the Tree.
        for (parent, name, id) in [(11, "a", 1), (11, "b", 1), (11, "c", 2), (0, "d", 2)] {
            b.push_file(parent, &u(name), sz(10, 10), 0, none, Some(id));
        }
        let (t, dropped) = b.build_with_dropped();
        assert_eq!(t.sizes(t.root()).allocated, 10);
        assert_eq!(dropped.files, HashMap::from([(11, 10)]));
    }

    #[test]
    fn dir_cycle_does_not_hang() {
        let mut b = TreeBuilder::new(1, &u("C:"));
        b.push_dir(2, 3, &u("a"), 0, NONE);
        b.push_dir(3, 2, &u("b"), 0, NONE);
        b.push_file(3, &u("f"), sz(9, 9), 0, NONE, None);
        let t = b.build();
        let o = find(&t, t.root(), ORPHANED_NAME);
        assert_eq!(t.sizes(o).allocated, 9);
        assert_eq!(t.len(), 5);
    }

    #[test]
    fn name_roundtrips_unpaired_surrogate() {
        let mut b = TreeBuilder::new(1, &u("C:"));
        b.push_file(1, &[0xD800, 0x61], sz(1, 1), 0, NONE, None);
        let t = b.build();
        let f = t.children(t.root()).next().unwrap();
        assert_eq!(t.name_utf16(f), &[0xD800, 0x61]);
    }

    #[test]
    fn path_is_rebuilt() {
        let mut b = TreeBuilder::new(1, &u("C:"));
        b.push_dir(2, 1, &u("d"), 0, NONE);
        b.push_file(2, &u("f"), sz(1, 1), 0, NONE, None);
        let t = b.build();
        let d = find(&t, t.root(), "d");
        let f = find(&t, d, "f");
        assert_eq!(t.path_utf16(f), u("C:\\d\\f"));
        assert_eq!(t.path_utf16(t.root()), u("C:"));
    }

    #[test]
    fn modified_of_folder_is_max_of_subtree() {
        let mut b = TreeBuilder::new(1, &u("C:"));
        b.push_dir(2, 1, &u("d"), 5, NONE);
        b.push_file(2, &u("f"), sz(1, 1), 50, NONE, None);
        b.push_file(1, &u("g"), sz(1, 1), 20, NONE, None);
        let t = b.build();
        let d = find(&t, t.root(), "d");
        assert_eq!(t.modified(d), 50);
        assert_eq!(t.modified(t.root()), 50);
    }

    #[test]
    fn deep_chain_does_not_overflow_stack() {
        let mut b = TreeBuilder::new(1, &u("C:"));
        for k in 2..200_000u64 {
            b.push_dir(k, k - 1, &u("d"), 0, NONE);
        }
        b.push_file(199_999, &u("f"), sz(3, 3), 0, NONE, None);
        let t = b.build();
        assert_eq!(t.sizes(t.root()).allocated, 3);
    }
}
