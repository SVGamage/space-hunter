//! Compacting a virtual disk that WSL or Docker made.
//!
//! The disk is only opened when nobody else has it open; WSL and Docker are
//! never stopped (R31). Windows may be interrupted while compacting, and the
//! disk stays usable.
//!
//! `OpenVirtualDisk` takes a path, not a handle, so the file is checked first
//! and its folder is held in place meanwhile. Somebody who can write to that
//! folder could still swap the file in between. The worst that does is
//! compact another valid virtual disk, which loses no data.

use std::io;
use std::ptr::{null, null_mut};
use std::time::Duration;

use windows_sys::Win32::Foundation::{
    CloseHandle, ERROR_IO_PENDING, ERROR_OPERATION_ABORTED, ERROR_SHARING_VIOLATION, ERROR_SUCCESS,
    HANDLE,
};
use windows_sys::Win32::Storage::Vhd::{
    COMPACT_VIRTUAL_DISK_FLAG_NONE, CompactVirtualDisk, GET_VIRTUAL_DISK_INFO,
    GET_VIRTUAL_DISK_INFO_PROVIDER_SUBTYPE, GetVirtualDiskInformation,
    GetVirtualDiskOperationProgress, OPEN_VIRTUAL_DISK_FLAG_NONE, OpenVirtualDisk,
    VIRTUAL_DISK_ACCESS_GET_INFO, VIRTUAL_DISK_ACCESS_METAOPS, VIRTUAL_DISK_PROGRESS,
    VIRTUAL_STORAGE_TYPE, VIRTUAL_STORAGE_TYPE_DEVICE_VHD, VIRTUAL_STORAGE_TYPE_DEVICE_VHDX,
    VIRTUAL_STORAGE_TYPE_VENDOR_MICROSOFT,
};
use windows_sys::Win32::System::IO::{CancelIoEx, OVERLAPPED};
use windows_sys::Win32::System::Threading::CreateEventW;

use super::SetError;
use crate::cleanup::ProtectionIndex;
use crate::cleanup::path::eq_ignore_case;
use crate::cleanup::shell::hold_in_place;
use crate::fs::{open_exclusive, verbatim};
use crate::scan::CancelToken;
use crate::tunable::facts::disk_state;
use crate::tunable::propose::{Blocked, DiskState};

const BACKSLASH: u16 = b'\\' as u16;
/// The provider subtype of a disk that grows as it is written to.
const SUBTYPE_DYNAMIC: u32 = 3;
const POLL: Duration = Duration::from_millis(200);

/// A virtual disk handle, closed on drop.
struct Disk(HANDLE);

impl Drop for Disk {
    fn drop(&mut self) {
        // SAFETY: opened by `open`, closed once.
        unsafe { CloseHandle(self.0) };
    }
}

fn os(what: &str, code: u32) -> SetError {
    let e = io::Error::from_raw_os_error(code as i32);
    SetError::unchanged(format!("{what}: {e}"))
}

/// Gives back the parts of the disk at `path` (normalized) that are empty.
pub(super) fn compact(
    path: &[u16],
    protection: &ProtectionIndex,
    cancel: &CancelToken,
) -> Result<(), SetError> {
    let ends_with = |ext: &str| {
        let ext: Vec<u16> = ext.encode_utf16().collect();
        path.len() > ext.len() && eq_ignore_case(&path[path.len() - ext.len()..], &ext)
    };
    let device = if ends_with(".vhdx") {
        VIRTUAL_STORAGE_TYPE_DEVICE_VHDX
    } else if ends_with(".vhd") {
        VIRTUAL_STORAGE_TYPE_DEVICE_VHD
    } else {
        return Err(SetError::unchanged("not a virtual disk"));
    };
    if !protection.may_delete_subtree(path) {
        return Err(SetError::Blocked(Blocked::Protected));
    }
    let parent = path
        .iter()
        .rposition(|&c| c == BACKSLASH)
        .map(|i| &path[..i])
        .ok_or_else(|| SetError::unchanged("not a full path"))?;
    // Until the disk is open, its folder can neither move nor become a link.
    let mut held = Vec::new();
    if hold_in_place(parent, &mut held).is_err() {
        return Err(match disk_state(path) {
            DiskState::Redirected => SetError::Blocked(Blocked::Redirected),
            _ => SetError::unchanged("its folder could not be held in place"),
        });
    }
    match disk_state(path) {
        // This decides whether it is in use: a virus scanner looking at it
        // makes it seem so, but does not stand in the way.
        DiskState::Ready | DiskState::InUse => match open_exclusive(path) {
            Ok(_) => {}
            Err(e) if e.raw_os_error() == Some(ERROR_SHARING_VIOLATION as i32) => {
                return Err(SetError::Blocked(Blocked::InUse));
            }
            Err(e) => {
                return Err(SetError::unchanged(format!(
                    "the disk cannot be opened: {e}"
                )));
            }
        },
        DiskState::Sparse => return Err(SetError::Blocked(Blocked::Sparse)),
        DiskState::Compressed => return Err(SetError::Blocked(Blocked::Compressed)),
        DiskState::Encrypted => return Err(SetError::Blocked(Blocked::Encrypted)),
        DiskState::NotExpandable => return Err(SetError::Blocked(Blocked::NotExpandable)),
        DiskState::Redirected => return Err(SetError::Blocked(Blocked::Redirected)),
        DiskState::Missing => return Err(SetError::unchanged("the disk is gone")),
        DiskState::Unreadable => return Err(SetError::unchanged("the disk cannot be opened")),
    }
    let disk = open(path, device)?;
    drop(held);
    if subtype(&disk)? != SUBTYPE_DYNAMIC {
        return Err(SetError::Blocked(Blocked::NotExpandable));
    }
    if cancel.is_cancelled() {
        return Err(SetError::Cancelled);
    }
    run(&disk, cancel)
}

