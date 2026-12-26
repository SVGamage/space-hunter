//! The rows of a Scan, a list of entries, a Comparison and the kinds of
//! files.

use std::cmp::Reverse;
use std::collections::{BinaryHeap, HashMap, HashSet};

use super::{Cell, Column, ExportError, Record, Source, Unit};
use crate::scan::CancelToken;
use crate::snapshot::{Change, ChangeState, Comparison};
use crate::tree::{NodeFlags, NodeId, NodeKind, Sizes, Tree};
use crate::view::format::count;
use crate::view::kinds::{FileKind, KindTotal};
use crate::view::rows::{ChangeKey, ChangeRow, children_in_order};

const BACKSLASH: u16 = b'\\' as u16;
/// Rows between two looks at the token.
const BETWEEN_CHECKS: u64 = 1024;

/// The headings, and the words that stand in cells.
#[derive(Clone, Default, Debug)]
pub struct Words {
    pub path: String,
    pub kind: String,
    pub level: String,
    pub allocated: String,
    pub logical: String,
    pub files: String,
    pub modified: String,
    pub notes: String,
    pub state: String,
    pub change: String,
    pub now: String,
    pub before: String,
    pub not_compared: String,
    pub extension: String,

    pub folder: String,
    pub file: String,
    /// A further path of a hard-linked file, whose sizes are 0 here.
    pub further_link: String,
    pub no_access: String,
    pub link: String,
    pub cloud: String,
    pub compressed: String,
    pub changed: String,
    pub new: String,
    pub new_or_was_small: String,
    pub gone: String,
    pub link_moved: String,
    pub is_not_compared: String,
    pub smaller_changes: String,
    pub no_extension: String,
    pub smaller_entry: String,
    /// `{n}` is their number.
    pub smaller_entries: String,
    /// In the order of [`FileKind::ALL`].
    pub kinds: [String; FileKind::COUNT],
}

impl Words {
    fn of(&self, kind: NodeKind) -> &str {
        match kind {
            NodeKind::Dir => &self.folder,
            NodeKind::File => &self.file,
        }
    }

    fn notes(&self, flags: NodeFlags, out: &mut String) {
        out.clear();
        for (flag, word) in [
            (NodeFlags::ACCESS_DENIED, &self.no_access),
            (NodeFlags::REPARSE, &self.link),
            (NodeFlags::EXTRA_LINK, &self.further_link),
            (NodeFlags::CLOUD, &self.cloud),
            (NodeFlags::COMPRESSED, &self.compressed),
        ] {
            if flags.contains(flag) {
                if !out.is_empty() {
                    out.push_str("; ");
                }
                out.push_str(word);
            }
        }
    }
}

fn columns<const N: usize>(of: [(&String, Unit); N]) -> Vec<Column> {
    let column = |(heading, unit): (&String, Unit)| Column {
        heading: heading.clone(),
        unit,
        in_csv_only: false,
    };
    of.into_iter().map(column).collect()
}

/// What an entry adds to its folder: a further path of a hard-linked file
/// adds nothing.
fn counted(tree: &Tree, node: NodeId) -> Sizes {
    if tree.flags(node).contains(NodeFlags::EXTRA_LINK) {
        Sizes::default()
    } else {
        tree.sizes(node)
    }
}

/// `C:` alone means the current folder of a program.
fn with_root(mut path: Vec<u16>) -> Vec<u16> {
    if path.last() == Some(&u16::from(b':')) {
        path.push(BACKSLASH);
    }
    path
}

/// Adds a name to a path and gives where the name begins.
fn push(path: &mut Vec<u16>, name: &[u16]) -> usize {
    if path.last() != Some(&BACKSLASH) {
        path.push(BACKSLASH);
    }
    let at = path.len();
    path.extend_from_slice(name);
    at
}

/// Where the last name of a path begins.
fn last_name(path: &[u16]) -> usize {
    let inside = path.len().saturating_sub(1);
    let last = path[..inside].iter().rposition(|&u| u == BACKSLASH);
    last.map_or(0, |i| i + 1)
}

