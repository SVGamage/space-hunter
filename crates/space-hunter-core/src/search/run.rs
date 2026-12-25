//! One search over all entries of a Tree, on several threads.

use std::cmp::Ordering;
use std::ops::Range;

use super::empty::empty_folders;
use super::text::Text;
use crate::cleanup::ProtectionIndex;
use crate::scan::CancelToken;
use crate::tree::{NodeFlags, NodeId, NodeKind, Tree};
use crate::view::kinds::{FileKind, kind_of};
use crate::view::rows::{SortKey, Unfold};

/// How many rows the app lists (R92).
pub const LIMIT: usize = 10_000;
/// The token is looked at every so many entries.
pub(super) const CANCEL_EVERY: usize = 4096;
/// Fewer entries are not worth a second thread.
const ONE_THREAD: usize = 1 << 16;
const MAX_THREADS: usize = 8;
/// Entries per word of [`Bits`].
const WORD: usize = 64;

#[derive(Copy, Clone, Eq, PartialEq, Hash, Debug)]
pub enum What {
    FilesAndFolders,
    Files,
    Folders,
    /// Without contents, which is not the same as without Allocated Size.
    EmptyFiles,
    /// See [`is_empty_folder`](super::is_empty_folder).
    EmptyFolders,
}

/// By the last modification; FILETIMEs. Something without a date fits only
/// `Any`.
#[derive(Copy, Clone, Eq, PartialEq, Debug)]
pub enum Changed {
    Any,
    Since(i64),
    NotSince(i64),
}

impl Changed {
    /// Whether something modified at this FILETIME fits. Without a date it
    /// fits only `Any`.
    pub(super) fn fits(self, modified: i64) -> bool {
        match self {
            Changed::Any => true,
            Changed::Since(t) => modified > 0 && modified >= t,
            Changed::NotSince(t) => modified > 0 && modified < t,
        }
    }
}

pub struct Query {
    pub text: Text,
    pub what: What,
    /// Files only, whatever `what` says, as folders have no kind.
    pub kind: Option<FileKind>,
    /// Allocated Size.
    pub at_least: u64,
    pub changed: Changed,
    /// Only what is below it.
    pub under: NodeId,
}

#[derive(Clone, Eq, PartialEq, Debug)]
pub struct Found {
    /// In order, at most as many as asked for.
    pub rows: Vec<NodeId>,
    /// What the rows are ordered by, and whether that is descending.
    pub order: (SortKey, bool),
    /// Of everything that was found.
    pub count: u64,
    /// Of everything that was found, and nothing twice (R96).
    pub allocated: u64,
    /// Empty folders that are Protected Paths.
    pub left_out: u64,
}

impl Found {
    pub(super) fn none(order: (SortKey, bool)) -> Self {
        Found {
            rows: Vec::new(),
            order,
            count: 0,
            allocated: 0,
            left_out: 0,
        }
    }
}

/// Everything that fits the query. `None` when it was cancelled, or when
/// empty folders are wanted without `protection`: what can't be judged is
/// not listed.
pub fn search(
    tree: &Tree,
    query: &Query,
    order: (SortKey, bool),
    limit: usize,
    protection: Option<&ProtectionIndex>,
    cancel: &CancelToken,
) -> Option<Found> {
    if cancel.is_cancelled() {
        return None;
    }
    if query.what == What::EmptyFolders {
        return empty_folders(tree, query, order, limit, protection?, cancel);
    }
    let threads = if tree.len() < ONE_THREAD {
        1
    } else {
        std::thread::available_parallelism().map_or(1, |n| n.get().min(MAX_THREADS))
    };
    search_on(threads, tree, query, order, limit, cancel)
}

/// One bit per entry.
pub(super) struct Bits(Vec<u64>);

impl Bits {
    pub(super) fn new(entries: usize) -> Self {
        Bits(vec![0; entries.div_ceil(WORD)])
    }

    pub(super) fn has(&self, i: usize) -> bool {
        self.0[i / WORD] >> (i % WORD) & 1 == 1
    }

    pub(super) fn set(&mut self, i: usize) {
        self.0[i / WORD] |= 1 << (i % WORD);
    }
}

/// Which entries are below a folder.
pub(super) enum Below {
    Root,
    Folder(Bits),
}

impl Below {
    pub(super) fn has(&self, i: usize) -> bool {
        match self {
            Below::Root => i != 0,
            Below::Folder(bits) => bits.has(i),
        }
    }
}

