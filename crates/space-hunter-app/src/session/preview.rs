//! The start of a file before it is saved. The writers of the file write it
//! as well, so that it can't show anything else.

use std::cell::Cell;

use space_hunter_core::export::{Column, ExportError, ExportProgress, Format, Record, Source};
use space_hunter_core::scan::CancelToken;

use super::export::{Subject, Wish, with_rows, write_rows};
use super::{Scanned, UtcOffset};

/// Below the headings.
pub const PREVIEW_ROWS: usize = 6;

/// The first rows of a file, for the user.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct Preview {
    /// The headings and the rows as they are in the file.
    pub rows: Vec<PreviewRow>,
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct PreviewRow {
    /// How far it is indented.
    pub level: u16,
    /// A line of a CSV file is a single one.
    pub cells: Vec<PreviewCell>,
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct PreviewCell {
    pub text: String,
    /// It stands at the right.
    pub number: bool,
}

/// The first rows of another source, which is not asked for more.
struct FirstRows<'a>(&'a dyn Source);

impl Source for FirstRows<'_> {
    fn first_heading(&self) -> &str {
        self.0.first_heading()
    }

    fn columns(&self) -> &[Column] {
        self.0.columns()
    }

    fn is_nested(&self) -> bool {
        self.0.is_nested()
    }

    fn count(&self, cancel: &CancelToken) -> Option<u64> {
        self.0.count(cancel)
    }

    fn each(
        &self,
        to: &mut dyn FnMut(&Record) -> Result<(), ExportError>,
    ) -> Result<(), ExportError> {
        let rows = Cell::new(0);
        self.0.each(&mut |record| {
            to(record)?;
            rows.set(rows.get() + 1);
            match rows.get() < PREVIEW_ROWS {
                true => Ok(()),
                false => Err(ExportError::Cancelled),
            }
        })
    }
}

/// The file up to the end of the first rows; `None` when cancelled.
fn start_of_file(
    wish: &Wish,
    scanned: &Scanned,
    offset: UtcOffset,
    cancel: &CancelToken,
) -> Option<String> {
    // The list on screen begins as the file does.
    let found = match &wish.subject {
        Subject::Found(results) => &*results.found.rows,
        _ => &[],
    };
    let mut start = Vec::new();
    let progress = ExportProgress::default();
    // It ends with an error where it is cut off. What was written stays.
    let _ = with_rows(wish, scanned, found, |rows| {
        let rows = FirstRows(rows);
        write_rows(&rows, wish, scanned, offset, &mut start, &progress, cancel)
    });
    (!cancel.is_cancelled()).then(|| String::from_utf8_lossy(&start).into_owned())
}

pub(super) fn preview(
    wish: &Wish,
    scanned: &Scanned,
    offset: UtcOffset,
    cancel: &CancelToken,
) -> Option<Preview> {
    let start = start_of_file(wish, scanned, offset, cancel)?;
    let rows = match wish.format {
        Format::Csv => lines(&start),
        Format::Html => table(&start),
    };
    Some(Preview { rows })
}

/// A name can't end a line: the writer sees to that.
fn lines(csv: &str) -> Vec<PreviewRow> {
    let line = |line: &str| PreviewRow {
        level: 0,
        cells: vec![PreviewCell {
            text: line.into(),
            number: false,
        }],
    };
    csv.trim_start_matches('\u{feff}')
        .lines()
        .map(line)
        .collect()
}

/// What stands in the table of a page. All text in it is escaped, so what
/// looks like a tag is one.
fn table(page: &str) -> Vec<PreviewRow> {
    let (_, table) = page.split_once("<table>").unwrap_or_default();
    let mut rows: Vec<PreviewRow> = Vec::new();
    for tag in table.split('<') {
        let Some((tag, text)) = tag.split_once('>') else {
            continue;
        };
        let (name, about) = tag.split_once(' ').unwrap_or((tag, ""));
        if name == "tr" {
            rows.push(PreviewRow::default());
        }
        let Some(row) = rows.last_mut() else { continue };
        match name {
            "th" | "td" => {
                row.level = row.level.max(level(about));
                row.cells.push(PreviewCell {
                    text: unescaped(text),
                    number: about.contains("class=\"n\""),
                });
            }
            "bdi" => {
                if let Some(cell) = row.cells.last_mut() {
                    cell.text = unescaped(text);
                }
            }
            _ => {}
        }
    }
    rows
}