#[derive(Copy, Clone, Eq, PartialEq, Debug)]
pub enum Which {
    Folders,
    FoldersAndFiles,
}

/// A folder and what is in it, the largest first, each folder before its
/// contents.
pub struct FolderTable<'a> {
    tree: &'a Tree,
    under: NodeId,
    which: Which,
    levels: Option<u16>,
    most: Option<usize>,
    words: &'a Words,
    columns: Vec<Column>,
}

/// The largest entries, and what was left out in which folder.
struct Chosen {
    entries: HashSet<NodeId>,
    left_out: HashMap<NodeId, (u64, Sizes)>,
}

/// What a row of a [`FolderTable`] is.
enum Item {
    Entry(NodeId),
    LeftOut(u64, Sizes),
}

impl<'a> FolderTable<'a> {
    /// `levels` below `under`, or all. With `most`, only the largest entries,
    /// so that there are at most that many rows, and a row in each folder
    /// for what was left out of it.
    pub fn new(
        tree: &'a Tree,
        under: NodeId,
        which: Which,
        levels: Option<u16>,
        most: Option<usize>,
        words: &'a Words,
    ) -> Self {
        let mut columns = columns([
            (&words.kind, Unit::Word),
            (&words.level, Unit::Count),
            (&words.allocated, Unit::Bytes),
            (&words.logical, Unit::Bytes),
            (&words.files, Unit::Count),
            (&words.modified, Unit::Time),
            (&words.notes, Unit::Word),
        ]);
        columns[1].in_csv_only = true;
        FolderTable {
            tree,
            under,
            which,
            levels,
            most,
            words,
            columns,
        }
    }

    /// The entries directly in a folder at `level` that can be rows.
    fn inside(&self, folder: NodeId, level: u16) -> impl Iterator<Item = NodeId> + 'a + use<'a> {
        let (tree, which) = (self.tree, self.which);
        let more = tree.kind(folder) == NodeKind::Dir && self.levels.is_none_or(|l| level < l);
        let children = more.then(|| tree.children(folder)).into_iter().flatten();
        children.filter(move |&n| which == Which::FoldersAndFiles || tree.kind(n) == NodeKind::Dir)
    }

    /// Takes the largest one after the other. No folder is smaller than what
    /// is in it, so the folder of each one is taken before it.
    fn choose(&self, most: usize) -> Chosen {
        let mut entries = HashSet::from([self.under]);
        let mut left_out: HashMap<NodeId, (u64, Sizes)> = HashMap::new();
        let mut heap = BinaryHeap::new();
        // Entries, and one row for each folder that lacks some of them.
        let mut rows = 1;
        let open = |folder: NodeId, level: u16, heap: &mut BinaryHeap<_>| {
            let (mut n, mut sizes) = (0, Sizes::default());
            for c in self.inside(folder, level) {
                let s = counted(self.tree, c);
                n += 1;
                sizes.allocated += s.allocated;
                sizes.logical += s.logical;
                heap.push((s.allocated, Reverse(c), folder, level.saturating_add(1)));
            }
            (n, sizes)
        };
        let all = open(self.under, 0, &mut heap);
        if all.0 > 0 {
            left_out.insert(self.under, all);
            rows += 1;
        }
        while let Some((_, Reverse(node), folder, level)) = heap.pop() {
            let has_more = self.inside(node, level).next().is_some();
            let completes = left_out.get(&folder).is_some_and(|l| l.0 == 1);
            let then = rows + 1 + usize::from(has_more) - usize::from(completes);
            if then > most {
                break;
            }
            rows = then;
            entries.insert(node);
            let s = counted(self.tree, node);
            if completes {
                left_out.remove(&folder);
            } else if let Some((n, sizes)) = left_out.get_mut(&folder) {
                *n -= 1;
                sizes.allocated -= s.allocated;
                sizes.logical -= s.logical;
            }
            if has_more {
                left_out.insert(node, open(node, level, &mut heap));
            }
        }
        Chosen { entries, left_out }
    }

