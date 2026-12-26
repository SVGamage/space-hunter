//! One page to read, send and print. It has no script and loads nothing, and
//! its policy forbids both.

use std::fmt::Write as _;
use std::io::Write;

use super::names::push_name;
use super::{BETWEEN_CHECKS, Cell, ExportError, ExportProgress, Offsets, Record, Source, Unit};
use crate::scan::CancelToken;
use crate::view::format::{change, count, date, size};

/// Browsers take very long to print more.
pub const HTML_ROWS: usize = 5_000;
/// Deeper folders are not indented further.
const DEEPEST: u16 = 12;

const STYLE: &str = include_str!("page.css");
/// SHA-256 of [`STYLE`], which is the only thing that the page may use.
const STYLE_HASH: &str = "sha256-Q82woXkB43aIcQqlKLxQifaX2E6KyqRQmXn3E6TTYk4=";

/// What stands above the table. All of it is escaped.
#[derive(Clone, Default, Debug)]
pub struct PageHead {
    pub title: String,
    pub facts: Vec<(String, String)>,
    pub notes: Vec<String>,
    /// Stands below the table if not all rows are in it.
    pub cut_off: String,
}

/// Writes the page and gives how many rows it has: at most [`HTML_ROWS`].
/// `to` should be buffered; it is flushed at the end.
pub fn write_html(
    source: &dyn Source,
    head: &PageHead,
    utc_offset: fn(i64) -> i32,
    to: &mut impl Write,
    progress: &ExportProgress,
    cancel: &CancelToken,
) -> Result<u64, ExportError> {
    let mut out = String::new();
    push_head(source, head, &mut out);
    to.write_all(out.as_bytes())?;

    let mut offsets = Offsets::new(utc_offset);
    let mut rows = 0;
    let written = source.each(&mut |record| {
        if rows % BETWEEN_CHECKS == 0 {
            if cancel.is_cancelled() {
                return Err(ExportError::Cancelled);
            }
            progress.set(rows);
        }
        if rows == HTML_ROWS as u64 {
            return Err(ExportError::Cancelled);
        }
        out.clear();
        push_row(source, record, &mut offsets, &mut out);
        to.write_all(out.as_bytes())?;
        rows += 1;
        Ok(())
    });
    let cut_off = match written {
        Ok(()) => false,
        // It stopped itself.
        Err(ExportError::Cancelled) if rows == HTML_ROWS as u64 => true,
        Err(e) => return Err(e),
    };
    if cancel.is_cancelled() {
        return Err(ExportError::Cancelled);
    }
    out.clear();
    out.push_str("</tbody>\n</table>\n");
    if cut_off {
        push_note(&head.cut_off, &mut out);
    }
    out.push_str("</body>\n</html>\n");
    to.write_all(out.as_bytes())?;
    to.flush()?;
    progress.set(rows);
    Ok(rows)
}

fn push_head(source: &dyn Source, head: &PageHead, out: &mut String) {
    out.push_str("<!DOCTYPE html>\n<html lang=\"en\">\n<head>\n<meta charset=\"utf-8\">\n");
    let _ = writeln!(
        out,
        "<meta http-equiv=\"Content-Security-Policy\" content=\"default-src 'none'; \
         style-src '{STYLE_HASH}'; base-uri 'none'; form-action 'none'\">"
    );
    out.push_str("<meta name=\"viewport\" content=\"width=device-width\">\n<title>");
    push_text(&head.title, out);
    let _ = write!(
        out,
        "</title>\n<style>{STYLE}</style>\n</head>\n<body>\n<h1>"
    );
    push_text(&head.title, out);
    out.push_str("</h1>\n<dl>\n");
    for (what, value) in &head.facts {
        out.push_str("<dt>");
        push_text(what, out);
        out.push_str("</dt><dd><bdi>");
        push_text(value, out);
        out.push_str("</bdi></dd>\n");
    }
    out.push_str("</dl>\n");
    for note in &head.notes {
        push_note(note, out);
    }
    out.push_str("<table>\n<caption>");
    push_text(&head.title, out);
    out.push_str("</caption>\n<thead>\n<tr><th scope=\"col\">");
    push_text(source.first_heading(), out);
    out.push_str("</th>");
    for column in source.columns().iter().filter(|c| !c.in_csv_only) {
        let class = match column.unit {
            Unit::Bytes | Unit::Change | Unit::Count => " class=\"n\"",
            Unit::Time | Unit::Word => "",
        };
        let _ = write!(out, "<th scope=\"col\"{class}>");
        push_text(&column.heading, out);
        out.push_str("</th>");
    }
    out.push_str("</tr>\n</thead>\n<tbody>\n");
}

