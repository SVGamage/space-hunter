//! Which copy to keep, as far as places and names tell. No copy is the
//! original for sure, so this is a suggestion.

use std::cmp::Reverse;

use super::{Duplicates, FileCopy, GroupId};
use crate::cleanup::path::{eq_ignore_case, fold, segments};
use crate::tree::{NodeId, Tree};

/// What speaks for the suggested copy.
#[derive(Copy, Clone, Debug, Eq, PartialEq)]
pub enum Why {
    /// It can't go anyway.
    HasToStay,
    /// Nor on the desktop, nor in a Temp folder.
    NotInDownloads,
    NameWithoutCopyMark,
    OlderChange,
    ShorterPath,
    /// Nothing but the order of the paths.
    First,
}

const PASSING: [&str; 3] = ["Downloads", "Desktop", "Temp"];

/// The names in a group that others are compared with, the shortest first.
/// More make no difference to people, only to the time it takes.
const NAMES: usize = 64;

/// The copy that the app suggests to keep, and the first thing that sets it
/// apart.
pub fn suggested(d: &Duplicates, tree: &Tree, g: GroupId) -> (NodeId, Why) {
    let copies = d.copies(g);
    let staying: Vec<&FileCopy> = copies.iter().filter(|c| c.stays.is_some()).collect();
    if !staying.is_empty() {
        return (best(tree, &staying).0, Why::HasToStay);
    }
    best(tree, &copies.iter().collect::<Vec<_>>())
}

fn best(tree: &Tree, copies: &[&FileCopy]) -> (NodeId, Why) {
    let mut names: Vec<Vec<u16>> = copies
        .iter()
        .map(|c| without_extension(tree.name_utf16(c.node)))
        .map(|n| n.iter().map(|&u| fold(u)).collect())
        .collect();
    let of_copies = names.clone();
    names.sort_by(|a, b| a.len().cmp(&b.len()).then_with(|| a.cmp(b)));
    names.dedup();
    names.truncate(NAMES);

    let mut left: Vec<Judged> = copies
        .iter()
        .zip(&of_copies)
        .map(|(c, name)| {
            let path = tree.path_utf16(c.node);
            Judged {
                node: c.node,
                passing: in_passing(&path),
                marked: has_copy_mark(name, &names),
                modified: tree.modified(c.node),
                path,
            }
        })
        .collect();
    let mut why = Why::First;
    type Key = fn(&Judged) -> i64;
    let steps: [(Why, Key); 4] = [
        (Why::NotInDownloads, |j| j.passing.into()),
        (Why::NameWithoutCopyMark, |j| j.marked.into()),
        (Why::OlderChange, |j| j.modified),
        (Why::ShorterPath, |j| j.path.len() as i64),
    ];
    for (reason, key) in steps {
        let least = left.iter().map(key).min().expect("a group has copies");
        let before = left.len();
        left.retain(|j| key(j) == least);
        if left.len() < before && why == Why::First {
            why = reason;
        }
    }
    let first = left.iter().max_by_key(|j| Reverse(&j.path));
    (first.expect("a group has copies").node, why)
}

struct Judged {
    node: NodeId,
    passing: bool,
    marked: bool,
    modified: i64,
    path: Vec<u16>,
}

/// In a folder where files are not meant to stay.
fn in_passing(path: &[u16]) -> bool {
    let is = |name: &[u16], passing: &str| {
        eq_ignore_case(name, &passing.encode_utf16().collect::<Vec<_>>())
    };
    let folders = segments(path).count() - 1;
    segments(path)
        .take(folders)
        .any(|name| PASSING.iter().any(|p| is(name, p)))
}

/// Whether a name looks like one that was made for a copy, in any language:
/// it is the name of another one with more to it, or ends in "(1)".
fn has_copy_mark(name: &[u16], others: &[Vec<u16>]) -> bool {
    others.iter().any(|o| {
        !o.is_empty() && o.len() < name.len() && name.windows(o.len()).any(|part| part == &o[..])
    }) || ends_in_number(name)
}

fn ends_in_number(name: &[u16]) -> bool {
    let unit = |c: char| c as u16;
    let Some(inside) = name.strip_suffix(&[unit(')')]) else {
        return false;
    };
    let digits = inside
        .iter()
        .rev()
        .take_while(|u| (unit('0')..=unit('9')).contains(u))
        .count();
    let before = &inside[..inside.len() - digits];
    digits > 0 && before.len() > 1 && before.last() == Some(&unit('('))
}

