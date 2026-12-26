//! File record header, fixups and attribute iteration.

use super::attrs::{Attribute, parse_attribute};
use super::{NtfsError, record_number, slice, u16_at, u32_at, u64_at};

const FLAG_IN_USE: u16 = 0x01;
const FLAG_DIRECTORY: u16 = 0x02;
const END_MARKER: u32 = 0xFFFF_FFFF;
const MIN_HEADER: usize = 0x30;
const MIN_ATTR_HEADER: usize = 0x10;

/// NTFS protects every 512-byte block of a record, whatever the volume's
/// sector size.
const FIXUP_BLOCK: usize = 512;

/// Undoes the update sequence: checks that each 512-byte block ends with the
/// USN and restores the original bytes saved in the update sequence array.
pub fn apply_fixups(record: &mut [u8]) -> Result<(), NtfsError> {
    let usa_off = usize::from(u16_at(record, 4)?);
    let usa_count = usize::from(u16_at(record, 6)?);
    if usa_count < 2 {
        return Err(NtfsError::BadFixup);
    }
    if (usa_count - 1) * FIXUP_BLOCK != record.len() {
        return Err(NtfsError::BadFixup);
    }
    let usa = slice(record, usa_off, 2 * usa_count)?.to_vec();
    for i in 1..usa_count {
        let tail = i * FIXUP_BLOCK - 2;
        let tail_bytes = record.get_mut(tail..tail + 2).ok_or(NtfsError::Truncated)?;
        if tail_bytes != &usa[0..2] {
            return Err(NtfsError::BadFixup);
        }
        tail_bytes.copy_from_slice(&usa[2 * i..2 * i + 2]);
    }
    Ok(())
}

/// A parsed file record header over a buffer whose fixups are already applied.
#[derive(Debug, Clone, Copy)]
pub struct FileRecord<'a> {
    pub record_number: u64,
    pub in_use: bool,
    pub is_dir: bool,
    pub base_record: u64,
    /// Holds more of `base_record`, which for `$MFT` itself is 0.
    pub is_extension: bool,
    buf: &'a [u8],
    first_attr: usize,
}

impl<'a> FileRecord<'a> {
    /// `Ok(None)` for `BAAD`/zeroed records and records not in use.
    pub fn parse(buf: &'a [u8], record_number_: u64) -> Result<Option<Self>, NtfsError> {
        let sig = slice(buf, 0, 4)?;
        if sig == b"BAAD" || sig == [0u8; 4] {
            return Ok(None);
        }
        if sig != b"FILE" {
            return Err(NtfsError::BadSignature);
        }
        if buf.len() < MIN_HEADER {
            return Err(NtfsError::Truncated);
        }
        let first_attr = usize::from(u16_at(buf, 0x14)?);
        let flags = u16_at(buf, 0x16)?;
        if flags & FLAG_IN_USE == 0 {
            return Ok(None);
        }
        let base = u64_at(buf, 0x20)?;
        if first_attr >= buf.len() {
            return Err(NtfsError::Truncated);
        }
        Ok(Some(Self {
            record_number: record_number_,
            in_use: true,
            is_dir: flags & FLAG_DIRECTORY != 0,
            base_record: record_number(base),
            // `$MFT` is record 0, but its sequence number is not 0.
            is_extension: base != 0,
            buf,
            first_attr,
        }))
    }

    /// Iterates the record's attributes. After an error the iterator ends.
    pub fn attributes(&self) -> impl Iterator<Item = Result<Attribute<'a>, NtfsError>> + use<'a> {
        Attributes {
            buf: self.buf,
            pos: self.first_attr,
            done: false,
        }
    }
}

struct Attributes<'a> {
    buf: &'a [u8],
    pos: usize,
    done: bool,
}

