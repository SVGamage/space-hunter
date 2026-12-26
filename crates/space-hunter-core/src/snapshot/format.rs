//! The file of a Snapshot:
//!
//! ```text
//! magic, version (u16), length of the header (u32), header,
//! one zlib stream: the header again, then the entries
//! ```
//!
//! Version 2 adds what Unaccounted Space consists of to the end of the
//! header; version 1 is still read. The copy puts the header under the checksum of the stream. Entries follow
//! breadth-first: the root, then for each folder the number of its children
//! and each child's flags, size and name. Fixed numbers are little-endian,
//! all others LEB128. Names are UTF-16, because NTFS allows names that are
//! not valid Unicode.
//!
//! Any program of the user can change such a file, so nothing in it is
//! trusted: memory grows with what was really read, never with a number that
//! the file claims.

use std::io::{self, Read, Write};

use miniz_oxide::deflate::compress_to_vec_zlib;
use miniz_oxide::inflate::{TINFLStatus, decompress_to_vec_zlib_with_limit};

use super::{
    DENIED, EXTRA_LINK, Entry, FOLDER, MAX_NAME, Snapshot, SnapshotError, SnapshotInfo, VolumeId,
};
use crate::scan::{Part, PartKind, ScanMethod, Sureness};

const MAGIC: [u8; 8] = *b"SHSNAP\r\n";
const VERSION: u16 = 2;
/// Without the parts of Unaccounted Space.
const VERSION_1: u16 = 1;
/// More than there are kinds.
const MAX_PARTS: usize = 32;
/// Magic, version and the length of the header.
const START: usize = MAGIC.len() + 2 + 4;

const MAX_HEADER: usize = 64 << 10;
pub(super) const MAX_FILE: usize = 256 << 20;
const MAX_UNPACKED: usize = 1 << 30;
/// Ten times what a Volume with ten million entries has.
const MAX_ENTRIES: usize = 16 << 20;
/// Keeps a small file from asking for a lot of memory. Real ones pack to a
/// quarter, and [`PACKING`] never gets this far; other packers reach 1000.
/// The allowance is for the smallest files.
const MAX_RATIO: usize = 256;
const ALLOWANCE: usize = 1 << 20;

/// Fast, and hardly larger than the slower ones.
const PACKING: u8 = 1;

fn most_unpacked(packed: usize) -> usize {
    packed
        .saturating_mul(MAX_RATIO)
        .saturating_add(ALLOWANCE)
        .min(MAX_UNPACKED)
}

fn put(out: &mut Vec<u8>, mut value: u64) {
    while value >= 0x80 {
        out.push(value as u8 | 0x80);
        value >>= 7;
    }
    out.push(value as u8);
}

fn put_text(out: &mut Vec<u8>, text: &str) {
    put(out, text.len() as u64);
    out.extend_from_slice(text.as_bytes());
}

/// The place of a kind is its number in the file: new ones go to the end.
const KINDS: [PartKind; 9] = [
    PartKind::FileTable,
    PartKind::FolderIndexes,
    PartKind::Journals,
    PartKind::OtherRecords,
    PartKind::ExtraStreams,
    PartKind::DeletedOpen,
    PartKind::UpdateReserve,
    PartKind::SetAside,
    PartKind::ShadowCopies,
];
/// As with [`KINDS`].
const SURENESS: [Sureness; 3] = [Sureness::Exact, Sureness::AtLeast, Sureness::About];

fn number_of<T: PartialEq>(all: &[T], one: &T) -> u8 {
    all.iter().position(|x| x == one).unwrap_or(all.len()) as u8
}

fn header(info: &SnapshotInfo) -> Vec<u8> {
    let mut out = Vec::new();
    put(&mut out, u64::from(info.volume.serial));
    put_text(&mut out, &info.volume.file_system);
    put_text(&mut out, &info.root);
    put_text(&mut out, &info.label);
    out.extend_from_slice(&info.taken.to_le_bytes());
    out.push(match info.method {
        ScanMethod::Walk => 0,
        ScanMethod::Mft => 1,
    });
    for n in [
        info.used_bytes,
        info.total_bytes,
        info.allocated,
        info.unaccounted,
    ] {
        put(&mut out, n);
    }
    put(&mut out, info.parts.len() as u64);
    for part in &info.parts {
        out.push(number_of(&KINDS, &part.kind));
        out.push(number_of(&SURENESS, &part.sureness));
        put(&mut out, part.bytes);
    }
    out
}

