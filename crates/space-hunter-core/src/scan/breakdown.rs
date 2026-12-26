//! What Unaccounted Space consists of. Pure: the scanners and
//! `space_facts` say what they know, and [`explain`] makes parts of it that,
//! together with the remainder, are always the total.

use crate::tree::{NodeFlags, NodeKind, Tree};

/// What a part of Unaccounted Space is used for.
#[derive(Copy, Clone, Eq, PartialEq, Hash, Debug)]
pub enum PartKind {
    /// `$MFT` and its mirror, without the small files stored inside it: the
    /// Tree counts those (R114).
    FileTable,
    /// The lists of names that NTFS keeps for each folder.
    FolderIndexes,
    /// `$LogFile` and the change journal.
    Journals,
    /// The other records of the file system: bitmap, security, bad clusters.
    OtherRecords,
    /// Alternate data streams (R113).
    ExtraStreams,
    /// Deleted files that a program still has open.
    DeletedOpen,
    /// What is still empty of Reserved Storage (R116).
    UpdateReserve,
    /// Free space that the file system keeps for itself.
    SetAside,
    /// Restore points and other shadow copies (R115).
    ShadowCopies,
}

/// How sure the size of a [`Part`] is (R110).
#[derive(Copy, Clone, Eq, PartialEq, Hash, Debug)]
pub enum Sureness {
    Exact,
    AtLeast,
    About,
}

#[derive(Copy, Clone, Eq, PartialEq, Debug)]
pub struct Part {
    pub kind: PartKind,
    pub bytes: u64,
    pub sureness: Sureness,
}

/// Unaccounted Space in parts. Their sum and `rest` are `total`.
#[derive(Clone, Default, Eq, PartialEq, Debug)]
pub struct Breakdown {
    /// The largest first; none of them is 0.
    pub parts: Vec<Part>,
    /// Used space minus files; below 0 if the files are more.
    pub total: i64,
    /// What nobody could explain; below 0 if the parts are more than the
    /// total. They are never cut to fit (R111).
    pub rest: i64,
    pub notes: Notes,
}

/// What can make the figures incomplete or a little off.
#[derive(Clone, Default, Eq, PartialEq, Debug)]
pub struct Notes {
    /// Folders the Scan could not open.
    pub denied_folders: u64,
    /// MFT records that could not be read, or only in part.
    pub damaged_records: u64,
    /// Used space after the Scan minus before.
    pub changed: Option<i64>,
    /// This user sees less of the Volume than there is.
    pub quota: bool,
}

impl Breakdown {
    pub fn part(&self, kind: PartKind) -> Option<Part> {
        self.parts.iter().copied().find(|p| p.kind == kind)
    }

    /// With what Windows says restore points take. Nothing changes if they
    /// are a part already.
    pub fn with_shadow_copies(&self, allocated: u64) -> Breakdown {
        let mut parts = self.parts.clone();
        if self.part(PartKind::ShadowCopies).is_none() {
            parts.push(Part {
                kind: PartKind::ShadowCopies,
                bytes: allocated,
                sureness: Sureness::Exact,
            });
        }
        Self::of(i128::from(self.total), parts, self.notes.clone())
    }

    fn of(total: i128, mut parts: Vec<Part>, notes: Notes) -> Breakdown {
        parts.retain(|p| p.bytes > 0);
        // Stable, so equal ones keep their order.
        parts.sort_by_key(|p| std::cmp::Reverse(p.bytes));
        let sum: i128 = parts.iter().map(|p| i128::from(p.bytes)).sum();
        Breakdown {
            parts,
            total: clamp(total),
            rest: clamp(total - sum),
            notes,
        }
    }
}

/// No Volume is that large; this only keeps nonsense from overflowing.
fn clamp(n: i128) -> i64 {
    n.clamp(i128::from(i64::MIN), i128::from(i64::MAX)) as i64
}

/// A size and how sure it is; `None` if nobody could say.
type Known = Option<(u64, Sureness)>;

/// What a Scan came across, in bytes.
#[derive(Clone, Default, Eq, PartialEq, Debug)]
pub(crate) struct Found {
    /// With the small files inside it.
    pub file_table: Known,
    pub folder_indexes: Known,
    pub journals: Known,
    pub other_records: Known,
    pub extra_streams: Known,
    pub deleted_open: Known,
    /// Files inside the file table, if the Scan saw which they are.
    pub small_files: Option<u64>,
    pub damaged_records: u64,
}

