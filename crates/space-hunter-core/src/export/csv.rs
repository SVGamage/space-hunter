//! A table for spreadsheets and scripts, made for Excel (R121).

use std::fmt::Write as _;
use std::io::Write;

use super::names::push_name;
use super::{BETWEEN_CHECKS, Cell, ExportError, ExportProgress, Offsets, Source};
use crate::cleanup::format_timestamp;
use crate::scan::CancelToken;

/// Without it Excel garbles every name that isn't plain English.
const BYTE_ORDER_MARK: &str = "\u{feff}";
const LINE_END: &str = "\r\n";

#[derive(Copy, Clone, Eq, PartialEq, Debug)]
pub enum Separator {
    Comma,
    Semicolon,
    Tab,
}

impl Separator {
    fn as_char(self) -> char {
        match self {
            Separator::Comma => ',',
            Separator::Semicolon => ';',
            Separator::Tab => '\t',
        }
    }
}

pub struct CsvStyle {
    pub separator: Separator,
    /// Minutes that local time is ahead of UTC at a FILETIME.
    pub utc_offset: fn(i64) -> i32,
}

/// Writes the headings and every row, and gives how many rows there were.
/// `to` should be buffered; it is flushed at the end.
pub fn write_csv(
    source: &dyn Source,
    style: &CsvStyle,
    to: &mut impl Write,
    progress: &ExportProgress,
    cancel: &CancelToken,
) -> Result<u64, ExportError> {
    let separator = style.separator.as_char();
    let mut line = String::from(BYTE_ORDER_MARK);
    push_quoted(source.first_heading(), &mut line);
    for column in source.columns() {
        line.push(separator);
        push_word(&column.heading, separator, &mut line);
    }
    line.push_str(LINE_END);
    to.write_all(line.as_bytes())?;

    let mut offsets = Offsets::new(style.utc_offset);
    let mut first = String::new();
    let mut rows = 0;
    source.each(&mut |record| {
        if rows % BETWEEN_CHECKS == 0 {
            if cancel.is_cancelled() {
                return Err(ExportError::Cancelled);
            }
            progress.set(rows);
        }
        line.clear();
        first.clear();
        push_name(record.first, &mut first);
        push_quoted(&first, &mut line);
        for cell in record.cells {
            line.push(separator);
            // Writing to a String can't fail.
            let _ = match *cell {
                Cell::Empty => Ok(()),
                Cell::Bytes(n) | Cell::Count(n) => write!(line, "{n}"),
                Cell::Change(n) => write!(line, "{n}"),
                Cell::Time(t) => {
                    push_time(t, &mut offsets, &mut line);
                    Ok(())
                }
                Cell::Word(word) => {
                    push_word(word, separator, &mut line);
                    Ok(())
                }
            };
        }
        line.push_str(LINE_END);
        to.write_all(line.as_bytes())?;
        rows += 1;
        Ok(())
    })?;
    if cancel.is_cancelled() {
        return Err(ExportError::Cancelled);
    }
    to.flush()?;
    progress.set(rows);
    Ok(rows)
}

fn push_quoted(text: &str, line: &mut String) {
    line.push('"');
    for (i, part) in text.split('"').enumerate() {
        if i > 0 {
            line.push_str("\"\"");
        }
        line.push_str(part);
    }
    line.push('"');
}

/// A word of the app, in quotes only where it needs them.
fn push_word(word: &str, separator: char, line: &mut String) {
    if word.contains([separator, '"', '\r', '\n']) {
        push_quoted(word, line);
    } else {
        line.push_str(word);
    }
}

/// `2026-12-23 14:05:59`, which Excel reads as a date.
fn push_time(filetime: i64, offsets: &mut Offsets, line: &mut String) {
    const TICKS_PER_MINUTE: i64 = 60 * 10_000_000;
    if filetime <= 0 {
        return;
    }
    let ahead = i64::from(offsets.at(filetime)) * TICKS_PER_MINUTE;
    let text = format_timestamp(filetime.saturating_add(ahead));
    line.push_str(&text.trim_end_matches('Z').replace('T', " "));
}

