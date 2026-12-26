//! File records to Tree entries. Pure: no I/O, host-tested.
//!
//! Workers turn raw records into [`Rec`]s; the single builder thread feeds
//! them to an [`Assembler`], which merges extension records into their base
//! and pushes the result into a [`TreeBuilder`].

use std::collections::HashMap;

use crate::ntfs::{
    AttrListSource, Attribute, DataAttr, FileRecord, StandardInfo, apply_fixups, clusters_in_use,
};
use crate::scan::breakdown::{Found, Sureness};
use crate::scan::walk_policy::is_special;
use crate::tree::{Dropped, NodeFlags, Sizes, Tree, TreeBuilder};

/// The root folder's record; it is the builder root, never pushed.
pub(crate) const ROOT_RECORD: u64 = 5;
/// `$Extend`: everything below it is NTFS metadata and is dropped.
pub(crate) const EXTEND_RECORD: u64 = 11;
/// Records below this are NTFS metadata files (except the root).
const FIRST_USER_RECORD: u64 = 16;
/// Records below this belong to NTFS, though those from 16 on are only kept
/// free for it.
const FIRST_ORDINARY_RECORD: u64 = 24;
const MFT_RECORD: u64 = 0;
const MFT_MIRROR_RECORD: u64 = 1;
const LOG_RECORD: u64 = 2;

const TYPE_INDEX_ALLOCATION: u32 = 0xA0;
/// Below `$Extend`, where only the names are certain.
const JOURNAL_NAME: &str = "$UsnJrnl";
const DELETED_NAME: &str = "$Deleted";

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

/// The space a record takes that isn't in its Tree entry, or is there in
/// another way. In clusters, counted from the runs: a size in a header can
/// claim more than there is.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct Taken {
    /// The unnamed `$DATA`.
    pub data: u64,
    /// The `WofCompressedData` stream.
    pub wof: u64,
    /// Every other named `$DATA`.
    pub streams: u64,
    /// `$INDEX_ALLOCATION`.
    pub index: u64,
    /// Every other attribute outside the record.
    pub other: u64,
    /// Bytes of the default stream that lie in the record itself, as the
    /// Tree counts them (R7).
    pub inside: u64,
    /// The same for the WOF stream.
    pub wof_inside: u64,
}

impl Taken {
    fn add(&mut self, more: &Taken) {
        let sums = [
            (&mut self.data, more.data),
            (&mut self.wof, more.wof),
            (&mut self.streams, more.streams),
            (&mut self.index, more.index),
            (&mut self.other, more.other),
            (&mut self.inside, more.inside),
            (&mut self.wof_inside, more.wof_inside),
        ];
        for (sum, n) in sums {
            *sum = sum.saturating_add(n);
        }
    }

    fn clusters(&self) -> u64 {
        [self.data, self.wof, self.streams, self.index, self.other]
            .into_iter()
            .fold(0, u64::saturating_add)
    }
}

/// What one in-use record (base or extension) contributes.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Rec {
    pub record: u64,
    /// The base this extension belongs to; `None` for a base record.
    pub base: Option<u64>,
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
    pub taken: Taken,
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

/// Applies fixups in place and extracts what the Tree needs, and what
/// explains Unaccounted Space.
pub(crate) fn parse_record(buf: &mut [u8], record: u64, total_clusters: u64) -> Parsed {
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
        base: fr.is_extension.then_some(fr.base_record),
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
            Ok(Attribute::Data(d)) => {
                let runs = d.runlist.as_deref().unwrap_or_default();
                let clusters = clusters_in_use(runs, total_clusters);
                let mut taken = Taken::default();
                match &d.name {
                    None => {
                        taken.data = clusters;
                        if d.starting_vcn == 0 && rec.data.is_none() {
                            rec.data = Some(data_sizes(&d));
                            taken.inside = resident_size(&d);
                        }
                    }
                    Some(n) if is_wof_stream(n) => {
                        taken.wof = clusters;
                        if d.starting_vcn == 0 && rec.wof_allocated.is_none() {
                            rec.wof_allocated = Some(data_sizes(&d).allocated);
                            taken.wof_inside = resident_size(&d);
                        }
                    }
                    Some(_) => taken.streams = clusters,
                }
                rec.taken.add(&taken);
            }
            Ok(Attribute::AttributeList(list)) => {
                rec.has_list = true;
                if let AttrListSource::NonResident { runs, .. } = list {
                    let clusters = clusters_in_use(&runs, total_clusters);
                    rec.taken.other = rec.taken.other.saturating_add(clusters);
                }
            }
            Ok(Attribute::ReparsePoint(tag)) => rec.reparse_tag = Some(tag),
            Ok(Attribute::Space { attr_type, runs }) => {
                let clusters = clusters_in_use(&runs, total_clusters);
                let sum = match attr_type {
                    TYPE_INDEX_ALLOCATION => &mut rec.taken.index,
                    _ => &mut rec.taken.other,
                };
                *sum = sum.saturating_add(clusters);
            }
            Ok(Attribute::Other) => {}
            Err(_) => rec.damaged = true,
        }
    }
    Parsed::Rec(rec)
}

