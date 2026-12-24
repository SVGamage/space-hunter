//! What grew on a Volume since a [`Snapshot`].
//!
//! Folder totals are exact on both sides, so the change of a folder is too.
//! Files under [`LARGE_FILE`] are only in those totals: whatever the listed
//! entries of a folder don't explain is its [`Comparison::rest`].

use std::cmp::Reverse;
use std::collections::HashMap;
use std::ops::Range;

use super::{DENIED, EXTRA_LINK, FOLDER, LARGE_FILE, Snapshot};
use crate::cleanup::path::fold;
use crate::scan::CancelToken;
use crate::tree::{NodeFlags, NodeId, NodeKind, ORPHANED_NAME, Tree};

/// Smaller changes are not listed.
const LISTED: u64 = LARGE_FILE;
/// Up to so many names are looked through one by one.
const FEW: usize = 8;
/// How many folders are compared between two looks at the cancel token.
const BETWEEN_CHECKS: usize = 1024;

/// An entry of a [`Comparison`].
#[derive(Copy, Clone, Eq, PartialEq, Hash, Debug)]
pub struct ChangeId(u32);

impl ChangeId {
    /// Position in the Comparison, below [`Comparison::len`]; for tables with
    /// one entry per change.
    pub fn index(self) -> usize {
        self.0 as usize
    }
}

#[derive(Copy, Clone, Eq, PartialEq, Debug)]
pub enum ChangeState {
    /// It was there before, and still is.
    Changed,
    New,
    /// A large file that the Snapshot doesn't have. It may have been there,
    /// under [`LARGE_FILE`]; the change is its whole size then too.
    NewOrWasSmall,
    Gone,
    /// The file has several paths, and only one of them counts: this one now
    /// and another one before, or the other way round.
    LinkMoved,
    /// One of the Scans could not open the folder (R60), or only an MFT Scan
    /// can see it, and the other one was a Walk Scan.
    NotCompared,
}

#[derive(Copy, Clone, Eq, PartialEq, Debug)]
pub struct Change {
    /// `None` if it is gone.
    pub node: Option<NodeId>,
    pub kind: NodeKind,
    pub state: ChangeState,
    /// Allocated Size then. 0 if it wasn't there, was too small to be known,
    /// or was counted at another path.
    pub before: u64,
    /// Allocated Size now; 0 if it is gone or counted at another path.
    pub now: u64,
    /// Without what can't be compared.
    pub change: i64,
    /// How much of it, or below it, can't be compared: the larger of before
    /// and now, for each such folder.
    pub not_compared: u64,
}

struct Listed {
    change: Change,
    first_child: u32,
    child_count: u32,
    name_start: u32,
    name_len: u16,
    rest: i64,
}

/// What changed by at least 1 MiB, as a tree with the Volume at the root.
/// Children lie next to each other, the biggest growth first.
pub struct Comparison {
    listed: Vec<Listed>,
    names: Vec<u16>,
}

impl Comparison {
    /// The Volume as a whole; it is there even if nothing changed.
    pub fn root(&self) -> ChangeId {
        ChangeId(0)
    }

    pub fn len(&self) -> usize {
        self.listed.len()
    }

    /// Whether there is nothing to list below the root.
    pub fn is_empty(&self) -> bool {
        self.listed.len() == 1
    }

    pub fn get(&self, id: ChangeId) -> Change {
        self.listed[id.index()].change
    }

    /// The biggest growth first, then what shrank or is gone.
    pub fn children(&self, id: ChangeId) -> impl ExactSizeIterator<Item = ChangeId> + '_ {
        let l = &self.listed[id.index()];
        (l.first_child..l.first_child + l.child_count).map(ChangeId)
    }

    /// The changes in a folder that are too small to be listed, together.
    pub fn rest(&self, id: ChangeId) -> i64 {
        self.listed[id.index()].rest
    }

    pub fn name(&self, id: ChangeId) -> &[u16] {
        let l = &self.listed[id.index()];
        let start = l.name_start as usize;
        &self.names[start..start + usize::from(l.name_len)]
    }

    /// What changed about an entry of the Tree that was compared. `None` if
    /// it is not listed, because too little did.
    pub fn of(&self, tree: &Tree, node: NodeId) -> Option<ChangeId> {
        let mut way: Vec<NodeId> = std::iter::successors(Some(node), |&n| tree.parent(n)).collect();
        // The root.
        way.pop();
        let mut at = self.root();
        for step in way.into_iter().rev() {
            at = self
                .children(at)
                .find(|&c| self.get(c).node == Some(step))?;
        }
        Some(at)
    }

    /// The way from the root down to where most of the growth is: each entry
    /// holds at least half of the growth of the one before it. Empty if the
    /// Volume did not grow. The last one can be a file.
    pub fn main_growth(&self) -> Vec<ChangeId> {
        let mut way = Vec::new();
        let mut next = Some(self.root());
        while let Some(id) = next {
            let growth = self.get(id).change;
            if growth <= 0 {
                break;
            }
            way.push(id);
            next = self
                .children(id)
                .next()
                .filter(|&c| self.get(c).change >= growth - self.get(c).change);
        }
        way
    }
}