/// From `class="l3"` or `class="l3 o"`.
fn level(about: &str) -> u16 {
    let class = about.split_once("class=\"l").map_or("", |(_, class)| class);
    let digits = class.split(['"', ' ']).next().unwrap_or_default();
    digits.parse().unwrap_or(0)
}

fn unescaped(text: &str) -> String {
    [
        ("&lt;", "<"),
        ("&gt;", ">"),
        ("&quot;", "\""),
        ("&#39;", "'"),
    ]
    .iter()
    .fold(text.to_string(), |text, (from, to)| text.replace(from, to))
    // The last one, or "&amp;lt;" would become a "<".
    .replace("&amp;", "&")
}

#[cfg(test)]
mod tests {
    use std::path::Path;
    use std::sync::Arc;

    use gpui::{Entity, TestAppContext};
    use space_hunter_core::export::Which;
    use space_hunter_core::tree::{NodeFlags, NodeId, Sizes, Tree, TreeBuilder};

    use super::super::testing::{Fake, cleanable, tree_of};
    use super::super::{Session, Step, View, VolumeState};
    use super::*;

    const C: &str = "C:\\";

    /// Names that would break a table, a formula, a line or a page, the
    /// largest first.
    const NASTY: [&str; 9] = [
        "a,b;c\td",
        "say \"hi\"",
        "two\r\nlines",
        "=1+1",
        "+1",
        "-1",
        "@SUM(A1)",
        "</bdi></th><td class=\"n\">x</td><tr>",
        "&lt;b&gt; &amp; 'c'",
    ];

    fn nasty(root: &str) -> Tree {
        let name = |name: &str| name.encode_utf16().collect::<Vec<u16>>();
        let mut b = TreeBuilder::new(0, &name(root.trim_end_matches('\\')));
        let none = NodeFlags::empty();
        for (i, folder) in NASTY.into_iter().enumerate() {
            let id = i as u64 + 1;
            b.push_dir(id, 0, &name(folder), 0, none);
            let bytes = 1 << (40 - i);
            let sizes = Sizes {
                allocated: bytes,
                logical: bytes,
            };
            b.push_file(id, &name(folder), sizes, 0, none, None);
        }
        b.build()
    }

    fn scan(fake: &Fake, s: &Entity<Session>, cx: &mut TestAppContext) -> Arc<Scanned> {
        s.update(cx, |s, cx| s.scan(C, cx));
        fake.run_jobs(cx);
        s.read_with(cx, |s, _| match s.state(C) {
            VolumeState::Ready(scanned) => scanned,
            _ => panic!("no Scan"),
        })
    }

    fn folders(under: NodeId, which: Which, levels: Option<u16>) -> Subject {
        Subject::Folders {
            under,
            which,
            levels,
        }
    }

    /// Saves these rows in both formats, and compares each file with what
    /// was shown before.
    fn check(
        fake: &Fake,
        s: &Entity<Session>,
        scanned: &Arc<Scanned>,
        subject: &Subject,
        cx: &mut TestAppContext,
    ) {
        for format in [Format::Csv, Format::Html] {
            s.update(cx, |s, cx| {
                s.close_export(C, cx);
                s.open_export(scanned, subject.clone(), cx);
                s.change_export(C, |wish| wish.format = format, cx);
            });
            fake.run_jobs(cx);
            let (wish, shown) = s.read_with(cx, |s, _| {
                let export = s.export(C).unwrap();
                (export.wish.clone(), export.preview.clone().unwrap())
            });
            let offset = s.read_with(cx, |s, _| s.utc_offset());
            let start = start_of_file(&wish, scanned, offset, &CancelToken::default());
            let start = start.unwrap();

            let name = format!(r"D:\lists\{}.{}", fake.files().len(), format.extension());
            s.update(cx, |s, cx| s.save_export(C, Path::new(&name), cx));
            fake.run_jobs(cx);
            s.read_with(cx, |s, _| {
                assert!(matches!(s.export(C).unwrap().step, Step::Done(Ok(_))));
            });
            let files = fake.files();
            let file = &files.iter().find(|f| f.0 == name).expect("no file").1;
            assert!(
                file.starts_with(&start),
                "{start}\nis not how this begins:\n{file}"
            );
            // And what is shown is what the file says.
            let all = match format {
                Format::Csv => lines(file),
                Format::Html => table(file),
            };
            let most = all.len().min(PREVIEW_ROWS + 1);
            assert_eq!(shown.rows, all[..most]);
        }
    }

