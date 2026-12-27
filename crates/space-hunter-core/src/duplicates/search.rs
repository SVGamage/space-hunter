//! From files of the same size to groups with the same contents.
//!
//! First three small pieces of each file are compared, then whole files.
//! After each stage, files that are alone drop out. Contents are compared by
//! their XXH3 with 128 bits: quick, but not made to resist someone who
//! builds two files on purpose. So nothing is removed on its word; a cleanup
//! compares the bytes again.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::ops::ControlFlow;
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};

use xxhash_rust::xxh3::Xxh3;

use super::Candidates;
use crate::cleanup::path::{MAX_PATH, is_unsafe_name, segments};
use crate::scan::CancelToken;
use crate::tree::{NodeId, Tree};

/// How much of a file [`Part::Sample`] reads: a third each from the start,
/// the middle and the end.
pub const SAMPLE: u64 = 48 << 10;

#[derive(Copy, Clone, Debug, Eq, PartialEq)]
pub enum Part {
    /// [`SAMPLE`] bytes, of a file that has more.
    Sample,
    Whole,
}

/// Which file a path leads to.
#[derive(Copy, Clone, Debug, Default, Eq, PartialEq, Hash)]
pub struct FileId {
    pub volume: u64,
    pub id: u128,
}

/// What was true of a file before and after it was read.
#[derive(Copy, Clone, Debug, Eq, PartialEq)]
pub struct Facts {
    pub file: FileId,
    pub logical: u64,
    /// How many paths it has.
    pub links: u32,
    /// It has more than its contents: named streams, other than the mark
    /// that it was downloaded.
    pub more_streams: bool,
}

/// Why a file could not be compared.
#[derive(Copy, Clone, Debug, Eq, PartialEq, Ord, PartialOrd)]
pub enum Unread {
    InUse,
    AccessDenied,
    /// Its contents may be somewhere else.
    Cloud,
    Encrypted,
    /// Of Windows.
    System,
    /// It isn't what the Scan saw, or changed while it was read.
    Changed,
    Gone,
    /// The code Windows gave.
    Other(u32),
    Cancelled,
}

/// Reads files. A trait so that everything else can be tested without any.
pub trait Contents: Sync {
    /// Calls `each` with the pieces of `part`, in order, and stops with
    /// [`Unread::Cancelled`] when it breaks.
    fn read(
        &self,
        path: &[u16],
        part: Part,
        each: &mut dyn FnMut(&[u8]) -> ControlFlow<()>,
    ) -> Result<Facts, Unread>;
}

#[derive(Copy, Clone, Debug, Default, Eq, PartialEq)]
pub enum Phase {
    #[default]
    Starting,
    Samples,
    Whole,
}

/// How far a search is. The totals are those of the phase.
#[derive(Copy, Clone, Debug, Default, Eq, PartialEq)]
pub struct SearchState {
    pub phase: Phase,
    pub files: u64,
    pub files_total: u64,
    pub bytes: u64,
    pub bytes_total: u64,
}

#[derive(Debug, Default)]
pub struct SearchProgress(Mutex<SearchState>);

impl SearchProgress {
    pub fn get(&self) -> SearchState {
        *self.0.lock().unwrap()
    }

    fn change(&self, how: impl FnOnce(&mut SearchState)) {
        how(&mut self.0.lock().unwrap());
    }
}

/// A group within its [`Duplicates`].
#[derive(Copy, Clone, Debug, Eq, PartialEq, Ord, PartialOrd, Hash)]
pub struct GroupId(u32);

/// Why a copy can't go.
#[derive(Copy, Clone, Debug, Eq, PartialEq)]
pub enum Stays {
    /// It has another path, so removing this one frees nothing.
    HardLinked,
    /// The other copies may not have what is in its further streams.
    MoreStreams,
    /// The Recycle Bin can't take it.
    PathTooLong,
    /// The Recycle Bin can't take it.
    UnsafeName,
}

/// One file of a group.
#[derive(Copy, Clone, Debug, Eq, PartialEq)]
pub struct FileCopy {
    pub node: NodeId,
    /// As the Scan saw it: right for compressed files too.
    pub allocated: u64,
    pub stays: Option<Stays>,
}