fn open(path: &[u16], device: u32) -> Result<Disk, SetError> {
    let mut name = verbatim(path);
    name.push(0);
    let kind = VIRTUAL_STORAGE_TYPE {
        DeviceId: device,
        VendorId: VIRTUAL_STORAGE_TYPE_VENDOR_MICROSOFT,
    };
    let mut h: HANDLE = null_mut();
    // SAFETY: `name` is NUL terminated; null parameters are the defaults;
    // `h` is a valid out-pointer.
    let rc = unsafe {
        OpenVirtualDisk(
            &kind,
            name.as_ptr(),
            VIRTUAL_DISK_ACCESS_METAOPS | VIRTUAL_DISK_ACCESS_GET_INFO,
            OPEN_VIRTUAL_DISK_FLAG_NONE,
            null(),
            &mut h,
        )
    };
    match rc {
        ERROR_SUCCESS => Ok(Disk(h)),
        ERROR_SHARING_VIOLATION => Err(SetError::Blocked(Blocked::InUse)),
        rc => Err(os("the disk cannot be opened", rc)),
    }
}

fn subtype(disk: &Disk) -> Result<u32, SetError> {
    // SAFETY: plain data; `Version` says which member is asked for.
    let mut info: GET_VIRTUAL_DISK_INFO = unsafe { std::mem::zeroed() };
    info.Version = GET_VIRTUAL_DISK_INFO_PROVIDER_SUBTYPE;
    let mut size = size_of::<GET_VIRTUAL_DISK_INFO>() as u32;
    // SAFETY: the handle is open and `info` is valid for `size` bytes.
    let rc = unsafe { GetVirtualDiskInformation(disk.0, &mut size, &mut info, null_mut()) };
    if rc != ERROR_SUCCESS {
        return Err(os("the disk cannot be examined", rc));
    }
    // SAFETY: on success this is the member that was filled.
    Ok(unsafe { info.Anonymous.ProviderSubtype })
}

