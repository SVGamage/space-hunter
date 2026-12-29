//! What a Volume held at an earlier Scan: every folder, and the large files.
//!
//! Small enough to keep a few per Volume (R55, R56). Pure, except for the
//! file access.

mod compare;
mod format;
mod pace;
#[cfg(windows)]
mod store;
mod thin;

use std::fmt;
use std::ops::Range;

pub use compare::{Change, ChangeId, ChangeState, Comparison, compare};
pub use format::read_info;
pub use pace::{Months, pace};
#[cfg(windows)]
pub use store::{Deleted, SaveError, Saved, Store};
pub use thin::{MOST_KEPT, to_drop};

#[cfg(windows)]
use crate::scan::ScanResult;
use crate::scan::{Part, ScanMethod};
use crate::tree::{NodeFlags, NodeId, NodeKind, Tree};
#[cfg(windows)]
use crate::volume::VolumeInfo;

/// Files from this Allocated Size on are in a Snapshot (R55).
pub const LARGE_FILE: u64 = 1 << 20;

/// Longer names don't exist on any Windows file system.
const MAX_NAME: usize = 32_767;

/// Which Volume it is, whatever letter it has (R59).
#[derive(Clone, Eq, PartialEq, Hash, Debug)]
pub struct VolumeId {
    pub serial: u32,
    /// "NTFS", "exFAT", ...
    pub file_system: String,
}

/// The Scan that a Snapshot was made from.
#[derive(Clone, Eq, PartialEq, Debug)]
pub struct SnapshotInfo {
    pub volume: VolumeId,
    /// Root path such as `C:\`, as it was then.
    pub root: String,
    /// As it was then.
    pub label: String,
    /// End of the Scan, as FILETIME (100 ns since 1601, UTC).
    pub taken: i64,
    pub method: ScanMethod,
    pub used_bytes: u64,
    pub total_bytes: u64,
    /// Allocated Size of everything the Scan found.
    pub allocated: u64,
    /// Unaccounted Space.
    pub unaccounted: u64,
    /// What it consisted of, as far as the Scan could tell. Empty in files
    /// from before 0.6.0.
    pub parts: Vec<Part>,
}

#[cfg(windows)]
impl SnapshotInfo {
    /// Of a Scan of `volume` that ended at `taken`. `None` for a Volume
    /// without a serial number, which could not be recognised again (R59).
    pub fn of(volume: &VolumeInfo, scan: &ScanResult, taken: i64) -> Option<Self> {
        Some(SnapshotInfo {
            volume: VolumeId {
                serial: volume.serial?,
                file_system: volume.file_system.clone(),
            },
            root: volume.root.clone(),
            label: volume.label.clone(),
            taken,
            method: scan.method,
            used_bytes: volume.used_bytes(),
            total_bytes: volume.total_bytes,
            allocated: scan.tree.sizes(scan.tree.root()).allocated,
            unaccounted: scan.unaccounted,
            parts: scan.breakdown.parts.clone(),
        })
    }
}

#[derive(Debug)]
pub enum SnapshotError {
    NotASnapshot,
    /// Written by a newer Space Hunter, in this version of the format.
    NewerVersion(u16),
    Damaged,
    /// Larger than any real one.
    TooBig,
    Io(std::io::Error),
}

impl fmt::Display for SnapshotError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotASnapshot => f.write_str("not a Snapshot"),
            Self::NewerVersion(v) => write!(f, "made by a newer version (format {v})"),
            Self::Damaged => f.write_str("the Snapshot is damaged"),
            Self::TooBig => f.write_str("the Snapshot is too large"),
            Self::Io(e) => write!(f, "I/O error: {e}"),
        }
    }
}

impl std::error::Error for SnapshotError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Io(e) => Some(e),
            _ => None,
        }
    }
}

const FOLDER: u8 = 1 << 0;
const DENIED: u8 = 1 << 1;
const EXTRA_LINK: u8 = 1 << 2;

