//! Locating the MFT and the reader → workers → builder pipeline. Windows only.

use std::io;
use std::sync::mpsc::{Receiver, Sender, SyncSender, channel, sync_channel};

use rayon::iter::{ParallelBridge, ParallelIterator};

use super::io::{AlignedBuf, Volume};
use super::layout::{
    CHUNK_BYTES, Extent, OwnedAttrList, attr_list_len, join_extents, mft_data_info, mft_extent,
    presize, runs_bytes, validate_geometry,
};
use super::records::{Assembler, Parsed, Stats, parse_record};
use crate::ntfs::{BootSector, Run, apply_fixups, parse_attribute_list};
use crate::scan::breakdown::Found;
use crate::scan::{CancelToken, ScanError, ScanProgress};
use crate::tree::Tree;
use crate::volume::VolumeInfo;

const IN_FLIGHT: usize = 8;
const TYPE_DATA: u32 = 0x80;
/// Enough for the boot sector on 512-byte and 4 KiB sector disks.
const BOOT_READ: usize = 4096;

fn invalid(msg: String) -> ScanError {
    ScanError::Io(io::Error::new(io::ErrorKind::InvalidData, msg))
}

/// Reads the MFT of an NTFS volume and builds its Tree. Needs elevation.
/// The root is record 5, named like `volume.root` without its trailing `\`.
pub fn mft_scan(
    volume: &VolumeInfo,
    progress: &ScanProgress,
    cancel: &CancelToken,
) -> Result<Tree, ScanError> {
    mft_scan_with_stats(volume, progress, cancel).map(|(tree, ..)| tree)
}

/// [`mft_scan`] plus counters of skipped or damaged records, and the space
/// that is in no file.
pub(crate) fn mft_scan_with_stats(
    volume: &VolumeInfo,
    progress: &ScanProgress,
    cancel: &CancelToken,
) -> Result<(Tree, Stats, Found), ScanError> {
    if !volume.is_ntfs() {
        return Err(ScanError::NotNtfs);
    }
    if cancel.is_cancelled() {
        return Err(ScanError::Cancelled);
    }
    let mut vol = Volume::open(&volume.root)?;
    let mut sector0 = AlignedBuf::new(BOOT_READ, BOOT_READ);
    vol.read_at(0, sector0.as_mut_slice())?;
    let boot = BootSector::parse(sector0.as_slice())
        .map_err(|e| invalid(format!("NTFS boot sector: {e}")))?;
    validate_geometry(&boot)?;
    vol.sector = u64::from(boot.bytes_per_sector);

    let geo = Geometry {
        cluster: u64::from(boot.bytes_per_cluster),
        record: u64::from(boot.file_record_size),
        total_clusters: boot.total_clusters(),
    };
    let (runs, real_size) = locate_mft(&vol, &boot, geo)?;
    let extent = mft_extent(
        real_size,
        runs_bytes(&runs, geo.cluster),
        geo.record,
        vol.sector,
        volume.total_bytes,
    );

    let root_name: Vec<u16> = volume.root.trim_end_matches('\\').encode_utf16().collect();
    progress.start(extent.record_count);
    let (entries, name_units) = presize(extent.record_count);
    let mut asm = Assembler::new(&root_name, entries, name_units, geo.cluster);

    let (chunk_tx, chunk_rx) = sync_channel::<Chunk>(IN_FLIGHT);
    let (out_tx, out_rx) = sync_channel::<ChunkOut>(IN_FLIGHT);
    let (recycle_tx, recycle_rx) = channel::<AlignedBuf>();

    let read_result = std::thread::scope(|s| {
        let vol = &vol;
        let runs = &runs;
        let reader =
            s.spawn(move || read_chunks(vol, runs, geo, extent, chunk_tx, recycle_rx, cancel));
        s.spawn(move || parse_chunks(chunk_rx, out_tx, recycle_tx, geo, extent, cancel));
        for out in out_rx {
            if cancel.is_cancelled() {
                continue;
            }
            let mut bytes = 0u64;
            let entries = out.parsed.len() as u64;
            for p in out.parsed {
                bytes += asm.add(p);
            }
            progress.add(entries, bytes);
            progress.advance(out.records);
        }
        match reader.join() {
            Ok(r) => r,
            Err(panic) => std::panic::resume_unwind(panic),
        }
    });
    if cancel.is_cancelled() {
        return Err(ScanError::Cancelled);
    }
    read_result?;
    progress.building();
    Ok(asm.finish())
}

#[derive(Clone, Copy)]
struct Geometry {
    cluster: u64,
    record: u64,
    total_clusters: u64,
}