fn run(disk: &Disk, cancel: &CancelToken) -> Result<(), SetError> {
    // SAFETY: no name and default security; checked below.
    let event = unsafe { CreateEventW(null(), 1, 0, null()) };
    if event.is_null() {
        return Err(SetError::unchanged(io::Error::last_os_error()));
    }
    let event = Disk(event);
    let mut overlapped = OVERLAPPED {
        hEvent: event.0,
        ..Default::default()
    };
    // SAFETY: the handle is open; null parameters are the defaults;
    // `overlapped` stays in place until the operation has ended.
    let rc = unsafe {
        CompactVirtualDisk(
            disk.0,
            COMPACT_VIRTUAL_DISK_FLAG_NONE,
            null(),
            &raw mut overlapped,
        )
    };
    if rc != ERROR_SUCCESS && rc != ERROR_IO_PENDING {
        return Err(os("the disk cannot be compacted", rc));
    }
    let mut asked = false;
    loop {
        let mut p = VIRTUAL_DISK_PROGRESS::default();
        // SAFETY: as above; `p` is a valid out-pointer.
        let rc = unsafe { GetVirtualDiskOperationProgress(disk.0, &raw const overlapped, &mut p) };
        let status = if rc == ERROR_SUCCESS {
            p.OperationStatus
        } else {
            // Whether it has ended is unknown, and `overlapped` must outlive
            // it.
            // SAFETY: the event is open.
            unsafe {
                windows_sys::Win32::System::Threading::WaitForSingleObject(event.0, u32::MAX)
            };
            rc
        };
        match status {
            ERROR_SUCCESS => return Ok(()),
            ERROR_IO_PENDING => {}
            ERROR_OPERATION_ABORTED if asked => return Err(SetError::Cancelled),
            rc => return Err(os("compacting stopped", rc)),
        }
        if cancel.is_cancelled() && !asked {
            asked = true;
            // SAFETY: the operation belongs to this handle.
            unsafe { CancelIoEx(disk.0, &raw const overlapped) };
        }
        std::thread::sleep(POLL);
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use windows_sys::Win32::Storage::Vhd::{
        ATTACH_VIRTUAL_DISK_FLAG_NO_DRIVE_LETTER, AttachVirtualDisk,
        CREATE_VIRTUAL_DISK_FLAG_FULL_PHYSICAL_ALLOCATION, CREATE_VIRTUAL_DISK_FLAG_NONE,
        CREATE_VIRTUAL_DISK_PARAMETERS, CREATE_VIRTUAL_DISK_VERSION_2, CreateVirtualDisk,
        GetVirtualDiskPhysicalPath, VIRTUAL_DISK_ACCESS_ALL, VIRTUAL_DISK_ACCESS_NONE,
    };

    use super::*;
    use crate::cleanup::delete::tests::{Fixture, junction, norm};
    use crate::cleanup::{Protect, ProtectedPaths};

    fn nothing_protected() -> ProtectionIndex {
        ProtectionIndex::new(&ProtectedPaths::default())
    }

    fn run_on(path: &Path) -> Result<(), SetError> {
        compact(&norm(path), &nothing_protected(), &CancelToken::default())
    }

    /// Makes an empty 64 MiB disk; it is never attached.
    fn create(path: &Path, fixed: bool) {
        let name: Vec<u16> = path.to_string_lossy().encode_utf16().chain([0]).collect();
        let kind = VIRTUAL_STORAGE_TYPE {
            DeviceId: VIRTUAL_STORAGE_TYPE_DEVICE_VHDX,
            VendorId: VIRTUAL_STORAGE_TYPE_VENDOR_MICROSOFT,
        };
        // SAFETY: plain data, filled in below.
        let mut p: CREATE_VIRTUAL_DISK_PARAMETERS = unsafe { std::mem::zeroed() };
        p.Version = CREATE_VIRTUAL_DISK_VERSION_2;
        p.Anonymous.Version2.MaximumSize = 64 << 20;
        let flags = if fixed {
            CREATE_VIRTUAL_DISK_FLAG_FULL_PHYSICAL_ALLOCATION
        } else {
            CREATE_VIRTUAL_DISK_FLAG_NONE
        };
        let mut h: HANDLE = null_mut();
        // SAFETY: every pointer is valid for the call.
        let rc = unsafe {
            CreateVirtualDisk(
                &kind,
                name.as_ptr(),
                VIRTUAL_DISK_ACCESS_NONE,
                null_mut(),
                flags,
                0,
                &p,
                null(),
                &mut h,
            )
        };
        assert_eq!(rc, ERROR_SUCCESS);
        drop(Disk(h));
    }

    #[test]
    fn compact_expandable_disk() {
        let f = Fixture::new("vhd-ok");
        let p = f.path("a.vhdx");
        create(&p, false);
        run_on(&p).unwrap();
        run_on(&p).unwrap();
    }

    #[test]
    fn compact_refuses_fixed_disk() {
        let f = Fixture::new("vhd-fixed");
        let p = f.path("a.vhdx");
        create(&p, true);
        let r = run_on(&p);
        assert!(
            matches!(r, Err(SetError::Blocked(Blocked::NotExpandable))),
            "{r:?}"
        );
    }

    #[test]
    fn compact_refuses_redirected_path() {
        let mut f = Fixture::new("vhd-link");
        f.file(r"real\a.vhdx", 5000);
        let link = f.path("link");
        junction(&link, &f.path("real"));
        f.add_link(link);
        let mut p = norm(&f.path("real"));
        p.truncate(p.len() - 4);
        p.extend(r"link\a.vhdx".encode_utf16());
        let before = std::fs::read(f.path(r"real\a.vhdx")).unwrap();
        let r = compact(&p, &nothing_protected(), &CancelToken::default());
        assert!(
            matches!(r, Err(SetError::Blocked(Blocked::Redirected))),
            "{r:?}"
        );
        assert_eq!(std::fs::read(f.path(r"real\a.vhdx")).unwrap(), before);
    }

    #[test]
    fn compact_refuses_protected_path() {
        let f = Fixture::new("vhd-prot");
        let p = f.path("a.vhdx");
        create(&p, false);
        let mut paths = ProtectedPaths::default();
        paths.add(&norm(&f.path("")), Protect::Subtree);
        let r = compact(
            &norm(&p),
            &ProtectionIndex::new(&paths),
            &CancelToken::default(),
        );
        assert!(matches!(r, Err(SetError::Blocked(Blocked::Protected))));
    }

    #[test]
    fn compact_refuses_sparse_and_in_use_and_other_files() {
        let f = Fixture::new("vhd-no");
        let p = f.path("a.vhdx");
        create(&p, false);
        {
            let _open = std::fs::File::open(&p).unwrap();
            let r = run_on(&p);
            assert!(matches!(r, Err(SetError::Blocked(Blocked::InUse))));
        }
        let out = std::process::Command::new("fsutil")
            .args(["sparse", "setflag"])
            .arg(&p)
            .output()
            .unwrap();
        assert!(out.status.success());
        let r = run_on(&p);
        assert!(matches!(r, Err(SetError::Blocked(Blocked::Sparse))));
        assert!(run_on(&f.file("a.img", 10)).is_err());
        assert!(run_on(&f.path("none.vhdx")).is_err());
    }

    #[test]
    fn compact_garbage_file_is_an_error() {
        let f = Fixture::new("vhd-junk");
        let p = f.file("a.vhdx", 0);
        let junk: Vec<u8> = (0..70_000u32).map(|i| ((i * 7919) >> 3) as u8).collect();
        std::fs::write(&p, &junk).unwrap();
        let r = run_on(&p);
        assert!(matches!(r, Err(SetError::Failed { .. })), "{r:?}");
        assert_eq!(std::fs::read(&p).unwrap(), junk);
    }

    #[test]
    fn compact_can_be_cancelled() {
        let f = Fixture::new("vhd-cancel");
        let p = f.path("a.vhdx");
        create(&p, false);
        let cancel = CancelToken::default();
        cancel.cancel();
        let r = compact(&norm(&p), &nothing_protected(), &cancel);
        assert!(matches!(r, Err(SetError::Cancelled)));
        run_on(&p).unwrap();
    }

    /// Attaches the disk without a drive letter and runs `f` with its
    /// device path. Needs admin rights.
    fn attached(path: &Path, f: impl FnOnce(&str)) {
        let name: Vec<u16> = path.to_string_lossy().encode_utf16().chain([0]).collect();
        let kind = VIRTUAL_STORAGE_TYPE {
            DeviceId: VIRTUAL_STORAGE_TYPE_DEVICE_VHDX,
            VendorId: VIRTUAL_STORAGE_TYPE_VENDOR_MICROSOFT,
        };
        let mut h: HANDLE = null_mut();
        // SAFETY: every pointer is valid for its call; the disk is detached
        // when its handle is closed.
        unsafe {
            let rc = OpenVirtualDisk(
                &kind,
                name.as_ptr(),
                VIRTUAL_DISK_ACCESS_ALL,
                OPEN_VIRTUAL_DISK_FLAG_NONE,
                null(),
                &mut h,
            );
            assert_eq!(rc, ERROR_SUCCESS);
            let disk = Disk(h);
            let rc = AttachVirtualDisk(
                disk.0,
                null_mut(),
                ATTACH_VIRTUAL_DISK_FLAG_NO_DRIVE_LETTER,
                0,
                null(),
                null(),
            );
            assert_eq!(rc, ERROR_SUCCESS);
            let mut buf = [0u16; 260];
            let mut size = size_of_val(&buf) as u32;
            let rc = GetVirtualDiskPhysicalPath(disk.0, &mut size, buf.as_mut_ptr());
            assert_eq!(rc, ERROR_SUCCESS);
            let len = buf.iter().position(|&c| c == 0).unwrap();
            f(&String::from_utf16_lossy(&buf[..len]));
        }
    }

    #[test]
    fn compact_frees_zeroed_blocks() {
        use std::io::{Seek, SeekFrom, Write};
        if !crate::tunable::apply::machine_tests::allowed() {
            return;
        }
        const MIB: usize = 1 << 20;
        let f = Fixture::new("vhd-zero");
        let p = f.path("a.vhdx");
        create(&p, false);
        let size = || std::fs::metadata(&p).unwrap().len();
        attached(&p, |device| {
            // As WSL has it while it runs.
            eprintln!("attached: {:?}", disk_state(&norm(&p)));
            assert!(matches!(run_on(&p), Err(SetError::Blocked(Blocked::InUse))));
            let mut d = std::fs::OpenOptions::new()
                .read(true)
                .write(true)
                .open(device)
                .unwrap();
            let mut x = 1u32;
            for data in [true, false] {
                d.seek(SeekFrom::Start(0)).unwrap();
                for _ in 0..64 {
                    let block: Vec<u8> = (0..MIB)
                        .map(|_| {
                            x = x.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                            if data { (x >> 24) as u8 } else { 0 }
                        })
                        .collect();
                    d.write_all(&block).unwrap();
                }
                d.sync_all().unwrap();
            }
        });
        let before = size();
        run_on(&p).unwrap();
        let after = size();
        eprintln!("{before} -> {after}");
        assert!(before >= after + 32 * MIB as u64, "{before} -> {after}");
        attached(&p, |device| assert!(!device.is_empty()));
    }
}
