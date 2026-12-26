//! What is on screen as a file: a [`Source`] gives the rows, a writer turns
//! them into bytes.
//!
//! Pure, on every OS. File names are untrusted: no name can start a cell,
//! end a row or close a tag. Every text of the app itself comes in through
//! [`Words`] and the headings.

mod csv;
mod html;
mod names;
#[cfg(windows)]
mod place;
mod source;

use std::collections::HashMap;
use std::io;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

pub use csv::{CsvStyle, Separator, write_csv};
pub use html::{HTML_ROWS, PageHead, write_html};
#[cfg(windows)]
pub use place::{Format, NewFile, PlaceError, Target, is_synced, target};
pub use source::{EntryTable, FolderTable, GrowthTable, KindTable, Which, Words, known_sizes};

use crate::scan::CancelToken;

/// A cell after the first one. Only words of the app are text.
#[derive(Copy, Clone, Eq, PartialEq, Debug)]
pub enum Cell<'a> {
    /// Nothing is said about what is not known.
    Empty,
    Bytes(u64),
    Change(i64),
    Count(u64),
    /// A FILETIME; none if it is 0.
    Time(i64),
    Word(&'a str),
}

#[derive(Copy, Clone, Eq, PartialEq, Debug)]
pub enum Unit {
    Bytes,
    Change,
    Count,
    Time,
    Word,
}

#[derive(Clone, Eq, PartialEq, Debug)]
pub struct Column {
    pub heading: String,
    pub unit: Unit,
    /// A page shows it in another way, such as the level by an indentation.
    pub in_csv_only: bool,
}

pub struct Record<'a> {
    /// The path; for kinds the extension with its dot, or a word. So it never
    /// starts with a character that makes a cell a formula.
    pub first: &'a [u16],
    /// Where the bare name begins in `first`.
    pub name: usize,
    /// What stands for the name where rows are nested, such as "12 smaller
    /// entries": `first` is the path of their folder then.
    pub instead: Option<&'a str>,
    /// 0 for the folder that was chosen.
    pub level: u16,
    /// As many as there are columns after the first.
    pub cells: &'a [Cell<'a>],
}

pub trait Source {
    fn first_heading(&self) -> &str;
    fn columns(&self) -> &[Column];
    /// Whether each row stands below its folder, so that its bare name says
    /// enough.
    fn is_nested(&self) -> bool {
        false
    }
    /// How many rows there will be; `None` when cancelled.
    fn count(&self, cancel: &CancelToken) -> Option<u64>;
    /// Stops at the first error of `to`, and gives it back.
    fn each(
        &self,
        to: &mut dyn FnMut(&Record) -> Result<(), ExportError>,
    ) -> Result<(), ExportError>;
}

/// Rows written so far; all clones share the number.
#[derive(Clone, Default)]
pub struct ExportProgress(Arc<AtomicU64>);

impl ExportProgress {
    pub fn rows(&self) -> u64 {
        self.0.load(Ordering::Relaxed)
    }

    fn set(&self, rows: u64) {
        self.0.store(rows, Ordering::Relaxed);
    }
}

/// Rows between two looks at the token.
const BETWEEN_CHECKS: u64 = 1024;

/// How far local time is ahead of UTC. Asking Windows for every row would
/// take longer than all the rest, so it is asked once for each day.
struct Offsets {
    ask: fn(i64) -> i32,
    /// `None` for a day on which it changes.
    days: HashMap<i64, Option<i32>>,
}

impl Offsets {
    fn new(ask: fn(i64) -> i32) -> Self {
        Offsets {
            ask,
            days: HashMap::new(),
        }
    }

    /// In minutes.
    fn at(&mut self, filetime: i64) -> i32 {
        const DAY: i64 = 24 * 60 * 60 * 10_000_000;
        let (ask, day) = (self.ask, filetime.div_euclid(DAY));
        let whole = self.days.entry(day).or_insert_with(|| {
            let start = day * DAY;
            let offset = ask(start);
            (ask(start.saturating_add(DAY - 1)) == offset).then_some(offset)
        });
        whole.unwrap_or_else(|| ask(filetime))
    }
}

#[derive(Debug)]
pub enum ExportError {
    Cancelled,
    Io(io::Error),
}

impl std::fmt::Display for ExportError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Cancelled => f.write_str("cancelled"),
            Self::Io(e) => write!(f, "I/O error: {e}"),
        }
    }
}

impl std::error::Error for ExportError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Cancelled => None,
            Self::Io(e) => Some(e),
        }
    }
}

impl From<io::Error> for ExportError {
    fn from(e: io::Error) -> Self {
        Self::Io(e)
    }
}

#[cfg(test)]
pub(crate) mod testing {
    use super::*;
    use crate::tree::{NodeFlags, Sizes, Tree, TreeBuilder};
    use crate::view::testing::{Rng, u};

