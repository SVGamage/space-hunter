//! File records to Tree entries. Pure: no I/O, host-tested.
//!
//! Workers turn raw records into [`Rec`]s; the single builder thread feeds
//! them to an [`Assembler`], which merges extension records into their base
//! and pushes the result into a [`TreeBuilder`].

use std::collections::HashMap;

use crate::ntfs::{Attribute, DataAttr, FileRecord, StandardInfo, apply_fixups};
use crate::scan::walk_policy::is_special;
use crate::tree::{NodeFlags, Sizes, Tree, TreeBuilder};

/// The root folder's record; it is the builder root, never pushed.
pub(crate) const ROOT_RECORD: u64 = 5;
/// `$Extend`: everything below it is NTFS metadata and is dropped.
pub(crate) const EXTEND_RECORD: u64 = 11;
/// Records below this are NTFS metadata files (except the root).
const FIRST_USER_RECORD: u64 = 16;

const NAMESPACE_DOS: u8 = 2;

const ATTR_COMPRESSED: u32 = 0x0800;
const ATTR_SPARSE: u32 = 0x0200;
const ATTR_REPARSE_POINT: u32 = 0x0400;
const ATTR_OFFLINE: u32 = 0x1000;
const ATTR_RECALL_ON_OPEN: u32 = 0x0004_0000;
const ATTR_RECALL_ON_DATA_ACCESS: u32 = 0x0040_0000;
const REPARSE_TAG_NAME_SURROGATE: u32 = 0x2000_0000;
const IO_REPARSE_TAG_WOF: u32 = 0x8000_0017;
/// Backing stream of a WOF-compressed file.
const WOF_STREAM: &str = "WofCompressedData";

/// One `$FILE_NAME`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Name {
    pub parent: u64,
    pub namespace: u8,
    pub units: Vec<u16>,
}

/// What one in-use record (base or extension) contributes.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Rec {
    pub record: u64,
    /// 0 for a base record, else the base this extension belongs to.
    pub base: u64,
    pub is_dir: bool,
    /// The record has an `$ATTRIBUTE_LIST`: more of it lives in extensions.
    pub has_list: bool,
    pub names: Vec<Name>,
    /// Sizes of the unnamed `$DATA` (from its `starting_vcn == 0` extent).
    pub data: Option<Sizes>,
    pub std: Option<StandardInfo>,
    /// Allocated size of the `WofCompressedData` stream (VCN-0 extent).
    pub wof_allocated: Option<u64>,
    /// From a resident `$REPARSE_POINT`.
    pub reparse_tag: Option<u32>,
    /// From a `$FILE_NAME`; used when `$REPARSE_POINT` is non-resident.
    pub name_reparse_tag: Option<u32>,
    /// An attribute failed to parse; what came before it was kept.
    pub damaged: bool,
}

/// Outcome of parsing one raw record.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Parsed {
    /// Not in use, zeroed or `BAAD`.
    Unused,
    /// Torn write or garbage header: the record is skipped.
    Bad,
    Rec(Rec),
}