fn push_note(note: &str, out: &mut String) {
    out.push_str("<p class=\"note\">");
    push_text(note, out);
    out.push_str("</p>\n");
}

fn push_row(source: &dyn Source, record: &Record, offsets: &mut Offsets, out: &mut String) {
    let nested = source.is_nested();
    let level = if nested { record.level.min(DEEPEST) } else { 0 };
    let instead = record.instead.filter(|_| nested);
    let other = if instead.is_some() { " o" } else { "" };
    let _ = write!(out, "<tr><th scope=\"row\" class=\"l{level}{other}\"><bdi>");
    match instead {
        Some(words) => push_text(words, out),
        // The first one says where the others are.
        None if nested && record.level > 0 => push_untrusted(&record.first[record.name..], out),
        None => push_untrusted(record.first, out),
    }
    out.push_str("</bdi></th>");
    for (cell, column) in record.cells.iter().zip(source.columns()) {
        if column.in_csv_only {
            continue;
        }
        let (class, text) = match *cell {
            Cell::Empty => ("", String::new()),
            Cell::Bytes(n) => (" class=\"n\"", size(n)),
            Cell::Change(n) => (" class=\"n\"", change(n)),
            Cell::Count(n) => (" class=\"n\"", count(n)),
            Cell::Time(t) if t <= 0 => ("", String::new()),
            Cell::Time(t) => (" class=\"t\"", date(t, offsets.at(t))),
            Cell::Word(word) => ("", word.to_string()),
        };
        let _ = write!(out, "<td{class}>");
        push_text(&text, out);
        out.push_str("</td>");
    }
    out.push_str("</tr>\n");
}

fn push_untrusted(name: &[u16], out: &mut String) {
    let mut text = String::with_capacity(name.len());
    push_name(name, &mut text);
    escape(&text, out);
}

/// Text that isn't a file name, but may contain one, or a label.
fn push_text(text: &str, out: &mut String) {
    push_untrusted(&text.encode_utf16().collect::<Vec<_>>(), out);
}

/// The only way that text from outside gets into the page.
fn escape(text: &str, out: &mut String) {
    for c in text.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            c => out.push(c),
        }
    }
}

#[cfg(test)]
mod tests {
    use sha2::{Digest, Sha256};

    use super::super::testing::{assert_golden, nasty_name, words};
    use super::super::{EntryTable, FolderTable, Which, Words};
    use super::*;
    use crate::tree::{NodeFlags, NodeId, Sizes, Tree, TreeBuilder};
    use crate::view::testing::{Rng, tree, u};

    fn utc(_: i64) -> i32 {
        0
    }

    fn head() -> PageHead {
        PageHead {
            title: "C: Windows".into(),
            facts: vec![
                ("Volume".into(), "C: Windows".into()),
                ("Scan".into(), "2026-12-23 14:05 (UTC+05:30)".into()),
            ],
            notes: vec!["Largest 5 of 7 entries".into()],
            cut_off: "Only the first rows are here.".into(),
        }
    }

    fn page(source: &dyn Source, head: &PageHead) -> String {
        let mut to = Vec::new();
        let progress = ExportProgress::default();
        let cancel = CancelToken::default();
        let rows = write_html(source, head, utc, &mut to, &progress, &cancel).unwrap();
        assert_eq!(rows, progress.rows());
        String::from_utf8(to).unwrap()
    }

    fn folders<'a>(t: &'a Tree, most: usize, w: &'a Words) -> FolderTable<'a> {
        FolderTable::new(t, t.root(), Which::FoldersAndFiles, None, Some(most), w)
    }