/// A folder comes before everything in it, so one pass is enough.
pub(super) fn inside(tree: &Tree, folder: NodeId, cancel: &CancelToken) -> Option<Below> {
    if folder == tree.root() {
        return Some(Below::Root);
    }
    let mut bits = Bits::new(tree.len());
    for n in tree.ids(1..tree.len()) {
        if n.index() % CANCEL_EVERY == 0 && cancel.is_cancelled() {
            return None;
        }
        if tree
            .parent(n)
            .is_some_and(|p| p == folder || bits.has(p.index()))
        {
            bits.set(n.index());
        }
    }
    Some(Below::Folder(bits))
}

/// The first entries in an order, in bounded memory. Equal ones are ordered
/// by their place in the Tree, so that it doesn't matter who found them.
pub(super) struct Best<'a> {
    tree: &'a Tree,
    order: (SortKey, bool),
    limit: usize,
    ids: Vec<NodeId>,
    /// The last of `limit` entries that are kept already.
    worst: Option<NodeId>,
}

impl<'a> Best<'a> {
    pub(super) fn new(tree: &'a Tree, order: (SortKey, bool), limit: usize) -> Self {
        Best {
            tree,
            order,
            limit,
            ids: Vec::new(),
            worst: None,
        }
    }

    fn compare(&self, a: NodeId, b: NodeId) -> Ordering {
        let (key, descending) = self.order;
        let (x, y) = if descending { (b, a) } else { (a, b) };
        Unfold::compare(self.tree, x, y, key).then(a.cmp(&b))
    }

    pub(super) fn add(&mut self, node: NodeId) {
        if self.limit == 0 || self.worst.is_some_and(|w| self.compare(node, w).is_gt()) {
            return;
        }
        self.ids.push(node);
        if self.ids.len() >= 2 * self.limit {
            self.cut();
        }
    }

    fn cut(&mut self) {
        if self.ids.len() <= self.limit || self.limit == 0 {
            return;
        }
        let mut ids = std::mem::take(&mut self.ids);
        ids.select_nth_unstable_by(self.limit - 1, |&a, &b| self.compare(a, b));
        ids.truncate(self.limit);
        self.worst = ids.last().copied();
        self.ids = ids;
    }

    pub(super) fn finish(mut self) -> Vec<NodeId> {
        self.cut();
        let mut ids = std::mem::take(&mut self.ids);
        ids.sort_unstable_by(|&a, &b| self.compare(a, b));
        ids
    }
}

impl Query {
    /// The cheap questions first. Where the entry is was asked already.
    fn fits(&self, tree: &Tree, n: NodeId) -> bool {
        let file = tree.kind(n) == NodeKind::File;
        let what = match self.what {
            _ if self.kind.is_some() && !file => false,
            What::FilesAndFolders => true,
            What::Folders => !file || self.kind.is_some(),
            What::Files => file,
            What::EmptyFiles => {
                let real = NodeFlags::REPARSE | NodeFlags::CLOUD | NodeFlags::SPECIAL;
                file && tree.sizes(n).logical == 0 && !tree.flags(n).intersects(real)
            }
            What::EmptyFolders => false,
        };
        what && tree.sizes(n).allocated >= self.at_least
            && self.changed.fits(tree.modified(n))
            && self.kind.is_none_or(|k| kind_of(tree.name_utf16(n)) == k)
            && self.text.matches(tree.name_utf16(n))
    }

    fn files_only(&self) -> bool {
        self.kind.is_some() || matches!(self.what, What::Files | What::EmptyFiles)
    }
}

/// What one thread found in its part.
struct Part {
    rows: Vec<NodeId>,
    count: u64,
    /// Without looking for entries inside others.
    allocated: u64,
    /// Which ones, if folders can be among them.
    bits: Vec<u64>,
}

fn search_part(
    tree: &Tree,
    query: &Query,
    below: &Below,
    part: Range<usize>,
    mut best: Best,
    cancel: &CancelToken,
) -> Option<Part> {
    let files_only = query.files_only();
    let mut bits = Bits::new(if files_only { 0 } else { part.len() });
    let (mut count, mut allocated) = (0, 0);
    let start = part.start;
    for n in tree.ids(part) {
        let i = n.index();
        if i % CANCEL_EVERY == 0 && cancel.is_cancelled() {
            return None;
        }
        if !below.has(i) || !query.fits(tree, n) {
            continue;
        }
        count += 1;
        if files_only {
            allocated += adds(tree, n);
        } else {
            bits.set(i - start);
        }
        best.add(n);
    }
    Some(Part {
        rows: best.finish(),
        count,
        allocated,
        bits: bits.0,
    })
}