/// What Windows says about a Volume, in bytes. `None` where it didn't.
#[derive(Clone, Default, Eq, PartialEq, Debug)]
pub(crate) struct SpaceFacts {
    pub cluster: Option<u64>,
    /// Size of one record of the file table.
    pub record: Option<u64>,
    pub file_table: Option<u64>,
    pub journal: Option<u64>,
    pub bitmap: Option<u64>,
    pub update_reserve: Option<u64>,
    pub set_aside: Option<u64>,
    pub quota: bool,
}

/// Sorts out what is known. What a Scan found counts before what Windows
/// says, and what neither knows is no part (never one of 0 bytes).
pub(crate) fn explain(used: u64, tree: &Tree, found: &Found, facts: &SpaceFacts) -> Breakdown {
    use PartKind::*;
    use Sureness::*;

    let says = |bytes: Option<u64>, sureness| bytes.map(|b| (b, sureness));
    let table = found.file_table.or(says(facts.file_table, AtLeast));
    let table = table.map(|(bytes, sureness)| {
        let inside = found
            .small_files
            .or_else(|| Some(small_files_in_table(tree, facts.cluster?, facts.record?)));
        (bytes.saturating_sub(inside.unwrap_or(0)), sureness)
    });
    let known = [
        (FileTable, table),
        (FolderIndexes, found.folder_indexes),
        (Journals, found.journals.or(says(facts.journal, About))),
        (
            OtherRecords,
            found.other_records.or(says(facts.bitmap, AtLeast)),
        ),
        (ExtraStreams, found.extra_streams),
        (DeletedOpen, found.deleted_open),
        (UpdateReserve, says(facts.update_reserve, Exact)),
        (SetAside, says(facts.set_aside, Exact)),
    ];
    let parts = known
        .into_iter()
        .filter_map(|(kind, known)| {
            known.map(|(bytes, sureness)| Part {
                kind,
                bytes,
                sureness,
            })
        })
        .collect();
    let files = tree.sizes(tree.root()).allocated;
    let notes = Notes {
        denied_folders: tree.count_with(NodeFlags::ACCESS_DENIED) as u64,
        damaged_records: found.damaged_records,
        changed: None,
        quota: facts.quota,
    };
    Breakdown::of(i128::from(used) - i128::from(files), parts, notes)
}

/// Allocated Size of the files that lie inside the file table. NTFS keeps a
/// small file in its record; the Scan counts it with its length rounded up
/// to 8 bytes (R7), while every other file takes whole clusters. Compressed
/// and sparse files can have such sizes too, so they are left out.
pub(crate) fn small_files_in_table(tree: &Tree, cluster: u64, record: u64) -> u64 {
    if cluster == 0 {
        return 0;
    }
    let other = NodeFlags::EXTRA_LINK | NodeFlags::COMPRESSED | NodeFlags::SPARSE;
    let small = |n| {
        let s = tree.sizes(n);
        let fits = s.allocated < record
            && s.logical.checked_next_multiple_of(8) == Some(s.allocated)
            && s.allocated % cluster != 0;
        let counts = tree.kind(n) == NodeKind::File && !tree.flags(n).intersects(other);
        (fits && counts).then_some(s.allocated)
    };
    tree.ids(0..tree.len()).filter_map(small).sum()
}

#[cfg(test)]
mod tests {
    use super::PartKind::*;
    use super::Sureness::*;
    use super::*;
    use crate::tree::{Sizes, TreeBuilder};

    const KIB: u64 = 1024;

    fn tree(files: &[(u64, u64, NodeFlags, Option<u128>)]) -> Tree {
        let mut b = TreeBuilder::new(0, &[u16::from(b'C')]);
        for (i, &(allocated, logical, flags, link)) in files.iter().enumerate() {
            let name: Vec<u16> = i.to_string().encode_utf16().collect();
            let sizes = Sizes { allocated, logical };
            b.push_file(0, &name, sizes, 0, flags, link);
        }
        b.build()
    }

    fn file(allocated: u64) -> Tree {
        tree(&[(allocated, allocated, NodeFlags::empty(), None)])
    }