    /// Gives every row with its path, where its name begins, and its level.
    fn walk<E>(
        &self,
        mut to: impl FnMut(Item, &[u16], usize, u16) -> Result<(), E>,
    ) -> Result<(), E> {
        let chosen = self.most.map(|most| self.choose(most));
        let mut path = with_root(self.tree.path_utf16(self.under));
        let name = last_name(&path);
        to(Item::Entry(self.under), &path, name, 0)?;
        // The open folders on the way down, each with what is left of it and
        // how long its path is.
        let mut open = vec![(self.under, self.inside(self.under, 0), path.len())];
        loop {
            let level = u16::try_from(open.len()).unwrap_or(u16::MAX);
            let Some((folder, inside, length)) = open.last_mut() else {
                return Ok(());
            };
            path.truncate(*length);
            let folder = *folder;
            let Some(node) = inside.next() else {
                if let Some(&(n, sizes)) = chosen.as_ref().and_then(|c| c.left_out.get(&folder)) {
                    to(Item::LeftOut(n, sizes), &path, last_name(&path), level)?;
                }
                open.pop();
                continue;
            };
            if chosen.as_ref().is_some_and(|c| !c.entries.contains(&node)) {
                continue;
            }
            let name = push(&mut path, self.tree.name_utf16(node));
            to(Item::Entry(node), &path, name, level)?;
            if self.tree.kind(node) == NodeKind::Dir {
                let inside = self.inside(node, level);
                open.push((node, inside, path.len()));
            }
        }
    }
}

impl Source for FolderTable<'_> {
    fn first_heading(&self) -> &str {
        &self.words.path
    }

    fn columns(&self) -> &[Column] {
        &self.columns
    }

    fn is_nested(&self) -> bool {
        true
    }

    fn count(&self, cancel: &CancelToken) -> Option<u64> {
        let mut rows = 0;
        let counted = self.walk(|_, _, _, _| {
            rows += 1;
            match rows % BETWEEN_CHECKS == 0 && cancel.is_cancelled() {
                true => Err(()),
                false => Ok(()),
            }
        });
        counted.ok().map(|()| rows)
    }

    fn each(
        &self,
        to: &mut dyn FnMut(&Record) -> Result<(), ExportError>,
    ) -> Result<(), ExportError> {
        let (tree, words) = (self.tree, self.words);
        let mut notes = String::new();
        self.walk(|item, first, name, level| {
            let depth = Cell::Count(level.into());
            match item {
                Item::Entry(node) => {
                    words.notes(tree.flags(node), &mut notes);
                    let sizes = counted(tree, node);
                    let extra = tree.flags(node).contains(NodeFlags::EXTRA_LINK);
                    let files = if extra { 0 } else { tree.file_count(node) };
                    to(&Record {
                        first,
                        name,
                        instead: None,
                        level,
                        cells: &[
                            Cell::Word(words.of(tree.kind(node))),
                            depth,
                            Cell::Bytes(sizes.allocated),
                            Cell::Bytes(sizes.logical),
                            Cell::Count(files),
                            Cell::Time(tree.modified(node)),
                            noted(&notes),
                        ],
                    })
                }
                Item::LeftOut(n, sizes) => {
                    let says = match n {
                        1 => words.smaller_entry.clone(),
                        n => words.smaller_entries.replace("{n}", &count(n)),
                    };
                    to(&Record {
                        first,
                        name,
                        instead: Some(&says),
                        level,
                        cells: &[
                            Cell::Empty,
                            depth,
                            Cell::Bytes(sizes.allocated),
                            Cell::Bytes(sizes.logical),
                            Cell::Empty,
                            Cell::Empty,
                            Cell::Empty,
                        ],
                    })
                }
            }
        })
    }
}

fn noted(notes: &str) -> Cell<'_> {
    match notes {
        "" => Cell::Empty,
        notes => Cell::Word(notes),
    }
}

/// Entries from anywhere in the Tree, in the order they are given.
pub struct EntryTable<'a> {
    tree: &'a Tree,
    rows: &'a [NodeId],
    words: &'a Words,
    columns: Vec<Column>,
}