#[derive(Clone, Debug)]
struct Group {
    copies: std::ops::Range<usize>,
    logical: u64,
    gain: u64,
}

/// What a search found.
#[derive(Clone, Debug, Default)]
pub struct Duplicates {
    /// Those of one group are together, in the order of the Tree.
    copies: Vec<FileCopy>,
    /// Most to gain first.
    groups: Vec<Group>,
    group_of: HashMap<NodeId, GroupId>,
    unread: Vec<(Unread, u64)>,
}

impl Duplicates {
    pub fn groups(&self) -> impl ExactSizeIterator<Item = GroupId> + use<> {
        (0..self.groups.len() as u32).map(GroupId)
    }

    pub fn copies(&self, g: GroupId) -> &[FileCopy] {
        &self.copies[self.groups[g.0 as usize].copies.clone()]
    }

    /// The Logical Size of each copy.
    pub fn logical(&self, g: GroupId) -> u64 {
        self.groups[g.0 as usize].logical
    }

    /// The Allocated Size that comes back at least, whichever copy the user
    /// keeps, when all others that can go do.
    pub fn gain(&self, g: GroupId) -> u64 {
        self.groups[g.0 as usize].gain
    }

    pub fn group_of(&self, node: NodeId) -> Option<GroupId> {
        self.group_of.get(&node).copied()
    }

    /// How many files could not be compared, for each reason.
    pub fn unread(&self) -> &[(Unread, u64)] {
        &self.unread
    }

    fn new(tree: &Tree, files: &[Read], unread: BTreeMap<Unread, u64>) -> Self {
        let mut out = Duplicates {
            unread: unread.into_iter().collect(),
            ..Duplicates::default()
        };
        for same in files.chunk_by(Read::same) {
            let start = out.copies.len();
            out.copies.extend(same.iter().map(|f| FileCopy {
                node: f.node,
                allocated: tree.sizes(f.node).allocated,
                stays: stays(tree, f),
            }));
            let copies = &out.copies[start..];
            let can_go = copies.iter().filter(|c| c.stays.is_none());
            let mut gain = can_go.clone().map(|c| c.allocated).sum();
            if copies.iter().all(|c| c.stays.is_none()) {
                gain -= can_go.map(|c| c.allocated).max().unwrap_or(0);
            }
            out.groups.push(Group {
                copies: start..out.copies.len(),
                logical: same[0].size,
                gain,
            });
        }
        let first = |g: &Group| out.copies[g.copies.start].node;
        out.groups
            .sort_by(|a, b| b.gain.cmp(&a.gain).then_with(|| first(a).cmp(&first(b))));
        out.group_of = out
            .groups()
            .flat_map(|g| out.copies(g).iter().map(move |c| (c.node, g)))
            .collect();
        out
    }
}

/// A file that was read, as far as the stage goes.
struct Read {
    size: u64,
    hash: u128,
    node: NodeId,
    facts: Facts,
}

impl Read {
    fn same(&self, other: &Read) -> bool {
        (self.size, self.hash) == (other.size, other.hash)
    }
}

fn stays(tree: &Tree, file: &Read) -> Option<Stays> {
    if file.facts.links > 1 {
        return Some(Stays::HardLinked);
    }
    if file.facts.more_streams {
        return Some(Stays::MoreStreams);
    }
    let path = tree.path_utf16(file.node);
    if path.len() + 1 >= MAX_PATH {
        return Some(Stays::PathTooLong);
    }
    let odd = segments(&path).skip(1).any(is_unsafe_name);
    odd.then_some(Stays::UnsafeName)
}