/// Applies fixups in place and extracts what the Tree needs.
pub(crate) fn parse_record(buf: &mut [u8], record: u64) -> Parsed {
    // A zeroed slot has no update sequence; let the header check say so.
    if buf.get(0..4) == Some(&[0u8; 4][..]) {
        return Parsed::Unused;
    }
    if apply_fixups(buf).is_err() {
        // `BAAD` records were never fixed up; treat them as unused.
        return if buf.get(0..4) == Some(&b"BAAD"[..]) {
            Parsed::Unused
        } else {
            Parsed::Bad
        };
    }
    let fr = match FileRecord::parse(buf, record) {
        Ok(Some(fr)) => fr,
        Ok(None) => return Parsed::Unused,
        Err(_) => return Parsed::Bad,
    };
    let mut rec = Rec {
        record,
        base: fr.base_record,
        is_dir: fr.is_dir,
        ..Rec::default()
    };
    for attr in fr.attributes() {
        match attr {
            Ok(Attribute::StandardInfo(s)) => rec.std = rec.std.or(Some(s)),
            Ok(Attribute::FileName(f)) => {
                rec.name_reparse_tag = rec.name_reparse_tag.or(f.reparse_tag);
                rec.names.push(Name {
                    parent: f.parent_record,
                    namespace: f.namespace,
                    units: f.name_utf16(),
                });
            }
            Ok(Attribute::Data(d)) if d.starting_vcn == 0 => match &d.name {
                None if rec.data.is_none() => rec.data = Some(data_sizes(&d)),
                Some(n) if rec.wof_allocated.is_none() && is_wof_stream(n) => {
                    rec.wof_allocated = Some(data_sizes(&d).allocated);
                }
                _ => {}
            },
            Ok(Attribute::Data(_)) => {}
            Ok(Attribute::AttributeList(_)) => rec.has_list = true,
            Ok(Attribute::ReparsePoint(tag)) => rec.reparse_tag = Some(tag),
            Ok(Attribute::Other) => {}
            Err(_) => rec.damaged = true,
        }
    }
    Parsed::Rec(rec)
}

fn is_wof_stream(name: &[u16]) -> bool {
    name.iter().copied().eq(WOF_STREAM.encode_utf16())
}

/// Sizes as Windows reports them: a resident stream occupies its length
/// rounded up to 8 bytes (what directory listings and Walk Scan show), a
/// non-resident one its allocated (or compressed) size.
fn data_sizes(d: &DataAttr) -> Sizes {
    Sizes {
        allocated: if d.non_resident {
            d.allocated
        } else {
            d.logical.next_multiple_of(8)
        },
        logical: d.logical,
    }
}

/// Names a record is listed under: Win32/POSIX names, or the DOS names when
/// there is nothing else.
pub(crate) fn kept_names(names: &[Name]) -> impl Iterator<Item = &Name> {
    let only_dos = names.iter().all(|n| n.namespace == NAMESPACE_DOS);
    names
        .iter()
        .filter(move |n| only_dos || n.namespace != NAMESPACE_DOS)
}

/// Same policy as Walk Scan: name surrogates (junctions, symlinks) get
/// REPARSE, cloud placeholders CLOUD, other reparse points SPECIAL, files
/// COMPRESSED/SPARSE.
pub(crate) fn entry_flags(attrs: u32, reparse_tag: Option<u32>, is_dir: bool) -> NodeFlags {
    let mut f = NodeFlags::empty();
    if attrs & ATTR_REPARSE_POINT != 0
        && reparse_tag.is_some_and(|t| t & REPARSE_TAG_NAME_SURROGATE != 0)
    {
        f |= NodeFlags::REPARSE;
    }
    if attrs & (ATTR_RECALL_ON_DATA_ACCESS | ATTR_RECALL_ON_OPEN | ATTR_OFFLINE) != 0 {
        f |= NodeFlags::CLOUD;
    }
    if is_special(attrs, reparse_tag.unwrap_or(0)) {
        f |= NodeFlags::SPECIAL;
    }
    if !is_dir {
        if attrs & ATTR_COMPRESSED != 0 {
            f |= NodeFlags::COMPRESSED;
        }
        // A WOF file's sparse default stream is WOF's storage detail, and
        // listings do not show it (R15).
        if attrs & ATTR_SPARSE != 0 && reparse_tag != Some(IO_REPARSE_TAG_WOF) {
            f |= NodeFlags::SPARSE;
        }
    }
    f
}

/// A file's sizes: its default stream, plus, for a WOF-compressed file, the
/// backing stream that holds its compressed contents (R11). Logical stays
/// the default stream's length.
fn file_sizes(rec: &Rec, tag: Option<u32>) -> Sizes {
    let mut sizes = rec.data.unwrap_or_default();
    if tag == Some(IO_REPARSE_TAG_WOF) {
        sizes.allocated = sizes
            .allocated
            .saturating_add(rec.wof_allocated.unwrap_or(0));
    }
    sizes
}

