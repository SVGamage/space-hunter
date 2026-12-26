//! What Windows says about the space of a Volume. None of it needs
//! administrator rights, and each question may be refused on its own: then
//! that part is missing.

use std::ffi::c_void;
use std::io;
use std::mem::size_of;
use std::ptr;

use windows_sys::Win32::Storage::FileSystem::{DISK_SPACE_INFORMATION, GetDiskSpaceInformationW};
use windows_sys::Win32::System::IO::DeviceIoControl;
use windows_sys::Win32::System::Ioctl::{
    FSCTL_GET_NTFS_VOLUME_DATA, FSCTL_QUERY_USN_JOURNAL, NTFS_VOLUME_DATA_BUFFER,
    USN_JOURNAL_DATA_V0,
};

use super::breakdown::SpaceFacts;
use crate::fs::{Handle, open_dir};
use crate::volume::{VolumeInfo, VolumeKind};

/// Asks about `volume`. Network Volumes are not asked: each question is a
/// round trip, and the answers would be about another PC.
pub(crate) fn space_facts(volume: &VolumeInfo) -> SpaceFacts {
    if volume.kind == VolumeKind::Network {
        return SpaceFacts::default();
    }
    let mut facts = disk_space(&volume.root)
        .map(|d| of_disk_space(&d))
        .unwrap_or_default();
    if volume.is_ntfs() {
        // Without any access, so that anyone may.
        let root: Vec<u16> = volume.root.encode_utf16().collect();
        if let Ok(root) = open_dir(&root, 0) {
            if let Ok(data) = ntfs_data(&root) {
                add_ntfs(&mut facts, &data);
            }
            facts.journal = journal(&root).ok().map(|j| journal_size(&j));
        }
    } else if volume.file_system.eq_ignore_ascii_case("exFAT") && volume.bytes_per_cluster > 0 {
        let cluster = u64::from(volume.bytes_per_cluster);
        facts.bitmap = Some(bitmap_size(volume.total_bytes / cluster, cluster));
    }
    facts
}

fn disk_space(root: &str) -> io::Result<DISK_SPACE_INFORMATION> {
    let root: Vec<u16> = root.encode_utf16().chain(Some(0)).collect();
    let mut info = DISK_SPACE_INFORMATION::default();
    // SAFETY: `root` is NUL terminated and `info` a valid out pointer.
    let hr = unsafe { GetDiskSpaceInformationW(root.as_ptr(), &mut info) };
    if hr < 0 {
        Err(io::Error::from_raw_os_error(hr))
    } else {
        Ok(info)
    }
}

/// Reserved Storage as far as it is still empty, and what else the file
/// system keeps free. Both count as used, though no file has them.
fn of_disk_space(d: &DISK_SPACE_INFORMATION) -> SpaceFacts {
    let unit = u64::from(d.SectorsPerAllocationUnit) * u64::from(d.BytesPerSector);
    let updates = d.VolumeStorageReserveAllocationUnits;
    let rest = d.TotalReservedAllocationUnits.saturating_sub(updates);
    SpaceFacts {
        update_reserve: Some(updates.saturating_mul(unit)),
        set_aside: Some(rest.saturating_mul(unit)),
        quota: d.CallerTotalAllocationUnits != d.ActualTotalAllocationUnits,
        ..SpaceFacts::default()
    }
}

fn add_ntfs(facts: &mut SpaceFacts, d: &NTFS_VOLUME_DATA_BUFFER) {
    let cluster = u64::from(d.BytesPerCluster);
    if cluster == 0 {
        return;
    }
    facts.cluster = Some(cluster);
    facts.record = Some(u64::from(d.BytesPerFileRecordSegment));
    facts.file_table = u64::try_from(d.MftValidDataLength).ok();
    let clusters = u64::try_from(d.TotalClusters).ok();
    facts.bitmap = clusters.map(|n| bitmap_size(n, cluster));
}

/// One bit for each cluster, in whole clusters.
fn bitmap_size(clusters: u64, cluster: u64) -> u64 {
    clusters
        .div_ceil(8)
        .checked_next_multiple_of(cluster)
        .unwrap_or(0)
}

/// What the journal holds. Its oldest part is given back in steps of
/// `AllocationDelta`, so this is about what it takes.
fn journal_size(j: &USN_JOURNAL_DATA_V0) -> u64 {
    let holds = u64::try_from(j.NextUsn.saturating_sub(j.FirstUsn)).unwrap_or(0);
    let step = j.AllocationDelta.max(1);
    holds.checked_next_multiple_of(step).unwrap_or(holds)
}

fn ntfs_data(root: &Handle) -> io::Result<NTFS_VOLUME_DATA_BUFFER> {
    let mut out = NTFS_VOLUME_DATA_BUFFER::default();
    ask(root, FSCTL_GET_NTFS_VOLUME_DATA, &mut out)?;
    Ok(out)
}

/// An error if there is no journal.
fn journal(root: &Handle) -> io::Result<USN_JOURNAL_DATA_V0> {
    let mut out = USN_JOURNAL_DATA_V0::default();
    ask(root, FSCTL_QUERY_USN_JOURNAL, &mut out)?;
    Ok(out)
}

