//! Where the MFT lives: boot geometry checks, `$MFT`'s own runlist, and
//! mapping byte ranges of the MFT stream to volume offsets. Pure, host-tested.

use std::io;

use crate::ntfs::{AttrListSource, Attribute, BootSector, FileRecord, Run};

/// Bytes handed to a worker at a time.
pub(crate) const CHUNK_BYTES: u64 = 4 << 20;

fn invalid(msg: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, msg.to_string())
}

/// Rejects geometry the reader cannot work with safely.
pub(crate) fn validate_geometry(b: &BootSector) -> io::Result<()> {
    let bps = u32::from(b.bytes_per_sector);
    if !bps.is_power_of_two() || bps < 256 {
        return Err(invalid("NTFS boot sector: bad bytes per sector"));
    }
    let frs = b.file_record_size;
    if !frs.is_power_of_two() || !(512..=64 * 1024).contains(&frs) {
        return Err(invalid("NTFS boot sector: bad file record size"));
    }
    if b.bytes_per_cluster == 0 {
        return Err(invalid("NTFS boot sector: bad cluster size"));
    }
    Ok(())
}

pub(crate) const fn round_up(x: u64, align: u64) -> u64 {
    x.div_ceil(align) * align
}

/// A piece of a stream range: a volume byte offset (None = sparse, reads as
/// zeros) and a length.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Segment {
    pub volume_offset: Option<u64>,
    pub len: u64,
}

/// Maps `[start, start + len)` of a stream to volume extents. `None` when the
/// range runs past the runlist or offsets overflow.
pub(crate) fn map_range(runs: &[Run], cluster: u64, start: u64, len: u64) -> Option<Vec<Segment>> {
    let end = start.checked_add(len)?;
    let mut out = Vec::new();
    let mut run_start = 0u64; // stream offset of the current run
    let mut pos = start;
    for r in runs {
        if pos >= end {
            break;
        }
        let run_len = r.clusters.checked_mul(cluster)?;
        let run_end = run_start.checked_add(run_len)?;
        if pos < run_end {
            let take = run_end.min(end) - pos;
            let within = pos - run_start;
            let volume_offset = match r.lcn {
                Some(lcn) => Some(lcn.checked_mul(cluster)?.checked_add(within)?),
                None => None,
            };
            out.push(Segment {
                volume_offset,
                len: take,
            });
            pos += take;
        }
        run_start = run_end;
    }
    (pos == end).then_some(out)
}

/// Total bytes a runlist covers.
pub(crate) fn runs_bytes(runs: &[Run], cluster: u64) -> u64 {
    runs.iter()
        .map(|r| r.clusters.saturating_mul(cluster))
        .fold(0u64, u64::saturating_add)
}

/// Joins `$DATA` extents (`(starting_vcn, runs)`) into one runlist. The
/// extents must tile the stream from VCN 0 without gaps or overlap.
pub(crate) fn join_extents(mut extents: Vec<(u64, Vec<Run>)>) -> io::Result<Vec<Run>> {
    extents.sort_by_key(|e| e.0);
    extents.dedup_by_key(|e| e.0);
    let mut out = Vec::new();
    let mut next_vcn = 0u64;
    for (vcn, runs) in extents {
        if vcn != next_vcn {
            return Err(invalid("$MFT data extents do not line up"));
        }
        for r in runs {
            next_vcn = next_vcn
                .checked_add(r.clusters)
                .ok_or_else(|| invalid("$MFT runlist overflows"))?;
            out.push(r);
        }
    }
    Ok(out)
}

/// An `$ATTRIBUTE_LIST` value, owned.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum OwnedAttrList {
    Resident(Vec<u8>),
    NonResident { runs: Vec<Run>, real_size: u64 },
}

/// What `$MFT`'s record (or one of its extension records) says about the
/// unnamed `$DATA`.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub(crate) struct MftDataInfo {
    /// `(starting_vcn, runs)` of each unnamed non-resident `$DATA` extent.
    pub extents: Vec<(u64, Vec<Run>)>,
    /// Real size, from the extent with `starting_vcn == 0`.
    pub real_size: Option<u64>,
    pub list: Option<OwnedAttrList>,
}