/// Takes values off the front; what isn't there is [`SnapshotError::Damaged`].
struct Input<'a>(&'a [u8]);

impl<'a> Input<'a> {
    fn bytes(&mut self, n: usize) -> Result<&'a [u8], SnapshotError> {
        if n > self.0.len() {
            return Err(SnapshotError::Damaged);
        }
        let (taken, rest) = self.0.split_at(n);
        self.0 = rest;
        Ok(taken)
    }

    fn byte(&mut self) -> Result<u8, SnapshotError> {
        Ok(self.bytes(1)?[0])
    }

    fn number(&mut self) -> Result<u64, SnapshotError> {
        let mut value = 0u64;
        for shift in (0..64).step_by(7) {
            let byte = self.byte()?;
            let bits = u64::from(byte & 0x7F);
            // The tenth byte has room for one more bit.
            if shift == 63 && bits > 1 {
                break;
            }
            value |= bits << shift;
            if byte & 0x80 == 0 {
                return Ok(value);
            }
        }
        Err(SnapshotError::Damaged)
    }

    fn length(&mut self) -> Result<usize, SnapshotError> {
        usize::try_from(self.number()?).map_err(|_| SnapshotError::Damaged)
    }

    fn text(&mut self) -> Result<String, SnapshotError> {
        let n = self.length()?;
        let bytes = self.bytes(n)?.to_vec();
        String::from_utf8(bytes).map_err(|_| SnapshotError::Damaged)
    }

    fn one_of<T: Copy>(&mut self, all: &[T]) -> Result<T, SnapshotError> {
        let at = usize::from(self.byte()?);
        all.get(at).copied().ok_or(SnapshotError::Damaged)
    }

    fn parts(&mut self) -> Result<Vec<Part>, SnapshotError> {
        let count = self.length()?;
        if count > MAX_PARTS {
            return Err(SnapshotError::Damaged);
        }
        let mut parts: Vec<Part> = Vec::new();
        for _ in 0..count {
            let part = Part {
                kind: self.one_of(&KINDS)?,
                sureness: self.one_of(&SURENESS)?,
                bytes: self.number()?,
            };
            if parts.iter().any(|p| p.kind == part.kind) {
                return Err(SnapshotError::Damaged);
            }
            parts.push(part);
        }
        Ok(parts)
    }
}

fn parse_header(version: u16, bytes: &[u8]) -> Result<SnapshotInfo, SnapshotError> {
    let mut input = Input(bytes);
    let serial = u32::try_from(input.number()?).map_err(|_| SnapshotError::Damaged)?;
    let info = SnapshotInfo {
        volume: VolumeId {
            serial,
            file_system: input.text()?,
        },
        root: input.text()?,
        label: input.text()?,
        taken: {
            let mut raw = [0; 8];
            raw.copy_from_slice(input.bytes(8)?);
            i64::from_le_bytes(raw)
        },
        method: match input.byte()? {
            0 => ScanMethod::Walk,
            1 => ScanMethod::Mft,
            _ => return Err(SnapshotError::Damaged),
        },
        used_bytes: input.number()?,
        total_bytes: input.number()?,
        allocated: input.number()?,
        unaccounted: input.number()?,
        parts: match version {
            VERSION_1 => Vec::new(),
            _ => input.parts()?,
        },
    };
    if !input.0.is_empty() {
        return Err(SnapshotError::Damaged);
    }
    Ok(info)
}

/// Fills `buf`; a file that ends before that gives `short`.
fn fill(from: &mut impl Read, buf: &mut [u8], short: SnapshotError) -> Result<(), SnapshotError> {
    from.read_exact(buf).map_err(|e| match e.kind() {
        io::ErrorKind::UnexpectedEof => short,
        _ => SnapshotError::Io(e),
    })
}

/// The version, and the header as it lies in the file. Leaves `from` at the zlib stream.
fn read_header(from: &mut impl Read) -> Result<(u16, Vec<u8>), SnapshotError> {
    let mut start = [0; START];
    fill(from, &mut start, SnapshotError::NotASnapshot)?;
    if start[..8] != MAGIC {
        return Err(SnapshotError::NotASnapshot);
    }
    let version = u16::from_le_bytes([start[8], start[9]]);
    match version {
        VERSION_1 | VERSION => {}
        0 => return Err(SnapshotError::Damaged),
        newer => return Err(SnapshotError::NewerVersion(newer)),
    }
    let len = u32::from_le_bytes([start[10], start[11], start[12], start[13]]) as usize;
    if len > MAX_HEADER {
        return Err(SnapshotError::Damaged);
    }
    let mut header = vec![0; len];
    fill(from, &mut header, SnapshotError::Damaged)?;
    Ok((version, header))
}