/// "holiday" of "holiday.mp4". What has a space in it is no extension.
fn without_extension(name: &[u16]) -> &[u16] {
    match name.iter().rposition(|&u| u == u16::from(b'.')) {
        Some(dot) if dot > 0 && !name[dot..].contains(&u16::from(b' ')) => &name[..dot],
        _ => name,
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use super::*;
    use crate::cleanup::{Environment, ProtectedPaths, ProtectionIndex};
    use crate::duplicates::search::testing::{Fake, InMemory};
    use crate::duplicates::{Facts, FileId, SearchOptions, candidates, search};
    use crate::tree::{NodeFlags, Sizes, TreeBuilder};
    use crate::view::testing::u;

    /// The suggestion among these copies: `(path, last change, links)`.
    fn suggest(files: &[(&str, i64, u32)]) -> (String, Why) {
        let mut b = TreeBuilder::new(0, &u("C:"));
        let mut keys: HashMap<&str, u64> = HashMap::new();
        let mut contents = InMemory::default();
        let sizes = Sizes {
            allocated: 100,
            logical: 100,
        };
        for (n, &(path, modified, links)) in files.iter().enumerate() {
            let mut parent = 0;
            for (i, _) in path.match_indices('\\') {
                let next = keys.len() as u64 + 1;
                let name = u(path[..i].rsplit('\\').next().unwrap());
                parent = *keys.entry(&path[..i]).or_insert_with(|| {
                    b.push_dir(next, parent, &name, 0, NodeFlags::empty());
                    next
                });
            }
            let name = u(path.rsplit('\\').next().unwrap());
            b.push_file(parent, &name, sizes, modified, NodeFlags::empty(), None);
            let facts = Facts {
                file: FileId {
                    volume: 1,
                    id: n as u128,
                },
                logical: 100,
                allocated: 100,
                links,
                more_streams: false,
            };
            let file = Fake {
                contents: vec![1; 100],
                facts: Some(facts),
                unread: None,
            };
            contents.files.insert(u(&format!(r"C:\{path}")), file);
        }
        let t = b.build();
        let options = SearchOptions {
            under: t.root(),
            min_size: 1,
        };
        let open = ProtectionIndex::new(&ProtectedPaths::default());
        let from = candidates(&t, &Environment::default(), &open, &[], &options);
        let (progress, cancel) = Default::default();
        let d = search(&t, from, &contents, 1, &progress, &cancel).unwrap();
        let (node, why) = suggested(&d, &t, d.groups().next().unwrap());
        let path = String::from_utf16_lossy(&t.path_utf16(node));
        (path[3..].to_string(), why)
    }

    #[test]
    fn suggestion_is_stable_and_has_a_reason() {
        type Case<'a> = (&'a [(&'a str, i64, u32)], &'a str, Why);
        let cases: [Case; 8] = [
            (
                &[(r"Downloads\a", 1, 1), (r"some\long\way\a", 2, 1)],
                r"some\long\way\a",
                Why::NotInDownloads,
            ),
            (
                &[(r"x\DESKTOP\y\a", 1, 1), (r"temp\a", 1, 1), (r"z\a", 9, 1)],
                r"z\a",
                Why::NotInDownloads,
            ),
            (
                &[(r"x\a (1).jpg", 1, 1), (r"x\y\a.jpg", 2, 1)],
                r"x\y\a.jpg",
                Why::NameWithoutCopyMark,
            ),
            (
                &[(r"x\a", 2, 1), (r"x\y\a", 1, 1)],
                r"x\y\a",
                Why::OlderChange,
            ),
            (
                &[(r"x\y\a", 1, 1), (r"x\a", 1, 1)],
                r"x\a",
                Why::ShorterPath,
            ),
            (&[(r"y\a", 1, 1), (r"x\a", 1, 1)], r"x\a", Why::First),
            (
                &[(r"Downloads\a (1)", 9, 2), (r"x\a", 1, 1)],
                r"Downloads\a (1)",
                Why::HasToStay,
            ),
            // A file with the name of such a folder is not in it.
            (
                &[(r"x\Temp", 1, 1), (r"y\Temp", 2, 1)],
                r"x\Temp",
                Why::OlderChange,
            ),
        ];
        for (files, keep, why) in cases {
            let mut files = files.to_vec();
            for _ in 0..files.len() {
                files.rotate_left(1);
                assert_eq!(suggest(&files), (keep.to_string(), why), "{files:?}");
            }
        }
    }

    /// Whether this name has a mark in a group with the other one.
    fn marked(name: &str, other: &str) -> bool {
        let folded = |n: &str| -> Vec<u16> {
            let name = u(n);
            without_extension(&name).iter().map(|&u| fold(u)).collect()
        };
        has_copy_mark(&folded(name), &[folded(other), folded(name)])
    }

    #[test]
    fn copy_marks_in_names() {
        for (name, other) in [
            ("a (1).jpg", "a.jpg"),
            ("a (12).jpg", "something else.jpg"),
            ("a(3)", "b"),
            ("a - Copy.jpg", "A.JPG"),
            ("a - Copy (2).jpg", "a.jpg"),
            ("a.jpg - Copy", "a.jpg"),
            ("a_edited.jpg", "a.jpg"),
        ] {
            assert!(marked(name, other), "{name}");
        }
        for (name, other) in [
            ("a.jpg", "a (1).jpg"),
            ("a.jpg", "a.jpeg"),
            ("(1).jpg", "b.jpg"),
            ("a (x).jpg", "b.jpg"),
            ("a ().jpg", "b.jpg"),
            ("a (2026) end.jpg", "b.jpg"),
            (".gitignore", "x"),
        ] {
            assert!(!marked(name, other), "{name}");
        }
    }

    #[test]
    fn copy_marks_in_other_languages() {
        for copy in [
            "rapport - Copie.docx",
            "Copie de rapport.docx",
            "Rapport - Kopie.docx",
            "rapport - コピー.docx",
            "Копия rapport.docx",
            "rapport - Αντιγραφή (2).docx",
        ] {
            assert!(marked(copy, "rapport.docx"), "{copy}");
            assert!(!marked("rapport.docx", copy), "{copy}");
        }
    }

    #[test]
    fn a_large_group_is_quick() {
        let names: Vec<String> = (0..2000).map(|i| format!(r"x\pic{i}.jpg")).collect();
        let files: Vec<_> = names.iter().map(|n| (&n[..], 1, 1)).collect();
        assert_eq!(suggest(&files).0, r"x\pic0.jpg");
    }
}