impl<'a> EntryTable<'a> {
    pub fn new(tree: &'a Tree, rows: &'a [NodeId], words: &'a Words) -> Self {
        let columns = columns([
            (&words.kind, Unit::Word),
            (&words.allocated, Unit::Bytes),
            (&words.logical, Unit::Bytes),
            (&words.files, Unit::Count),
            (&words.modified, Unit::Time),
            (&words.notes, Unit::Word),
        ]);
        EntryTable {
            tree,
            rows,
            words,
            columns,
        }
    }
}

impl Source for EntryTable<'_> {
    fn first_heading(&self) -> &str {
        &self.words.path
    }

    fn columns(&self) -> &[Column] {
        &self.columns
    }

    fn count(&self, _: &CancelToken) -> Option<u64> {
        Some(self.rows.len() as u64)
    }

    fn each(
        &self,
        to: &mut dyn FnMut(&Record) -> Result<(), ExportError>,
    ) -> Result<(), ExportError> {
        let (tree, words) = (self.tree, self.words);
        let mut notes = String::new();
        for &node in self.rows {
            let path = with_root(tree.path_utf16(node));
            words.notes(tree.flags(node), &mut notes);
            let sizes = counted(tree, node);
            let extra = tree.flags(node).contains(NodeFlags::EXTRA_LINK);
            let files = if extra { 0 } else { tree.file_count(node) };
            to(&Record {
                first: &path,
                name: last_name(&path),
                instead: None,
                level: 0,
                cells: &[
                    Cell::Word(words.of(tree.kind(node))),
                    Cell::Bytes(sizes.allocated),
                    Cell::Bytes(sizes.logical),
                    Cell::Count(files),
                    Cell::Time(tree.modified(node)),
                    noted(&notes),
                ],
            })?;
        }
        Ok(())
    }
}

/// All rows of a Comparison, each folder before what is in it.
pub struct GrowthTable<'a> {
    comparison: &'a Comparison,
    /// Of the Volume. The Comparison itself begins below it.
    root: &'a [u16],
    order: (ChangeKey, bool),
    words: &'a Words,
    columns: Vec<Column>,
}

impl<'a> GrowthTable<'a> {
    pub fn new(
        comparison: &'a Comparison,
        root: &'a [u16],
        order: (ChangeKey, bool),
        words: &'a Words,
    ) -> Self {
        let columns = columns([
            (&words.kind, Unit::Word),
            (&words.state, Unit::Word),
            (&words.change, Unit::Change),
            (&words.now, Unit::Bytes),
            (&words.before, Unit::Bytes),
            (&words.not_compared, Unit::Bytes),
        ]);
        GrowthTable {
            comparison,
            root,
            order,
            words,
            columns,
        }
    }

    fn walk<E>(
        &self,
        mut to: impl FnMut(ChangeRow, &[u16], usize, u16) -> Result<(), E>,
    ) -> Result<(), E> {
        let c = self.comparison;
        let inside = |row| children_in_order(c, row, self.order).into_iter();
        let mut path = with_root(self.root.to_vec());
        let mut open = vec![(inside(ChangeRow::Entry(c.root())), path.len())];
        while let Some((rows, length)) = open.last_mut() {
            path.truncate(*length);
            let Some(row) = rows.next() else {
                open.pop();
                continue;
            };
            let level = u16::try_from(open.len()).unwrap_or(u16::MAX);
            match row {
                ChangeRow::Rest(_) => to(row, &path, last_name(&path), level)?,
                ChangeRow::Entry(id) => {
                    let name = push(&mut path, c.name(id));
                    to(row, &path, name, level)?;
                    if c.children(id).len() > 0 {
                        open.push((inside(row), path.len()));
                    }
                }
            }
        }
        Ok(())
    }

    fn state(&self, state: ChangeState) -> &str {
        let w = self.words;
        match state {
            ChangeState::Changed => &w.changed,
            ChangeState::New => &w.new,
            ChangeState::NewOrWasSmall => &w.new_or_was_small,
            ChangeState::Gone => &w.gone,
            ChangeState::LinkMoved => &w.link_moved,
            ChangeState::NotCompared => &w.is_not_compared,
        }
    }
}