/// An entry of the Snapshot, of the Tree, or of both.
struct Pair {
    parent: u32,
    before: Option<u32>,
    now: Option<NodeId>,
    children: Range<u32>,
    change: Change,
    /// Parts of `change.before` and `change.now` that can't be compared.
    hidden_before: u64,
    hidden_now: u64,
    listed: bool,
}

/// `None` if it was cancelled.
pub fn compare(before: &Snapshot, now: &Tree, cancel: &CancelToken) -> Option<Comparison> {
    let mut pairs = match_up(before, now, cancel)?;
    add_up(&mut pairs);
    Some(list(before, now, &pairs))
}

/// Pairs of all folders, and of the files that changed enough to be listed.
/// Breadth-first, so the children of a folder are next to each other.
fn match_up(before: &Snapshot, now: &Tree, cancel: &CancelToken) -> Option<Vec<Pair>> {
    let mut pairs = vec![pair(before, now, 0, Some(0), Some(now.root()), false)];
    let mut head = 0;
    while head < pairs.len() {
        if head % BETWEEN_CHECKS == 0 && cancel.is_cancelled() {
            return None;
        }
        let p = &pairs[head];
        let first = pairs.len() as u32;
        if p.change.kind == NodeKind::Dir && p.change.state != ChangeState::NotCompared {
            let (was, is) = (p.before, p.now);
            let new_folder = was.is_none();
            each_child(before, now, was, is, |b, n| {
                let mut p = pair(before, now, head as u32, b, n, new_folder);
                if head == 0 && only_mft(before, now, &p) {
                    p.hide();
                }
                let size = p.change.change.unsigned_abs().max(p.change.not_compared);
                if p.change.kind == NodeKind::Dir || size >= LISTED {
                    pairs.push(p);
                }
            });
        }
        pairs[head].children = first..pairs.len() as u32;
        head += 1;
    }
    (!cancel.is_cancelled()).then_some(pairs)
}

impl Pair {
    /// Makes it [`ChangeState::NotCompared`].
    fn hide(&mut self) {
        let c = &mut self.change;
        c.state = ChangeState::NotCompared;
        c.change = 0;
        c.not_compared = c.before.max(c.now);
        (self.hidden_before, self.hidden_now) = (c.before, c.now);
    }

    fn name<'a>(&self, before: &'a Snapshot, now: &'a Tree) -> &'a [u16] {
        match (self.now, self.before) {
            (Some(n), _) => now.name_utf16(n),
            (None, Some(b)) => before.name(b),
            (None, None) => &[],
        }
    }
}

/// Whether a child of the root is missing on one side because that was a Walk
/// Scan: only an MFT Scan finds files without a folder.
fn only_mft(before: &Snapshot, now: &Tree, p: &Pair) -> bool {
    let one_sided = p.before.is_some() != p.now.is_some();
    let name = p.name(before, now).iter().copied();
    one_sided && name.eq(ORPHANED_NAME.encode_utf16())
}

fn pair(
    before: &Snapshot,
    now: &Tree,
    parent: u32,
    was: Option<u32>,
    is: Option<NodeId>,
    new_folder: bool,
) -> Pair {
    let entry = was.map(|b| &before.entries[b as usize]);
    let node_flags = is.map_or(NodeFlags::empty(), |n| now.flags(n));
    let folder = match is {
        Some(n) => now.kind(n) == NodeKind::Dir,
        None => entry.is_some_and(|e| e.flags & FOLDER != 0),
    };
    let was_link = entry.is_some_and(|e| e.flags & EXTRA_LINK != 0);
    let is_link = !folder && node_flags.contains(NodeFlags::EXTRA_LINK);
    let old = entry.map_or(0, |e| e.allocated);
    // The Tree gives a further link its full size, but no folder counts it.
    let new = is
        .filter(|_| !is_link)
        .map_or(0, |n| now.sizes(n).allocated);
    let denied = entry.is_some_and(|e| e.flags & DENIED != 0)
        || node_flags.contains(NodeFlags::ACCESS_DENIED);
    let state = match (entry, is) {
        (Some(_), None) => ChangeState::Gone,
        (Some(_), Some(_)) if was_link != is_link => ChangeState::LinkMoved,
        (Some(_), Some(_)) => ChangeState::Changed,
        (None, _) if folder || new_folder => ChangeState::New,
        (None, _) => ChangeState::NewOrWasSmall,
    };
    let mut pair = Pair {
        parent,
        before: was,
        now: is,
        children: 0..0,
        change: Change {
            node: is,
            kind: if folder {
                NodeKind::Dir
            } else {
                NodeKind::File
            },
            state,
            before: old,
            now: new,
            change: difference(new, old),
            not_compared: 0,
        },
        hidden_before: 0,
        hidden_now: 0,
        listed: false,
    };
    if folder && denied {
        pair.hide();
    }
    pair
}