    #[test]
    fn page_golden() {
        let w = words();
        let t = tree(&[
            (r"Users\Zoë\film.mp4", 5 << 30),
            (r"Users\Zoë\a & b <i>.txt", 5000),
            (r"Users\Zoë\little", 1),
            (r"Windows\x.dll", 3 << 20),
            ("pagefile.sys", 2 << 30),
        ]);
        let text = page(&folders(&t, 9, &w), &head());
        assert_golden("folders.html", &text);
    }

    /// Every tag as it is written, with its attributes.
    fn tags(page: &str) -> Vec<&str> {
        let mut tags = Vec::new();
        let mut rest = page;
        while let Some(start) = rest.find('<') {
            let end = start + rest[start..].find('>').expect("a tag without an end");
            tags.push(&rest[start..=end]);
            rest = &rest[end + 1..];
        }
        tags
    }

    fn named(names: &[Vec<u16>]) -> Tree {
        let mut b = TreeBuilder::new(0, &u("C:"));
        for (i, name) in (1..).zip(names) {
            let parent = i / 3;
            let sizes = Sizes {
                allocated: 1000 - i,
                logical: 1,
            };
            if i <= names.len() as u64 / 2 {
                b.push_dir(i, parent, name, 0, NodeFlags::empty());
            } else {
                b.push_file(parent, name, sizes, 0, NodeFlags::empty(), None);
            }
        }
        b.build()
    }

    #[test]
    fn no_name_leaves_its_cell() {
        let (mut rng, w) = (Rng(41), words());
        let worst = [
            "</td></tr>",
            "<script>alert(1)</script>",
            "--><img onerror=alert(1) src=x>",
            "&lt;b&gt;",
            "\" onmouseover=\"x",
            "' style='x",
            "</bdi></style></title>",
            "<!--",
            "]]>",
        ];
        let mut nasty: Vec<Vec<u16>> = worst.iter().map(|w| u(w)).collect();
        nasty.extend((0..300).map(|_| nasty_name(&mut rng)));
        let plain: Vec<Vec<u16>> = (0..nasty.len()).map(|i| u(&format!("n{i}"))).collect();
        let (nasty, plain) = (named(&nasty), named(&plain));
        let (a, b) = (
            page(&folders(&nasty, 1000, &w), &head()),
            page(&folders(&plain, 1000, &w), &head()),
        );
        let (mut found, mut expected) = (tags(&a), tags(&b));
        found.sort_unstable();
        expected.sort_unstable();
        assert_eq!(found, expected);
        assert!(!a.replace(['\n'], "").contains(char::is_control));
        // Nor in a list, where the whole path is shown.
        let list = |t: &Tree| {
            let all: Vec<NodeId> = t.children(t.root()).collect();
            tags(&page(&EntryTable::new(t, &all, &w), &head())).len()
        };
        assert_eq!(list(&nasty), list(&plain));
    }

    #[test]
    fn the_label_is_escaped_too() {
        let (t, w) = (tree(&[]), words());
        let bad = "<script>\"'&\u{202e}";
        let head = PageHead {
            title: bad.into(),
            facts: vec![(bad.into(), bad.into())],
            notes: vec![bad.into()],
            cut_off: String::new(),
        };
        let text = page(&folders(&t, 9, &w), &head);
        assert!(!text.contains("<script") && !text.contains('\u{202e}'));
        let good = "&lt;script&gt;&quot;&#39;&amp;\\u{202e}";
        assert_eq!(text.matches(good).count(), 6);
    }

    #[test]
    fn the_page_allows_nothing() {
        let (t, w) = (tree(&[("secret", 1)]), words());
        let text = page(&folders(&t, 9, &w), &head());
        let policy = format!(
            "content=\"default-src 'none'; style-src '{STYLE_HASH}'; base-uri 'none'; \
             form-action 'none'\">"
        );
        let at = text.find(&policy).expect("no policy");
        assert!(at < text.find("<title>").unwrap() && at < text.find("<style>").unwrap());
        assert!(text.find("charset").unwrap() < at);
        let tags = tags(&text);
        for never in ["<script", "<a", "<img", "<link", "<iframe", "<form"] {
            assert!(!tags.iter().any(|t| t.starts_with(never)), "{never}");
        }
        assert!(
            !tags
                .iter()
                .any(|t| t.contains("style=") || t.contains(" on"))
        );
    }