/// One folder or large file, 24 bytes.
#[derive(Eq, PartialEq, Debug)]
struct Entry {
    /// Folders: with everything below, small files too. 0 for a further path
    /// to a file that is counted elsewhere.
    allocated: u64,
    first_child: u32,
    child_count: u32,
    name_start: u32,
    name_len: u16,
    flags: u8,
}

/// Entries lie breadth-first, as in a [`Tree`], so the children of a folder
/// are next to each other.
#[derive(Eq, PartialEq, Debug)]
pub struct Snapshot {
    pub info: SnapshotInfo,
    /// Never empty: the first one is the root.
    entries: Vec<Entry>,
    names: Vec<u16>,
}

impl Snapshot {
    /// `info.allocated` is taken from the Tree.
    pub fn of(tree: &Tree, mut info: SnapshotInfo) -> Self {
        info.allocated = tree.sizes(tree.root()).allocated;
        let mut snapshot = Snapshot {
            info,
            entries: Vec::new(),
            names: Vec::new(),
        };
        // The node behind each entry, in the same order.
        let mut nodes = vec![tree.root()];
        snapshot.push(tree, tree.root());
        let mut head = 0;
        while head < nodes.len() {
            let first_child = nodes.len() as u32;
            for child in tree.children(nodes[head]) {
                let folder = tree.kind(child) == NodeKind::Dir;
                if folder || tree.sizes(child).allocated >= LARGE_FILE {
                    nodes.push(child);
                    snapshot.push(tree, child);
                }
            }
            let entry = &mut snapshot.entries[head];
            entry.first_child = first_child;
            entry.child_count = nodes.len() as u32 - first_child;
            head += 1;
        }
        snapshot.entries.shrink_to_fit();
        snapshot.names.shrink_to_fit();
        snapshot
    }

    fn push(&mut self, tree: &Tree, node: NodeId) {
        let name = tree.name_utf16(node);
        let name = &name[..name.len().min(MAX_NAME)];
        let of_tree = tree.flags(node);
        let mut flags = 0;
        if tree.kind(node) == NodeKind::Dir {
            flags |= FOLDER;
        }
        if of_tree.contains(NodeFlags::ACCESS_DENIED) {
            flags |= DENIED;
        }
        // A folder has no further links, and counts what is below it.
        let extra = flags & FOLDER == 0 && of_tree.contains(NodeFlags::EXTRA_LINK);
        if extra {
            flags |= EXTRA_LINK;
        }
        self.entries.push(Entry {
            // The Tree gives a further link its full size, but no folder
            // counts it.
            allocated: if extra { 0 } else { tree.sizes(node).allocated },
            first_child: 0,
            child_count: 0,
            name_start: self.names.len() as u32,
            name_len: name.len() as u16,
            flags,
        });
        self.names.extend_from_slice(name);
    }

    /// Folders and large files, with the root.
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    fn children(&self, entry: u32) -> Range<u32> {
        let e = &self.entries[entry as usize];
        e.first_child..e.first_child + e.child_count
    }

    fn name(&self, entry: u32) -> &[u16] {
        let e = &self.entries[entry as usize];
        let start = e.name_start as usize;
        &self.names[start..start + usize::from(e.name_len)]
    }
}

#[cfg(test)]
pub(crate) mod testing {
    use super::*;
    use crate::scan::{PartKind, Sureness};
    use crate::tree::{Sizes, TreeBuilder};
    use crate::view::testing::{Rng, u};

    pub const MIB: u64 = 1 << 20;

    pub fn info() -> SnapshotInfo {
        SnapshotInfo {
            volume: VolumeId {
                serial: 0x1234_ABCD,
                file_system: "NTFS".into(),
            },
            root: "C:\\".into(),
            label: "Daten ä".into(),
            taken: 133_000_000_000_000_000,
            method: ScanMethod::Walk,
            used_bytes: 900 * MIB,
            total_bytes: 1000 * MIB,
            allocated: 0,
            unaccounted: 7 * MIB,
            parts: vec![
                Part {
                    kind: PartKind::FileTable,
                    bytes: 4 * MIB,
                    sureness: Sureness::AtLeast,
                },
                Part {
                    kind: PartKind::UpdateReserve,
                    bytes: 1,
                    sureness: Sureness::Exact,
                },
            ],
        }
    }