/// Reads only the beginning of the file, for lists. Whether the rest is
/// intact shows when the whole is read.
pub fn read_info(from: &mut impl Read) -> Result<SnapshotInfo, SnapshotError> {
    let (version, header) = read_header(from)?;
    parse_header(version, &header)
}

impl Snapshot {
    /// Refuses, with `InvalidInput`, what [`Snapshot::read`] would refuse.
    pub fn write(&self, to: &mut impl Write) -> io::Result<()> {
        let too_big = || io::Error::new(io::ErrorKind::InvalidInput, "too large for a Snapshot");
        let header = header(&self.info);
        if header.len() > MAX_HEADER || self.entries.len() > MAX_ENTRIES {
            return Err(too_big());
        }
        let mut body = Vec::with_capacity(header.len() + self.entries.len() * 8);
        body.extend_from_slice(&header);
        self.put_entry(&mut body, 0);
        for (i, e) in self.entries.iter().enumerate() {
            if e.flags & FOLDER != 0 {
                put(&mut body, u64::from(e.child_count));
                for child in self.children(i as u32) {
                    self.put_entry(&mut body, child);
                }
            }
        }
        let packed = compress_to_vec_zlib(&body, PACKING);
        let size = START + header.len() + packed.len();
        if size > MAX_FILE || body.len() > most_unpacked(packed.len()) {
            return Err(too_big());
        }
        to.write_all(&MAGIC)?;
        to.write_all(&VERSION.to_le_bytes())?;
        to.write_all(&(header.len() as u32).to_le_bytes())?;
        to.write_all(&header)?;
        to.write_all(&packed)
    }

    fn put_entry(&self, out: &mut Vec<u8>, entry: u32) {
        let e = &self.entries[entry as usize];
        out.push(e.flags);
        put(out, e.allocated);
        let name = self.name(entry);
        put(out, name.len() as u64);
        out.extend(name.iter().flat_map(|u| u.to_le_bytes()));
    }

    pub fn read(bytes: &[u8]) -> Result<Self, SnapshotError> {
        if bytes.len() > MAX_FILE {
            return Err(SnapshotError::TooBig);
        }
        let mut rest = bytes;
        let (version, header) = read_header(&mut rest)?;
        let info = parse_header(version, &header)?;
        let body = decompress_to_vec_zlib_with_limit(rest, most_unpacked(rest.len())).map_err(
            |e| match e.status {
                TINFLStatus::HasMoreOutput => SnapshotError::TooBig,
                _ => SnapshotError::Damaged,
            },
        )?;
        let mut input = Input(&body);
        if input.bytes(header.len())? != header {
            return Err(SnapshotError::Damaged);
        }
        let mut snapshot = Snapshot {
            info,
            entries: Vec::new(),
            names: Vec::new(),
        };
        snapshot.take_entry(&mut input)?;
        let root = &snapshot.entries[0];
        // Changes are signed, so the whole must fit into an `i64`. No entry
        // is larger than the root.
        if root.flags & FOLDER == 0
            || root.allocated != snapshot.info.allocated
            || i64::try_from(root.allocated).is_err()
        {
            return Err(SnapshotError::Damaged);
        }
        let mut head = 0;
        while head < snapshot.entries.len() {
            let first_child = snapshot.entries.len();
            if snapshot.entries[head].flags & FOLDER != 0 {
                let mut left = snapshot.entries[head].allocated;
                let count = input.length()?;
                for _ in 0..count {
                    let size = snapshot.take_entry(&mut input)?;
                    left = left.checked_sub(size).ok_or(SnapshotError::Damaged)?;
                }
            }
            let end = snapshot.entries.len();
            let entry = &mut snapshot.entries[head];
            entry.first_child = first_child as u32;
            entry.child_count = (end - first_child) as u32;
            head += 1;
        }
        if !input.0.is_empty() {
            return Err(SnapshotError::Damaged);
        }
        snapshot.entries.shrink_to_fit();
        snapshot.names.shrink_to_fit();
        Ok(snapshot)
    }