/// What an entry adds to a total. A further hard link shows its size, but
/// adds nothing.
fn adds(tree: &Tree, n: NodeId) -> u64 {
    if tree.flags(n).contains(NodeFlags::EXTRA_LINK) {
        0
    } else {
        tree.sizes(n).allocated
    }
}

fn search_on(
    threads: usize,
    tree: &Tree,
    query: &Query,
    order: (SortKey, bool),
    limit: usize,
    cancel: &CancelToken,
) -> Option<Found> {
    let below = &inside(tree, query.under, cancel)?;
    // Whole words of bits, so that the parts can be put together again.
    let step = tree
        .len()
        .div_ceil(threads)
        .next_multiple_of(WORD)
        .max(WORD);
    let parts: Option<Vec<Part>> = std::thread::scope(|s| {
        let running: Vec<_> = (0..tree.len())
            .step_by(step)
            .map(|from| {
                let part = from..(from + step).min(tree.len());
                let best = Best::new(tree, order, limit);
                s.spawn(move || search_part(tree, query, below, part, best, cancel))
            })
            .collect();
        let done = running.into_iter().map(|t| match t.join() {
            Ok(part) => part,
            Err(panic) => std::panic::resume_unwind(panic),
        });
        done.collect()
    });

    let mut found = Found::none(order);
    let mut best = Best::new(tree, order, limit);
    let mut bits = Vec::new();
    for part in parts? {
        found.count += part.count;
        found.allocated += part.allocated;
        part.rows.into_iter().for_each(|n| best.add(n));
        bits.extend(part.bits);
    }
    found.rows = best.finish();
    if !query.files_only() {
        found.allocated = outermost(tree, &Bits(bits), cancel)?;
    }
    Some(found)
}