    fn base64(bytes: &[u8]) -> String {
        const LETTERS: &[u8; 64] =
            b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
        let mut out = String::new();
        for part in bytes.chunks(3) {
            let mut n = [0u8; 4];
            n[1..=part.len()].copy_from_slice(part);
            let n = u32::from_be_bytes(n);
            for i in 0..4 {
                let letter = LETTERS[(n >> (18 - 6 * i)) as usize & 63];
                out.push(if i <= part.len() { letter.into() } else { '=' });
            }
        }
        out
    }

    #[test]
    fn the_style_has_the_named_hash() {
        assert!(!STYLE.contains('\r') && !STYLE.contains('<'));
        let hash = format!("sha256-{}", base64(&Sha256::digest(STYLE)));
        assert_eq!(STYLE_HASH, hash);
    }

    #[test]
    fn no_address_in_the_page() {
        let (t, w) = (tree(&[("x", 1)]), words());
        let text = page(&folders(&t, 9, &w), &head());
        for never in ["http:", "https:", "src=", "href=", "url(", "@import"] {
            assert!(!text.contains(never), "{never}");
        }
    }

    #[test]
    fn stops_at_the_limit_and_says_so() {
        let w = words();
        let mut b = TreeBuilder::new(0, &u("C:"));
        for i in 0..HTML_ROWS + 20 {
            let name = u(&format!("f{i}"));
            b.push_file(0, &name, Sizes::default(), 0, NodeFlags::empty(), None);
        }
        let t = b.build();
        let all: Vec<NodeId> = t.children(t.root()).collect();
        let rows = |n: usize| {
            let text = page(&EntryTable::new(&t, &all[..n], &w), &head());
            let says = text.contains(&head().cut_off);
            assert!(text.ends_with("</html>\n"));
            (text.matches("scope=\"row\"").count(), says)
        };
        assert_eq!(rows(HTML_ROWS + 20), (HTML_ROWS, true));
        assert_eq!(rows(HTML_ROWS), (HTML_ROWS, false));
        // The largest ones fit, with what is left out of each folder.
        let text = page(&folders(&t, HTML_ROWS, &w), &head());
        assert!(!text.contains(&head().cut_off) && text.contains("22 smaller entries"));
    }

    #[test]
    fn a_table_has_headings_for_screen_readers() {
        let (t, w) = (tree(&[(r"a\b", 1)]), words());
        let text = page(&folders(&t, 9, &w), &head());
        assert!(text.contains("<html lang=\"en\">"));
        assert!(text.contains("<caption>C: Windows</caption>"));
        // Path and all but the level, which the indentation shows.
        assert_eq!(text.matches("<th scope=\"col\"").count(), 7);
        assert_eq!(text.matches("<th scope=\"row\"").count(), 3);
        assert!(!text.contains("Level"));
    }

    #[test]
    fn deep_levels_stay_at_the_last_class() {
        let w = words();
        let mut b = TreeBuilder::new(0, &u("C:"));
        for i in 1..=30 {
            b.push_dir(i, i - 1, &u("d"), 0, NodeFlags::empty());
        }
        let t = b.build();
        let text = page(&folders(&t, 99, &w), &head());
        assert_eq!(text.matches("class=\"l12\"").count(), 30 - 11);
        assert!(!text.contains("class=\"l13\""));
        assert!(STYLE.contains(".l12 "));
    }

    #[test]
    fn cancel_stops_it() {
        let (t, w) = (tree(&[("x", 1)]), words());
        let cancel = CancelToken::default();
        cancel.cancel();
        let result = write_html(
            &folders(&t, 9, &w),
            &head(),
            utc,
            &mut Vec::new(),
            &ExportProgress::default(),
            &cancel,
        );
        assert!(matches!(result, Err(ExportError::Cancelled)));
    }
}