#[cfg(test)]
mod tests {
    use std::io;

    use super::super::testing::{assert_golden, nasty_name, nasty_tree, rows, words};
    use super::super::{EntryTable, FolderTable, GrowthTable, KindTable, Which, Words};
    use super::*;
    use crate::snapshot::compare;
    use crate::snapshot::testing::{MIB, snapshot};
    use crate::tree::{NodeFlags, NodeId, Sizes, Tree, TreeBuilder};
    use crate::view::kinds::by_kind;
    use crate::view::rows::ChangeKey;
    use crate::view::testing::{Rng, tree, u};

    fn utc(_: i64) -> i32 {
        0
    }

    fn style(separator: Separator) -> CsvStyle {
        CsvStyle {
            separator,
            utc_offset: utc,
        }
    }

    fn csv(source: &dyn Source, style: &CsvStyle) -> String {
        let mut to = Vec::new();
        let progress = ExportProgress::default();
        let rows = write_csv(source, style, &mut to, &progress, &CancelToken::default()).unwrap();
        assert_eq!(rows, progress.rows());
        String::from_utf8(to).unwrap()
    }

    fn everything<'a>(t: &'a Tree, w: &'a Words) -> FolderTable<'a> {
        FolderTable::new(t, t.root(), Which::FoldersAndFiles, None, None, w)
    }

    /// 2026-12-23T14:05:59Z
    const TIME: i64 = (1_798_034_759 + 11_644_473_600) * 10_000_000;

    fn golden_tree() -> Tree {
        let mut b = TreeBuilder::new(0, &u("C:"));
        let none = NodeFlags::empty();
        let sizes = |allocated, logical| Sizes { allocated, logical };
        b.push_dir(1, 0, &u("Müller, Söhne"), TIME, none);
        b.push_dir(2, 1, &u("日本語"), 0, none);
        b.push_file(2, &u("=1+1;x.txt"), sizes(4096, 12), TIME, none, None);
        b.push_file(1, &u("say \"hi\""), sizes(8192, 8000), TIME, none, None);
        b.push_file(1, &u("one"), sizes(1 << 40, 1 << 40), TIME, none, Some(1));
        b.push_file(0, &u("two"), sizes(1 << 40, 1 << 40), TIME, none, Some(1));
        b.push_dir(3, 0, &u("shut"), 0, NodeFlags::ACCESS_DENIED);
        let marks = NodeFlags::CLOUD | NodeFlags::COMPRESSED;
        b.push_file(0, &u("a\u{202e}txt.exe"), sizes(0, 5), 0, marks, None);
        b.build()
    }

    #[test]
    fn folders_golden() {
        let (t, w) = (golden_tree(), words());
        let text = csv(&everything(&t, &w), &style(Separator::Comma));
        assert_golden("folders.csv", &text);
    }

    #[test]
    fn semicolon_golden() {
        let (t, w) = (golden_tree(), words());
        let folders = FolderTable::new(&t, t.root(), Which::Folders, Some(2), None, &w);
        let text = csv(&folders, &style(Separator::Semicolon));
        assert_golden("folders-semicolon.csv", &text);
    }

    #[test]
    fn growth_golden() {
        let w = words();
        let before = tree(&[
            (r"a\big", MIB),
            (r"a\little", 5000),
            ("gone", 9 * MIB),
            ("same", 2 * MIB),
        ]);
        let now = tree(&[
            (r"a\big", 30 * MIB),
            (r"a\little", 9000),
            ("new", 5 * MIB),
            ("same", 2 * MIB),
        ]);
        let c = compare(&snapshot(&before), &now, &CancelToken::default()).unwrap();
        let root = u("C:");
        let table = GrowthTable::new(&c, &root, (ChangeKey::Change, true), &w);
        assert_golden("growth.csv", &csv(&table, &style(Separator::Comma)));
    }

    #[test]
    fn kinds_golden() {
        let w = words();
        let t = tree(&[
            ("a.MP4", 900),
            ("b.mkv", 100),
            ("none", 50),
            (r"x\c.p,q", 7),
            ("d.zip", 300),
        ]);
        let kinds = by_kind(&t, t.root());
        let table = KindTable::new(&kinds, &w);
        assert_golden("kinds.csv", &csv(&table, &style(Separator::Comma)));
    }