/// Reads `$MFT`'s data extents from a fixed-up record. Strict: any parse
/// error is fatal, since the whole scan depends on it.
pub(crate) fn mft_data_info(record: &[u8], record_number: u64) -> io::Result<MftDataInfo> {
    let fr = FileRecord::parse(record, record_number)
        .map_err(|e| invalid(&format!("$MFT record {record_number}: {e}")))?
        .ok_or_else(|| invalid("$MFT record is not in use"))?;
    let mut info = MftDataInfo::default();
    for attr in fr.attributes() {
        match attr.map_err(|e| invalid(&format!("$MFT record {record_number}: {e}")))? {
            Attribute::Data(d) if !d.named && d.non_resident => {
                if d.starting_vcn == 0 {
                    info.real_size = Some(d.logical);
                }
                info.extents
                    .push((d.starting_vcn, d.runlist.unwrap_or_default()));
            }
            Attribute::AttributeList(src) => {
                info.list = Some(match src {
                    AttrListSource::Resident(b) => OwnedAttrList::Resident(b.to_vec()),
                    AttrListSource::NonResident { runs, real_size } => {
                        OwnedAttrList::NonResident { runs, real_size }
                    }
                });
            }
            _ => {}
        }
    }
    Ok(info)
}

/// The part of the MFT stream to read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Extent {
    /// Records `0..record_count` are parsed.
    pub record_count: u64,
    /// Bytes to read: records rounded up to a whole sector, within the runs.
    pub stream_end: u64,
}

/// What part of the MFT to read. `real_size` and the runs come from the
/// volume itself and are not trusted: the record count is also bounded by
/// the volume's size (`volume_bytes`, 0 when unknown), and nothing here
/// can overflow.
pub(crate) fn mft_extent(
    real_size: u64,
    runs_bytes: u64,
    record_size: u64,
    sector: u64,
    volume_bytes: u64,
) -> Extent {
    let mut bytes = real_size.min(runs_bytes);
    if volume_bytes > 0 {
        bytes = bytes.min(volume_bytes);
    }
    let record_count = bytes / record_size.max(1);
    // record_count * record_size <= bytes, so only the rounding can overflow.
    let records_bytes = record_count * record_size.max(1);
    let stream_end = records_bytes
        .div_ceil(sector.max(1))
        .saturating_mul(sector.max(1))
        .min(runs_bytes);
    Extent {
        record_count,
        stream_end,
    }
}

/// Records the Tree is sized for up front; bigger MFTs grow as they go.
pub(crate) const PRESIZE_MAX_RECORDS: u64 = 2_000_000;
/// Average name length guess, in UTF-16 units per record.
const NAME_UNITS_PER_RECORD: u64 = 12;

/// `(entries, name_units)` to reserve for `record_count` records.
pub(crate) fn presize(record_count: u64) -> (usize, usize) {
    let records = record_count.min(PRESIZE_MAX_RECORDS);
    let units = records
        .checked_mul(NAME_UNITS_PER_RECORD)
        .unwrap_or(PRESIZE_MAX_RECORDS * NAME_UNITS_PER_RECORD);
    (records as usize, units as usize)
}

/// Largest `$MFT` attribute list read; real ones are a few KiB.
pub(crate) const MAX_ATTR_LIST_BYTES: u64 = 1 << 20;