/// `T` has to be the plain structure that `code` fills in.
fn ask<T>(root: &Handle, code: u32, out: &mut T) -> io::Result<()> {
    let mut got = 0u32;
    // SAFETY: the handle is open and synchronous; `out` is valid for the
    // size passed, and no input is given.
    let ok = unsafe {
        DeviceIoControl(
            root.raw(),
            code,
            ptr::null(),
            0,
            ptr::from_mut(out).cast::<c_void>(),
            size_of::<T>() as u32,
            &mut got,
            ptr::null_mut(),
        )
    };
    if ok == 0 {
        return Err(io::Error::last_os_error());
    }
    if (got as usize) < size_of::<T>() {
        return Err(io::ErrorKind::UnexpectedEof.into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::volume::list_volumes;

    fn system_volume() -> VolumeInfo {
        let root = format!("{}\\", std::env::var("SystemDrive").unwrap());
        list_volumes()
            .into_iter()
            .find(|v| v.root.eq_ignore_ascii_case(&root))
            .expect("system volume listed")
    }

    fn space() -> DISK_SPACE_INFORMATION {
        DISK_SPACE_INFORMATION {
            SectorsPerAllocationUnit: 8,
            BytesPerSector: 512,
            ..DISK_SPACE_INFORMATION::default()
        }
    }

    #[test]
    fn reserve_and_set_aside_are_apart() {
        let facts = of_disk_space(&DISK_SPACE_INFORMATION {
            TotalReservedAllocationUnits: 100,
            VolumeStorageReserveAllocationUnits: 90,
            ..space()
        });
        assert_eq!(facts.update_reserve, Some(90 * 4096));
        assert_eq!(facts.set_aside, Some(10 * 4096));
        // Nonsense gives nothing instead of a huge number.
        let facts = of_disk_space(&DISK_SPACE_INFORMATION {
            VolumeStorageReserveAllocationUnits: 90,
            ..space()
        });
        assert_eq!(facts.set_aside, Some(0));
    }

    #[test]
    fn quota_is_noticed() {
        let with = |caller| {
            of_disk_space(&DISK_SPACE_INFORMATION {
                ActualTotalAllocationUnits: 1000,
                CallerTotalAllocationUnits: caller,
                ..space()
            })
        };
        assert!(!with(1000).quota);
        assert!(with(200).quota);
    }

    #[test]
    fn a_journal_takes_whole_steps() {
        let j = |first, next| USN_JOURNAL_DATA_V0 {
            FirstUsn: first,
            NextUsn: next,
            AllocationDelta: 100,
            ..USN_JOURNAL_DATA_V0::default()
        };
        assert_eq!(journal_size(&j(1000, 1250)), 300);
        assert_eq!(journal_size(&j(5, 5)), 0);
        assert_eq!(journal_size(&j(9, 5)), 0);
        assert_eq!(journal_size(&USN_JOURNAL_DATA_V0::default()), 0);
    }

    #[test]
    fn a_bitmap_has_a_bit_for_each_cluster() {
        assert_eq!(bitmap_size(8 * 4096, 4096), 4096);
        assert_eq!(bitmap_size(8 * 4096 + 1, 4096), 8192);
        assert_eq!(bitmap_size(u64::MAX, 1 << 63), 1 << 63);
    }

    #[test]
    fn no_journal_is_no_part() {
        // A folder of an NTFS Volume answers; a Volume that isn't there
        // can't, and nothing of it is 0.
        let vol = VolumeInfo {
            root: r"C:\no such folder\at all\".into(),
            ..system_volume()
        };
        let facts = space_facts(&vol);
        assert_eq!((facts.journal, facts.file_table), (None, None));
    }

    #[test]
    fn facts_are_read_without_rights() {
        let vol = system_volume();
        let facts = space_facts(&vol);
        assert!(vol.is_ntfs());
        let used = vol.used_bytes();
        for (what, bytes) in [
            ("file table", facts.file_table),
            ("bitmap", facts.bitmap),
            ("cluster", facts.cluster),
            ("record", facts.record),
        ] {
            let bytes = bytes.unwrap_or_else(|| panic!("no {what}"));
            assert!((1..used).contains(&bytes), "{what} {bytes}");
        }
        assert_eq!(facts.cluster, Some(u64::from(vol.bytes_per_cluster)));
        for bytes in [facts.update_reserve, facts.set_aside] {
            assert!(bytes.expect("no answer") < used);
        }
        // There need not be a journal.
        assert!(facts.journal.is_none_or(|j| j < used));
    }

    #[test]
    fn used_is_files_and_reserved() {
        let d = disk_space(&system_volume().root).unwrap();
        assert_eq!(
            d.UsedAllocationUnits + d.TotalReservedAllocationUnits,
            d.ActualTotalAllocationUnits - d.ActualAvailableAllocationUnits
        );
    }

    #[test]
    fn network_volumes_are_not_asked() {
        let vol = VolumeInfo {
            kind: VolumeKind::Network,
            ..system_volume()
        };
        assert_eq!(space_facts(&vol), SpaceFacts::default());
    }
}