    /// Appends the next entry, still without children, and gives its size.
    fn take_entry(&mut self, input: &mut Input) -> Result<u64, SnapshotError> {
        if self.entries.len() == MAX_ENTRIES {
            return Err(SnapshotError::TooBig);
        }
        let flags = input.byte()?;
        let allocated = input.number()?;
        let units = input.length()?;
        let known = flags & !(FOLDER | DENIED | EXTRA_LINK) == 0;
        let link = flags & EXTRA_LINK != 0;
        if !known || units > MAX_NAME || link && (allocated != 0 || flags & FOLDER != 0) {
            return Err(SnapshotError::Damaged);
        }
        let name = input.bytes(units * 2)?;
        self.entries.push(Entry {
            allocated,
            first_child: 0,
            child_count: 0,
            name_start: self.names.len() as u32,
            name_len: units as u16,
            flags,
        });
        self.names.extend(
            name.chunks_exact(2)
                .map(|c| u16::from_le_bytes([c[0], c[1]])),
        );
        Ok(allocated)
    }
}

#[cfg(test)]
mod tests {
    use super::super::testing::*;
    use super::*;
    use crate::tree::{NodeFlags, Sizes, TreeBuilder};
    use crate::view::testing::{Rng, tree, u};

    fn packed(s: &Snapshot) -> Vec<u8> {
        let mut out = Vec::new();
        s.write(&mut out).unwrap();
        out
    }

    /// A file with any header and body, right checksum included.
    fn file(header: &[u8], body: &[u8]) -> Vec<u8> {
        let mut out = MAGIC.to_vec();
        out.extend(VERSION.to_le_bytes());
        out.extend((header.len() as u32).to_le_bytes());
        out.extend(header);
        out.extend(compress_to_vec_zlib(&[header, body].concat(), 9));
        out
    }

    fn small() -> Snapshot {
        snapshot(&tree(&[
            ("Users\\ä\\film.mkv", 700 * MIB),
            ("Users\\ä\\note.txt", 10),
            ("Windows\\x.dll", 2 * MIB),
            ("empty\\", 0),
        ]))
    }

    /// Written by 0.5.0.
    const V1: &str = "5348534e41500d0a010033000000cdd7d29101044e54465303433a5c08446174656e\
        20c3a40080209bcb82d80100808080c203808080f403808080de028080c0037801258c3d0e01511485bf7b9f\
        496619b3020b987644a941a7513c89f8893091e86eec40adb510a1148d86ea55966001ee509c2fe7245fcefd\
        f93848ab37e8f643558ef2ceb88ecbe27ac28ae36dff12ccec121c9f0649cdce417c26d58a12fdf76cc886c8\
        da296491052b6a7688fc547983344f49f30953e62eb43d33b67c01341d2742";

    fn version_1() -> (Vec<u8>, Snapshot) {
        let byte = |i| u8::from_str_radix(&V1[i..i + 2], 16).unwrap();
        let mut s = snapshot(&tree(&[("Users\\ä\\film.mkv", 700 * MIB), ("empty\\", 0)]));
        s.info.parts.clear();
        ((0..V1.len()).step_by(2).map(byte).collect(), s)
    }

    fn both_versions() -> [(Vec<u8>, Snapshot); 2] {
        [(packed(&small()), small()), version_1()]
    }

    #[test]
    fn version_1_is_still_read() {
        let (bytes, s) = version_1();
        assert_eq!(bytes[8], 1);
        assert_eq!(Snapshot::read(&bytes).unwrap(), s);
        assert_eq!(read_info(&mut &bytes[..]).unwrap(), s.info);
        // It is written as version 2, without any part.
        let again = packed(&s);
        assert_eq!(again[8], 2);
        assert_eq!(Snapshot::read(&again).unwrap(), s);
    }

    fn with_parts(parts: Vec<Part>) -> Vec<u8> {
        header(&SnapshotInfo { parts, ..info() })
    }

    #[test]
    fn parts_round_trip() {
        let parts: Vec<Part> = KINDS
            .iter()
            .enumerate()
            .map(|(i, &kind)| Part {
                kind,
                bytes: u64::MAX >> (7 * i),
                sureness: SURENESS[i % 3],
            })
            .collect();
        let back = parse_header(VERSION, &with_parts(parts.clone())).unwrap();
        assert_eq!(back.parts, parts);
    }