/// `$MFT`'s full runlist and real size, following its `$ATTRIBUTE_LIST`
/// into extension records when the MFT is too fragmented for record 0.
fn locate_mft(
    vol: &Volume,
    boot: &BootSector,
    geo: Geometry,
) -> Result<(Vec<Run>, u64), ScanError> {
    // Until the full runlist is known, record 0 is reached through the boot
    // sector's MFT cluster.
    let bootstrap = [Run {
        lcn: Some(boot.mft_lcn),
        clusters: geo.record.div_ceil(geo.cluster),
    }];
    let rec0 = read_record(vol, &bootstrap, geo, 0)?;
    let info0 = mft_data_info(&rec0, 0)?;
    let real_size = info0
        .real_size
        .ok_or_else(|| invalid("$MFT has no unnamed $DATA".into()))?;
    let mut extents = info0.extents;
    if let Some(list) = info0.list {
        // Extension records are located through the extents record 0 holds.
        let base_runs = join_extents(extents.clone())?;
        let bytes = match list {
            OwnedAttrList::Resident(b) => b,
            OwnedAttrList::NonResident { runs, real_size } => {
                let len = attr_list_len(real_size, runs_bytes(&runs, geo.cluster))?;
                vol.read_stream_range(&runs, geo.cluster, 0, len)?
            }
        };
        let entries = parse_attribute_list(&bytes)
            .map_err(|e| invalid(format!("$MFT attribute list: {e}")))?;
        let mut ext_records: Vec<u64> = entries
            .iter()
            .filter(|e| e.attr_type == TYPE_DATA && e.record != 0)
            .map(|e| e.record)
            .collect();
        ext_records.sort_unstable();
        ext_records.dedup();
        for n in ext_records {
            let rec = read_record(vol, &base_runs, geo, n)?;
            extents.extend(mft_data_info(&rec, n)?.extents);
        }
    }
    Ok((join_extents(extents)?, real_size))
}

/// Reads and fixes up one MFT record through `runs`.
fn read_record(vol: &Volume, runs: &[Run], geo: Geometry, n: u64) -> Result<Vec<u8>, ScanError> {
    let start = n
        .checked_mul(geo.record)
        .ok_or_else(|| invalid(format!("$MFT record {n} out of range")))?;
    let mut rec = vol.read_stream_range(runs, geo.cluster, start, geo.record)?;
    apply_fixups(&mut rec).map_err(|e| invalid(format!("$MFT record {n}: {e}")))?;
    Ok(rec)
}

struct Chunk {
    buf: AlignedBuf,
    /// Bytes of `buf` that hold MFT data.
    len: usize,
    first_record: u64,
}

struct ChunkOut {
    records: u64,
    parsed: Vec<Parsed>,
}

/// Reader thread: walks the MFT stream in chunk-sized pieces.
fn read_chunks(
    vol: &Volume,
    runs: &[Run],
    geo: Geometry,
    extent: Extent,
    tx: SyncSender<Chunk>,
    recycled: Receiver<AlignedBuf>,
    cancel: &CancelToken,
) -> io::Result<()> {
    let mut start = 0u64;
    while start < extent.stream_end {
        if cancel.is_cancelled() {
            return Ok(());
        }
        let len = CHUNK_BYTES.min(extent.stream_end - start) as usize;
        let mut buf = recycled
            .try_recv()
            .unwrap_or_else(|_| AlignedBuf::new(CHUNK_BYTES as usize, vol.sector as usize));
        vol.read_stream(runs, geo.cluster, start, &mut buf.as_mut_slice()[..len])?;
        let chunk = Chunk {
            buf,
            len,
            first_record: start / geo.record,
        };
        if tx.send(chunk).is_err() {
            return Ok(());
        }
        start += len as u64;
    }
    Ok(())
}

/// Worker side: parses chunks on the rayon pool, in any order.
fn parse_chunks(
    rx: Receiver<Chunk>,
    out: SyncSender<ChunkOut>,
    recycle: Sender<AlignedBuf>,
    geo: Geometry,
    extent: Extent,
    cancel: &CancelToken,
) {
    rx.into_iter()
        .par_bridge()
        .for_each_with((out, recycle), |(out, recycle), mut chunk| {
            let record = geo.record as usize;
            let in_chunk = (chunk.len / record) as u64;
            let records = in_chunk.min(extent.record_count.saturating_sub(chunk.first_record));
            let mut parsed = Vec::new();
            if !cancel.is_cancelled() {
                parsed.reserve(records as usize);
                let data = &mut chunk.buf.as_mut_slice()[..chunk.len];
                for (i, raw) in data
                    .chunks_exact_mut(record)
                    .take(records as usize)
                    .enumerate()
                {
                    let p = parse_record(raw, chunk.first_record + i as u64, geo.total_clusters);
                    if !matches!(p, Parsed::Unused) {
                        parsed.push(p);
                    }
                }
            }
            let _ = recycle.send(chunk.buf);
            let _ = out.send(ChunkOut { records, parsed });
        });
}