/// The sizes now and before, as far as they are known: nothing is said about
/// what nobody could look into, or what is counted elsewhere.
pub fn known_sizes(c: &Change) -> (Option<u64>, Option<u64>) {
    let (now, before) = match c.state {
        ChangeState::New | ChangeState::NewOrWasSmall => (true, false),
        ChangeState::Gone => (false, true),
        ChangeState::LinkMoved | ChangeState::NotCompared => (c.now > 0, c.before > 0),
        ChangeState::Changed => (true, true),
    };
    (now.then_some(c.now), before.then_some(c.before))
}

impl Source for GrowthTable<'_> {
    fn first_heading(&self) -> &str {
        &self.words.path
    }

    fn columns(&self) -> &[Column] {
        &self.columns
    }

    fn count(&self, cancel: &CancelToken) -> Option<u64> {
        let mut rows = 0;
        let counted = self.walk(|_, _, _, _| {
            rows += 1;
            match rows % BETWEEN_CHECKS == 0 && cancel.is_cancelled() {
                true => Err(()),
                false => Ok(()),
            }
        });
        counted.ok().map(|()| rows)
    }

    fn each(
        &self,
        to: &mut dyn FnMut(&Record) -> Result<(), ExportError>,
    ) -> Result<(), ExportError> {
        let bytes = |b: Option<u64>| b.map_or(Cell::Empty, Cell::Bytes);
        self.walk(|row, first, name, level| {
            let (cells, instead) = match row {
                ChangeRow::Rest(folder) => (
                    [
                        Cell::Empty,
                        Cell::Word(&self.words.smaller_changes),
                        Cell::Change(self.comparison.rest(folder)),
                        Cell::Empty,
                        Cell::Empty,
                        Cell::Empty,
                    ],
                    Some(self.words.smaller_changes.as_str()),
                ),
                ChangeRow::Entry(id) => {
                    let c = self.comparison.get(id);
                    let (now, before) = known_sizes(&c);
                    let change = match c.state {
                        ChangeState::NotCompared => Cell::Empty,
                        _ => Cell::Change(c.change),
                    };
                    (
                        [
                            Cell::Word(self.words.of(c.kind)),
                            Cell::Word(self.state(c.state)),
                            change,
                            bytes(now),
                            bytes(before),
                            bytes(Some(c.not_compared).filter(|&b| b > 0)),
                        ],
                        None,
                    )
                }
            };
            to(&Record {
                first,
                name,
                instead,
                level,
                cells: &cells,
            })
        })
    }
}

/// One row for each extension, by kind.
pub struct KindTable<'a> {
    kinds: &'a [KindTotal],
    words: &'a Words,
    columns: Vec<Column>,
}

impl<'a> KindTable<'a> {
    pub fn new(kinds: &'a [KindTotal], words: &'a Words) -> Self {
        let columns = columns([
            (&words.kind, Unit::Word),
            (&words.allocated, Unit::Bytes),
            (&words.logical, Unit::Bytes),
            (&words.files, Unit::Count),
        ]);
        KindTable {
            kinds,
            words,
            columns,
        }
    }
}

