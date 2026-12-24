//! The few places that say most about a Volume: what holds the space, and
//! what changed.
//!
//! "Users" is no answer to "what takes my space?", and "Videos" is. So a
//! folder that only holds other people's folders, such as those of Windows,
//! gives way to what is in it, and so does one that holds most of the Volume.

use std::cmp::Reverse;
use std::collections::BinaryHeap;

use crate::cleanup::path::fold;
use crate::snapshot::{ChangeId, ChangeState, Comparison};
use crate::tree::{NodeFlags, NodeId, NodeKind, Tree};

/// What a folder is, as far as its place and name tell.
#[derive(Copy, Clone, Debug, Eq, PartialEq)]
enum Folder {
    Root,
    Users,
    Profile,
    AppData,
    /// Programs, Windows, or what apps keep: each folder in it is a thing of
    /// its own.
    Shelf,
    Other,
}

impl Folder {
    /// The folder with this name in this one.
    fn child(self, name: &[u16]) -> Folder {
        let is = |names: &[&str]| {
            names.iter().any(|n| {
                let name = name.iter().map(|&u| fold(u));
                name.eq(n.encode_utf16().map(fold))
            })
        };
        const SHELVES: &[&str] = &[
            "Program Files",
            "Program Files (x86)",
            "ProgramData",
            "Windows",
        ];
        match self {
            Folder::Root if is(&["Users"]) => Folder::Users,
            Folder::Root if is(SHELVES) => Folder::Shelf,
            Folder::Users => Folder::Profile,
            Folder::Profile if is(&["AppData"]) => Folder::AppData,
            Folder::AppData => Folder::Shelf,
            _ => Folder::Other,
        }
    }

    fn gives_way(self) -> bool {
        self != Folder::Other
    }
}

/// The places that hold most, at most `want` of them: none lies inside
/// another. Largest first.
pub fn largest_places(tree: &Tree, want: usize) -> Vec<NodeId> {
    let whole = tree.sizes(tree.root()).allocated;
    // Less is not worth a line, and leaving it out keeps this quick.
    let least = (whole / 100).max(1);
    let size = |n: NodeId| tree.sizes(n).allocated;
    let inside = |folder: NodeId, kind: Folder| {
        let large = tree.children(folder).filter(move |&n| {
            // No folder counts a further link of a file.
            size(n) >= least && !tree.flags(n).contains(NodeFlags::EXTRA_LINK)
        });
        large.map(move |n| (n, kind.child(tree.name_utf16(n))))
    };
    let key = |(n, kind): (NodeId, Folder)| (size(n), Reverse(n), OfFolder(kind));
    let mut heap: BinaryHeap<_> = inside(tree.root(), Folder::Root).map(key).collect();
    let mut places = Vec::new();
    while places.len() < want {
        let Some((bytes, Reverse(node), OfFolder(kind))) = heap.pop() else {
            break;
        };
        if tree.kind(node) == NodeKind::Dir && (kind.gives_way() || bytes >= whole.div_ceil(2)) {
            let parts: Vec<_> = inside(node, kind).collect();
            // A thousand small things are better named together.
            let named: u64 = parts.iter().map(|&(n, _)| size(n)).sum();
            if named >= bytes.div_ceil(2) {
                heap.extend(parts.into_iter().map(key));
                continue;
            }
        }
        places.push(node);
    }
    places
}

/// Goes along in the heap, and has no say in its order.
#[derive(Copy, Clone)]
struct OfFolder(Folder);

impl PartialEq for OfFolder {
    fn eq(&self, _: &Self) -> bool {
        true
    }
}

impl Eq for OfFolder {}