fn difference(now: u64, before: u64) -> i64 {
    now.wrapping_sub(before) as i64
}

/// Calls `found` for every child of the two folders that matters: what both
/// have, folders of one side, and large files of one side.
fn each_child(
    before: &Snapshot,
    now: &Tree,
    was: Option<u32>,
    is: Option<NodeId>,
    mut found: impl FnMut(Option<u32>, Option<NodeId>),
) {
    let olds = was.map_or(0..0, |b| before.children(b));
    let folder = |b: u32| before.entries[b as usize].flags & FOLDER != 0;
    let is_folder = |n: NodeId| now.kind(n) == NodeKind::Dir;
    // A small file matters only if it was large before.
    let matters = |n: NodeId| is_folder(n) || now.sizes(n).allocated >= LARGE_FILE;

    // First by the exact name: a folder can hold two that differ in case.
    let mut exact = Names::of(olds.clone().map(|b| (folder(b), before.name(b), b)));
    let mut left: Vec<NodeId> = Vec::new();
    for n in is.into_iter().flat_map(|n| now.children(n)) {
        match exact.take(is_folder(n), now.name_utf16(n)) {
            Some(b) => found(Some(b), Some(n)),
            None if matters(n) || exact.left > 0 => left.push(n),
            None => {}
        }
    }

    // Then without regard to case.
    let folded = |name: &[u16]| name.iter().map(|&u| fold(u)).collect::<Vec<u16>>();
    let gone: Vec<u32> = exact.rest().collect();
    let names: Vec<Vec<u16>> = gone.iter().map(|&b| folded(before.name(b))).collect();
    let entries = gone.iter().zip(&names);
    let mut loose = Names::of(entries.map(|(&b, name)| (folder(b), &name[..], b)));
    for n in left {
        let same = (loose.left > 0)
            .then(|| loose.take(is_folder(n), &folded(now.name_utf16(n))))
            .flatten();
        if same.is_some() || matters(n) {
            found(same, Some(n));
        }
    }
    for b in loose.rest() {
        found(Some(b), None);
    }
}