impl Source for KindTable<'_> {
    fn first_heading(&self) -> &str {
        &self.words.extension
    }

    fn columns(&self) -> &[Column] {
        &self.columns
    }

    fn count(&self, _: &CancelToken) -> Option<u64> {
        Some(self.kinds.iter().map(|k| k.extensions.len() as u64).sum())
    }

    fn each(
        &self,
        to: &mut dyn FnMut(&Record) -> Result<(), ExportError>,
    ) -> Result<(), ExportError> {
        for k in self.kinds {
            for e in &k.extensions {
                let first: Vec<u16> = match e.ext.as_str() {
                    "" => self.words.no_extension.encode_utf16().collect(),
                    ext => format!(".{ext}").encode_utf16().collect(),
                };
                to(&Record {
                    first: &first,
                    name: 0,
                    instead: None,
                    level: 0,
                    cells: &[
                        Cell::Word(&self.words.kinds[k.kind as usize]),
                        Cell::Bytes(e.sizes.allocated),
                        Cell::Bytes(e.sizes.logical),
                        Cell::Count(e.files),
                    ],
                })?;
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::super::testing::{Row, rows, words};
    use super::*;
    use crate::snapshot::compare;
    use crate::snapshot::testing::{MIB, mixed_tree, snapshot};
    use crate::tree::TreeBuilder;
    use crate::view::kinds::by_kind;
    use crate::view::rows::Rows;
    use crate::view::testing::{Rng, node, random_tree, tree, u};

    const FILES: Which = Which::FoldersAndFiles;

    fn table<'a>(
        t: &'a Tree,
        which: Which,
        levels: Option<u16>,
        most: Option<usize>,
        w: &'a Words,
    ) -> FolderTable<'a> {
        FolderTable::new(t, t.root(), which, levels, most, w)
    }

    fn sample() -> Tree {
        tree(&[
            (r"big\inner\deep.bin", 50),
            (r"big\a.txt", 40),
            (r"small\x", 10),
            ("file", 60),
        ])
    }

    fn paths(rows: &[Row]) -> Vec<&str> {
        rows.iter().map(|r| r.first.as_str()).collect()
    }

    #[test]
    fn the_chosen_folder_is_first() {
        let (t, w) = (sample(), words());
        let all = rows(&table(&t, FILES, None, None, &w));
        assert_eq!(
            paths(&all),
            [
                r"C:\",
                r"C:\big",
                r"C:\big\inner",
                r"C:\big\inner\deep.bin",
                r"C:\big\a.txt",
                r"C:\file",
                r"C:\small",
                r"C:\small\x",
            ]
        );
        let levels: Vec<u16> = all.iter().map(|r| r.level).collect();
        assert_eq!(levels, [0, 1, 2, 3, 2, 1, 1, 2]);
        assert_eq!(all[3].name, "deep.bin");
        let below = FolderTable::new(&t, node(&t, "big"), FILES, Some(1), None, &w);
        let below = rows(&below);
        assert_eq!(paths(&below), [r"C:\big", r"C:\big\inner", r"C:\big\a.txt"]);
        assert_eq!((below[0].level, below[0].name.as_str()), (0, "big"));
    }

    #[test]
    fn levels_cut_off() {
        let (t, w) = (sample(), words());
        for (levels, n) in [(0, 1), (1, 4), (2, 7), (3, 8), (9, 8)] {
            let all = rows(&table(&t, FILES, Some(levels), None, &w));
            assert_eq!(all.len(), n, "{levels}");
            assert!(all.iter().all(|r| r.level <= levels));
        }
    }

    #[test]
    fn folders_only_has_no_files() {
        let (t, w) = (sample(), words());
        let all = rows(&table(&t, Which::Folders, None, None, &w));
        assert_eq!(
            paths(&all),
            [r"C:\", r"C:\big", r"C:\big\inner", r"C:\small"]
        );
        assert!(all.iter().all(|r| r.cells[0] == "Folder"));
    }

    #[test]
    fn count_is_the_number_of_rows() {
        let (mut rng, w) = (Rng(5), words());
        for n in [0, 1, 40, 700] {
            let t = random_tree(&mut rng, n);
            for which in [Which::Folders, FILES] {
                for levels in [None, Some(0), Some(2)] {
                    for most in [None, Some(1), Some(17), Some(10_000)] {
                        let table = table(&t, which, levels, most, &w);
                        let all = rows(&table);
                        let count = table.count(&CancelToken::default());
                        assert_eq!(count, Some(all.len() as u64));
                        if let Some(most) = most {
                            assert!(all.len() <= most.max(2), "{} of {most}", all.len());
                        }
                    }
                }
            }
        }
        let t = random_tree(&mut rng, 5000);
        let cancel = CancelToken::default();
        cancel.cancel();
        assert_eq!(table(&t, FILES, None, None, &w).count(&cancel), None);
    }

    fn number(cell: &str) -> u64 {
        cell.parse().unwrap()
    }

    /// Rows directly below each row add up to it.
    fn assert_adds_up(all: &[Row]) {
        for (i, r) in all.iter().enumerate() {
            if r.cells[0] != "Folder" {
                continue;
            }
            let inside = all[i + 1..].iter().take_while(|x| x.level > r.level);
            let (mut allocated, mut logical) = (0, 0);
            for x in inside.filter(|x| x.level == r.level + 1) {
                allocated += number(&x.cells[2]);
                logical += number(&x.cells[3]);
            }
            let own = (number(&r.cells[2]), number(&r.cells[3]));
            assert_eq!((allocated, logical), own, "{}", r.first);
        }
    }

    #[test]
    fn files_add_up_to_their_folder() {
        let (mut rng, w) = (Rng(6), words());
        for n in [0, 30, 900] {
            for t in [random_tree(&mut rng, n), mixed_tree(&mut rng, n)] {
                let all = rows(&table(&t, FILES, None, None, &w));
                assert_eq!(all.len(), t.len());
                assert_adds_up(&all);
                // Those of kind "File" are the whole sum.
                let files = all.iter().filter(|r| r.cells[0] == "File");
                let sum: u64 = files.map(|r| number(&r.cells[2])).sum();
                assert_eq!(sum, t.sizes(t.root()).allocated);
            }
        }
    }

    #[test]
    fn what_is_left_out_is_counted() {
        let (mut rng, w) = (Rng(7), words());
        for n in [3, 60, 900] {
            for most in [2, 5, 100, 400] {
                let t = mixed_tree(&mut rng, n);
                let all = rows(&table(&t, FILES, None, Some(most), &w));
                assert!(all.len() <= most);
                assert_adds_up(&all);
                let left = |r: &&Row| r.instead.is_some();
                let left: u64 = all
                    .iter()
                    .filter(left)
                    .map(|r| number(r.instead.as_ref().unwrap().split(' ').next().unwrap()))
                    .sum();
                if left == 0 {
                    assert_eq!(all.len(), t.len());
                }
            }
        }
    }

    #[test]
    fn the_largest_come_with_their_folders() {
        let (t, w) = (sample(), words());
        let all = rows(&table(&t, FILES, None, Some(7), &w));
        assert_eq!(
            paths(&all),
            [
                r"C:\",
                r"C:\big",
                r"C:\big\inner",
                r"C:\big\inner\deep.bin",
                r"C:\big\a.txt",
                r"C:\file",
                r"C:\",
            ]
        );
        // Only `small` did not fit.
        assert_eq!(all[6].instead.as_deref(), Some("1 smaller entry"));
    }

    #[test]
    fn a_further_link_counts_nothing_and_says_so() {
        let w = words();
        let mut b = TreeBuilder::new(0, &u("C:"));
        let sizes = Sizes {
            allocated: 100,
            logical: 90,
        };
        let none = NodeFlags::empty();
        b.push_file(0, &u("one"), sizes, 0, none, Some(7));
        b.push_file(0, &u("two"), sizes, 0, NodeFlags::COMPRESSED, Some(7));
        let t = b.build();
        for all in [
            rows(&table(&t, FILES, None, None, &w)),
            rows(&table(&t, FILES, None, Some(9), &w)),
        ] {
            assert_adds_up(&all);
            let two = all.iter().find(|r| r.name == "two").unwrap();
            assert_eq!(two.cells[2..5], ["0", "0", "0"]);
            assert_eq!(two.cells[6], "Further link; Compressed");
        }
        let nodes: Vec<NodeId> = t.children(t.root()).collect();
        let all = rows(&EntryTable::new(&t, &nodes, &w));
        let two = all.iter().find(|r| r.name == "two").unwrap();
        assert_eq!(two.cells[1..4], ["0", "0", "0"]);
    }

    #[test]
    fn growth_has_the_rows_of_the_screen() {
        let (mut rng, w) = (Rng(8), words());
        for n in [0, 20, 600] {
            let (before, now) = (mixed_tree(&mut rng, n), mixed_tree(&mut rng, n));
            let c = compare(&snapshot(&before), &now, &CancelToken::default()).unwrap();
            for order in [
                (ChangeKey::Change, true),
                (ChangeKey::Name, false),
                (ChangeKey::Now, true),
            ] {
                let mut shown = Rows::new(&c, ChangeRow::Entry(c.root()));
                shown.sort(&c, order.0, order.1);
                let mut row = 0;
                while row < shown.len() {
                    shown.toggle(&c, row);
                    row += 1;
                }
                let root = u("C:");
                let table = GrowthTable::new(&c, &root, order, &w);
                let all = rows(&table);
                assert_eq!(all.len(), shown.len());
                assert_eq!(table.count(&CancelToken::default()), Some(all.len() as u64));
                for (r, i) in all.iter().zip(0..) {
                    let on_screen = shown.get(i).unwrap();
                    assert_eq!(r.level, on_screen.depth + 1);
                    if let ChangeRow::Entry(id) = on_screen.node {
                        assert_eq!(u(&r.name), c.name(id));
                    }
                }
            }
        }
    }

    fn growth(before: &Tree, now: &Tree) -> Vec<Row> {
        let w = words();
        let c = compare(&snapshot(before), now, &CancelToken::default()).unwrap();
        let root = u("C:");
        rows(&GrowthTable::new(&c, &root, (ChangeKey::Change, true), &w))
    }

    #[test]
    fn unknown_sizes_are_empty_not_zero() {
        let before = tree(&[("old", 5 * MIB), ("same", 3 * MIB)]);
        let now = tree(&[("new", 9 * MIB), ("same", 3 * MIB)]);
        let all = growth(&before, &now);
        let row = |name: &str| all.iter().find(|r| r.name == name).unwrap();
        let nine = (9 * MIB).to_string();
        assert_eq!(row("new").cells[2..], [&nine, &nine, "", ""]);
        let five = (5 * MIB).to_string();
        assert_eq!(row("old").cells[2], format!("-{five}"));
        assert_eq!(row("old").cells[3..], ["", &five, ""]);
    }

    #[test]
    fn smaller_changes_name_their_folder() {
        let before = tree(&[(r"a\big", MIB), (r"a\little", 5000)]);
        let now = tree(&[(r"a\big", 30 * MIB), (r"a\little", 9000)]);
        let all = growth(&before, &now);
        let rest = all.iter().find(|r| r.instead.is_some()).unwrap();
        assert_eq!(rest.first, r"C:\a");
        assert_eq!(rest.cells, ["", "Smaller changes", "4000", "", "", ""]);
    }

    #[test]
    fn a_missing_extension_has_a_word() {
        let w = words();
        let t = tree(&[("a.MP4", 9), ("b.mp4", 1), ("none", 5), ("=1+1", 0)]);
        let kinds = by_kind(&t, t.root());
        let all = rows(&KindTable::new(&kinds, &w));
        assert_eq!(paths(&all), [".mp4", "(none)"]);
        assert_eq!(all[0].cells, ["Video", "10", "10", "2"]);
        assert_eq!(all[1].cells, ["Other", "5", "5", "2"]);
    }

    #[test]
    fn a_deep_tree_does_not_overflow() {
        const DEEP: u64 = 30_000;
        let w = words();
        let mut b = TreeBuilder::new(0, &u("C:"));
        for i in 1..=DEEP {
            b.push_dir(i, i - 1, &u("d"), 0, NodeFlags::empty());
        }
        let t = b.build();
        let table = table(&t, Which::Folders, None, None, &w);
        assert_eq!(table.count(&CancelToken::default()), Some(DEEP + 1));
        let mut longest = 0;
        table
            .each(&mut |r| {
                longest = longest.max(r.first.len());
                Ok(())
            })
            .unwrap();
        assert_eq!(longest as u64, 2 * DEEP + 2);
    }

    #[test]
    fn an_error_stops_it() {
        let (t, w) = (sample(), words());
        let mut seen = 0;
        let result = table(&t, FILES, None, None, &w).each(&mut |_| {
            seen += 1;
            match seen {
                3 => Err(ExportError::Cancelled),
                _ => Ok(()),
            }
        });
        assert!(matches!(result, Err(ExportError::Cancelled)));
        assert_eq!(seen, 3);
    }
}