/// Leaves the files that are the same as another, sorted, and of those only
/// groups where one can go. Two paths of one file are one copy.
fn drop_lonely(tree: &Tree, mut files: Vec<Read>) -> Vec<Read> {
    files.sort_by(|a, b| {
        let largest = (b.size, a.hash, a.node);
        largest.cmp(&(a.size, b.hash, b.node))
    });
    let mut keep = Vec::with_capacity(files.len());
    let mut ids = HashSet::new();
    for same in files.chunk_by(Read::same) {
        ids.clear();
        let from = keep.len();
        keep.extend(same.iter().map(|f| ids.insert(f.facts.file)));
        let mut copies = same
            .iter()
            .zip(&keep[from..])
            .filter(|(_, new)| **new)
            .map(|(f, _)| f);
        if ids.len() < 2 || copies.all(|f| stays(tree, f).is_some()) {
            keep[from..].fill(false);
        }
    }
    let mut keep = keep.into_iter();
    files.retain(|_| keep.next() == Some(true));
    files
}

struct Search<'a> {
    tree: &'a Tree,
    contents: &'a dyn Contents,
    lanes: usize,
    progress: &'a SearchProgress,
    cancel: &'a CancelToken,
    unread: BTreeMap<Unread, u64>,
}

impl Search<'_> {
    /// Reads this part of all files. `None` when cancelled.
    fn stage(&mut self, part: Part, mut files: Vec<(u64, NodeId)>) -> Option<Vec<Read>> {
        let to_read = |size: u64| match part {
            Part::Sample => size.min(SAMPLE),
            Part::Whole => size,
        };
        self.progress.change(|p| {
            *p = SearchState {
                phase: match part {
                    Part::Sample => Phase::Samples,
                    Part::Whole => Phase::Whole,
                },
                files_total: files.len() as u64,
                bytes_total: files.iter().map(|f| to_read(f.0)).sum(),
                ..SearchState::default()
            }
        });
        if self.lanes <= 1 {
            // A hard disk has the files of one folder close together.
            files.sort_by_cached_key(|f| self.tree.path_utf16(f.1));
        }
        let next = AtomicUsize::new(0);
        let done = Mutex::new((Vec::with_capacity(files.len()), Vec::new()));
        let lane = || {
            while let Some(&(size, node)) = files.get(next.fetch_add(1, Ordering::Relaxed)) {
                if self.cancel.is_cancelled() {
                    return;
                }
                let result = self.read(part, node, size, to_read(size));
                let mut done = done.lock().unwrap();
                match result {
                    Ok(read) => done.0.push(read),
                    Err(why) => done.1.push(why),
                }
            }
        };
        std::thread::scope(|s| {
            for _ in 0..self.lanes.clamp(1, files.len().max(1)) {
                s.spawn(lane);
            }
        });
        if self.cancel.is_cancelled() {
            return None;
        }
        let (read, unread) = done.into_inner().unwrap();
        for why in unread {
            *self.unread.entry(why).or_default() += 1;
        }
        Some(drop_lonely(self.tree, read))
    }

    fn read(&self, part: Part, node: NodeId, size: u64, to_read: u64) -> Result<Read, Unread> {
        let mut hash = Xxh3::new();
        // Never past what was promised, should the file have grown.
        let (mut counted, mut grown) = (0, false);
        let path = self.tree.path_utf16(node);
        let facts = self.contents.read(&path, part, &mut |piece| {
            hash.update(piece);
            let more = (piece.len() as u64).min(to_read - counted);
            grown = more < piece.len() as u64;
            counted += more;
            self.progress.change(|p| p.bytes += more);
            if grown || self.cancel.is_cancelled() {
                return ControlFlow::Break(());
            }
            ControlFlow::Continue(())
        });
        self.progress.change(|p| {
            p.files += 1;
            p.bytes += to_read - counted;
        });
        if grown {
            return Err(Unread::Changed);
        }
        let facts = facts?;
        if facts.logical != size {
            return Err(Unread::Changed);
        }
        Ok(Read {
            size,
            hash: hash.digest128(),
            node,
            facts,
        })
    }
}