    /// Splits as a spreadsheet does, and says which cells were in quotes.
    /// Shares nothing with the writer.
    fn parse(text: &str, separator: char) -> Vec<Vec<(String, bool)>> {
        let text = text.strip_prefix('\u{feff}').unwrap_or(text);
        let (mut rows, mut row) = (Vec::new(), Vec::new());
        let mut chars = text.chars().peekable();
        while chars.peek().is_some() {
            let (mut cell, quoted) = (String::new(), chars.next_if_eq(&'"').is_some());
            if quoted {
                while let Some(c) = chars.next() {
                    if c != '"' {
                        cell.push(c);
                    } else if chars.next_if_eq(&'"').is_some() {
                        cell.push('"');
                    } else {
                        break;
                    }
                }
            }
            // What follows a closing quote belongs to the cell.
            while let Some(c) = chars.next_if(|&c| c != separator && c != '\r') {
                cell.push(c);
            }
            row.push((cell, quoted));
            if chars.next() == Some('\r') {
                assert_eq!(chars.next(), Some('\n'));
                rows.push(std::mem::take(&mut row));
            }
        }
        assert!(row.is_empty(), "no line end");
        rows
    }

    const SEPARATORS: [Separator; 3] = [Separator::Comma, Separator::Semicolon, Separator::Tab];

    /// Undoes `\u{…}`. No nasty name has a backslash of its own.
    fn unescape(text: &str) -> Vec<u16> {
        let mut out = Vec::new();
        let mut rest = text;
        while let Some((before, after)) = rest.split_once(r"\u{") {
            out.extend(before.encode_utf16());
            let (code, after) = after.split_once('}').unwrap();
            out.push(u16::from_str_radix(code, 16).unwrap());
            rest = after;
        }
        out.extend(rest.encode_utf16());
        out
    }

    #[test]
    fn what_is_written_is_read_back() {
        let (mut rng, w) = (Rng(31), words());
        for n in [0, 5, 400] {
            let t = nasty_tree(&mut rng, n);
            let table = everything(&t, &w);
            let expected = rows(&table);
            let mut paths = Vec::new();
            table
                .each(&mut |r| {
                    paths.push(r.first.to_vec());
                    Ok(())
                })
                .unwrap();
            for separator in SEPARATORS {
                let parsed = parse(&csv(&table, &style(separator)), separator.as_char());
                assert_eq!(parsed.len(), expected.len() + 1);
                for ((cells, row), path) in parsed[1..].iter().zip(&expected).zip(&paths) {
                    assert!(cells[0].1, "not in quotes");
                    assert_eq!(unescape(&cells[0].0), *path);
                    let others: Vec<&str> = cells[1..].iter().map(|c| c.0.as_str()).collect();
                    // Times are 0 in these trees, which is no time.
                    let mut expected = row.cells.clone();
                    expected[5].clear();
                    assert_eq!(others, expected);
                }
            }
        }
    }

    /// Whatever Excel takes for the separator.
    #[test]
    fn no_name_can_start_a_cell() {
        let (mut rng, w) = (Rng(32), words());
        let t = nasty_tree(&mut rng, 600);
        let all: Vec<NodeId> = t.children(t.root()).collect();
        let kinds = by_kind(&t, t.root());
        let folders = everything(&t, &w);
        let entries = EntryTable::new(&t, &all, &w);
        let kinds = KindTable::new(&kinds, &w);
        let sources: [&dyn Source; 3] = [&folders, &entries, &kinds];
        for source in sources {
            for written in SEPARATORS {
                let text = csv(source, &style(written));
                for read in [',', ';', '\t', '|'] {
                    for (cell, _) in parse(&text, read).into_iter().flatten() {
                        let dangerous =
                            ['=', '+', '-', '@', '＝', '＋', '－', '＠', '\t', '\r', '\n'];
                        let number = cell.parse::<i64>().is_ok();
                        assert!(number || !cell.starts_with(dangerous), "{cell:?}");
                    }
                }
            }
        }
    }