    pub fn snapshot(tree: &Tree) -> Snapshot {
        Snapshot::of(tree, info())
    }

    /// The entry at a path below the root.
    pub fn entry(s: &Snapshot, path: &str) -> Option<u32> {
        path.split('\\')
            .try_fold(0, |at, name| s.children(at).find(|&c| s.name(c) == u(name)))
    }

    /// Folders, large and small files, further hard links and folders that
    /// can't be opened.
    pub fn mixed_tree(rng: &mut Rng, n: u64) -> Tree {
        let mut b = TreeBuilder::new(0, &u("C:"));
        let mut folders = vec![0];
        for i in 1..=n {
            let parent = folders[rng.below(folders.len() as u64) as usize];
            let name = u(&format!("n{i}"));
            match rng.below(10) {
                0..=2 => {
                    b.push_dir(i, parent, &name, 0, NodeFlags::empty());
                    folders.push(i);
                }
                3 => b.push_dir(i, parent, &name, 0, NodeFlags::ACCESS_DENIED),
                kind => {
                    let allocated = rng.below(4) * rng.below(2 * MIB);
                    // One size per file, whichever path it is seen at.
                    let (allocated, link) = match kind {
                        4 => (3 * MIB, Some(1)),
                        5 => (4096, Some(2)),
                        _ => (allocated, None),
                    };
                    let sizes = Sizes {
                        allocated,
                        logical: allocated,
                    };
                    b.push_file(parent, &name, sizes, 0, NodeFlags::empty(), link);
                }
            }
        }
        b.build()
    }
}

#[cfg(test)]
mod tests {
    use super::testing::*;
    use super::*;
    use crate::tree::{Sizes, TreeBuilder};
    use crate::view::testing::{tree, u};

    #[test]
    fn folder_totals_include_small_files() {
        let s = snapshot(&tree(&[
            ("a\\big", 5 * MIB),
            ("a\\small", MIB - 1),
            ("a\\edge", MIB),
            ("b\\c\\tiny", 10),
        ]));
        let size = |p| entry(&s, p).map(|e| s.entries[e as usize].allocated);
        assert_eq!(size("a"), Some(7 * MIB - 1));
        assert_eq!(size("a\\big"), Some(5 * MIB));
        assert_eq!(size("a\\edge"), Some(MIB));
        assert_eq!(size("a\\small"), None);
        assert_eq!(size("b\\c"), Some(10));
        assert_eq!(size("b\\c\\tiny"), None);
        assert_eq!(s.info.allocated, 7 * MIB + 9);
        assert_eq!(s.len(), 6);
    }

    #[test]
    fn extra_links_are_kept_without_a_size() {
        let mut b = TreeBuilder::new(0, &u("C:"));
        let sizes = |allocated| Sizes {
            allocated,
            logical: allocated,
        };
        for (name, size, id) in [
            ("a", 9 * MIB, 1),
            ("b", 9 * MIB, 1),
            ("c", 10, 2),
            ("d", 10, 2),
        ] {
            b.push_file(0, &u(name), sizes(size), 0, NodeFlags::empty(), Some(id));
        }
        let s = snapshot(&b.build());
        let get = |p| entry(&s, p).map(|e| &s.entries[e as usize]);
        assert_eq!(get("a").map(|e| (e.allocated, e.flags)), Some((9 * MIB, 0)));
        assert_eq!(
            get("b").map(|e| (e.allocated, e.flags)),
            Some((0, EXTRA_LINK))
        );
        assert_eq!((get("c"), get("d")), (None, None));
        assert_eq!(s.info.allocated, 9 * MIB + 10);
    }
}