/// Reads the candidates with `lanes` files at a time, and puts those with the
/// same contents together. `None` when it was cancelled.
pub fn search(
    tree: &Tree,
    from: Candidates,
    contents: &dyn Contents,
    lanes: usize,
    progress: &SearchProgress,
    cancel: &CancelToken,
) -> Option<Duplicates> {
    let mut search = Search {
        tree,
        contents,
        lanes,
        progress,
        cancel,
        unread: BTreeMap::new(),
    };
    // The largest come first. Small ones are read whole at once.
    let mut files = from.files;
    let small = files.split_off(files.partition_point(|f| f.0 > SAMPLE));
    let sampled = search.stage(Part::Sample, files)?;
    let mut files: Vec<_> = sampled.iter().map(|f| (f.size, f.node)).collect();
    files.extend(small);
    let read = search.stage(Part::Whole, files)?;
    Some(Duplicates::new(tree, &read, search.unread))
}

#[cfg(test)]
pub(crate) mod testing {
    use super::*;

    /// What a search would have found: groups of files, each with whether it
    /// has to stay.
    pub fn found(tree: &Tree, groups: &[Vec<(NodeId, bool)>]) -> Duplicates {
        let mut files = Vec::new();
        for (hash, group) in groups.iter().enumerate() {
            files.extend(group.iter().map(|&(node, stays)| Read {
                size: 1,
                hash: hash as u128,
                node,
                facts: Facts {
                    file: FileId {
                        volume: 1,
                        id: node.index() as u128,
                    },
                    logical: 1,
                    links: 1 + u32::from(stays),
                    more_streams: false,
                },
            }));
        }
        Duplicates::new(tree, &files, BTreeMap::new())
    }

    /// A file in memory.
    #[derive(Clone, Default)]
    pub struct Fake {
        pub contents: Vec<u8>,
        pub facts: Option<Facts>,
        pub unread: Option<Unread>,
    }

    /// Files by their path, and how often each was read.
    #[derive(Default)]
    pub struct InMemory {
        pub files: HashMap<Vec<u16>, Fake>,
        pub reads: Mutex<Vec<(Vec<u16>, Part)>>,
        /// Cancelled at the first piece.
        pub cancel_at_piece: Option<CancelToken>,
        pub pieces: AtomicUsize,
    }