    #[gpui::test]
    fn the_preview_is_the_start_of_the_file(cx: &mut TestAppContext) {
        let fake = Fake::with(&[C]);
        fake.set_tree(nasty);
        let s = fake.session(cx);
        let scanned = scan(&fake, &s, cx);
        let root = scanned.result.tree.root();
        for which in [Which::Folders, Which::FoldersAndFiles] {
            for levels in [Some(1), None] {
                check(&fake, &s, &scanned, &folders(root, which, levels), cx);
            }
        }
    }

    /// Fewer rows than there is room for, and more than a list can show.
    #[gpui::test]
    fn it_is_the_start_of_short_and_of_long_files(cx: &mut TestAppContext) {
        for tree in [cleanable, |root: &str| tree_of(root, 10_050)] {
            let fake = Fake::with(&[C]);
            fake.set_tree(tree);
            let s = fake.session(cx);
            let scanned = scan(&fake, &s, cx);
            let tree = &scanned.result.tree;
            let inner = tree.children(tree.root()).last().unwrap();
            for under in [tree.root(), inner] {
                let subject = folders(under, Which::FoldersAndFiles, None);
                check(&fake, &s, &scanned, &subject, cx);
            }
            s.update(cx, |s, cx| {
                s.search(&scanned, View::Largest.wanted(), tree.root(), cx);
            });
            fake.run_jobs(cx);
            let results = s.read_with(cx, |s, _| s.searched(C).unwrap().results.clone());
            check(&fake, &s, &scanned, &Subject::Found(results.unwrap()), cx);
        }
    }

    /// Names in a page are what they are on the disk, and no name makes a
    /// cell or a row.
    #[gpui::test]
    fn nasty_names_stay_in_their_cells(cx: &mut TestAppContext) {
        let fake = Fake::with(&[C]);
        fake.set_tree(nasty);
        let s = fake.session(cx);
        let scanned = scan(&fake, &s, cx);
        let shown = |under, format| {
            let wish = Wish {
                subject: folders(under, Which::Folders, Some(1)),
                format,
                separator: space_hunter_core::export::Separator::Comma,
            };
            preview(&wish, &scanned, |_| 0, &CancelToken::default()).unwrap()
        };
        let tree = &scanned.result.tree;
        for folder in tree.children(tree.root()) {
            for (format, columns) in [(Format::Csv, 1), (Format::Html, 7)] {
                let rows = shown(folder, format).rows;
                assert_eq!(rows.len(), 2, "{format:?}");
                assert!(rows.iter().all(|row| row.cells.len() == columns));
            }
            let name = tree.name_lossy(folder);
            if !name.contains(['\r', '\t']) {
                let path = &shown(folder, Format::Html).rows[1].cells[0].text;
                assert_eq!(*path, format!("{C}{name}"));
            }
        }
        let rows = shown(tree.root(), Format::Html).rows;
        assert_eq!((rows[1].level, rows[2].level), (0, 1));
        assert!(rows[2].cells[2].number && !rows[2].cells[0].number);
    }

    /// Counts what it is asked for.
    struct Endless(Cell<usize>);

    impl Source for Endless {
        fn first_heading(&self) -> &str {
            "Path"
        }

        fn columns(&self) -> &[Column] {
            &[]
        }

        fn count(&self, _: &CancelToken) -> Option<u64> {
            None
        }

        fn each(
            &self,
            to: &mut dyn FnMut(&Record) -> Result<(), ExportError>,
        ) -> Result<(), ExportError> {
            loop {
                self.0.set(self.0.get() + 1);
                to(&Record {
                    first: &[u16::from(b'a')],
                    name: 0,
                    instead: None,
                    level: 0,
                    cells: &[],
                })?;
            }
        }
    }

    #[test]
    fn no_more_rows_are_read_than_shown() {
        let endless = Endless(Cell::new(0));
        let mut seen = 0;
        let end = FirstRows(&endless).each(&mut |_| {
            seen += 1;
            Ok(())
        });
        assert!(matches!(end, Err(ExportError::Cancelled)));
        assert_eq!((seen, endless.0.get()), (PREVIEW_ROWS, PREVIEW_ROWS));
    }
}