    /// xorshift64*.
    struct Rng(u64);

    impl Rng {
        fn next(&mut self) -> u64 {
            self.0 ^= self.0 >> 12;
            self.0 ^= self.0 << 25;
            self.0 ^= self.0 >> 27;
            self.0.wrapping_mul(0x2545_F491_4F6C_DD1D)
        }

        /// `None` now and then.
        fn size(&mut self, bits: u32) -> Option<u64> {
            let n = self.next();
            (n % 5 != 0).then(|| self.next() >> (64 - bits))
        }

        fn known(&mut self, bits: u32) -> Known {
            let sureness = [Exact, AtLeast, About][(self.next() % 3) as usize];
            self.size(bits).map(|b| (b, sureness))
        }
    }

    fn random(rng: &mut Rng, bits: u32) -> (Found, SpaceFacts) {
        let found = Found {
            file_table: rng.known(bits),
            folder_indexes: rng.known(bits),
            journals: rng.known(bits),
            other_records: rng.known(bits),
            extra_streams: rng.known(bits),
            deleted_open: rng.known(bits),
            small_files: rng.size(bits),
            damaged_records: 0,
        };
        let facts = SpaceFacts {
            cluster: rng.size(13),
            record: rng.size(11),
            file_table: rng.size(bits),
            journal: rng.size(bits),
            bitmap: rng.size(bits),
            update_reserve: rng.size(bits),
            set_aside: rng.size(bits),
            quota: false,
        };
        (found, facts)
    }

    #[test]
    fn parts_and_rest_are_the_total() {
        let mut rng = Rng(0x5EED);
        for _ in 0..2000 {
            let files = rng.next() >> 14;
            let used = rng.next() >> 14;
            let (found, facts) = random(&mut rng, 50);
            let b = explain(used, &file(files), &found, &facts);
            let sum: i64 = b.parts.iter().map(|p| p.bytes as i64).sum();
            assert_eq!(b.total, used as i64 - files as i64);
            assert_eq!(sum + b.rest, b.total, "{b:?}");
            let unaccounted = crate::scan::unaccounted(used, files);
            assert_eq!(b.total.max(0) as u64, unaccounted);
        }
        // Nonsense must not overflow.
        for _ in 0..100 {
            let (found, facts) = random(&mut rng, 64);
            let b = explain(u64::MAX, &file(0), &found, &facts);
            assert_eq!(b.total, i64::MAX);
            let b = explain(0, &file(u64::MAX), &found, &facts);
            assert_eq!((b.total, b.rest), (i64::MIN, i64::MIN));
            b.with_shadow_copies(u64::MAX);
        }
    }

    #[test]
    fn too_much_is_a_minus_not_a_cut() {
        let facts = SpaceFacts {
            update_reserve: Some(70),
            set_aside: Some(50),
            ..SpaceFacts::default()
        };
        let b = explain(1100, &file(1000), &Found::default(), &facts);
        assert_eq!((b.total, b.rest), (100, -20));
        assert_eq!(b.part(UpdateReserve).unwrap().bytes, 70);
        assert_eq!(b.part(SetAside).unwrap().bytes, 50);
    }

    #[test]
    fn more_files_than_used_space() {
        let b = explain(
            100,
            &file(150),
            &Found::default(),
            &SpaceFacts::default(),
        );
        assert_eq!((b.total, b.rest), (-50, -50));
        assert_eq!(crate::scan::unaccounted(100, 150), 0);
    }

    #[test]
    fn small_files_are_not_counted_twice() {
        let none = NodeFlags::empty();
        let t = tree(&[
            (304, 300, none, None),
            (8, 1, none, None),
            (4096, 300, none, None),
            (0, 0, none, None),
            // Too large for a record of 1 KiB.
            (1096, 1096, none, None),
        ]);
        let facts = SpaceFacts {
            cluster: Some(4096),
            record: Some(KIB),
            file_table: Some(10 * KIB),
            ..SpaceFacts::default()
        };
        let used = 100 * KIB;
        let b = explain(used, &t, &Found::default(), &facts);
        let table = b.part(FileTable).unwrap();
        assert_eq!((table.bytes, table.sureness), (10 * KIB - 312, AtLeast));
        // An MFT Scan knows which they are.
        let found = Found {
            file_table: Some((20 * KIB, Exact)),
            small_files: Some(KIB),
            ..Found::default()
        };
        let table = explain(used, &t, &found, &facts).part(FileTable).unwrap();
        assert_eq!((table.bytes, table.sureness), (19 * KIB, Exact));
        // It never goes below nothing.
        let found = Found {
            small_files: Some(50 * KIB),
            ..found
        };
        assert_eq!(explain(used, &t, &found, &facts).part(FileTable), None);
    }