/// The total of the matches that are not inside another one.
fn outermost(tree: &Tree, matches: &Bits, cancel: &CancelToken) -> Option<u64> {
    let mut covered = Bits::new(tree.len());
    let mut allocated = 0;
    for n in tree.ids(1..tree.len()) {
        let i = n.index();
        if i % CANCEL_EVERY == 0 && cancel.is_cancelled() {
            return None;
        }
        let p = tree.parent(n).map_or(0, NodeId::index);
        if matches.has(p) || covered.has(p) {
            covered.set(i);
        } else if matches.has(i) {
            allocated += adds(tree, n);
        }
    }
    Some(allocated)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::search::testing::{every_what, everything, wild_tree};
    use crate::tree::{Sizes, TreeBuilder};
    use crate::view::testing::{Rng, node, tree, u};

    const BY_SIZE: (SortKey, bool) = (SortKey::Allocated, true);
    const KEYS: [SortKey; 5] = [
        SortKey::Name,
        SortKey::Allocated,
        SortKey::Logical,
        SortKey::Files,
        SortKey::Modified,
    ];

    fn run(t: &Tree, q: &Query) -> Found {
        search(t, q, BY_SIZE, LIMIT, None, &CancelToken::default()).unwrap()
    }

    fn names(t: &Tree, f: &Found) -> Vec<String> {
        f.rows.iter().map(|&n| t.name_lossy(n)).collect()
    }

    fn is_below(t: &Tree, n: NodeId, folder: NodeId) -> bool {
        std::iter::successors(t.parent(n), |&p| t.parent(p)).any(|p| p == folder)
    }

    /// Random questions about random trees, against the plain way to answer.
    #[test]
    fn finds_what_a_simple_filter_finds() {
        let mut rng = Rng(11);
        for round in 0..400 {
            let t = wild_tree(&mut rng, 80);
            let what = [
                What::FilesAndFolders,
                What::Files,
                What::Folders,
                What::EmptyFiles,
            ][rng.below(4) as usize];
            let date = rng.below(50) as i64;
            let q = Query {
                text: Text::new(["", "a", "b*", "1 c"][rng.below(4) as usize]),
                what,
                kind: [None, None, Some(FileKind::Video), Some(FileKind::Other)]
                    [rng.below(4) as usize],
                at_least: [0, 0, 1, 1 << 20][rng.below(4) as usize],
                changed: [Changed::Any, Changed::Since(date), Changed::NotSince(date)]
                    [rng.below(3) as usize],
                under: t.ids(0..t.len()).nth(rng.below(3) as usize).unwrap(),
            };
            let mut expected: Vec<NodeId> = t
                .ids(0..t.len())
                .filter(|&n| {
                    let file = t.kind(n) == NodeKind::File;
                    let (name, m) = (t.name_utf16(n), t.modified(n));
                    is_below(&t, n, q.under)
                        && q.text.matches(name)
                        && match q.kind {
                            Some(k) => file && kind_of(name) == k,
                            None => what != What::Folders || !file,
                        }
                        && (what != What::Files || file)
                        && (what != What::EmptyFiles
                            || (file
                                && t.sizes(n).logical == 0
                                && !t.flags(n).contains(NodeFlags::REPARSE)
                                && !t.flags(n).contains(NodeFlags::CLOUD)
                                && !t.flags(n).contains(NodeFlags::SPECIAL)))
                        && t.sizes(n).allocated >= q.at_least
                        && match q.changed {
                            Changed::Any => true,
                            Changed::Since(d) => m > 0 && m >= d,
                            Changed::NotSince(d) => m > 0 && m < d,
                        }
                })
                .collect();
            let total: u64 = expected
                .iter()
                .filter(|&&n| !t.flags(n).contains(NodeFlags::EXTRA_LINK))
                .filter(|&&n| !expected.iter().any(|&f| is_below(&t, n, f)))
                .map(|&n| t.sizes(n).allocated)
                .sum();
            let order = (KEYS[rng.below(5) as usize], rng.below(2) == 0);
            let threads = 1 + rng.below(4) as usize;
            let cancel = CancelToken::default();
            let f = search_on(threads, &t, &q, order, LIMIT, &cancel).unwrap();
            expected.sort_by(|&a, &b| {
                let c = Unfold::compare(&t, a, b, order.0);
                if order.1 { c.reverse() } else { c }.then(a.cmp(&b))
            });
            assert_eq!(f.rows, expected, "round {round}");
            assert_eq!(f.count, expected.len() as u64, "round {round}");
            assert_eq!(f.allocated, total, "round {round}");
        }
    }

    #[test]
    fn the_limit_keeps_the_first_of_each_order() {
        let mut rng = Rng(5);
        let t = wild_tree(&mut rng, 3000);
        let q = everything(&t);
        for key in KEYS {
            for descending in [false, true] {
                let order = (key, descending);
                let find = |limit| search(&t, &q, order, limit, None, &CancelToken::default());
                let all = find(t.len()).unwrap();
                for limit in [0, 1, 7, 100] {
                    let some = find(limit).unwrap();
                    assert_eq!(some.rows, all.rows[..limit], "{order:?} {limit}");
                    assert_eq!((some.count, some.allocated), (all.count, all.allocated));
                    assert_eq!(some.order, order);
                }
            }
        }
    }

    #[test]
    fn threads_change_nothing() {
        let mut rng = Rng(6);
        let t = wild_tree(&mut rng, 5000);
        let q = everything(&t);
        let find =
            |threads| search_on(threads, &t, &q, BY_SIZE, 50, &CancelToken::default()).unwrap();
        let one = find(1);
        for threads in [2, 3, 8, 200] {
            assert_eq!(find(threads), one);
        }
    }

    #[test]
    fn totals_count_nothing_twice() {
        let t = tree(&[
            (r"x\inner x\one x", 10),
            (r"x\inner x\two", 5),
            (r"other\three x", 7),
        ]);
        let mut q = everything(&t);
        q.text = Text::new("x");
        let f = run(&t, &q);
        // All of `x` and the file elsewhere, though four things match.
        assert_eq!((f.count, f.allocated), (4, 22));

        let mut b = TreeBuilder::new(0, &u("C:"));
        let sizes = Sizes {
            allocated: 100,
            logical: 100,
        };
        b.push_dir(1, 0, &u("a"), 0, NodeFlags::empty());
        for (parent, name) in [(1, "first"), (0, "second")] {
            let flags = NodeFlags::empty();
            b.push_file(parent, &u(name), sizes, 0, flags, Some(7));
        }
        let t = b.build();
        let mut q = everything(&t);
        q.what = What::Files;
        let f = run(&t, &q);
        assert_eq!((f.count, f.allocated), (2, 100));
        // Only the further link fits: it is listed, and adds nothing.
        q.text = Text::new("second");
        let f = run(&t, &q);
        assert_eq!((f.count, f.allocated), (1, 0));
    }

    #[test]
    fn total_never_exceeds_the_folder() {
        let mut rng = Rng(9);
        for _ in 0..200 {
            let t = wild_tree(&mut rng, 60);
            for under in t.ids(0..t.len()) {
                let mut q = everything(&t);
                q.under = under;
                q.text = Text::new(["", "a", "b"][rng.below(3) as usize]);
                assert!(run(&t, &q).allocated <= t.sizes(under).allocated);
            }
        }
    }

    #[test]
    fn only_below_the_chosen_folder() {
        let t = tree(&[(r"a\in\deep", 3), (r"a\near", 2), (r"b\far", 9)]);
        let mut q = everything(&t);
        q.under = node(&t, "a");
        assert_eq!(names(&t, &run(&t, &q)), ["in", "deep", "near"]);
        q.under = node(&t, r"b\far");
        assert_eq!(run(&t, &q).count, 0);
    }

    #[test]
    fn unknown_dates_match_no_age() {
        let mut b = TreeBuilder::new(0, &u("C:"));
        for (name, date) in [("zero", 0), ("negative", -5), ("known", 5)] {
            let flags = NodeFlags::empty();
            b.push_file(0, &u(name), Sizes::default(), date, flags, None);
        }
        let t = b.build();
        let mut q = everything(&t);
        for changed in [Changed::Since(-10), Changed::Since(5), Changed::NotSince(6)] {
            q.changed = changed;
            assert_eq!(names(&t, &run(&t, &q)), ["known"], "{changed:?}");
        }
        q.changed = Changed::NotSince(5);
        assert_eq!(run(&t, &q).count, 0);
    }

    fn files(entries: &[(&str, u64, u64, NodeFlags)]) -> Tree {
        let mut b = TreeBuilder::new(0, &u("C:"));
        for &(name, allocated, logical, flags) in entries {
            let sizes = Sizes { allocated, logical };
            b.push_file(0, &u(name), sizes, 0, flags, None);
        }
        b.build()
    }

    #[test]
    fn small_files_in_the_mft_are_not_empty() {
        let t = files(&[
            ("in the MFT", 0, 40, NodeFlags::empty()),
            ("empty", 0, 0, NodeFlags::empty()),
        ]);
        let mut q = everything(&t);
        q.what = What::EmptyFiles;
        assert_eq!(names(&t, &run(&t, &q)), ["empty"]);
    }

    #[test]
    fn links_and_aliases_are_not_empty_files() {
        let t = files(&[
            ("link", 0, 0, NodeFlags::REPARSE),
            ("alias", 0, 0, NodeFlags::SPECIAL),
            ("in the cloud", 0, 0, NodeFlags::CLOUD),
            ("empty", 0, 0, NodeFlags::COMPRESSED),
        ]);
        let mut q = everything(&t);
        q.what = What::EmptyFiles;
        assert_eq!(names(&t, &run(&t, &q)), ["empty"]);
    }

    #[test]
    fn a_kind_means_files() {
        let t = tree(&[(r"clips.mp4\a.mkv", 3), ("b.txt", 1)]);
        let mut q = everything(&t);
        q.kind = Some(FileKind::Video);
        for what in [What::FilesAndFolders, What::Files, What::Folders] {
            q.what = what;
            assert_eq!(names(&t, &run(&t, &q)), ["a.mkv"], "{what:?}");
        }
    }

    #[test]
    fn cancel_stops_it() {
        let t = wild_tree(&mut Rng(3), 200);
        let cancel = CancelToken::default();
        cancel.cancel();
        let mut q = everything(&t);
        let nothing = ProtectionIndex::new(&Default::default());
        for what in every_what() {
            q.what = what;
            let found = search(&t, &q, BY_SIZE, 5, Some(&nothing), &cancel);
            assert_eq!(found, None, "{what:?}");
        }
    }

    #[test]
    fn empty_tree_finds_nothing() {
        let t = TreeBuilder::new(0, &u("C:")).build();
        let nothing = ProtectionIndex::new(&Default::default());
        for what in every_what() {
            let mut q = everything(&t);
            q.what = what;
            let found = search(&t, &q, BY_SIZE, 5, Some(&nothing), &CancelToken::default());
            assert_eq!(found, Some(Found::none(BY_SIZE)), "{what:?}");
        }
    }
}