impl PartialOrd for OfFolder {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for OfFolder {
    fn cmp(&self, _: &Self) -> std::cmp::Ordering {
        std::cmp::Ordering::Equal
    }
}

impl Comparison {
    /// The largest changes, at most `want` of them, each as the way from the
    /// root down to it; none lies inside another. What grew comes first,
    /// then what shrank.
    pub fn main_changes(&self, want: usize) -> Vec<Vec<ChangeId>> {
        let whole = self.get(self.root()).change.unsigned_abs();
        let mut found: Vec<Vec<ChangeId>> = Vec::new();
        let mut open = vec![(vec![self.root()], Folder::Root)];
        while let Some((way, kind)) = open.pop() {
            let id = way[way.len() - 1];
            for child in self.children(id) {
                let c = self.get(child);
                // It is the same file as before, counted elsewhere.
                if c.state == ChangeState::LinkMoved {
                    continue;
                }
                let shared = matches!(kind, Folder::Root | Folder::Other);
                let kind = kind.child(self.name(child));
                let mut way = way.clone();
                way.push(child);
                let size = c.change.unsigned_abs();
                // On a drive for data, "Data" is no answer either.
                let most = shared && whole > 0 && size >= whole.div_ceil(2);
                // A new folder is one thing, whatever is in it.
                let may = c.kind == NodeKind::Dir && c.state == ChangeState::Changed;
                if may && (kind.gives_way() || most) {
                    let named = self.children(child).map(|c| self.get(c).change);
                    let named: u64 = named.map(i64::unsigned_abs).sum();
                    if named >= size.div_ceil(2) {
                        open.push((way, kind));
                        continue;
                    }
                }
                if size > 0 {
                    found.push(way);
                }
            }
        }
        let change = |way: &Vec<ChangeId>| self.get(way[way.len() - 1]).change;
        found.sort_by_key(|way| {
            (
                Reverse(change(way).unsigned_abs()),
                way[way.len() - 1].index(),
            )
        });
        found.truncate(want);
        found.sort_by_key(|way| {
            let change = change(way);
            (change < 0, Reverse(change.unsigned_abs()))
        });
        found
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scan::CancelToken;
    use crate::snapshot::compare;
    use crate::snapshot::testing::snapshot;
    use crate::tree::{Sizes, TreeBuilder};
    use crate::view::testing::{Rng, random_tree, tree, u};

    const MIB: u64 = 1 << 20;

    fn names(t: &Tree, want: usize) -> Vec<String> {
        let path = |n| String::from_utf16_lossy(&t.path_utf16(n));
        largest_places(t, want).into_iter().map(path).collect()
    }

    fn above(t: &Tree, n: NodeId) -> impl Iterator<Item = NodeId> + '_ {
        std::iter::successors(t.parent(n), |&n| t.parent(n))
    }

    #[test]
    fn places_are_what_people_call_things() {
        let t = tree(&[
            ("users\\Sam\\Videos\\a.mp4", 60),
            ("users\\Sam\\Videos\\b.mp4", 52),
            ("users\\Sam\\AppData\\Local\\Docker\\wsl\\disk\\d.vhdx", 38),
            ("users\\Sam\\AppData\\Roaming\\Slack\\x", 5),
            ("Program Files (x86)\\Steam\\steamapps\\common\\g", 61),
            ("Windows\\WinSxS\\x", 17),
            ("Windows\\System32\\x", 12),
            ("pagefile.sys", 16),
            ("Games\\one", 20),
            ("Games\\two", 20),
        ]);
        assert_eq!(
            names(&t, 6),
            [
                "C:\\users\\Sam\\Videos",
                "C:\\Program Files (x86)\\Steam",
                "C:\\Games",
                "C:\\users\\Sam\\AppData\\Local\\Docker",
                "C:\\Windows\\WinSxS",
                "C:\\pagefile.sys",
            ]
        );
    }

    #[test]
    fn a_folder_with_one_large_child_gives_way() {
        let t = tree(&[
            ("Data\\Films\\a", 300),
            ("Data\\Films\\b", 200),
            ("Data\\Music\\c", 300),
            ("x", 10),
        ]);
        let films = [
            "C:\\Data\\Music",
            "C:\\Data\\Films\\a",
            "C:\\Data\\Films\\b",
        ];
        let mut found = names(&t, 3);
        found.sort();
        let mut films = films.map(String::from);
        films.sort();
        assert_eq!(found, films);
    }

    #[test]
    fn many_small_things_are_named_together() {
        let files: Vec<String> = (0..500).map(|i| format!("Photos\\{i}.jpg")).collect();
        let mut files: Vec<(&str, u64)> = files.iter().map(|f| (&f[..], 2)).collect();
        files.push(("a", 5));
        assert_eq!(names(&tree(&files), 5), ["C:\\Photos"]);
    }