    #[test]
    fn an_unknown_part_is_damaged() {
        let part = Part {
            kind: PartKind::ShadowCopies,
            bytes: 5,
            sureness: Sureness::About,
        };
        let good = with_parts(vec![part]);
        assert!(parse_header(VERSION, &good).is_ok());
        // Kind, sureness and size are the last three bytes.
        for from_end in [3, 2] {
            let mut bad = good.clone();
            let at = bad.len() - from_end;
            bad[at] += 1;
            let e = parse_header(VERSION, &bad);
            assert!(matches!(e, Err(SnapshotError::Damaged)), "{e:?}");
        }
        // The same kind twice.
        let e = parse_header(VERSION, &with_parts(vec![part, part]));
        assert!(matches!(e, Err(SnapshotError::Damaged)), "{e:?}");
        // Version 1 has none.
        let e = parse_header(VERSION_1, &good);
        assert!(matches!(e, Err(SnapshotError::Damaged)), "{e:?}");
    }

    #[test]
    fn many_parts_are_refused() {
        let mut head = with_parts(Vec::new());
        head.pop();
        for count in [33, u64::MAX] {
            let mut bad = head.clone();
            put(&mut bad, count);
            bad.extend([0; 200]);
            let e = parse_header(VERSION, &bad);
            assert!(matches!(e, Err(SnapshotError::Damaged)), "{e:?}");
        }
    }

    #[test]
    fn round_trip_keeps_folders_and_large_files() {
        let s = small();
        let back = Snapshot::read(&packed(&s)).unwrap();
        assert_eq!(back, s);
        let size = |p| entry(&back, p).map(|e| back.entries[e as usize].allocated);
        assert_eq!(size("Users\\ä"), Some(700 * MIB + 10));
        assert_eq!(size("Users\\ä\\film.mkv"), Some(700 * MIB));
        assert_eq!(size("Users\\ä\\note.txt"), None);
        assert_eq!(size("empty"), Some(0));
    }

    #[test]
    fn odd_names_survive() {
        // Half a surrogate pair is allowed on NTFS, and is not Unicode.
        let names = [vec![0xD800], vec![0xDC00, 0x41, 0xD800], vec![0x78; 255]];
        let mut b = TreeBuilder::new(0, &u("C:"));
        for (i, name) in names.iter().enumerate() {
            b.push_dir(i as u64 + 1, 0, name, 0, NodeFlags::empty());
        }
        let s = Snapshot::read(&packed(&snapshot(&b.build()))).unwrap();
        for name in &names {
            assert!(s.children(0).any(|c| s.name(c) == name), "{name:?}");
        }
    }

    #[test]
    fn empty_volume_round_trips() {
        let s = snapshot(&TreeBuilder::new(0, &u("E:")).build());
        assert_eq!(s.len(), 1);
        assert_eq!(Snapshot::read(&packed(&s)).unwrap(), s);
    }

    #[test]
    fn random_trees_round_trip() {
        let mut rng = Rng(11);
        for n in [1, 5, 60, 900, 4000] {
            let s = snapshot(&mixed_tree(&mut rng, n));
            assert_eq!(Snapshot::read(&packed(&s)).unwrap(), s, "{n}");
        }
    }

    #[test]
    fn every_cut_is_refused() {
        for (whole, _) in both_versions() {
            for n in 0..whole.len() {
                let e = Snapshot::read(&whole[..n]);
                assert!(e.is_err(), "cut at {n}");
                let _ = read_info(&mut &whole[..n]);
            }
        }
    }

    #[test]
    fn every_flipped_byte_is_refused_or_harmless() {
        for (whole, s) in both_versions() {
            for at in 0..whole.len() {
                for bit in 0..8 {
                    let mut bad = whole.clone();
                    bad[at] ^= 1 << bit;
                    if let Ok(back) = Snapshot::read(&bad) {
                        assert_eq!(back, s, "byte {at}, bit {bit}");
                    }
                    let _ = read_info(&mut &bad[..]);
                }
            }
        }
    }