    impl Contents for InMemory {
        fn read(
            &self,
            path: &[u16],
            part: Part,
            each: &mut dyn FnMut(&[u8]) -> ControlFlow<()>,
        ) -> Result<Facts, Unread> {
            self.reads.lock().unwrap().push((path.to_vec(), part));
            let index = self.files.keys().filter(|k| k[..] < *path).count();
            let file = self.files.get(path).ok_or(Unread::Gone)?;
            if let Some(why) = file.unread {
                return Err(why);
            }
            let c = &file.contents;
            let third = SAMPLE as usize / 3;
            let middle = c.len().saturating_sub(third) / 2;
            let parts = match part {
                Part::Whole => vec![&c[..]],
                Part::Sample => {
                    assert!(c.len() as u64 > SAMPLE);
                    let end = &c[c.len() - third..];
                    vec![&c[..third], &c[middle..middle + third], end]
                }
            };
            for piece in parts.into_iter().flat_map(|p| p.chunks(1000)) {
                self.pieces.fetch_add(1, Ordering::Relaxed);
                if let Some(cancel) = &self.cancel_at_piece {
                    cancel.cancel();
                }
                if each(piece).is_break() {
                    return Err(Unread::Cancelled);
                }
            }
            Ok(file.facts.unwrap_or(Facts {
                file: FileId {
                    volume: 1,
                    id: index as u128,
                },
                logical: c.len() as u64,
                links: 1,
                more_streams: false,
            }))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::testing::{Fake, InMemory};
    use super::*;
    use crate::cleanup::{Environment, ProtectedPaths, ProtectionIndex};
    use crate::duplicates::{SearchOptions, candidates};
    use crate::tree::{NodeFlags, Sizes, TreeBuilder};
    use crate::view::testing::{Rng, tree, u};

    const BIG: usize = 200_000;

    fn of(seed: u8, len: usize) -> Vec<u8> {
        (0..len).map(|i| (i % 251) as u8 ^ seed).collect()
    }

    fn file(contents: &[u8]) -> Fake {
        Fake {
            contents: contents.to_vec(),
            ..Fake::default()
        }
    }

    fn facts(id: u128, len: usize) -> Facts {
        Facts {
            file: FileId { volume: 1, id },
            logical: len as u64,
            links: 1,
            more_streams: false,
        }
    }

    /// The tree of these files, and their contents.
    fn volume(files: &[(&str, Fake)]) -> (Tree, InMemory) {
        let sizes: Vec<_> = files
            .iter()
            .map(|(p, f)| (*p, f.contents.len() as u64))
            .collect();
        let path = |p: &str| u(&format!(r"C:\{p}"));
        let files = files.iter().map(|(p, f)| (path(p), f.clone())).collect();
        let contents = InMemory {
            files,
            ..InMemory::default()
        };
        (tree(&sizes), contents)
    }

    fn all(t: &Tree) -> Candidates {
        let open = ProtectionIndex::new(&ProtectedPaths::default());
        let options = SearchOptions {
            under: t.root(),
            min_size: 1,
        };
        candidates(t, &Environment::default(), &open, &[], &options)
    }

    fn run(t: &Tree, contents: &InMemory, lanes: usize) -> Duplicates {
        let progress = SearchProgress::default();
        let found = search(
            t,
            all(t),
            contents,
            lanes,
            &progress,
            &CancelToken::default(),
        );
        let end = progress.get();
        assert_eq!(
            (end.files, end.bytes),
            (end.files_total, end.bytes_total),
            "{end:?}"
        );
        found.unwrap()
    }

    fn names(t: &Tree, d: &Duplicates) -> Vec<Vec<String>> {
        let name = |c: &FileCopy| String::from_utf16_lossy(&t.path_utf16(c.node))[3..].to_string();
        d.groups()
            .map(|g| {
                let mut names: Vec<_> = d.copies(g).iter().map(name).collect();
                names.sort();
                names
            })
            .collect()
    }

    #[test]
    fn same_contents_make_a_group() {
        let (t, c) = volume(&[
            (r"x\a", file(&of(1, BIG))),
            (r"y\b", file(&of(1, BIG))),
            (r"y\other", file(&of(2, BIG))),
            (r"x\small", file(&of(3, 500))),
            (r"y\small", file(&of(3, 500))),
            (r"z\small", file(&of(3, 500))),
            (r"z\alone", file(&of(4, 500))),
        ]);
        let d = run(&t, &c, 1);
        assert_eq!(
            names(&t, &d),
            [
                vec![r"x\a", r"y\b"],
                vec![r"x\small", r"y\small", r"z\small"]
            ]
        );
        let groups: Vec<_> = d.groups().collect();
        assert_eq!(
            (d.logical(groups[0]), d.gain(groups[0])),
            (200_000, 200_000)
        );
        assert_eq!((d.logical(groups[1]), d.gain(groups[1])), (500, 1000));
        for g in groups {
            for copy in d.copies(g) {
                assert_eq!(d.group_of(copy.node), Some(g));
            }
        }
        assert_eq!(d.group_of(t.root()), None);
        assert!(d.unread().is_empty());
    }

    #[test]
    fn differ_only_outside_the_sample() {
        let mut other = of(1, BIG);
        other[30_000] ^= 1;
        let (t, c) = volume(&[("a", file(&of(1, BIG))), ("b", file(&other))]);
        assert!(names(&t, &run(&t, &c, 1)).is_empty());
        assert_eq!(c.reads.lock().unwrap().len(), 4);
    }

    #[test]
    fn differ_only_in_the_last_byte() {
        for len in [1, 500, SAMPLE as usize, SAMPLE as usize + 1, BIG] {
            let mut other = of(1, len);
            other[len - 1] ^= 1;
            let (t, c) = volume(&[("a", file(&of(1, len))), ("b", file(&other))]);
            assert!(names(&t, &run(&t, &c, 1)).is_empty(), "{len}");
            // The sample has the end of a file.
            assert_eq!(c.reads.lock().unwrap().len(), 2);
        }
    }

    #[test]
    fn small_files_are_read_once() {
        let same = file(&of(1, SAMPLE as usize));
        let (t, c) = volume(&[("a", same.clone()), ("b", same)]);
        assert_eq!(run(&t, &c, 1).groups().len(), 1);
        let reads = c.reads.lock().unwrap();
        assert!(reads.len() == 2 && reads.iter().all(|r| r.1 == Part::Whole));
    }

    #[test]
    fn one_file_twice_is_one_copy() {
        let one = Fake {
            facts: Some(Facts {
                links: 2,
                ..facts(7, BIG)
            }),
            ..file(&of(1, BIG))
        };
        let (t, c) = volume(&[("a", one.clone()), ("b", one)]);
        assert!(names(&t, &run(&t, &c, 1)).is_empty());
        // Known after the samples.
        let reads = c.reads.lock().unwrap();
        assert!(reads.iter().all(|r| r.1 == Part::Sample));
    }

    #[test]
    fn two_paths_of_one_file_and_a_copy() {
        let one = Fake {
            facts: Some(Facts {
                links: 2,
                ..facts(7, BIG)
            }),
            ..file(&of(1, BIG))
        };
        let copy = Fake {
            facts: Some(facts(8, BIG)),
            ..file(&of(1, BIG))
        };
        let (t, c) = volume(&[("a", one.clone()), ("b", one), ("c", copy)]);
        let d = run(&t, &c, 1);
        assert_eq!(names(&t, &d), [["a", "c"]]);
        let g = d.groups().next().unwrap();
        let stays: Vec<_> = d.copies(g).iter().map(|c| c.stays).collect();
        assert!(stays.contains(&Some(Stays::HardLinked)) && stays.contains(&None));
        // All that can go, because one stays anyway.
        assert_eq!(d.gain(g), BIG as u64);
    }

    #[test]
    fn unread_files_are_counted_not_guessed() {
        let not = |why| Fake {
            unread: Some(why),
            ..file(&of(1, BIG))
        };
        let (t, c) = volume(&[
            ("a", file(&of(1, BIG))),
            ("b", file(&of(1, BIG))),
            ("c", not(Unread::InUse)),
            ("d", not(Unread::Cloud)),
            ("e", not(Unread::InUse)),
            ("f", not(Unread::Other(225))),
        ]);
        let d = run(&t, &c, 1);
        assert_eq!(names(&t, &d), [["a", "b"]]);
        assert_eq!(
            d.unread(),
            [
                (Unread::InUse, 2),
                (Unread::Cloud, 1),
                (Unread::Other(225), 1)
            ]
        );
    }

    #[test]
    fn size_differs_from_the_scan() {
        let grown = |id| Fake {
            facts: Some(Facts {
                logical: 999_999,
                ..facts(id, BIG)
            }),
            ..file(&of(1, BIG))
        };
        let (t, mut c) = volume(&[("a", grown(1)), ("b", grown(2))]);
        // More comes than was promised.
        for f in c.files.values_mut() {
            f.contents.extend(of(1, BIG));
        }
        let d = run(&t, &c, 1);
        assert!(names(&t, &d).is_empty());
        assert_eq!(d.unread(), [(Unread::Changed, 2)]);
    }

    /// Random groups: whichever copy stays, the others give back as much as
    /// was promised.
    #[test]
    fn gain_holds_whichever_copy_is_kept() {
        let mut rng = Rng(5);
        let names: Vec<String> = (0..40).map(|i| format!("f{i:02}")).collect();
        for _ in 0..100 {
            let files: Vec<_> = names
                .iter()
                .enumerate()
                .map(|(i, name)| {
                    let facts = Facts {
                        links: 1 + u32::from(rng.below(4) == 0),
                        more_streams: rng.below(5) == 0,
                        ..facts(i as u128, 600)
                    };
                    let contents = of(rng.below(9) as u8, 600);
                    let facts = Some(facts);
                    let unread = None;
                    (
                        &name[..],
                        Fake {
                            contents,
                            facts,
                            unread,
                        },
                    )
                })
                .collect();
            let (_, c) = volume(&files);
            let mut b = TreeBuilder::new(0, &u("C:"));
            for name in &names {
                let sizes = Sizes {
                    allocated: rng.below(2000),
                    logical: 600,
                };
                b.push_file(0, &u(name), sizes, 0, NodeFlags::empty(), None);
            }
            let t = b.build();
            let d = run(&t, &c, 1 + rng.below(3) as usize);
            assert!(d.groups().map(|g| d.gain(g)).is_sorted_by(|a, b| a >= b));
            for g in d.groups() {
                let copies = d.copies(g);
                let can_go = |c: &&FileCopy| c.stays.is_none();
                assert!(copies.len() >= 2 && copies.iter().any(|c| c.stays.is_none()));
                let sum: u64 = copies.iter().filter(can_go).map(|c| c.allocated).sum();
                let least = if copies.iter().any(|c| c.stays.is_some()) {
                    sum
                } else {
                    copies
                        .iter()
                        .map(|kept| sum - kept.allocated)
                        .min()
                        .unwrap()
                };
                assert_eq!(d.gain(g), least);
            }
        }
    }

    #[test]
    fn group_that_has_to_stay_whole_is_not_listed() {
        let linked = |id| Fake {
            facts: Some(Facts {
                links: 2,
                ..facts(id, BIG)
            }),
            ..file(&of(1, BIG))
        };
        let long = format!(r"{}\{}\c", "x".repeat(200), "y".repeat(60));
        let (t, c) = volume(&[
            ("a", linked(1)),
            ("b", linked(2)),
            (&long, file(&of(1, BIG))),
            (r"aux\d", file(&of(1, BIG))),
        ]);
        assert!(names(&t, &run(&t, &c, 1)).is_empty());
        let reads = c.reads.lock().unwrap();
        assert!(reads.iter().all(|r| r.1 == Part::Sample));
    }

    #[test]
    fn lanes_do_not_change_the_result() {
        let names: Vec<String> = (0..60).map(|i| format!(r"d{}\f{i}", i % 7)).collect();
        let files: Vec<_> = names
            .iter()
            .enumerate()
            .map(|(i, n)| (&n[..], file(&of((i % 11) as u8, [900, BIG][i % 2]))))
            .collect();
        let (t, c) = volume(&files);
        let one = run(&t, &c, 1);
        assert_eq!(one.groups().len(), 22);
        for lanes in [0, 2, 8, 100] {
            let many = run(&t, &c, lanes);
            assert_eq!(many.copies, one.copies);
            assert!(many.groups().eq(one.groups()));
        }
    }

    #[test]
    fn one_lane_reads_in_the_order_of_the_paths() {
        let f = file(&of(1, 500));
        let (t, c) = volume(&[(r"b\1", f.clone()), (r"a\2", f.clone()), (r"a\1", f)]);
        run(&t, &c, 1);
        let reads = c.reads.lock().unwrap();
        assert_eq!(reads.len(), 3);
        assert!(reads.is_sorted_by(|a, b| a.0 < b.0));
    }

    #[test]
    fn cancel_stops_within_one_piece() {
        let (t, mut c) = volume(&[("a", file(&of(1, BIG))), ("b", file(&of(1, BIG)))]);
        let cancel = CancelToken::default();
        c.cancel_at_piece = Some(cancel.clone());
        let progress = SearchProgress::default();
        assert!(search(&t, all(&t), &c, 1, &progress, &cancel).is_none());
        assert_eq!(c.pieces.load(Ordering::Relaxed), 1);
        assert_eq!(c.reads.lock().unwrap().len(), 1);
    }

    #[test]
    fn progress_ends_at_its_total() {
        // `run` looks at the end; this one at what the phases promise.
        let (t, c) = volume(&[
            ("a", file(&of(1, BIG))),
            ("b", file(&of(2, BIG))),
            ("c", file(&of(3, 700))),
            ("d", file(&of(4, 700))),
        ]);
        let progress = SearchProgress::default();
        assert_eq!(progress.get().phase, Phase::Starting);
        search(&t, all(&t), &c, 2, &progress, &CancelToken::default()).unwrap();
        // No two samples were the same, so only the small ones were left.
        let end = SearchState {
            phase: Phase::Whole,
            files: 2,
            files_total: 2,
            bytes: 1400,
            bytes_total: 1400,
        };
        assert_eq!(progress.get(), end);
    }
}