/// Folds an extension record into its base.
fn merge(base: &mut Rec, ext: Rec) {
    base.names.extend(ext.names);
    base.data = base.data.or(ext.data);
    base.std = base.std.or(ext.std);
    base.wof_allocated = base.wof_allocated.or(ext.wof_allocated);
    base.reparse_tag = base.reparse_tag.or(ext.reparse_tag);
    base.name_reparse_tag = base.name_reparse_tag.or(ext.name_reparse_tag);
    base.damaged |= ext.damaged;
}

/// Counters for the report; not part of the public API.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Stats {
    /// Records skipped for a torn write or garbage header.
    pub bad: u64,
    /// Records kept best-effort after an attribute failed to parse.
    pub damaged: u64,
    /// In-use base records without any name.
    pub nameless: u64,
    /// Extension records whose base never needed them (or never came).
    pub stray_extensions: u64,
}

/// Owns the `TreeBuilder` on the builder thread.
pub(crate) struct Assembler {
    tb: TreeBuilder,
    /// Base records with an `$ATTRIBUTE_LIST`, held until the MFT is consumed.
    pending: HashMap<u64, Rec>,
    /// Extension records by base record number.
    extensions: HashMap<u64, Vec<Rec>>,
    pub stats: Stats,
}

impl Assembler {
    /// `entries` and `name_units` only presize; see `layout::presize`.
    pub fn new(root_name: &[u16], entries: usize, name_units: usize) -> Self {
        let mut tb = TreeBuilder::with_capacity(ROOT_RECORD, root_name, entries, name_units);
        tb.push_excluded_dir(EXTEND_RECORD);
        Self {
            tb,
            pending: HashMap::new(),
            extensions: HashMap::new(),
            stats: Stats::default(),
        }
    }

    /// Adds one parsed record. Returns the allocated bytes it put in the
    /// Tree (for progress).
    pub fn add(&mut self, parsed: Parsed) -> u64 {
        let rec = match parsed {
            Parsed::Unused => return 0,
            Parsed::Bad => {
                self.stats.bad += 1;
                return 0;
            }
            Parsed::Rec(rec) => rec,
        };
        if rec.damaged {
            self.stats.damaged += 1;
        }
        if rec.base != 0 {
            self.extensions.entry(rec.base).or_default().push(rec);
            return 0;
        }
        if rec.record < FIRST_USER_RECORD {
            return 0;
        }
        if rec.has_list {
            self.pending.insert(rec.record, rec);
            return 0;
        }
        self.emit(&rec)
    }

    /// Merges held records with their extensions and builds the Tree.
    pub fn finish(mut self) -> (Tree, Stats) {
        let mut pending: Vec<Rec> = self.pending.drain().map(|(_, r)| r).collect();
        pending.sort_unstable_by_key(|r| r.record);
        for mut base in pending {
            if let Some(mut exts) = self.extensions.remove(&base.record) {
                exts.sort_unstable_by_key(|r| r.record);
                for e in exts {
                    merge(&mut base, e);
                }
            }
            self.emit(&base);
        }
        self.stats.stray_extensions = self.extensions.values().map(|v| v.len() as u64).sum();
        (self.tb.build(), self.stats)
    }