    /// Compares with a file in `tests/golden/export`. With `SH_GOLDEN` set
    /// it is written instead, to be looked at before it is committed.
    pub fn assert_golden(name: &str, text: &str) {
        let folder = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/golden/export");
        let file = std::path::Path::new(folder).join(name);
        if std::env::var_os("SH_GOLDEN").is_some() {
            std::fs::create_dir_all(folder).unwrap();
            std::fs::write(&file, text).unwrap();
        }
        let golden = std::fs::read(&file).unwrap();
        assert!(
            golden == text.as_bytes(),
            "{name} is not as before:\n{text}"
        );
    }

    /// Made of what breaks files, spreadsheets, pages and terminals.
    pub fn nasty_name(rng: &mut Rng) -> Vec<u16> {
        const PARTS: [&str; 33] = [
            "=",
            "+",
            "-",
            "@",
            "＝",
            "＋",
            "－",
            "＠",
            "\"",
            "'",
            ",",
            ";",
            "|",
            "\t",
            "\r",
            "\n",
            "\0",
            " ",
            ".",
            "\u{202e}",
            "\u{200f}",
            "\u{2028}",
            "\u{85}",
            "\u{1f600}",
            "a",
            "1",
            "<",
            ">",
            "&",
            "cmd|'/c x'!A1",
            "\u{feff}",
            "é",
            "/",
        ];
        let mut name = Vec::new();
        for _ in 0..=rng.below(6) {
            match rng.below(12) {
                0 => name.push(0xD800 + rng.below(0x800) as u16),
                _ => name.extend(u(PARTS[rng.below(PARTS.len() as u64) as usize])),
            }
        }
        name
    }

    /// Entries with such names, and no times.
    pub fn nasty_tree(rng: &mut Rng, n: u64) -> Tree {
        let mut b = TreeBuilder::new(0, &u("C:"));
        let mut folders = vec![0];
        for i in 1..=n {
            let parent = folders[rng.below(folders.len() as u64) as usize];
            let name = nasty_name(rng);
            if rng.below(3) == 0 {
                b.push_dir(i, parent, &name, 0, NodeFlags::empty());
                folders.push(i);
            } else {
                let sizes = Sizes {
                    allocated: rng.below(1 << 30),
                    logical: rng.below(1 << 30),
                };
                b.push_file(parent, &name, sizes, 0, NodeFlags::empty(), None);
            }
        }
        b.build()
    }

    /// A row, with every cell as text.
    pub struct Row {
        pub first: String,
        pub name: String,
        pub instead: Option<String>,
        pub level: u16,
        pub cells: Vec<String>,
    }

    pub fn rows(source: &dyn Source) -> Vec<Row> {
        let mut rows = Vec::new();
        let result = source.each(&mut |r| {
            assert_eq!(r.cells.len(), source.columns().len());
            for (cell, column) in r.cells.iter().zip(source.columns()) {
                let unit = match cell {
                    Cell::Empty => continue,
                    Cell::Bytes(_) => Unit::Bytes,
                    Cell::Change(_) => Unit::Change,
                    Cell::Count(_) => Unit::Count,
                    Cell::Time(_) => Unit::Time,
                    Cell::Word(_) => Unit::Word,
                };
                assert_eq!(unit, column.unit, "{}", column.heading);
            }
            rows.push(Row {
                first: String::from_utf16_lossy(r.first),
                name: String::from_utf16_lossy(&r.first[r.name..]),
                instead: r.instead.map(Into::into),
                level: r.level,
                cells: r.cells.iter().map(text).collect(),
            });
            Ok(())
        });
        result.unwrap();
        rows
    }

    fn text(cell: &Cell) -> String {
        match *cell {
            Cell::Empty => String::new(),
            Cell::Bytes(n) | Cell::Count(n) => n.to_string(),
            Cell::Change(n) | Cell::Time(n) => n.to_string(),
            Cell::Word(w) => w.into(),
        }
    }

    pub fn words() -> Words {
        let s = String::from;
        Words {
            path: s("Path"),
            kind: s("Kind"),
            level: s("Level"),
            allocated: s("Allocated Size (bytes)"),
            logical: s("Logical Size (bytes)"),
            files: s("Files"),
            modified: s("Modified (local time)"),
            notes: s("Notes"),
            state: s("State"),
            change: s("Change (bytes)"),
            now: s("Now (bytes)"),
            before: s("Before (bytes)"),
            not_compared: s("Not compared (bytes)"),
            extension: s("Extension"),
            folder: s("Folder"),
            file: s("File"),
            further_link: s("Further link"),
            no_access: s("No access"),
            link: s("Link"),
            cloud: s("Cloud"),
            compressed: s("Compressed"),
            changed: s("Changed"),
            new: s("New"),
            new_or_was_small: s("New, or was under 1 MiB"),
            gone: s("Gone"),
            link_moved: s("Hard link"),
            is_not_compared: s("Not compared"),
            smaller_changes: s("Smaller changes"),
            no_extension: s("(none)"),
            smaller_entry: s("1 smaller entry"),
            smaller_entries: s("{n} smaller entries"),
            kinds: [
                "Video", "Image", "Audio", "Document", "Archive", "Code", "App", "System", "Other",
            ]
            .map(s),
        }
    }
}