    /// The checksum is right in all of these, as in a file made on purpose.
    #[test]
    fn lies_are_refused() {
        let head = |allocated| {
            header(&SnapshotInfo {
                allocated,
                ..info()
            })
        };
        let folder = |size: u64, children: u64| {
            let mut out = vec![FOLDER];
            put(&mut out, size);
            put(&mut out, 0);
            put(&mut out, children);
            out
        };
        let refused = |allocated: u64, body: Vec<u8>| {
            let e = Snapshot::read(&file(&head(allocated), &body));
            assert!(matches!(e, Err(SnapshotError::Damaged)), "{e:?}");
        };
        assert!(Snapshot::read(&file(&head(5), &folder(5, 0))).is_ok());
        // Children that aren't there, however many.
        refused(5, folder(5, 1));
        refused(5, folder(5, u64::MAX));
        // Another total than the header has, and one that has no sign bit left.
        refused(6, folder(5, 0));
        refused(u64::MAX, folder(u64::MAX, 0));
        // A child larger than its folder.
        refused(5, [folder(5, 1), vec![0, 6, 0]].concat());
        // A further link with a size, an unknown flag, a name without an end.
        refused(5, [folder(5, 1), vec![EXTRA_LINK, 1, 0]].concat());
        refused(5, [folder(5, 1), vec![0x80, 1, 0]].concat());
        refused(5, [folder(5, 1), vec![0, 1, 9, 0]].concat());
        // Something after the last entry, a root that is a file, nothing.
        refused(5, [folder(5, 0), vec![0]].concat());
        refused(5, vec![0, 5, 0]);
        refused(5, Vec::new());
        // A number that never ends.
        refused(5, [vec![FOLDER], vec![0xFF; 20]].concat());
    }

    #[test]
    fn a_small_file_cannot_ask_for_much_memory() {
        let head = header(&info());
        // 100 MiB of nothing packs to about 100 KiB.
        let bomb = file(&head, &vec![0; 100 << 20]);
        assert!(bomb.len() < 1 << 20);
        assert!(matches!(Snapshot::read(&bomb), Err(SnapshotError::TooBig)));
        // A header that claims to be huge isn't read into a buffer that size.
        let mut long = file(&head, &[]);
        long[10..14].copy_from_slice(&u32::MAX.to_le_bytes());
        assert!(matches!(Snapshot::read(&long), Err(SnapshotError::Damaged)));
    }

    #[test]
    fn what_cannot_be_read_back_is_not_written() {
        // Folders without a name pack far better than any real Volume.
        let mut b = TreeBuilder::new(0, &u("C:"));
        for i in 1..=400_000 {
            b.push_dir(i, 0, &[], 0, NodeFlags::empty());
        }
        let mut out = Vec::new();
        match snapshot(&b.build()).write(&mut out) {
            Ok(()) => assert!(Snapshot::read(&out).is_ok()),
            Err(e) => {
                assert_eq!(e.kind(), io::ErrorKind::InvalidInput);
                assert!(out.is_empty());
            }
        }
    }

    #[test]
    fn newer_version_says_so() {
        let mut bytes = packed(&small());
        bytes[8..10].copy_from_slice(&7u16.to_le_bytes());
        for e in [
            Snapshot::read(&bytes).err(),
            read_info(&mut &bytes[..]).err(),
        ] {
            assert!(matches!(e, Some(SnapshotError::NewerVersion(7))), "{e:?}");
        }
    }

    #[test]
    fn other_files_are_no_snapshots() {
        for bytes in [&b""[..], b"SHSNAP", b"a text that is long enough"] {
            let e = Snapshot::read(bytes);
            assert!(matches!(e, Err(SnapshotError::NotASnapshot)), "{e:?}");
        }
    }

    #[test]
    fn info_is_read_without_the_body() {
        let s = small();
        let bytes = packed(&s);
        let len = START + header(&s.info).len();
        assert_eq!(read_info(&mut &bytes[..len]).unwrap(), s.info);
    }

    #[test]
    fn failed_writes_are_told() {
        struct Full;
        impl Write for Full {
            fn write(&mut self, _: &[u8]) -> io::Result<usize> {
                Err(io::Error::from(io::ErrorKind::StorageFull))
            }
            fn flush(&mut self) -> io::Result<()> {
                Ok(())
            }
        }
        let e = small().write(&mut Full).unwrap_err();
        assert_eq!(e.kind(), io::ErrorKind::StorageFull);
    }

    #[test]
    fn deep_trees_do_not_overflow() {
        let mut b = TreeBuilder::new(0, &u("C:"));
        for i in 0..50_000 {
            b.push_dir(i + 1, i, &u("d"), 0, NodeFlags::empty());
        }
        let sizes = Sizes {
            allocated: 3 * MIB,
            logical: 0,
        };
        b.push_file(50_000, &u("f"), sizes, 0, NodeFlags::empty(), None);
        let s = snapshot(&b.build());
        assert_eq!(Snapshot::read(&packed(&s)).unwrap(), s);
    }
}