    #[test]
    fn starts_with_a_byte_order_mark() {
        let (t, w) = (golden_tree(), words());
        let text = csv(&everything(&t, &w), &style(Separator::Comma));
        assert!(text.as_bytes().starts_with(b"\xEF\xBB\xBF\"Path\",Kind,"));
        assert_eq!(text.matches('\u{feff}').count(), 1);
    }

    #[test]
    fn every_row_is_one_line() {
        let (mut rng, w) = (Rng(33), words());
        let t = nasty_tree(&mut rng, 300);
        let text = csv(&everything(&t, &w), &style(Separator::Comma));
        assert_eq!(text.split("\r\n").count(), t.len() + 2);
        let inside = text.replace("\r\n", "");
        assert!(!inside.contains(char::is_control));
    }

    #[test]
    fn numbers_are_plain() {
        let (t, w) = (tree(&[("x", 1_234_567_890)]), words());
        let text = csv(&everything(&t, &w), &style(Separator::Comma));
        assert!(text.contains("\"C:\\x\",File,1,1234567890,1234567890,1,,\r\n"));
    }

    /// Clocks go forward by an hour on day 100 at 01:00, and back by half an
    /// hour on day 200 at 12:00.
    fn moving(filetime: i64) -> i32 {
        const HOUR: i64 = 60 * 60 * 10_000_000;
        match filetime {
            t if t < (100 * 24 + 1) * HOUR => 60,
            t if t < (200 * 24 + 12) * HOUR => 120,
            _ => 90,
        }
    }

    #[test]
    fn times_use_the_offset_of_their_day() {
        const HOUR: i64 = 60 * 60 * 10_000_000;
        let mut offsets = Offsets::new(moving);
        // Twice, so that the second round is from memory.
        for _ in 0..2 {
            for day in [0, 99, 100, 101, 199, 200, 201] {
                for hour in 0..24 {
                    let t = (day * 24 + hour) * HOUR;
                    assert_eq!(offsets.at(t), moving(t), "day {day}, {hour}:00");
                }
            }
        }
        let time = |t| {
            let mut line = String::new();
            push_time(t, &mut Offsets::new(moving), &mut line);
            line
        };
        assert_eq!(time(TIME), "2026-12-23 15:35:59");
        assert_eq!((time(0), time(-5)), (String::new(), String::new()));
        assert!(!time(i64::MAX).is_empty());
    }

    #[test]
    fn cancel_stops_it() {
        let (t, w) = (golden_tree(), words());
        let cancel = CancelToken::default();
        cancel.cancel();
        let mut to = Vec::new();
        let result = write_csv(
            &everything(&t, &w),
            &style(Separator::Comma),
            &mut to,
            &ExportProgress::default(),
            &cancel,
        );
        assert!(matches!(result, Err(ExportError::Cancelled)));
        assert!(!String::from_utf8(to).unwrap().contains("C:"));
    }

    struct Full(usize);

    impl Write for Full {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            if self.0 < bytes.len() {
                return Err(io::ErrorKind::StorageFull.into());
            }
            self.0 -= bytes.len();
            Ok(bytes.len())
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    #[test]
    fn a_failing_writer_is_reported() {
        let (t, w) = (golden_tree(), words());
        let result = write_csv(
            &everything(&t, &w),
            &style(Separator::Comma),
            &mut Full(300),
            &ExportProgress::default(),
            &CancelToken::default(),
        );
        let Err(ExportError::Io(e)) = result else {
            panic!("no error");
        };
        assert_eq!(e.kind(), io::ErrorKind::StorageFull);
    }

    #[test]
    fn nasty_names_are_nasty() {
        let mut rng = Rng(34);
        let names: Vec<Vec<u16>> = (0..500).map(|_| nasty_name(&mut rng)).collect();
        let any = |c: char| names.iter().any(|n| n.contains(&(c as u16)));
        assert!(
            ['=', '"', ',', ';', '\t', '\n', '\0', '<']
                .into_iter()
                .all(any)
        );
        assert!(names.iter().any(|n| String::from_utf16(n).is_err()));
    }
}