    #[test]
    fn a_large_file_is_a_place() {
        let t = tree(&[("VMs\\big.vhdx", 900), ("b", 100)]);
        assert_eq!(names(&t, 5), ["C:\\VMs\\big.vhdx", "C:\\b"]);
    }

    #[test]
    fn a_further_link_is_no_place() {
        let mut b = TreeBuilder::new(0, &u("C:"));
        let sizes = Sizes {
            allocated: 100,
            logical: 100,
        };
        for name in ["one", "two"] {
            b.push_file(0, &u(name), sizes, 0, NodeFlags::empty(), Some(7));
        }
        assert_eq!(largest_places(&b.build(), 5).len(), 1);
    }

    #[test]
    fn empty_tree_has_no_places() {
        assert!(names(&tree(&[]), 5).is_empty());
        assert!(names(&tree(&[("a\\b", 0)]), 5).is_empty());
    }

    #[test]
    fn places_do_not_overlap() {
        let mut rng = Rng(5);
        for n in [1, 30, 400, 3000] {
            for _ in 0..20 {
                let t = random_tree(&mut rng, n);
                let places = largest_places(&t, 8);
                assert!(places.len() <= 8);
                let size = |n: &NodeId| t.sizes(*n).allocated;
                assert!(places.windows(2).all(|p| size(&p[0]) >= size(&p[1])));
                for &p in &places {
                    assert!(above(&t, p).all(|a| !places.contains(&a)));
                }
            }
        }
    }

    fn diff(before: &Tree, now: &Tree) -> Comparison {
        compare(&snapshot(before), now, &CancelToken::default()).unwrap()
    }

    fn changes(c: &Comparison, want: usize) -> Vec<(String, i64)> {
        let line = |way: Vec<ChangeId>| {
            let names = way.iter().map(|&id| String::from_utf16_lossy(c.name(id)));
            let path = names.collect::<Vec<_>>().join("\\");
            (path, c.get(way[way.len() - 1]).change / MIB as i64)
        };
        c.main_changes(want).into_iter().map(line).collect()
    }

    #[test]
    fn shrinking_comes_after_growth() {
        let before = tree(&[
            ("Users\\Sam\\Videos\\a", 10 * MIB),
            ("Users\\Sam\\Downloads\\a", 50 * MIB),
            ("Users\\Sam\\AppData\\Local\\npm\\a", 3 * MIB),
        ]);
        let now = tree(&[
            ("Users\\Sam\\Videos\\a", 10 * MIB),
            ("Users\\Sam\\Videos\\b", 9 * MIB),
            ("Users\\Sam\\Videos\\c", 9 * MIB),
            ("Users\\Sam\\Downloads\\a", 30 * MIB),
            ("Users\\Sam\\AppData\\Local\\npm\\a", 6 * MIB),
            ("Windows.old\\Users\\Sam\\x", 14 * MIB),
        ]);
        let c = diff(&before, &now);
        let all = [
            ("C:\\Users\\Sam\\Videos", 18),
            ("C:\\Windows.old", 14),
            ("C:\\Users\\Sam\\AppData\\Local\\npm", 3),
            ("C:\\Users\\Sam\\Downloads", -20),
        ];
        let all = all.map(|(path, change)| (path.to_string(), change));
        assert_eq!(changes(&c, 9), all);
        // The largest ones stay, whichever way they went.
        let three = [&all[0], &all[1], &all[3]].map(Clone::clone);
        assert_eq!(changes(&c, 3), three);
        assert!(changes(&diff(&now, &now), 5).is_empty());
    }

    #[test]
    fn changes_do_not_overlap() {
        let mut rng = Rng(11);
        for n in [30, 400, 3000] {
            for _ in 0..10 {
                let (a, b) = (random_tree(&mut rng, n), random_tree(&mut rng, n));
                let c = diff(&a, &b);
                let ways = c.main_changes(6);
                for (i, way) in ways.iter().enumerate() {
                    let last = way[way.len() - 1];
                    let others = ways.iter().enumerate().filter(|(j, _)| *j != i);
                    for (_, other) in others {
                        assert!(!other.contains(&last));
                    }
                }
            }
        }
    }
}