fn is_wof_stream(name: &[u16]) -> bool {
    name.iter().copied().eq(WOF_STREAM.encode_utf16())
}

/// What a stream inside its record adds to the Tree.
fn resident_size(d: &DataAttr) -> u64 {
    if d.non_resident {
        0
    } else {
        data_sizes(d).allocated
    }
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
    base.taken.add(&ext.taken);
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
    cluster: u64,
    sums: Sums,
    /// Folders with an index outside their record, and its clusters. Which
    /// of them are below `$Extend` isn't known before the Tree is built.
    indexes: Vec<(u64, u64)>,
    /// The few entries with other space that is in no Tree entry.
    loose: Vec<Loose>,
    /// The folder `$Extend\$Deleted`.
    deleted: Option<u64>,
}

/// In bytes.
#[derive(Default)]
struct Sums {
    file_table: u64,
    folder_indexes: u64,
    journals: u64,
    other_records: u64,
    extra_streams: u64,
    deleted_open: u64,
    small_files: u64,
}

struct Loose {
    /// The folder itself, or those that a file is in.
    folders: Vec<u64>,
    /// Clusters.
    streams: u64,
    other: u64,
}

fn add(sum: &mut u64, bytes: u64) {
    *sum = sum.saturating_add(bytes);
}

impl Assembler {
    /// `entries` and `name_units` only presize; see `layout::presize`.
    pub fn new(root_name: &[u16], entries: usize, name_units: usize, cluster: u64) -> Self {
        let mut tb = TreeBuilder::with_capacity(ROOT_RECORD, root_name, entries, name_units);
        tb.push_excluded_dir(EXTEND_RECORD);
        Self {
            tb,
            pending: HashMap::new(),
            extensions: HashMap::new(),
            stats: Stats::default(),
            cluster,
            sums: Sums::default(),
            indexes: Vec::new(),
            loose: Vec::new(),
            deleted: None,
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
        if let Some(base) = rec.base {
            self.extensions.entry(base).or_default().push(rec);
            return 0;
        }
        if rec.has_list {
            self.pending.insert(rec.record, rec);
            return 0;
        }
        self.emit(&rec)
    }

    /// Merges held records with their extensions and builds the Tree.
    pub fn finish(mut self) -> (Tree, Stats, Found) {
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
        let (tree, dropped) =
            std::mem::replace(&mut self.tb, TreeBuilder::new(0, &[])).build_with_dropped();
        let found = self.sort_out(&dropped);
        (tree, self.stats, found)
    }

    fn bytes(&self, clusters: u64) -> u64 {
        clusters.saturating_mul(self.cluster)
    }

    /// What belongs to files and folders of NTFS below `$Extend`, and what
    /// to the user's.
    fn sort_out(&mut self, dropped: &Dropped) -> Found {
        // The topmost folder that an entry was dropped with.
        let top_of = |folder: u64| {
            let extend = (folder == EXTEND_RECORD).then_some(EXTEND_RECORD);
            extend.or_else(|| dropped.folders.get(&folder).copied())
        };
        let mut sums = std::mem::take(&mut self.sums);
        let mut belongs_to_ntfs = |top: u64, bytes: u64| {
            if self.deleted == Some(top) {
                add(&mut sums.deleted_open, bytes);
            } else {
                add(&mut sums.other_records, bytes);
            }
        };
        for (&top, &bytes) in &dropped.files {
            belongs_to_ntfs(top, bytes);
        }
        let (mut indexes, mut streams) = (0u64, 0u64);
        for &(folder, clusters) in &self.indexes {
            match top_of(folder) {
                Some(top) => belongs_to_ntfs(top, self.bytes(clusters)),
                None => add(&mut indexes, self.bytes(clusters)),
            }
        }
        for l in &self.loose {
            let tops: Option<Vec<u64>> = l.folders.iter().map(|&f| top_of(f)).collect();
            match tops.and_then(|t| t.first().copied()) {
                Some(top) => {
                    belongs_to_ntfs(top, self.bytes(l.streams.saturating_add(l.other)));
                }
                None => {
                    add(&mut streams, self.bytes(l.streams));
                    belongs_to_ntfs(EXTEND_RECORD, self.bytes(l.other));
                }
            }
        }
        add(&mut sums.folder_indexes, indexes);
        add(&mut sums.extra_streams, streams);
        let exact = |bytes| Some((bytes, Sureness::Exact));
        Found {
            file_table: exact(sums.file_table),
            folder_indexes: exact(sums.folder_indexes),
            journals: exact(sums.journals),
            other_records: exact(sums.other_records),
            extra_streams: exact(sums.extra_streams),
            deleted_open: exact(sums.deleted_open),
            small_files: Some(sums.small_files),
            damaged_records: self.stats.bad + self.stats.damaged,
        }
    }

    /// NTFS' own files, which are no entries of the Tree, and its root.
    fn add_metafile(&mut self, rec: &Rec) {
        let t = &rec.taken;
        let all = self.bytes(t.clusters());
        match rec.record {
            MFT_RECORD | MFT_MIRROR_RECORD => add(&mut self.sums.file_table, all),
            LOG_RECORD => add(&mut self.sums.journals, all),
            ROOT_RECORD => {
                let (index, streams) = (self.bytes(t.index), self.bytes(t.streams));
                add(&mut self.sums.folder_indexes, index);
                add(&mut self.sums.extra_streams, streams);
                let rest = t.data.saturating_add(t.wof).saturating_add(t.other);
                let rest = self.bytes(rest);
                add(&mut self.sums.other_records, rest);
            }
            _ => add(&mut self.sums.other_records, all),
        }
    }

    /// In use, but in no folder: a deleted file that is still open.
    fn add_nameless(&mut self, rec: &Rec) {
        let all = self.bytes(rec.taken.clusters());
        if rec.record < FIRST_ORDINARY_RECORD {
            add(&mut self.sums.other_records, all);
            return;
        }
        let inside = rec.taken.inside;
        add(&mut self.sums.deleted_open, all.saturating_add(inside));
        add(&mut self.sums.small_files, inside);
    }

    /// The space of an entry of the Tree that its size there leaves out.
    fn add_taken(&mut self, rec: &Rec, first: &Name, is_wof: bool) {
        let t = &rec.taken;
        let is_named = |name: &str| {
            first.parent == EXTEND_RECORD && first.units.iter().copied().eq(name.encode_utf16())
        };
        if !rec.is_dir {
            add(&mut self.sums.small_files, t.inside);
            if is_wof {
                add(&mut self.sums.small_files, t.wof_inside);
            }
        }
        let mut streams = t.streams;
        if !is_wof {
            streams = streams.saturating_add(t.wof);
        }
        let mut other = t.other;
        if is_named(JOURNAL_NAME) {
            let all = streams.saturating_add(other).saturating_add(t.index);
            let all = self.bytes(all);
            add(&mut self.sums.journals, all);
            return;
        }
        if rec.is_dir {
            if is_named(DELETED_NAME) {
                // It has space of its own even when nothing is in it.
                self.deleted = Some(rec.record);
                let own = self.bytes(t.clusters());
                add(&mut self.sums.other_records, own);
                return;
            }
            if t.index > 0 {
                self.indexes.push((rec.record, t.index));
            }
            other = other.saturating_add(t.data);
        } else {
            other = other.saturating_add(t.index);
        }
        if streams > 0 || other > 0 {
            let folders = if rec.is_dir {
                vec![rec.record]
            } else {
                kept_names(&rec.names).map(|n| n.parent).collect()
            };
            self.loose.push(Loose {
                folders,
                streams,
                other,
            });
        }
    }

    fn emit(&mut self, rec: &Rec) -> u64 {
        if rec.record < FIRST_USER_RECORD {
            self.add_metafile(rec);
            return 0;
        }
        let mut names = kept_names(&rec.names);
        let Some(first) = names.next() else {
            self.stats.nameless += 1;
            self.add_nameless(rec);
            return 0;
        };
        let (modified, attrs) = rec.std.map_or((0, 0), |s| (s.modified, s.file_attributes));
        let tag = rec.reparse_tag.or(rec.name_reparse_tag);
        let flags = entry_flags(attrs, tag, rec.is_dir);
        self.add_taken(rec, first, tag == Some(IO_REPARSE_TAG_WOF));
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
        parse_record(&mut buf, record, CLUSTERS)
    }

    fn rec(p: Parsed) -> Rec {
        match p {
            Parsed::Rec(r) => r,
            other => panic!("expected a record, got {other:?}"),
        }
    }

    const CLUSTERS: u64 = 1 << 20;
    const CLUSTER: u64 = 4096;

    fn assemble(records: Vec<Parsed>) -> (Tree, Stats, Found) {
        let mut a = Assembler::new(&u("C:"), records.len(), 0, CLUSTER);
        for r in records {
            a.add(r);
        }
        a.finish()
    }

    fn build(records: Vec<Parsed>) -> (Tree, Stats) {
        let (tree, stats, _) = assemble(records);
        (tree, stats)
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
        assert_eq!(parse_record(&mut [0u8; 1024], 40, CLUSTERS), Parsed::Unused);
        let mut torn = protect(build_record(0x01, 0, &[]));
        torn[1022] ^= 0xFF;
        assert_eq!(parse_record(&mut torn, 40, CLUSTERS), Parsed::Bad);
        let mut junk = protect(build_record(0x01, 0, &[]));
        junk[0..4].copy_from_slice(b"JUNK");
        assert_eq!(parse_record(&mut junk, 40, CLUSTERS), Parsed::Bad);
        let mut baad = build_record(0x01, 0, &[]);
        baad[0..4].copy_from_slice(b"BAAD");
        assert_eq!(parse_record(&mut baad, 40, CLUSTERS), Parsed::Unused);
    }

    #[test]
    fn parse_keeps_attributes_before_a_malformed_one() {
        let mut buf = build_record(0x01, 0, &[fname(5, 1, "kept.txt"), data(4096, 10)]);
        // Corrupt the $DATA attribute's length (second attribute).
        let second = 0x38 + fname(5, 1, "kept.txt").len();
        buf[second + 4..second + 8].copy_from_slice(&0xFFFF_0000u32.to_le_bytes());
        let r = rec(parse_record(&mut protect(buf), 40, CLUSTERS));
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
            parse_record(&mut torn, 60, CLUSTERS),
            parsed(0x01, 0, 61, &[fname(999, 1, "lost"), data(4096, 1)]),
            parsed(0x01, 0, 62, &[std(0, 0)]),
        ]);
        assert_eq!(stats.bad, 1);
        assert_eq!(stats.nameless, 1);
        let o = child(&t, t.root(), ORPHANED_NAME);
        assert_eq!(names(&t, o), ["lost"]);
    }

    /// Clusters of each part, and bytes of the small files.
    #[derive(Debug, Default, PartialEq)]
    struct Sum {
        table: u64,
        indexes: u64,
        journals: u64,
        other: u64,
        streams: u64,
        deleted: u64,
        small: u64,
    }

    fn found(records: Vec<Parsed>) -> Sum {
        let (_, _, f) = assemble(records);
        let clusters = |known: Option<(u64, Sureness)>| {
            let (bytes, sureness) = known.unwrap();
            assert_eq!((bytes % CLUSTER, sureness), (0, Sureness::Exact));
            bytes / CLUSTER
        };
        Sum {
            table: clusters(f.file_table),
            indexes: clusters(f.folder_indexes),
            journals: clusters(f.journals),
            other: clusters(f.other_records),
            streams: clusters(f.extra_streams),
            deleted: clusters(f.deleted_open),
            small: f.small_files.unwrap(),
        }
    }

    /// An attribute with `n` (below 128) clusters at LCN 16. Its header
    /// claims far more, which nobody may believe.
    fn space(ty: u32, name: &str, n: u8) -> Vec<u8> {
        non_resident_attr(ty, name, 0, 1 << 50, 1 << 50, 0, &[0x11, n, 0x10, 0])
    }

    fn at_vcn(mut attr: Vec<u8>, vcn: u64) -> Vec<u8> {
        attr[0x10..0x18].copy_from_slice(&vcn.to_le_bytes());
        attr
    }

    /// `$Extend` with a journal, a folder with a file, and `$Deleted`.
    fn extend() -> Vec<Parsed> {
        vec![
            parsed(
                0x03,
                0,
                11,
                &[fname(5, 3, "$Extend"), space(0xA0, "$I30", 1)],
            ),
            parsed(
                0x03,
                0,
                31,
                &[fname(11, 3, "$RmMetadata"), space(0xA0, "$I30", 2)],
            ),
            parsed(
                0x03,
                0,
                32,
                &[fname(11, 3, DELETED_NAME), space(0xA0, "$I30", 16)],
            ),
        ]
    }

    #[test]
    fn folder_index_is_counted() {
        let sum = found(vec![
            parsed(0x03, 0, 5, &[fname(5, 3, "."), space(0xA0, "$I30", 3)]),
            parsed(0x03, 0, 40, &[fname(5, 3, "d"), space(0xA0, "$I30", 5)]),
            parsed(0x03, 0, 41, &[fname(40, 3, "e")]),
        ]);
        let expected = Sum {
            indexes: 8,
            ..Sum::default()
        };
        assert_eq!(sum, expected);
    }

    #[test]
    fn named_streams_are_counted() {
        let sum = found(vec![
            parsed(
                0x01,
                0,
                40,
                &[fname(5, 1, "f"), data(4096, 9), space(0x80, "a", 7)],
            ),
            parsed(0x03, 0, 41, &[fname(5, 1, "d"), space(0x80, "b", 4)]),
            // One that lies in the record takes nothing.
            parsed(
                0x01,
                0,
                42,
                &[fname(5, 1, "g"), resident_attr(0x80, "c", &[1u8; 100])],
            ),
        ]);
        let expected = Sum {
            streams: 11,
            ..Sum::default()
        };
        assert_eq!(sum, expected);
    }

    #[test]
    fn wof_stream_is_no_extra_stream() {
        let file = |extra: Vec<Vec<u8>>| {
            let mut attrs = vec![std(1, 0x400), fname(5, 1, "w"), space(0x80, WOF_STREAM, 6)];
            attrs.extend(extra);
            found(vec![parsed(0x01, 0, 40, &attrs)]).streams
        };
        assert_eq!(file(vec![reparse(IO_REPARSE_TAG_WOF)]), 0);
        assert_eq!(file(vec![reparse(0x8000_0013)]), 6);
        assert_eq!(file(vec![]), 6);
    }

    /// A file whose stream is in three pieces, in three records.
    fn in_pieces() -> Vec<Parsed> {
        let list = attr_list_entry(0x80, 0, 50, 0);
        vec![
            parsed(0x01, 40, 51, &[at_vcn(space(0x80, "a", 4), 3)]),
            parsed(
                0x01,
                0,
                40,
                &[
                    space(0x20, "", 1),
                    resident_attr(0x20, "", &list),
                    fname(5, 1, "f"),
                    space(0x80, "a", 1),
                ],
            ),
            parsed(0x01, 40, 50, &[at_vcn(space(0x80, "a", 2), 1)]),
        ]
    }

    #[test]
    fn an_extension_record_counts_once() {
        let sum = found(in_pieces());
        assert_eq!((sum.streams, sum.other), (7, 1));
        let mut records = in_pieces();
        records.reverse();
        assert_eq!(found(records), sum);
    }

    #[test]
    fn every_extent_counts() {
        let sum = found(vec![parsed(
            0x01,
            0,
            9,
            &[
                fname(5, 3, "$Secure"),
                space(0x80, "$SDS", 2),
                at_vcn(space(0x80, "$SDS", 3), 2),
                space(0xA0, "$SII", 1),
            ],
        )]);
        assert_eq!(sum.other, 6);
    }

    #[test]
    fn bad_clusters_count_only_when_there_are_some() {
        let bad = |runs: &[u8]| {
            let claims = CLUSTERS * CLUSTER;
            let attr = non_resident_attr(0x80, "$Bad", 0, claims, claims, 0, runs);
            found(vec![parsed(0x01, 0, 8, &[fname(5, 3, "$BadClus"), attr])]).other
        };
        // 2^20 clusters, all of them a hole.
        assert_eq!(bad(&[0x03, 0x00, 0x00, 0x10, 0]), 0);
        assert_eq!(bad(&[0x01, 0x20, 0x11, 0x03, 0x20, 0x01, 0x50, 0]), 3);
    }

    #[test]
    fn journal_is_found_by_name() {
        // Mostly a hole, as the real one is.
        let j = non_resident_attr(
            0x80,
            "$J",
            0x8000,
            1 << 40,
            1 << 40,
            1 << 39,
            &[0x01, 0x70, 0x11, 0x09, 0x20, 0],
        );
        let journal = |number| {
            let mut records = extend();
            let name = fname(11, 3, "$UsnJrnl");
            records.push(parsed(0x01, 0, number, &[name, j.clone()]));
            records.push(parsed(
                0x01,
                0,
                2,
                &[fname(5, 3, "$LogFile"), space(0x80, "", 5)],
            ));
            found(records)
        };
        for number in [27, 38, 7000] {
            let sum = journal(number);
            assert_eq!((sum.journals, sum.other, sum.streams), (14, 19, 0));
        }
        // A user's file of that name is no journal.
        let sum = found(vec![parsed(0x01, 0, 60, &[fname(5, 3, "$UsnJrnl"), j])]);
        assert_eq!((sum.journals, sum.streams), (0, 9));
    }

    #[test]
    fn file_table_in_further_records() {
        // The base of these is record 0 with its sequence number.
        let mft = 1 << 48;
        let list = attr_list_entry(0x80, 0, 30, 0);
        let (tree, stats, f) = assemble(vec![
            parsed(
                0x01,
                0,
                0,
                &[
                    resident_attr(0x20, "", &list),
                    fname(5, 3, "$MFT"),
                    space(0x80, "", 10),
                    space(0xB0, "", 1),
                ],
            ),
            parsed(0x01, 0, 1, &[fname(5, 3, "$MFTMirr"), space(0x80, "", 2)]),
            parsed(0x01, mft, 15, &[at_vcn(space(0x80, "", 20), 10)]),
            parsed(0x01, mft, 30, &[at_vcn(space(0x80, "", 40), 30)]),
        ]);
        assert_eq!(f.file_table, Some((73 * CLUSTER, Sureness::Exact)));
        assert_eq!((stats.nameless, stats.stray_extensions), (0, 0));
        assert_eq!(tree.len(), 1);
    }

    #[test]
    fn deleted_but_open_files_are_found() {
        let mut records = extend();
        records.extend([
            // In $Deleted, with a stream.
            parsed(
                0x01,
                0,
                60,
                &[
                    fname(32, 0, "0001"),
                    data(8 * CLUSTER, 1),
                    space(0x80, "a", 1),
                ],
            ),
            // In no folder at all, with and without clusters.
            parsed(0x01, 0, 61, &[space(0x80, "", 4)]),
            parsed(0x01, 0, 62, &[std(1, 0)]),
            // Kept free by NTFS, not deleted by anyone.
            parsed(0x01, 0, 17, &[std(1, 0)]),
        ]);
        let sum = found(records);
        assert_eq!((sum.deleted, sum.other, sum.streams), (13, 19, 0));
    }

    #[test]
    fn small_files_are_added_up() {
        let small = |len: usize| resident_attr(0x80, "", &vec![1u8; len]);
        let (_, _, f) = assemble(vec![
            parsed(
                0x01,
                0,
                40,
                &[fname(5, 1, "f"), fname(5, 1, "g"), small(300)],
            ),
            parsed(0x01, 0, 41, &[fname(5, 1, "h"), data(4096, 100)]),
            parsed(0x01, 0, 42, &[small(10)]),
            // $Volume is no file of the user.
            parsed(0x01, 0, 3, &[fname(5, 3, "$Volume"), small(50)]),
        ]);
        assert_eq!(f.small_files, Some(304 + 16));
        // The one without a name is in no Tree, so it is a part.
        assert_eq!(f.deleted_open, Some((16, Sureness::Exact)));
    }

    #[test]
    fn streams_below_extend_are_records_in_any_order() {
        let mut records = extend();
        records.push(parsed(
            0x01,
            0,
            33,
            &[fname(31, 3, "$Repair"), space(0x80, "$Config", 5)],
        ));
        records.push(parsed(
            0x01,
            0,
            34,
            &[fname(11, 3, "$ObjId"), space(0xA0, "$O", 7)],
        ));
        let sum = found(records);
        let expected = Sum {
            other: 1 + 2 + 16 + 5 + 7,
            ..Sum::default()
        };
        assert_eq!(sum, expected);
        let mut records = extend();
        records.insert(
            0,
            parsed(0x01, 0, 34, &[fname(11, 3, "$ObjId"), space(0xA0, "$O", 7)]),
        );
        records.insert(
            0,
            parsed(
                0x01,
                0,
                33,
                &[fname(31, 3, "$Repair"), space(0x80, "$Config", 5)],
            ),
        );
        records.reverse();
        assert_eq!(found(records), expected);
    }

    fn describe(t: &Tree) -> Vec<(String, u64, u64, NodeFlags)> {
        t.ids(0..t.len())
            .map(|n| {
                let s = t.sizes(n);
                let path = String::from_utf16_lossy(&t.path_utf16(n));
                (path, s.allocated, s.logical, t.flags(n))
            })
            .collect()
    }

    #[test]
    fn the_tree_stays_the_same() {
        let more = [space(0x80, "a", 3), space(0x50, "", 1), space(0xE0, "", 1)];
        let records = |extra: &[Vec<u8>]| {
            let with = |flags, n, mut attrs: Vec<Vec<u8>>| {
                attrs.extend_from_slice(extra);
                parsed(flags, 0, n, &attrs)
            };
            vec![
                with(0x03, 40, vec![fname(5, 1, "d")]),
                with(0x01, 41, vec![fname(40, 1, "f"), data(8192, 8000)]),
                with(
                    0x01,
                    42,
                    vec![fname(5, 1, "g"), fname(40, 1, "h"), data(4096, 1)],
                ),
            ]
        };
        let (plain, stats) = build(records(&[]));
        let (full, more_stats) = build(records(&more));
        assert_eq!(describe(&plain), describe(&full));
        assert_eq!(stats, more_stats);
        // A runlist that makes no sense in one of them is no damage either.
        let broken = non_resident_attr(0x50, "", 0, 1, 1, 0, &[0xFF, 0xFF]);
        let (tree, stats) = build(records(&[broken]));
        assert_eq!(describe(&plain), describe(&tree));
        assert_eq!(stats.damaged, 0);
    }

    #[test]
    fn random_records_do_not_panic() {
        let mut x = 0x9E37_79B9_7F4A_7C15u64;
        let mut next = || {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            x
        };
        let good = build_record(
            0x01,
            0,
            &[
                fname(5, 1, "f"),
                space(0x80, "", 9),
                space(0x80, "a", 9),
                space(0xA0, "$I30", 9),
            ],
        );
        let mut records = Vec::new();
        for i in 0..4000 {
            let mut r = good.clone();
            for _ in 0..next() % 12 {
                let at = 0x16 + (next() % 0x200) as usize;
                r[at] = next() as u8;
            }
            records.push(parse_record(&mut protect(r), i % 90, 1000));
        }
        let (_, _, f) = assemble(records);
        // Nobody claims more than the Volume has, per attribute.
        for known in [f.file_table, f.folder_indexes, f.extra_streams] {
            assert!(known.unwrap().0 < 4000 * 20 * 1000 * CLUSTER);
        }
    }
}