/// Entries of one folder by kind and name. Each can be taken once.
struct Names<'a> {
    entries: Vec<(bool, &'a [u16], Option<u32>)>,
    /// Only for many entries. Of equal names, which no real folder has, only
    /// the first can be found.
    map: HashMap<(bool, &'a [u16]), usize>,
    /// How many are not taken yet.
    left: usize,
}

impl<'a> Names<'a> {
    fn of(entries: impl Iterator<Item = (bool, &'a [u16], u32)>) -> Self {
        let entries: Vec<_> = entries.map(|(f, name, b)| (f, name, Some(b))).collect();
        let mut map = HashMap::new();
        if entries.len() > FEW {
            map.reserve(entries.len());
            for (i, &(folder, name, _)) in entries.iter().enumerate() {
                map.entry((folder, name)).or_insert(i);
            }
        }
        Names {
            left: entries.len(),
            entries,
            map,
        }
    }

    fn take(&mut self, folder: bool, name: &[u16]) -> Option<u32> {
        let at = if self.entries.len() > FEW {
            *self.map.get(&(folder, name))?
        } else {
            self.entries
                .iter()
                .position(|e| (e.0, e.1) == (folder, name))?
        };
        let entry = self.entries[at].2.take()?;
        self.left -= 1;
        Some(entry)
    }

    fn rest(&self) -> impl Iterator<Item = u32> + '_ {
        self.entries.iter().filter_map(|e| e.2)
    }
}

/// Takes what can't be compared out of every folder above it, and finds what
/// to list. Children come after their folder, so this goes backwards.
fn add_up(pairs: &mut [Pair]) {
    for i in (0..pairs.len()).rev() {
        let p = &mut pairs[i];
        let c = &mut p.change;
        if c.kind == NodeKind::Dir && c.state != ChangeState::NotCompared {
            c.change = difference(c.now - p.hidden_now, c.before - p.hidden_before);
        }
        let large = c.change.unsigned_abs() >= LISTED
            || c.state == ChangeState::NotCompared && c.not_compared >= LISTED;
        p.listed |= large || i == 0;
        if i == 0 {
            break;
        }
        let (listed, not_compared) = (p.listed, c.not_compared);
        let (hidden_before, hidden_now) = (p.hidden_before, p.hidden_now);
        let parent = &mut pairs[p.parent as usize];
        parent.listed |= listed;
        parent.hidden_before += hidden_before;
        parent.hidden_now += hidden_now;
        parent.change.not_compared = parent.change.not_compared.saturating_add(not_compared);
    }
}

fn list(before: &Snapshot, now: &Tree, pairs: &[Pair]) -> Comparison {
    let mut listed: Vec<Listed> = Vec::new();
    let mut names: Vec<u16> = Vec::new();
    // The pair behind each listed entry, in the same order.
    let mut order: Vec<u32> = vec![0];
    let mut head = 0;
    while head < order.len() {
        let p = &pairs[order[head] as usize];
        let first = order.len();
        order.extend(p.children.clone().filter(|&c| pairs[c as usize].listed));
        order[first..].sort_unstable_by_key(|&c| {
            let p = &pairs[c as usize];
            (
                Reverse(p.change.change),
                p.name(before, now),
                p.change.kind as u8,
            )
        });
        let sum = order[first..].iter().fold(0i64, |s, &c| {
            s.wrapping_add(pairs[c as usize].change.change)
        });
        let name = p.name(before, now);
        listed.push(Listed {
            change: p.change,
            first_child: first as u32,
            child_count: (order.len() - first) as u32,
            name_start: names.len() as u32,
            name_len: name.len() as u16,
            rest: if p.change.kind == NodeKind::Dir {
                p.change.change.wrapping_sub(sum)
            } else {
                0
            },
        });
        names.extend_from_slice(name);
        head += 1;
    }
    Comparison { listed, names }
}

#[cfg(test)]
mod tests {
    use super::super::testing::*;
    use super::*;
    use crate::tree::{Sizes, TreeBuilder};
    use crate::view::testing::{Rng, tree, u};

    fn diff(before: &Tree, now: &Tree) -> Comparison {
        compare(&snapshot(before), now, &CancelToken::default()).unwrap()
    }

    fn at(c: &Comparison, path: &str) -> Option<ChangeId> {
        path.split('\\').try_fold(c.root(), |id, name| {
            c.children(id).find(|&n| c.name(n) == u(name))
        })
    }

    /// State and change of the entry at `path`.
    fn seen(c: &Comparison, path: &str) -> Option<(ChangeState, i64)> {
        at(c, path).map(|id| (c.get(id).state, c.get(id).change))
    }

    fn root(c: &Comparison) -> Change {
        c.get(c.root())
    }

    const M: i64 = MIB as i64;

    /// A folder or file for [`build`]: the folder's position, name, and for a
    /// file its size and which file it is a path of.
    enum Item<'a> {
        Dir(u64, &'a str, NodeFlags),
        File(u64, &'a str, u64, Option<u128>),
    }
    use Item::{Dir, File};

    /// The root is 0, and the first item is 1.
    fn build(items: &[Item]) -> Tree {
        let mut b = TreeBuilder::new(0, &u("C:"));
        for (key, item) in (1..).zip(items) {
            match *item {
                Dir(parent, name, flags) => b.push_dir(key, parent, &u(name), 0, flags),
                File(parent, name, allocated, link) => {
                    let sizes = Sizes {
                        allocated,
                        logical: allocated,
                    };
                    b.push_file(parent, &u(name), sizes, 0, NodeFlags::empty(), link);
                }
            }
        }
        b.build()
    }

    const OPEN: NodeFlags = NodeFlags::empty();
    const SHUT: NodeFlags = NodeFlags::ACCESS_DENIED;

    #[test]
    fn same_tree_has_no_changes() {
        let mut rng = Rng(21);
        for n in [0, 10, 800] {
            let t = mixed_tree(&mut rng, n);
            let c = diff(&t, &t);
            assert!(c.is_empty(), "{n}");
            assert_eq!((root(&c).change, c.rest(c.root())), (0, 0));
            assert_eq!(c.main_growth(), []);
        }
    }

    #[test]
    fn growth_reaches_every_folder_above() {
        let before = tree(&[("a\\b\\f", 10 * MIB), ("a\\g", 3 * MIB), ("h", MIB)]);
        let now = tree(&[("a\\b\\f", 15 * MIB), ("a\\g", 3 * MIB), ("h", MIB)]);
        let c = diff(&before, &now);
        for path in ["a", "a\\b", "a\\b\\f"] {
            assert_eq!(
                seen(&c, path),
                Some((ChangeState::Changed, 5 * M)),
                "{path}"
            );
        }
        assert_eq!(root(&c).change, 5 * M);
        assert_eq!((root(&c).before, root(&c).now), (14 * MIB, 19 * MIB));
        assert_eq!((seen(&c, "h"), seen(&c, "a\\g")), (None, None));
    }

    #[test]
    fn new_and_gone_folders() {
        let before = tree(&[("old\\x\\f", 4 * MIB), ("old\\small", 9), ("stay", 1)]);
        let now = tree(&[("new\\y\\g", 7 * MIB), ("new\\small", 5), ("stay", 1)]);
        let c = diff(&before, &now);
        for (path, change) in [
            ("old", -4 * M - 9),
            ("old\\x", -4 * M),
            ("old\\x\\f", -4 * M),
        ] {
            assert_eq!(seen(&c, path), Some((ChangeState::Gone, change)), "{path}");
            assert_eq!(c.get(at(&c, path).unwrap()).node, None);
        }
        for (path, change) in [("new", 7 * M + 5), ("new\\y", 7 * M), ("new\\y\\g", 7 * M)] {
            assert_eq!(seen(&c, path), Some((ChangeState::New, change)), "{path}");
        }
        assert_eq!(c.rest(at(&c, "old").unwrap()), -9);
        assert_eq!(root(&c).change, 3 * M - 4);
        // Growth first.
        let order: Vec<_> = c.children(c.root()).map(|i| c.name(i).to_vec()).collect();
        assert_eq!(order, [u("new"), u("old")]);
    }

    #[test]
    fn small_files_show_at_their_folder() {
        let files: Vec<(String, u64)> = (0..20).map(|i| (format!("cache\\{i}"), MIB / 2)).collect();
        let files: Vec<(&str, u64)> = files.iter().map(|(p, s)| (&p[..], *s)).collect();
        let c = diff(&tree(&files[..5]), &tree(&files));
        let cache = at(&c, "cache").unwrap();
        assert_eq!(c.get(cache).change, 15 * M / 2);
        assert_eq!(c.children(cache).len(), 0);
        assert_eq!(c.rest(cache), 15 * M / 2);
    }

    #[test]
    fn a_file_that_shrank_below_the_limit_is_exact() {
        let c = diff(&tree(&[("f", 5 * MIB)]), &tree(&[("f", 100)]));
        assert_eq!(seen(&c, "f"), Some((ChangeState::Changed, 100 - 5 * M)));
        assert_eq!(c.rest(c.root()), 0);
        // By a hair: too little to be listed.
        let c = diff(&tree(&[("f", MIB)]), &tree(&[("f", 100)]));
        assert_eq!(seen(&c, "f"), None);
        assert_eq!(c.rest(c.root()), 100 - M);
    }

    #[test]
    fn new_or_was_small_only_where_it_is_unknown() {
        let before = tree(&[("a\\grew", 1000), ("a\\other", 1)]);
        let now = tree(&[("a\\grew", 3 * MIB), ("a\\other", 1), ("b\\f", 3 * MIB)]);
        let c = diff(&before, &now);
        assert_eq!(
            seen(&c, "a\\grew"),
            Some((ChangeState::NewOrWasSmall, 3 * M))
        );
        let a = at(&c, "a").unwrap();
        assert_eq!((c.get(a).change, c.rest(a)), (3 * M - 1000, -1000));
        assert_eq!(seen(&c, "b\\f"), Some((ChangeState::New, 3 * M)));
    }

    #[test]
    fn moved_inside_a_folder_is_visible() {
        let before = tree(&[("a\\x\\f", 9 * MIB), ("a\\y\\", 0)]);
        let now = tree(&[("a\\x\\", 0), ("a\\y\\f", 9 * MIB)]);
        let c = diff(&before, &now);
        assert_eq!(seen(&c, "a"), Some((ChangeState::Changed, 0)));
        assert_eq!(seen(&c, "a\\x\\f"), Some((ChangeState::Gone, -9 * M)));
        assert_eq!(
            seen(&c, "a\\y\\f"),
            Some((ChangeState::NewOrWasSmall, 9 * M))
        );
        assert_eq!(c.main_growth(), []);
    }

    #[test]
    fn case_changes_are_no_change() {
        let before = tree(&[("Users\\Ärger.BIN", 9 * MIB), ("x\\f", 5 * MIB)]);
        let now = tree(&[("USERS\\ärger.bin", 9 * MIB), ("X\\F", 7 * MIB)]);
        let c = diff(&before, &now);
        assert_eq!(seen(&c, "USERS"), None);
        assert_eq!(seen(&c, "X\\F"), Some((ChangeState::Changed, 2 * M)));
        // Also in a folder with many entries.
        let many = |name: fn(i32) -> String| {
            let files: Vec<String> = (0..40).map(name).collect();
            let files: Vec<_> = files.iter().map(|f| (&f[..], 2 * MIB)).collect();
            tree(&files)
        };
        let c = diff(&many(|i| format!("File{i}")), &many(|i| format!("fILE{i}")));
        assert!(c.is_empty());
    }

    /// Possible on NTFS, in folders made for Linux programs.
    #[test]
    fn two_names_that_differ_in_case_only() {
        let before = tree(&[("Make", 5 * MIB), ("make", 2 * MIB)]);
        let now = tree(&[("Make", 5 * MIB), ("make", 9 * MIB)]);
        let c = diff(&before, &now);
        assert_eq!(seen(&c, "make"), Some((ChangeState::Changed, 7 * M)));
        assert_eq!(seen(&c, "Make"), None);
        // One of the two is gone.
        let c = diff(&before, &tree(&[("make", 2 * MIB)]));
        assert_eq!(seen(&c, "Make"), Some((ChangeState::Gone, -5 * M)));
        assert_eq!(seen(&c, "make"), None);
    }

    #[test]
    fn file_became_folder() {
        let c = diff(&tree(&[("x", 5 * MIB)]), &tree(&[("x\\f", 5 * MIB)]));
        let states: Vec<_> = c
            .children(c.root())
            .map(|i| (c.get(i).kind, c.get(i).state, c.get(i).change))
            .collect();
        assert_eq!(
            states,
            [
                (NodeKind::Dir, ChangeState::New, 5 * M),
                (NodeKind::File, ChangeState::Gone, -5 * M),
            ]
        );
        assert_eq!(root(&c).change, 0);
    }

    #[test]
    fn denied_folder_is_not_growth() {
        let shut = build(&[
            Dir(0, "a", OPEN),
            Dir(1, "secret", SHUT),
            File(1, "f", 4 * MIB, None),
        ]);
        let open = build(&[
            Dir(0, "a", OPEN),
            Dir(1, "secret", OPEN),
            File(1, "f", 6 * MIB, None),
            Dir(2, "in", OPEN),
            File(4, "g", 50 * MIB, None),
        ]);
        // The first Scan as administrator finds what was there all along,
        // and one without afterwards does not lose it.
        for (c, change, sizes) in [
            (diff(&shut, &open), 2 * M, (0, 50 * MIB)),
            (diff(&open, &shut), -2 * M, (50 * MIB, 0)),
        ] {
            let secret = c.get(at(&c, "a\\secret").unwrap());
            assert_eq!((secret.state, secret.change), (ChangeState::NotCompared, 0));
            assert_eq!((secret.before, secret.now), sizes);
            assert_eq!(c.children(at(&c, "a\\secret").unwrap()).len(), 0);
            for id in [c.root(), at(&c, "a").unwrap()] {
                assert_eq!(c.get(id).change, change);
                assert_eq!(c.get(id).not_compared, 50 * MIB);
                assert_eq!(c.rest(id), 0);
            }
        }
        // Closed both times: there is nothing to say about it.
        let c = diff(&shut, &shut);
        assert!(c.is_empty());
        assert_eq!(root(&c).not_compared, 0);
        // Inside a folder that is new, or gone.
        let c = diff(&build(&[]), &shut);
        assert_eq!(seen(&c, "a"), Some((ChangeState::New, 4 * M)));
        assert_eq!(seen(&c, "a\\secret"), None);
    }

    /// Files whose folder is missing have a folder of their own there.
    #[test]
    fn what_only_an_mft_scan_sees_is_not_growth() {
        let walk = tree(&[("a\\f", 2 * MIB)]);
        let mft = |size| tree(&[("a\\f", 5 * MIB), ("<Orphaned files>\\x", size)]);
        for (c, sign) in [
            (diff(&walk, &mft(6 * MIB)), 1),
            (diff(&mft(6 * MIB), &walk), -1),
        ] {
            let orphans = seen(&c, "<Orphaned files>");
            assert_eq!(orphans, Some((ChangeState::NotCompared, 0)));
            assert_eq!(root(&c).change, sign * 3 * M);
            assert_eq!(root(&c).not_compared, 6 * MIB);
        }
        // Seen both times, it is compared like anything else.
        let c = diff(&mft(6 * MIB), &mft(9 * MIB));
        assert_eq!((root(&c).change, root(&c).not_compared), (3 * M, 0));
    }

    #[test]
    fn extra_links_count_nothing() {
        let links = |n: u64| {
            let names = ["a", "b", "c", "d"];
            let items = names.iter().take(n as usize);
            let items: Vec<Item> = items.map(|name| File(0, name, 8 * MIB, Some(1))).collect();
            build(&items)
        };
        // Two more paths to a file take no space.
        let c = diff(&links(2), &links(4));
        assert!(c.is_empty());
        assert_eq!((root(&c).change, c.rest(c.root())), (0, 0));
        let c = diff(&links(4), &links(2));
        assert!(c.is_empty());
    }

    #[test]
    fn deleting_the_counted_link_frees_nothing() {
        let before = build(&[
            Dir(0, "a", OPEN),
            Dir(0, "b", OPEN),
            File(1, "f", 8 * MIB, Some(1)),
            File(2, "f", 8 * MIB, Some(1)),
        ]);
        let now = build(&[
            Dir(0, "a", OPEN),
            Dir(0, "b", OPEN),
            File(2, "f", 8 * MIB, Some(1)),
        ]);
        let c = diff(&before, &now);
        assert_eq!(seen(&c, "a\\f"), Some((ChangeState::Gone, -8 * M)));
        assert_eq!(seen(&c, "b\\f"), Some((ChangeState::LinkMoved, 8 * M)));
        assert_eq!(root(&c).change, 0);
        // And the other way round: a new path that is counted instead.
        let c = diff(&now, &before);
        assert_eq!(seen(&c, "b\\f"), Some((ChangeState::LinkMoved, -8 * M)));
        assert_eq!(root(&c).change, 0);
    }

    /// Of every folder, over the whole comparison.
    fn check_sums(c: &Comparison) {
        for id in (0..c.len() as u32).map(ChangeId) {
            let change = c.get(id);
            let sum: i64 = c.children(id).map(|i| c.get(i).change).sum();
            if change.kind == NodeKind::Dir {
                assert_eq!(change.change, sum + c.rest(id));
            }
            let hidden: u64 = c.children(id).map(|i| c.get(i).not_compared).sum();
            match change.state {
                ChangeState::NotCompared => {
                    assert_eq!(change.change, 0);
                    assert_eq!(change.not_compared, change.before.max(change.now));
                }
                _ => assert!(change.not_compared >= hidden),
            }
            let order: Vec<i64> = c.children(id).map(|i| c.get(i).change).collect();
            assert!(order.is_sorted_by_key(|&c| Reverse(c)));
            for child in c.children(id) {
                let get = c.get(child);
                let listed = get.change.unsigned_abs() >= LISTED
                    || get.not_compared >= LISTED
                    || c.children(child).len() > 0;
                assert!(listed, "{get:?}");
            }
        }
    }

    /// Two trees with the same names, so that a lot of them match.
    fn two_trees(rng: &mut Rng) -> [Tree; 2] {
        let seed = 1 + rng.below(1 << 40);
        // Reads the same numbers at first, and other ones later.
        let first = 50 + rng.below(300);
        [0, 77].map(|other| {
            let mut rng = Rng(seed);
            let mut b = TreeBuilder::new(0, &u("C:"));
            let mut folders = vec![0];
            for i in 1..=500 {
                if i == first {
                    rng = Rng(seed + 1 + other);
                }
                let parent = folders[rng.below(folders.len() as u64) as usize];
                let name = u(&format!("n{}", rng.below(4) * 1000 + i));
                match rng.below(10) {
                    0..=3 => {
                        let shut = rng.below(8) == 0;
                        let flags = if shut { SHUT } else { OPEN };
                        b.push_dir(i, parent, &name, 0, flags);
                        folders.push(i);
                    }
                    kind => {
                        let (allocated, link) = match kind {
                            4 => (3 * MIB, Some(1)),
                            5 => (5 * MIB, Some(2)),
                            _ => (rng.below(4) * rng.below(2 * MIB), None),
                        };
                        let sizes = Sizes {
                            allocated,
                            logical: allocated,
                        };
                        b.push_file(parent, &name, sizes, 0, OPEN, link);
                    }
                }
            }
            b.build()
        })
    }

    /// What the change of the root has to be, worked out another way: all
    /// files that are counted, without those below a folder that is closed
    /// in one of the trees.
    fn expected(before: &Tree, now: &Tree) -> i64 {
        let shut: Vec<Vec<u16>> = [before, now]
            .iter()
            .flat_map(|t| {
                walk(t)
                    .filter(|&n| t.flags(n).contains(SHUT))
                    .map(|n| t.path_utf16(n))
            })
            .collect();
        let sum = |t: &Tree| -> i64 {
            walk(t)
                .filter(|&n| t.kind(n) == NodeKind::File)
                .filter(|&n| !t.flags(n).contains(NodeFlags::EXTRA_LINK))
                .filter(|&n| {
                    let path = t.path_utf16(n);
                    let below = |s: &Vec<u16>| {
                        path.starts_with(s) && path.get(s.len()) == Some(&u16::from(b'\\'))
                    };
                    !shut.iter().any(below)
                })
                .map(|n| t.sizes(n).allocated as i64)
                .sum()
        };
        sum(now) - sum(before)
    }

    fn walk(t: &Tree) -> impl Iterator<Item = NodeId> + '_ {
        let mut open = vec![t.root()];
        std::iter::from_fn(move || {
            let n = open.pop()?;
            open.extend(t.children(n));
            Some(n)
        })
    }

    #[test]
    fn changes_add_up() {
        let mut rng = Rng(5);
        let mut states = std::collections::HashSet::new();
        for _ in 0..150 {
            let [a, b] = two_trees(&mut rng);
            let c = diff(&a, &b);
            check_sums(&c);
            assert_eq!(root(&c).change, expected(&a, &b));
            let ids = (0..c.len() as u32).map(ChangeId);
            states.extend(ids.map(|i| format!("{:?}", c.get(i).state)));
        }
        assert_eq!(states.len(), 6, "the trees have some of each: {states:?}");
    }

    #[test]
    fn backwards_is_the_negative() {
        let mut rng = Rng(6);
        for _ in 0..100 {
            let [a, b] = two_trees(&mut rng);
            let (there, back) = (diff(&a, &b), diff(&b, &a));
            // Every folder that is in both, and what is not compared.
            let mut open = vec![(there.root(), back.root())];
            while let Some((x, y)) = open.pop() {
                let (cx, cy) = (there.get(x), back.get(y));
                assert_eq!(cx.change, -cy.change);
                assert_eq!(cx.not_compared, cy.not_compared);
                assert_eq!((cx.before, cx.now), (cy.now, cy.before));
                for c in there.children(x) {
                    let kind = there.get(c).kind;
                    if kind == NodeKind::Dir {
                        let same = back
                            .children(y)
                            .find(|&d| back.get(d).kind == kind && back.name(d) == there.name(c));
                        open.push((c, same.expect("listed both ways")));
                    }
                }
            }
        }
    }

    #[test]
    fn main_growth_stops_where_it_splits() {
        let before = tree(&[("u\\s\\", 0), ("w\\", 0)]);
        let now = tree(&[
            ("u\\s\\a", 10 * MIB),
            ("u\\s\\b", 9 * MIB),
            ("u\\s\\c", 8 * MIB),
            ("w\\x", 5 * MIB),
        ]);
        let c = diff(&before, &now);
        let way = |c: &Comparison| -> Vec<String> {
            let names = c.main_growth().into_iter();
            names.map(|i| String::from_utf16_lossy(c.name(i))).collect()
        };
        assert_eq!(way(&c), ["C:", "u", "s"]);
        // One file is all of it.
        let c = diff(&before, &tree(&[("u\\s\\a", 10 * MIB), ("w\\", 0)]));
        assert_eq!(way(&c), ["C:", "u", "s", "a"]);
        // It got less on the whole.
        assert_eq!(way(&diff(&now, &before)), [""; 0]);
    }

    #[test]
    fn deep_tree_does_not_overflow() {
        let deep = |size| {
            let mut items: Vec<Item> = (0..50_000).map(|i| Dir(i, "d", OPEN)).collect();
            items.push(File(50_000, "f", size, None));
            build(&items)
        };
        let c = diff(&deep(2 * MIB), &deep(4 * MIB));
        assert_eq!(c.len(), 50_002);
        assert_eq!(c.main_growth().len(), 50_002);
    }

    #[test]
    fn cancel_stops_it() {
        let t = tree(&[("a", MIB)]);
        let cancel = CancelToken::default();
        cancel.cancel();
        assert!(compare(&snapshot(&t), &t, &cancel).is_none());
    }

    /// Only a file made on purpose has them.
    #[test]
    fn equal_names_do_not_upset_it() {
        for n in [2u64, 30] {
            let twins: Vec<Item> = (0..n).map(|_| File(0, "f", 2 * MIB, None)).collect();
            let c = diff(&build(&twins), &tree(&[("f", 2 * MIB)]));
            check_sums(&c);
            assert_eq!(root(&c).change, -2 * M * (n as i64 - 1));
        }
    }
}