impl<'a> Attributes<'a> {
    fn next_attr(&mut self) -> Result<Option<Attribute<'a>>, NtfsError> {
        let ty = u32_at(self.buf, self.pos)?;
        if ty == END_MARKER {
            return Ok(None);
        }
        let len = u32_at(self.buf, self.pos + 4)? as usize;
        if len < MIN_ATTR_HEADER {
            return Err(NtfsError::Truncated);
        }
        let attr = slice(self.buf, self.pos, len)?;
        self.pos += len;
        parse_attribute(ty, attr).map(Some)
    }
}

impl<'a> Iterator for Attributes<'a> {
    type Item = Result<Attribute<'a>, NtfsError>;

    fn next(&mut self) -> Option<Self::Item> {
        if self.done {
            return None;
        }
        match self.next_attr() {
            Ok(Some(a)) => Some(Ok(a)),
            Ok(None) => {
                self.done = true;
                None
            }
            Err(e) => {
                self.done = true;
                Some(Err(e))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ntfs::test_support::*;
    use crate::ntfs::{AttrListEntry, AttrListSource, Run, parse_attribute_list};

    #[test]
    fn fixups_restore_sector_ends() {
        let mut r = vec![0u8; 1024];
        r[4..6].copy_from_slice(&0x30u16.to_le_bytes());
        r[6..8].copy_from_slice(&3u16.to_le_bytes());
        r[0x30..0x32].copy_from_slice(&0x0102u16.to_le_bytes());
        r[0x32..0x34].copy_from_slice(&0xAAAAu16.to_le_bytes());
        r[0x34..0x36].copy_from_slice(&0xBBBBu16.to_le_bytes());
        r[510..512].copy_from_slice(&0x0102u16.to_le_bytes());
        r[1022..1024].copy_from_slice(&0x0102u16.to_le_bytes());
        apply_fixups(&mut r).unwrap();
        assert_eq!(&r[510..512], &[0xAA, 0xAA]);
        assert_eq!(&r[1022..1024], &[0xBB, 0xBB]);
    }

    #[test]
    fn fixups_detect_torn_write() {
        let mut r = vec![0u8; 1024];
        r[4..6].copy_from_slice(&0x30u16.to_le_bytes());
        r[6..8].copy_from_slice(&3u16.to_le_bytes());
        r[0x30..0x32].copy_from_slice(&0x0102u16.to_le_bytes());
        r[510..512].copy_from_slice(&0x0102u16.to_le_bytes());
        r[1022..1024].copy_from_slice(&0x7777u16.to_le_bytes());
        assert_eq!(apply_fixups(&mut r).unwrap_err(), NtfsError::BadFixup);
    }

    #[test]
    fn fixups_cover_a_4096_byte_record() {
        let mut r = vec![0u8; 4096];
        r[4..6].copy_from_slice(&0x30u16.to_le_bytes());
        r[6..8].copy_from_slice(&9u16.to_le_bytes());
        r[0x30..0x32].copy_from_slice(&0x0102u16.to_le_bytes());
        for i in 1..9usize {
            r[0x30 + 2 * i..0x32 + 2 * i].copy_from_slice(&[i as u8, 0xC0]);
            r[i * 512 - 2..i * 512].copy_from_slice(&0x0102u16.to_le_bytes());
        }
        apply_fixups(&mut r).unwrap();
        for i in 1..9usize {
            assert_eq!(&r[i * 512 - 2..i * 512], &[i as u8, 0xC0]);
        }
    }

    #[test]
    fn fixups_reject_count_that_mismatches_record_length() {
        let mut r = vec![0u8; 1024];
        r[4..6].copy_from_slice(&0x30u16.to_le_bytes());
        r[6..8].copy_from_slice(&9u16.to_le_bytes());
        assert_eq!(apply_fixups(&mut r).unwrap_err(), NtfsError::BadFixup);
        r[6..8].copy_from_slice(&1u16.to_le_bytes());
        assert_eq!(apply_fixups(&mut r).unwrap_err(), NtfsError::BadFixup);
    }

    #[test]
    fn attribute_list_tolerates_zero_padding_tail() {
        let mut list = attr_list_entry(0x80, 0, 9, 0);
        list.extend([0u8; 8]);
        assert_eq!(parse_attribute_list(&list).unwrap().len(), 1);
        list.extend([0u8; 24]);
        assert_eq!(parse_attribute_list(&list).unwrap().len(), 1);
    }

    #[test]
    fn fixups_with_bogus_header_do_not_panic() {
        let mut r = vec![0u8; 1024];
        r[4..6].copy_from_slice(&0xFFF0u16.to_le_bytes());
        r[6..8].copy_from_slice(&3u16.to_le_bytes());
        assert_eq!(apply_fixups(&mut r).unwrap_err(), NtfsError::Truncated);
        assert!(apply_fixups(&mut [0u8; 2]).is_err());
    }

    #[test]
    fn record_reads_name_sizes_and_time() {
        let buf = build_record(
            0x01,
            0,
            &[
                resident_attr(0x10, "", &std_info_value(133_000_000_000_000_000, 0x20)),
                resident_attr(0x30, "", &file_name_value(5, 1, "report.pdf")),
                non_resident_attr(0x80, "", 0, 8192, 5000, 0, &[0x11, 0x02, 0x10, 0x00]),
            ],
        );
        let rec = FileRecord::parse(&buf, 42).unwrap().unwrap();
        assert_eq!(rec.record_number, 42);
        assert!(rec.in_use);
        assert!(!rec.is_dir);
        let attrs: Vec<_> = rec.attributes().collect::<Result<_, _>>().unwrap();
        assert_eq!(attrs.len(), 3);
        match &attrs[0] {
            Attribute::StandardInfo(s) => {
                assert_eq!(s.modified, 133_000_000_000_000_000);
                assert_eq!(s.file_attributes, 0x20);
            }
            _ => panic!("expected StandardInfo"),
        }
        match &attrs[1] {
            Attribute::FileName(f) => {
                assert_eq!(f.parent_record, 5);
                assert_eq!(f.namespace, 1);
                assert_eq!(String::from_utf16(&f.name_utf16()).unwrap(), "report.pdf");
                assert!(!f.is_dos_only());
            }
            _ => panic!("expected FileName"),
        }
        match &attrs[2] {
            Attribute::Data(d) => {
                assert!(!d.named);
                assert!(d.non_resident);
                assert_eq!(d.logical, 5000);
                assert_eq!(d.allocated, 8192);
                assert_eq!(d.starting_vcn, 0);
                assert_eq!(
                    d.runlist.as_deref(),
                    Some(
                        &[Run {
                            lcn: Some(16),
                            clusters: 2
                        }][..]
                    )
                );
            }
            _ => panic!("expected Data"),
        }
    }

    #[test]
    fn compressed_data_uses_compressed_size() {
        let buf = build_record(
            0x01,
            0,
            &[non_resident_attr(
                0x80,
                "",
                0x0001,
                65536,
                60000,
                4096,
                &[0x11, 0x01, 0x10, 0],
            )],
        );
        let rec = FileRecord::parse(&buf, 1).unwrap().unwrap();
        let a = rec.attributes().next().unwrap().unwrap();
        match a {
            Attribute::Data(d) => assert_eq!(d.allocated, 4096),
            _ => panic!(),
        }
    }

    #[test]
    fn sparse_data_uses_compressed_size() {
        let buf = build_record(
            0x01,
            0,
            &[non_resident_attr(
                0x80,
                "",
                0x8000,
                65536,
                60000,
                8192,
                &[0x11, 0x01, 0x10, 0],
            )],
        );
        let rec = FileRecord::parse(&buf, 1).unwrap().unwrap();
        match rec.attributes().next().unwrap().unwrap() {
            Attribute::Data(d) => assert_eq!(d.allocated, 8192),
            _ => panic!(),
        }
    }

    #[test]
    fn resident_data_allocates_zero() {
        let buf = build_record(0x01, 0, &[resident_attr(0x80, "", &[7u8; 300])]);
        let rec = FileRecord::parse(&buf, 1).unwrap().unwrap();
        match rec.attributes().next().unwrap().unwrap() {
            Attribute::Data(d) => {
                assert_eq!(d.logical, 300);
                assert_eq!(d.allocated, 0);
                assert!(!d.non_resident);
                assert!(d.runlist.is_none());
            }
            _ => panic!(),
        }
    }

    #[test]
    fn named_data_stream_is_flagged() {
        let buf = build_record(
            0x01,
            0,
            &[resident_attr(0x80, "Zone.Identifier", &[1, 2, 3])],
        );
        let rec = FileRecord::parse(&buf, 1).unwrap().unwrap();
        match rec.attributes().next().unwrap().unwrap() {
            Attribute::Data(d) => {
                assert!(d.named);
                assert_eq!(d.name, Some("Zone.Identifier".encode_utf16().collect()));
            }
            _ => panic!(),
        }
    }

    #[test]
    fn non_resident_stream_name_is_read() {
        let buf = build_record(
            0x01,
            0,
            &[non_resident_attr(
                0x80,
                "WofCompressedData",
                0,
                8192,
                5000,
                0,
                &[0x11, 0x02, 0x10, 0],
            )],
        );
        let rec = FileRecord::parse(&buf, 1).unwrap().unwrap();
        match rec.attributes().next().unwrap().unwrap() {
            Attribute::Data(d) => {
                assert_eq!(d.name, Some("WofCompressedData".encode_utf16().collect()));
                assert_eq!(d.allocated, 8192);
            }
            _ => panic!(),
        }
    }

    #[test]
    fn stream_name_out_of_bounds_is_an_error() {
        let mut a = resident_attr(0x80, "x", &[1]);
        a[0x0A..0x0C].copy_from_slice(&0xFFF0u16.to_le_bytes());
        let buf = build_record(0x01, 0, &[a]);
        let rec = FileRecord::parse(&buf, 1).unwrap().unwrap();
        assert!(rec.attributes().next().unwrap().is_err());
    }

    #[test]
    fn file_name_carries_the_reparse_tag_of_reparse_points() {
        let mut v = file_name_value(5, 1, "w.bin");
        v[0x3C..0x40].copy_from_slice(&0x8000_0017u32.to_le_bytes());
        // Without the reparse attribute the field is an EA size: ignored.
        let buf = build_record(0x01, 0, &[resident_attr(0x30, "", &v)]);
        let rec = FileRecord::parse(&buf, 1).unwrap().unwrap();
        match rec.attributes().next().unwrap().unwrap() {
            Attribute::FileName(f) => assert_eq!(f.reparse_tag, None),
            _ => panic!(),
        }
        v[0x38..0x3C].copy_from_slice(&0x0400u32.to_le_bytes());
        let buf = build_record(0x01, 0, &[resident_attr(0x30, "", &v)]);
        let rec = FileRecord::parse(&buf, 1).unwrap().unwrap();
        match rec.attributes().next().unwrap().unwrap() {
            Attribute::FileName(f) => assert_eq!(f.reparse_tag, Some(0x8000_0017)),
            _ => panic!(),
        }
    }

    #[test]
    fn dos_only_names_are_detectable() {
        let buf = build_record(
            0x01,
            0,
            &[resident_attr(
                0x30,
                "",
                &file_name_value(5, 2, "REPORT~1.PDF"),
            )],
        );
        let rec = FileRecord::parse(&buf, 1).unwrap().unwrap();
        match rec.attributes().next().unwrap().unwrap() {
            Attribute::FileName(f) => assert!(f.is_dos_only()),
            _ => panic!(),
        }
    }

    #[test]
    fn attribute_list_parses_entries() {
        let mut list = attr_list_entry(0x80, 0, 0x0001_0000_0000_0010, 0);
        list.extend(attr_list_entry(0x30, 7, 99, 1));
        let entries = parse_attribute_list(&list).unwrap();
        assert_eq!(
            entries,
            vec![
                AttrListEntry {
                    attr_type: 0x80,
                    record: 0x10,
                    starting_vcn: 0
                },
                AttrListEntry {
                    attr_type: 0x30,
                    record: 99,
                    starting_vcn: 7
                },
            ]
        );
    }

    #[test]
    fn attribute_list_attribute_is_surfaced() {
        let list = attr_list_entry(0x80, 0, 9, 0);
        let buf = build_record(0x01, 0, &[resident_attr(0x20, "", &list)]);
        let rec = FileRecord::parse(&buf, 1).unwrap().unwrap();
        match rec.attributes().next().unwrap().unwrap() {
            Attribute::AttributeList(AttrListSource::Resident(b)) => assert_eq!(b, &list[..]),
            _ => panic!(),
        }
    }

    #[test]
    fn resident_reparse_point_yields_its_tag() {
        let mut value = 0xA000_0003u32.to_le_bytes().to_vec();
        value.extend([0u8; 12]);
        let buf = build_record(0x01, 0, &[resident_attr(0xC0, "", &value)]);
        let rec = FileRecord::parse(&buf, 1).unwrap().unwrap();
        assert_eq!(
            rec.attributes().next().unwrap().unwrap(),
            Attribute::ReparsePoint(0xA000_0003)
        );
        // Too short to hold a tag: an error, not a panic.
        let buf = build_record(0x01, 0, &[resident_attr(0xC0, "", &[1, 2])]);
        let rec = FileRecord::parse(&buf, 1).unwrap().unwrap();
        assert!(rec.attributes().next().unwrap().is_err());
    }

    #[test]
    fn directory_and_base_record() {
        let buf = build_record(0x03, 0x0005_0000_0000_0033, &[]);
        let rec = FileRecord::parse(&buf, 1).unwrap().unwrap();
        assert!(rec.is_dir);
        assert_eq!(rec.base_record, 0x33);
        assert_eq!(rec.attributes().count(), 0);
    }

    #[test]
    fn unused_record_is_none() {
        let buf = build_record(0x00, 0, &[]);
        assert!(FileRecord::parse(&buf, 1).unwrap().is_none());
    }

    #[test]
    fn baad_and_zeroed_records_are_none() {
        let mut buf = build_record(0x01, 0, &[]);
        buf[0..4].copy_from_slice(b"BAAD");
        assert!(FileRecord::parse(&buf, 1).unwrap().is_none());
        assert!(FileRecord::parse(&[0u8; 1024], 1).unwrap().is_none());
    }

    #[test]
    fn garbage_signature_is_an_error() {
        let mut buf = build_record(0x01, 0, &[]);
        buf[0..4].copy_from_slice(b"JUNK");
        assert_eq!(
            FileRecord::parse(&buf, 1).unwrap_err(),
            NtfsError::BadSignature
        );
        let mut buf = build_record(0x01, 0, &[]);
        buf.truncate(0x20);
        assert_eq!(
            FileRecord::parse(&buf, 1).unwrap_err(),
            NtfsError::Truncated
        );
        assert_eq!(
            FileRecord::parse(&buf[..2], 1).unwrap_err(),
            NtfsError::Truncated
        );
    }

    #[test]
    fn corrupt_attribute_lengths_yield_errors_not_panics() {
        let mut buf = build_record(0x01, 0, &[resident_attr(0x80, "", &[1, 2, 3])]);
        buf[0x38 + 4..0x38 + 8].copy_from_slice(&0xFFFF_0000u32.to_le_bytes());
        let rec = FileRecord::parse(&buf, 1).unwrap().unwrap();
        let mut it = rec.attributes();
        assert_eq!(it.next().unwrap().unwrap_err(), NtfsError::Truncated);
        assert!(it.next().is_none());
        // value offset pointing outside the attribute
        let mut buf = build_record(0x01, 0, &[resident_attr(0x80, "", &[1, 2, 3])]);
        buf[0x38 + 0x14..0x38 + 0x16].copy_from_slice(&0x7000u16.to_le_bytes());
        let rec = FileRecord::parse(&buf, 1).unwrap().unwrap();
        assert_eq!(
            rec.attributes().next().unwrap().unwrap_err(),
            NtfsError::Truncated
        );
    }
}