/// Checks a non-resident `$MFT` attribute list's claimed size against its
/// runs and [`MAX_ATTR_LIST_BYTES`] before anything is allocated for it.
pub(crate) fn attr_list_len(real_size: u64, runs_bytes: u64) -> io::Result<u64> {
    if real_size > runs_bytes.min(MAX_ATTR_LIST_BYTES) {
        return Err(invalid("$MFT attribute list size is implausible"));
    }
    Ok(real_size)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ntfs::test_support::*;

    fn boot(bps: u16, cluster: u32, frs: u32) -> BootSector {
        BootSector {
            bytes_per_sector: bps,
            bytes_per_cluster: cluster,
            mft_lcn: 4,
            file_record_size: frs,
            total_sectors: 1 << 20,
        }
    }

    fn run(lcn: Option<u64>, clusters: u64) -> Run {
        Run { lcn, clusters }
    }

    #[test]
    fn geometry_validation() {
        assert!(validate_geometry(&boot(512, 4096, 1024)).is_ok());
        assert!(validate_geometry(&boot(4096, 4096, 4096)).is_ok());
        assert!(validate_geometry(&boot(256, 256, 512)).is_ok());
        for bad in [
            boot(500, 4096, 1024),
            boot(128, 4096, 1024),
            boot(512, 4096, 256),
            boot(512, 4096, 1536),
            boot(512, 4096, 128 * 1024),
            boot(512, 0, 1024),
        ] {
            let e = validate_geometry(&bad).unwrap_err();
            assert_eq!(e.kind(), io::ErrorKind::InvalidData, "{bad:?}");
        }
    }

    #[test]
    fn map_range_splits_across_runs_and_holes() {
        let runs = [run(Some(10), 2), run(None, 1), run(Some(3), 4)];
        // Cluster 100 bytes: stream 0..200 at 1000, 200..300 sparse, 300..700 at 300.
        assert_eq!(
            map_range(&runs, 100, 150, 300).unwrap(),
            vec![
                Segment {
                    volume_offset: Some(1150),
                    len: 50
                },
                Segment {
                    volume_offset: None,
                    len: 100
                },
                Segment {
                    volume_offset: Some(300),
                    len: 150
                },
            ]
        );
        assert_eq!(
            map_range(&runs, 100, 0, 700)
                .unwrap()
                .iter()
                .map(|s| s.len)
                .sum::<u64>(),
            700
        );
        assert!(map_range(&runs, 100, 600, 101).is_none());
        assert!(map_range(&[run(Some(u64::MAX), 1)], 4096, 0, 1).is_none());
        assert_eq!(map_range(&runs, 100, 50, 0).unwrap(), vec![]);
    }

    #[test]
    fn join_extents_orders_and_checks_continuity() {
        let a = (0, vec![run(Some(100), 8)]);
        let b = (8, vec![run(Some(500), 2), run(Some(900), 6)]);
        let c = (16, vec![run(Some(50), 1)]);
        let joined = join_extents(vec![c.clone(), a.clone(), b.clone()]).unwrap();
        assert_eq!(joined.len(), 4);
        assert_eq!(joined[3], run(Some(50), 1));
        // Gap between extents.
        assert!(join_extents(vec![a.clone(), c.clone()]).is_err());
        // Must start at VCN 0.
        assert!(join_extents(vec![b]).is_err());
        // Duplicate extents (record 0 listed in its own attribute list).
        assert_eq!(join_extents(vec![a.clone(), a]).unwrap().len(), 1);
    }

    #[test]
    fn extent_stops_at_real_size_and_rounds_to_sectors() {
        let e = mft_extent(10 * 1024 + 100, 1 << 20, 1024, 4096, 1 << 40);
        assert_eq!(e.record_count, 10);
        assert_eq!(e.stream_end, 12 * 1024);
        // Runs shorter than real size bound both.
        let e = mft_extent(1 << 30, 8192, 1024, 512, 1 << 40);
        assert_eq!((e.record_count, e.stream_end), (8, 8192));
        assert_eq!(round_up(0, 512), 0);
    }

    #[test]
    fn absurd_mft_sizes_are_bounded_without_panics() {
        let huge = runs_bytes(&[run(Some(0), u64::MAX), run(Some(1), u64::MAX)], 4096);
        assert_eq!(huge, u64::MAX);
        // The volume's size bounds the record count.
        let e = mft_extent(u64::MAX, huge, 1024, 4096, 256 << 30);
        assert_eq!(e.record_count, (256 << 30) / 1024);
        assert_eq!(e.stream_end, 256 << 30);
        // Unknown volume size: still no overflow.
        let e = mft_extent(u64::MAX, u64::MAX, 1024, 4096, 0);
        assert_eq!(e.record_count, u64::MAX / 1024);
        assert!(e.stream_end >= e.record_count * 1024);
        let e = mft_extent(u64::MAX, u64::MAX, 4096, 4096, 0);
        assert_eq!(e.stream_end, u64::MAX / 4096 * 4096);
        // Presizing is capped whatever the count.
        assert_eq!(presize(u64::MAX), (2_000_000, 24_000_000));
        assert_eq!(presize(10), (10, 120));
        // Attribute lists: within the runs and at most 1 MiB.
        assert_eq!(attr_list_len(4000, 4096).unwrap(), 4000);
        for (real, runs) in [
            (u64::MAX, u64::MAX),
            (5000, 4096),
            ((1 << 20) + 1, u64::MAX),
        ] {
            let e = attr_list_len(real, runs).unwrap_err();
            assert_eq!(e.kind(), io::ErrorKind::InvalidData);
        }
    }

    #[test]
    fn mft_record_yields_extents_and_list() {
        let list = attr_list_entry(0x80, 0, 0, 0);
        let buf = build_record(
            0x01,
            0,
            &[
                resident_attr(0x20, "", &list),
                non_resident_attr(0x80, "", 0, 65536, 50_000, 0, &[0x11, 0x10, 0x20, 0]),
                non_resident_attr(0xB0, "", 0, 4096, 8, 0, &[0x11, 0x01, 0x30, 0]),
            ],
        );
        let info = mft_data_info(&buf, 0).unwrap();
        assert_eq!(info.real_size, Some(50_000));
        assert_eq!(info.extents, vec![(0, vec![run(Some(32), 16)])]);
        assert_eq!(info.list, Some(OwnedAttrList::Resident(list)));
    }

    #[test]
    fn mft_record_errors_are_fatal() {
        let mut buf = build_record(0x01, 0, &[resident_attr(0x80, "", &[1])]);
        buf[0x38 + 4..0x38 + 8].copy_from_slice(&0xFFFF_0000u32.to_le_bytes());
        assert!(mft_data_info(&buf, 0).is_err());
        assert!(mft_data_info(&build_record(0x00, 0, &[]), 0).is_err());
    }
}