    fn emit(&mut self, rec: &Rec) -> u64 {
        let mut names = kept_names(&rec.names);
        let Some(first) = names.next() else {
            self.stats.nameless += 1;
            return 0;
        };
        let (modified, attrs) = rec.std.map_or((0, 0), |s| (s.modified, s.file_attributes));
        let tag = rec.reparse_tag.or(rec.name_reparse_tag);
        let flags = entry_flags(attrs, tag, rec.is_dir);
        if rec.is_dir {
            self.tb
                .push_dir(rec.record, first.parent, &first.units, modified, flags);
            return 0;
        }
        let sizes = file_sizes(rec, tag);
        // Only a record with several names can have its links grouped.
        let link_id = (kept_names(&rec.names).nth(1).is_some()).then_some(u128::from(rec.record));
        for name in std::iter::once(first).chain(names) {
            self.tb
                .push_file(name.parent, &name.units, sizes, modified, flags, link_id);
        }
        sizes.allocated
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ntfs::test_support::*;
    use crate::tree::{NodeId, NodeKind, ORPHANED_NAME};

    fn u(s: &str) -> Vec<u16> {
        s.encode_utf16().collect()
    }

    fn child(t: &Tree, parent: NodeId, name: &str) -> NodeId {
        t.children(parent)
            .find(|&c| t.name_lossy(c) == name)
            .unwrap_or_else(|| panic!("no child {name}"))
    }

    fn names(t: &Tree, id: NodeId) -> Vec<String> {
        let mut v: Vec<String> = t.children(id).map(|c| t.name_lossy(c)).collect();
        v.sort();
        v
    }

    fn std(modified: i64, attrs: u32) -> Vec<u8> {
        resident_attr(0x10, "", &std_info_value(modified, attrs))
    }

    fn fname(parent: u64, ns: u8, name: &str) -> Vec<u8> {
        resident_attr(0x30, "", &file_name_value(parent, ns, name))
    }

    fn data(alloc: u64, real: u64) -> Vec<u8> {
        non_resident_attr(0x80, "", 0, alloc, real, 0, &[0x11, 0x01, 0x10, 0])
    }

    /// Writes the update sequence so the record needs real fixups.
    fn protect(mut r: Vec<u8>) -> Vec<u8> {
        for i in 1..=r.len() / 512 {
            let tail = i * 512 - 2;
            let saved = [r[tail], r[tail + 1]];
            r[0x30 + 2 * i..0x32 + 2 * i].copy_from_slice(&saved);
            r[tail..tail + 2].copy_from_slice(&USN.to_le_bytes());
        }
        r
    }

    fn parsed(flags: u16, base: u64, record: u64, attrs: &[Vec<u8>]) -> Parsed {
        let mut buf = protect(build_record(flags, base, attrs));
        parse_record(&mut buf, record)
    }

    fn rec(p: Parsed) -> Rec {
        match p {
            Parsed::Rec(r) => r,
            other => panic!("expected a record, got {other:?}"),
        }
    }

    fn build(records: Vec<Parsed>) -> (Tree, Stats) {
        let mut a = Assembler::new(&u("C:"), records.len(), 0);
        for r in records {
            a.add(r);
        }
        a.finish()
    }

    #[test]
    fn parse_extracts_names_sizes_time_and_flags() {
        let r = rec(parsed(
            0x01,
            0,
            40,
            &[
                std(77, 0x800),
                fname(5, 1, "report.pdf"),
                fname(5, 2, "REPORT~1.PDF"),
                data(8192, 5000),
            ],
        ));
        assert_eq!(r.record, 40);
        assert!(!r.is_dir && !r.has_list && !r.damaged);
        assert_eq!(r.names.len(), 2);
        assert_eq!(
            r.data,
            Some(Sizes {
                allocated: 8192,
                logical: 5000
            })
        );
        assert_eq!(r.std.unwrap().modified, 77);
    }

    #[test]
    fn parse_classifies_unused_bad_and_zeroed() {
        assert_eq!(parsed(0x00, 0, 40, &[]), Parsed::Unused);
        assert_eq!(parse_record(&mut [0u8; 1024], 40), Parsed::Unused);
        let mut torn = protect(build_record(0x01, 0, &[]));
        torn[1022] ^= 0xFF;
        assert_eq!(parse_record(&mut torn, 40), Parsed::Bad);
        let mut junk = protect(build_record(0x01, 0, &[]));
        junk[0..4].copy_from_slice(b"JUNK");
        assert_eq!(parse_record(&mut junk, 40), Parsed::Bad);
        let mut baad = build_record(0x01, 0, &[]);
        baad[0..4].copy_from_slice(b"BAAD");
        assert_eq!(parse_record(&mut baad, 40), Parsed::Unused);
    }

    #[test]
    fn parse_keeps_attributes_before_a_malformed_one() {
        let mut buf = build_record(0x01, 0, &[fname(5, 1, "kept.txt"), data(4096, 10)]);
        // Corrupt the $DATA attribute's length (second attribute).
        let second = 0x38 + fname(5, 1, "kept.txt").len();
        buf[second + 4..second + 8].copy_from_slice(&0xFFFF_0000u32.to_le_bytes());
        let r = rec(parse_record(&mut protect(buf), 40));
        assert!(r.damaged);
        assert_eq!(r.names.len(), 1);
        assert_eq!(r.data, None);
        let (t, stats) = build(vec![Parsed::Rec(r)]);
        assert_eq!(stats.damaged, 1);
        assert_eq!(names(&t, t.root()), ["kept.txt"]);
    }

    #[test]
    fn only_the_vcn0_unnamed_data_extent_sets_sizes() {
        let later = {
            let mut a = data(999_999, 999_999);
            a[0x10..0x18].copy_from_slice(&5u64.to_le_bytes()); // starting VCN
            a
        };
        let ads = resident_attr(0x80, "Zone.Identifier", &[1u8; 100]);
        let r = rec(parsed(0x01, 0, 40, &[fname(5, 1, "f"), later, ads]));
        assert_eq!(r.data, None);
        let r = rec(parsed(0x01, 0, 40, &[fname(5, 1, "f"), data(4096, 3000)]));
        assert_eq!(r.data.unwrap().logical, 3000);
    }

    #[test]
    fn resident_data_occupies_its_length_rounded_to_8() {
        for (len, alloc) in [(0usize, 0u64), (2, 8), (8, 8), (300, 304)] {
            let r = rec(parsed(
                0x01,
                0,
                40,
                &[fname(5, 1, "f"), resident_attr(0x80, "", &vec![1u8; len])],
            ));
            assert_eq!(
                r.data,
                Some(Sizes {
                    allocated: alloc,
                    logical: len as u64
                }),
                "{len}"
            );
        }
    }

    #[test]
    fn reparse_tag_and_attribute_list_are_noted() {
        let mut rp = 0xA000_0003u32.to_le_bytes().to_vec();
        rp.extend([0u8; 12]);
        let list = attr_list_entry(0x80, 0, 41, 0);
        let r = rec(parsed(
            0x03,
            0,
            40,
            &[
                resident_attr(0x20, "", &list),
                fname(5, 1, "j"),
                resident_attr(0xC0, "", &rp),
            ],
        ));
        assert!(r.is_dir && r.has_list);
        assert_eq!(r.reparse_tag, Some(0xA000_0003));
    }

    fn reparse(tag: u32) -> Vec<u8> {
        let mut rp = tag.to_le_bytes().to_vec();
        rp.extend([0u8; 12]);
        resident_attr(0xC0, "", &rp)
    }

    /// Default stream of a WOF file: sparse, nothing allocated.
    fn wof_default(real: u64) -> Vec<u8> {
        non_resident_attr(0x80, "", 0x8000, real.next_multiple_of(4096), real, 0, &[0])
    }

    fn wof_backing(alloc: u64, real: u64) -> Vec<u8> {
        non_resident_attr(
            0x80,
            "WofCompressedData",
            0,
            alloc,
            real,
            0,
            &[0x11, 0x01, 0x10, 0],
        )
    }

    #[test]
    fn wof_file_allocation_includes_its_backing_stream() {
        let r = rec(parsed(
            0x01,
            0,
            40,
            &[
                std(1, 0x400 | 0x200),
                fname(5, 1, "w.bin"),
                wof_default(4 << 20),
                wof_backing(65536, 60_000),
                reparse(0x8000_0017),
            ],
        ));
        assert_eq!(r.wof_allocated, Some(65536));
        let (t, _) = build(vec![Parsed::Rec(r)]);
        let w = child(&t, t.root(), "w.bin");
        assert_eq!(
            t.sizes(w),
            Sizes {
                allocated: 65536,
                logical: 4 << 20
            }
        );
        // WOF is not a name surrogate (no REPARSE) and its sparse default
        // stream is not shown (R15).
        assert_eq!(t.flags(w), NodeFlags::empty());
    }

    #[test]
    fn wof_stream_counts_only_for_the_wof_tag() {
        // Same streams, other tag (or none): the named stream is an ADS.
        for extra in [vec![reparse(0x8000_0013)], vec![]] {
            let mut attrs = vec![
                std(1, 0x400),
                fname(5, 1, "w.bin"),
                data(8192, 8000),
                wof_backing(65536, 60_000),
            ];
            attrs.extend(extra);
            let (t, _) = build(vec![parsed(0x01, 0, 40, &attrs)]);
            assert_eq!(t.sizes(t.root()).allocated, 8192);
        }
    }

    #[test]
    fn wof_streams_merge_from_extension_records() {
        let list = attr_list_entry(0x80, 0, 50, 0);
        let (t, _) = build(vec![
            parsed(0x01, 41, 50, &[wof_backing(12288, 10_000)]),
            parsed(
                0x01,
                0,
                41,
                &[
                    std(1, 0x400),
                    resident_attr(0x20, "", &list),
                    fname(5, 1, "w.bin"),
                    wof_default(1 << 20),
                    reparse(0x8000_0017),
                ],
            ),
        ]);
        assert_eq!(t.sizes(t.root()).allocated, 12288);
        assert_eq!(t.sizes(t.root()).logical, 1 << 20);
    }

    #[test]
    fn file_name_reparse_tag_stands_in_for_a_non_resident_reparse_point() {
        let mut v = file_name_value(5, 1, "link");
        v[0x38..0x3C].copy_from_slice(&0x400u32.to_le_bytes());
        v[0x3C..0x40].copy_from_slice(&0xA000_000Cu32.to_le_bytes());
        let (t, _) = build(vec![parsed(
            0x01,
            0,
            40,
            &[std(1, 0x400), resident_attr(0x30, "", &v)],
        )]);
        assert_eq!(t.flags(child(&t, t.root(), "link")), NodeFlags::REPARSE);
        // A resident $REPARSE_POINT wins over the name's copy.
        let (t, _) = build(vec![parsed(
            0x01,
            0,
            40,
            &[
                std(1, 0x400),
                resident_attr(0x30, "", &v),
                reparse(0x8000_0013),
            ],
        )]);
        assert_eq!(t.flags(child(&t, t.root(), "link")), NodeFlags::SPECIAL);
    }

    #[test]
    fn dos_names_are_dropped_unless_alone() {
        let n = |ns, s: &str| Name {
            parent: 5,
            namespace: ns,
            units: u(s),
        };
        let both = [n(1, "Long Name.txt"), n(2, "LONGNA~1.TXT")];
        let kept: Vec<_> = kept_names(&both).collect();
        assert_eq!(kept, [&both[0]]);
        let alone = [n(2, "ONLY.TXT")];
        assert_eq!(kept_names(&alone).count(), 1);
        let posix_and_win32dos = [n(0, "a"), n(3, "B.TXT"), n(2, "x")];
        assert_eq!(kept_names(&posix_and_win32dos).count(), 2);
    }

    #[test]
    fn flags_follow_walk_policy() {
        let junction = entry_flags(0x400 | 0x10, Some(0xA000_0003), true);
        assert_eq!(junction, NodeFlags::REPARSE);
        // Cloud folder: reparse but not a name surrogate.
        let cloud = entry_flags(0x400 | 0x40_0000, Some(0x9000_001A), true);
        assert_eq!(cloud, NodeFlags::CLOUD);
        assert_eq!(entry_flags(0x1000, None, false), NodeFlags::CLOUD);
        assert_eq!(entry_flags(0x4_0000, None, false), NodeFlags::CLOUD);
        assert_eq!(
            entry_flags(0x800 | 0x200, None, false),
            NodeFlags::COMPRESSED | NodeFlags::SPARSE
        );
        // Folders never carry COMPRESSED/SPARSE.
        assert_eq!(entry_flags(0x800 | 0x200, None, true), NodeFlags::empty());
    }

    #[test]
    fn an_app_alias_is_special() {
        let flags = entry_flags(0x400, Some(0x8000_001B), false);
        assert_eq!(flags, NodeFlags::SPECIAL);
    }

    #[test]
    fn wof_cloud_and_links_are_not_special() {
        for tag in [0x8000_0017, 0x9000_001A, 0x9000_A01A, 0xA000_000C] {
            let flags = entry_flags(0x400, Some(tag), false);
            assert!(!flags.contains(NodeFlags::SPECIAL), "{tag:#x}");
        }
    }

    #[test]
    fn an_unknown_tag_is_special() {
        assert_eq!(entry_flags(0x400, None, false), NodeFlags::SPECIAL);
    }

    #[test]
    fn wof_files_are_not_flagged_sparse() {
        assert_eq!(
            entry_flags(0x400 | 0x200, Some(0x8000_0017), false),
            NodeFlags::empty()
        );
        // Sparse with any other tag, or no reparse point, stays SPARSE.
        assert_eq!(
            entry_flags(0x400 | 0x200, Some(0x8000_0013), false),
            NodeFlags::SPARSE | NodeFlags::SPECIAL
        );
        assert_eq!(entry_flags(0x200, None, false), NodeFlags::SPARSE);
        // Compression is still reported.
        assert_eq!(
            entry_flags(0x400 | 0x200 | 0x800, Some(0x8000_0017), false),
            NodeFlags::COMPRESSED
        );
    }

    #[test]
    fn builds_folders_files_and_skips_metadata() {
        let (t, _) = build(vec![
            // $MFT, $Secure and the root itself are not entries.
            parsed(0x01, 0, 0, &[fname(5, 3, "$MFT"), data(1 << 20, 1 << 20)]),
            parsed(0x01, 0, 9, &[fname(5, 3, "$Secure")]),
            parsed(0x03, 0, 5, &[fname(5, 3, ".")]),
            parsed(0x03, 0, 11, &[fname(5, 3, "$Extend")]),
            // Under $Extend: dropped, not orphaned.
            parsed(
                0x01,
                0,
                30,
                &[fname(11, 3, "$UsnJrnl"), data(1 << 30, 1 << 30)],
            ),
            parsed(0x03, 0, 31, &[fname(11, 3, "$RmMetadata")]),
            parsed(0x01, 0, 32, &[fname(31, 3, "$Repair"), data(4096, 4096)]),
            // User content.
            parsed(0x03, 0, 40, &[std(10, 0), fname(5, 3, "Users")]),
            parsed(
                0x01,
                0,
                41,
                &[
                    std(20, 0),
                    fname(40, 1, "big.bin"),
                    fname(40, 2, "BIG~1.BIN"),
                    data(8192, 8000),
                ],
            ),
            parsed(0x01, 0, 42, &[std(30, 0), fname(5, 3, "empty.txt")]),
        ]);
        let root = t.root();
        assert_eq!(t.name_lossy(root), "C:");
        assert_eq!(names(&t, root), ["Users", "empty.txt"]);
        let users = child(&t, root, "Users");
        assert_eq!(t.kind(users), NodeKind::Dir);
        assert_eq!(names(&t, users), ["big.bin"]);
        assert_eq!(
            t.sizes(root),
            Sizes {
                allocated: 8192,
                logical: 8000
            }
        );
        assert_eq!(t.file_count(root), 2);
        assert_eq!(t.modified(users), 20);
        assert_eq!(t.sizes(child(&t, root, "empty.txt")), Sizes::default());
    }

    #[test]
    fn hard_links_count_once() {
        let (t, _) = build(vec![
            parsed(0x03, 0, 40, &[fname(5, 1, "d")]),
            parsed(
                0x01,
                0,
                41,
                &[
                    fname(5, 1, "a.bin"),
                    fname(40, 0, "a2"),
                    data(10_240, 10_000),
                ],
            ),
        ]);
        let root = t.root();
        assert_eq!(t.sizes(root).allocated, 10_240);
        assert_eq!(t.file_count(root), 1);
        let a = child(&t, root, "a.bin");
        let a2 = child(&t, child(&t, root, "d"), "a2");
        assert!(!t.flags(a).contains(NodeFlags::EXTRA_LINK));
        assert!(t.flags(a2).contains(NodeFlags::EXTRA_LINK));
        assert_eq!(t.sizes(a2).allocated, 10_240);
    }

    #[test]
    fn counted_link_does_not_depend_on_name_order_in_the_record() {
        for reversed in [false, true] {
            let mut ns = vec![fname(40, 1, "a2"), fname(5, 1, "z.bin")];
            if reversed {
                ns.reverse();
            }
            ns.push(data(4096, 4000));
            let (t, _) = build(vec![
                parsed(0x01, 0, 41, &ns),
                parsed(0x03, 0, 40, &[fname(5, 1, "d")]),
            ]);
            let root = t.root();
            // "d\a2" sorts before "z.bin".
            let a2 = child(&t, child(&t, root, "d"), "a2");
            assert!(!t.flags(a2).contains(NodeFlags::EXTRA_LINK));
            assert!(
                t.flags(child(&t, root, "z.bin"))
                    .contains(NodeFlags::EXTRA_LINK)
            );
            assert_eq!(t.sizes(root).allocated, 4096);
        }
    }

    #[test]
    fn directories_use_their_first_kept_name_only() {
        let (t, _) = build(vec![parsed(
            0x03,
            0,
            40,
            &[fname(5, 1, "Program Files"), fname(5, 2, "PROGRA~1")],
        )]);
        assert_eq!(names(&t, t.root()), ["Program Files"]);
    }

    #[test]
    fn extension_records_merge_into_their_base() {
        let list = attr_list_entry(0x80, 0, 50, 0);
        let (t, stats) = build(vec![
            // Extension arrives first, holding the VCN-0 $DATA and a link.
            parsed(
                0x01,
                41,
                50,
                &[data(1 << 20, 1_000_000), fname(5, 1, "link2")],
            ),
            parsed(
                0x01,
                41,
                51,
                &[{
                    let mut a = data(9, 9);
                    a[0x10..0x18].copy_from_slice(&256u64.to_le_bytes());
                    a
                }],
            ),
            parsed(
                0x01,
                0,
                41,
                &[
                    std(5, 0),
                    resident_attr(0x20, "", &list),
                    fname(5, 1, "huge.vhd"),
                ],
            ),
            // Stray extension whose base has no list: dropped.
            parsed(0x01, 42, 52, &[fname(5, 1, "ghost")]),
            parsed(0x01, 0, 42, &[fname(5, 1, "plain")]),
        ]);
        let root = t.root();
        assert_eq!(names(&t, root), ["huge.vhd", "link2", "plain"]);
        let huge = child(&t, root, "huge.vhd");
        assert_eq!(
            t.sizes(huge),
            Sizes {
                allocated: 1 << 20,
                logical: 1_000_000
            }
        );
        assert!(
            t.flags(child(&t, root, "link2"))
                .contains(NodeFlags::EXTRA_LINK)
        );
        assert_eq!(t.sizes(root).allocated, 1 << 20);
        assert_eq!(stats.stray_extensions, 1);
    }

    #[test]
    fn orphans_and_bad_records_are_counted_not_fatal() {
        let mut torn = protect(build_record(0x01, 0, &[fname(5, 1, "x")]));
        torn[510] ^= 1;
        let (t, stats) = build(vec![
            parse_record(&mut torn, 60),
            parsed(0x01, 0, 61, &[fname(999, 1, "lost"), data(4096, 1)]),
            parsed(0x01, 0, 62, &[std(0, 0)]),
        ]);
        assert_eq!(stats.bad, 1);
        assert_eq!(stats.nameless, 1);
        let o = child(&t, t.root(), ORPHANED_NAME);
        assert_eq!(names(&t, o), ["lost"]);
    }
}