    #[test]
    fn compressed_and_sparse_files_are_not_small_files() {
        let t = tree(&[
            (304, 300, NodeFlags::COMPRESSED, None),
            (304, 300, NodeFlags::SPARSE, None),
            // Not its length rounded up.
            (304, 5000, NodeFlags::empty(), None),
        ]);
        assert_eq!(small_files_in_table(&t, 4096, 1024), 0);
        let t = file(304);
        assert_eq!(small_files_in_table(&t, 4096, 1024), 304);
        assert_eq!(small_files_in_table(&t, 0, 1024), 0);
    }

    #[test]
    fn a_further_link_is_not_counted_again() {
        let none = NodeFlags::empty();
        let t = tree(&[(304, 300, none, Some(7)), (304, 300, none, Some(7))]);
        assert_eq!(small_files_in_table(&t, 4096, 1024), 304);
    }

    #[test]
    fn unknown_is_missing_not_zero() {
        let b = explain(100, &file(40), &Found::default(), &SpaceFacts::default());
        assert_eq!((b.parts.len(), b.rest), (0, 60));
        // Neither is one that is there with nothing in it.
        let found = Found {
            extra_streams: Some((0, Exact)),
            ..Found::default()
        };
        let b = explain(100, &file(40), &found, &SpaceFacts::default());
        assert_eq!(b.part(ExtraStreams), None);
    }

    #[test]
    fn a_scan_counts_before_what_windows_says() {
        let found = Found {
            journals: Some((64, Exact)),
            other_records: Some((32, Exact)),
            ..Found::default()
        };
        let facts = SpaceFacts {
            journal: Some(40),
            bitmap: Some(8),
            ..SpaceFacts::default()
        };
        let of = |found: &Found| {
            let b = explain(1000, &file(0), found, &facts);
            [Journals, OtherRecords].map(|k| b.part(k).map(|p| (p.bytes, p.sureness)).unwrap())
        };
        assert_eq!(of(&found), [(64, Exact), (32, Exact)]);
        assert_eq!(of(&Found::default()), [(40, About), (8, AtLeast)]);
    }

    #[test]
    fn largest_first() {
        let mut rng = Rng(7);
        for _ in 0..200 {
            let (found, facts) = random(&mut rng, 40);
            let b = explain(1 << 50, &file(0), &found, &facts);
            assert!(b.parts.is_sorted_by(|a, b| a.bytes >= b.bytes), "{b:?}");
            assert!(b.parts.iter().all(|p| p.bytes > 0));
        }
    }

    #[test]
    fn shadow_copies_come_out_of_the_rest() {
        let b = explain(500, &file(100), &Found::default(), &SpaceFacts::default());
        let more = b.with_shadow_copies(300);
        assert_eq!((more.total, more.rest), (400, 100));
        assert_eq!(more.part(ShadowCopies).unwrap().bytes, 300);
        assert_eq!(b.with_shadow_copies(0), b);
    }

    #[test]
    fn shadow_copies_are_added_once() {
        let b = explain(500, &file(100), &Found::default(), &SpaceFacts::default());
        let once = b.with_shadow_copies(300);
        assert_eq!(once.with_shadow_copies(200), once);
    }

    #[test]
    fn folders_that_stayed_closed_are_a_note() {
        let mut b = TreeBuilder::new(0, &[u16::from(b'C')]);
        b.push_dir(1, 0, &[1], 0, NodeFlags::ACCESS_DENIED);
        let facts = SpaceFacts {
            quota: true,
            ..SpaceFacts::default()
        };
        let notes = explain(9, &b.build(), &Found::default(), &facts).notes;
        assert_eq!((notes.denied_folders, notes.quota), (1, true));
    }
}
