//! Small facts about the running system that a cleanup run needs: the
//! time, running processes, free space, elevation, and the backup/restore
//! privileges (R18), and seeing cloud files for what they are.

use std::io;
use std::marker::PhantomData;
use std::mem::size_of;
use std::ptr;

use windows_sys::Wdk::Storage::FileSystem::RtlSetThreadPlaceholderCompatibilityMode;
use windows_sys::Win32::Foundation::{
    CloseHandle, ERROR_NOT_ALL_ASSIGNED, FILETIME, GetLastError, HANDLE, INVALID_HANDLE_VALUE, LUID,
};
use windows_sys::Win32::Security::{
    AdjustTokenPrivileges, LUID_AND_ATTRIBUTES, LookupPrivilegeValueW, SE_BACKUP_NAME,
    SE_PRIVILEGE_ENABLED, SE_RESTORE_NAME, TOKEN_ADJUST_PRIVILEGES, TOKEN_PRIVILEGES, TOKEN_QUERY,
};
use windows_sys::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;
use windows_sys::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS,
};
use windows_sys::Win32::System::SystemInformation::GetSystemTimeAsFileTime;
use windows_sys::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};

pub use crate::volume::is_elevated;

/// The current time as a FILETIME (100 ns ticks since 1601-01-01 UTC).
pub fn now_filetime() -> i64 {
    let mut ft = FILETIME {
        dwLowDateTime: 0,
        dwHighDateTime: 0,
    };
    // SAFETY: `ft` is a valid out-pointer.
    unsafe { GetSystemTimeAsFileTime(&mut ft) };
    ((u64::from(ft.dwHighDateTime) << 32) | u64::from(ft.dwLowDateTime)) as i64
}

/// Lowercase executable names of the running processes (Toolhelp32
/// snapshot). Empty when the snapshot fails.
pub fn running_processes() -> Vec<String> {
    // SAFETY: plain call; the result is checked below.
    let snap = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) };
    if snap == INVALID_HANDLE_VALUE {
        return Vec::new();
    }
    let mut names = Vec::new();
    let mut entry = PROCESSENTRY32W {
        dwSize: size_of::<PROCESSENTRY32W>() as u32,
        ..Default::default()
    };
    // SAFETY: `snap` is a process snapshot and `entry.dwSize` is set.
    let mut ok = unsafe { Process32FirstW(snap, &mut entry) };
    while ok != 0 {
        let len = entry
            .szExeFile
            .iter()
            .position(|&c| c == 0)
            .unwrap_or(entry.szExeFile.len());
        names.push(String::from_utf16_lossy(&entry.szExeFile[..len]).to_lowercase());
        // SAFETY: as above.
        ok = unsafe { Process32NextW(snap, &mut entry) };
    }
    // SAFETY: opened above, closed once.
    unsafe { CloseHandle(snap) };
    names
}

/// Free bytes on the Volume at `volume_root` (such as `C:\`), for every
/// user: quotas are not applied.
pub fn free_bytes(volume_root: &str) -> io::Result<u64> {
    let mut root: Vec<u16> = volume_root.encode_utf16().collect();
    if root.last() != Some(&u16::from(b'\\')) {
        root.push(u16::from(b'\\'));
    }
    root.push(0);
    let (mut avail, mut total, mut free) = (0u64, 0u64, 0u64);
    // SAFETY: `root` is NUL terminated and the out-pointers are valid.
    let ok = unsafe { GetDiskFreeSpaceExW(root.as_ptr(), &mut avail, &mut total, &mut free) };
    if ok == 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(free)
    }
}

/// `TOKEN_PRIVILEGES` with room for the two privileges adjusted here.
#[repr(C)]
struct TwoPrivileges {
    count: u32,
    privileges: [LUID_AND_ATTRIBUTES; 2],
}

/// Enables `SeBackupPrivilege` and `SeRestorePrivilege` for this process
/// while it lives, and puts back their previous state when dropped. Only
/// used around a `system_owned` item such as `Windows.old` (R18).
pub(crate) struct PrivilegeGuard {
    token: HANDLE,
    previous: Box<TwoPrivileges>,
}

impl PrivilegeGuard {
    /// Fails, changing nothing, when the process is not elevated or the
    /// token lacks either privilege.
    pub(crate) fn backup_restore() -> io::Result<Self> {
        if !is_elevated() {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "backup and restore privileges need an elevated process",
            ));
        }
        let mut new = TwoPrivileges {
            count: 2,
            privileges: [LUID_AND_ATTRIBUTES {
                Luid: LUID {
                    LowPart: 0,
                    HighPart: 0,
                },
                Attributes: SE_PRIVILEGE_ENABLED,
            }; 2],
        };
        for (slot, name) in new
            .privileges
            .iter_mut()
            .zip([SE_BACKUP_NAME, SE_RESTORE_NAME])
        {
            // SAFETY: `name` is a static NUL-terminated string; `Luid` is a
            // valid out-pointer.
            if unsafe { LookupPrivilegeValueW(ptr::null(), name, &mut slot.Luid) } == 0 {
                return Err(io::Error::last_os_error());
            }
        }
        let mut token: HANDLE = ptr::null_mut();
        // SAFETY: the pseudo-handle is always valid; `token` is an out-pointer.
        if unsafe {
            OpenProcessToken(
                GetCurrentProcess(),
                TOKEN_ADJUST_PRIVILEGES | TOKEN_QUERY,
                &mut token,
            )
        } == 0
        {
            return Err(io::Error::last_os_error());
        }
        let mut previous = Box::new(TwoPrivileges {
            count: 0,
            privileges: new.privileges,
        });
        let mut len = 0u32;
        // SAFETY: `new` and `previous` are TOKEN_PRIVILEGES-shaped with two
        // entries; `previous` is writable for its stated size.
        let ok = unsafe {
            AdjustTokenPrivileges(
                token,
                0,
                (&new as *const TwoPrivileges).cast::<TOKEN_PRIVILEGES>(),
                size_of::<TwoPrivileges>() as u32,
                (&mut *previous as *mut TwoPrivileges).cast::<TOKEN_PRIVILEGES>(),
                &mut len,
            )
        };
        // SAFETY: trivially safe; read right after the call.
        let err = unsafe { GetLastError() };
        if ok == 0 {
            // Nothing was changed.
            // SAFETY: opened above, closed once.
            unsafe { CloseHandle(token) };
            return Err(io::Error::from_raw_os_error(err as i32));
        }
        let guard = PrivilegeGuard { token, previous };
        if err == ERROR_NOT_ALL_ASSIGNED {
            // Dropping the guard puts back whatever was enabled.
            drop(guard);
            return Err(io::Error::from_raw_os_error(err as i32));
        }
        Ok(guard)
    }
}

impl Drop for PrivilegeGuard {
    fn drop(&mut self) {
        if self.previous.count > 0 {
            // SAFETY: `previous` is the state AdjustTokenPrivileges reported
            // for exactly the privileges it changed.
            unsafe {
                AdjustTokenPrivileges(
                    self.token,
                    0,
                    (&*self.previous as *const TwoPrivileges).cast::<TOKEN_PRIVILEGES>(),
                    0,
                    ptr::null_mut(),
                    ptr::null_mut(),
                )
            };
        }
        // SAFETY: opened in `backup_restore`, closed once.
        unsafe { CloseHandle(self.token) };
    }
}

/// `PHCM_EXPOSE_PLACEHOLDERS` (ntifs.h).
const PHCM_EXPOSE_PLACEHOLDERS: i8 = 2;

/// While it lives, this thread sees cloud placeholders as what they are.
///
/// Windows hides the cloud reparse tag and attribute from most programs, so
/// a fully downloaded cloud file looks like any other file, in listings and
/// through handles. The setting is per thread: other threads (a Walk Scan)
/// are unaffected, and so the work it is meant for must stay on this one.
/// Dropping it puts the thread's previous mode back; it cannot be sent to
/// another thread.
pub(crate) struct ExposePlaceholders {
    previous: i8,
    _this_thread: PhantomData<*const ()>,
}

impl ExposePlaceholders {
    pub(crate) fn new() -> io::Result<Self> {
        // SAFETY: changes only how this thread sees placeholders.
        let previous =
            unsafe { RtlSetThreadPlaceholderCompatibilityMode(PHCM_EXPOSE_PLACEHOLDERS) };
        if previous < 0 {
            return Err(io::Error::other(format!(
                "RtlSetThreadPlaceholderCompatibilityMode failed with {previous}"
            )));
        }
        Ok(ExposePlaceholders {
            previous,
            _this_thread: PhantomData,
        })
    }
}

impl Drop for ExposePlaceholders {
    fn drop(&mut self) {
        // SAFETY: as in `new`; `previous` is the mode it returned.
        unsafe { RtlSetThreadPlaceholderCompatibilityMode(self.previous) };
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use windows_sys::Wdk::Storage::FileSystem::RtlQueryThreadPlaceholderCompatibilityMode;

    /// This thread's placeholder mode: 0 is the process default, 2 exposed.
    pub(crate) fn placeholder_mode() -> i8 {
        // SAFETY: no arguments, no side effects.
        unsafe { RtlQueryThreadPlaceholderCompatibilityMode() }
    }

    #[test]
    fn expose_placeholders_is_per_thread_and_restores() {
        let before = placeholder_mode();
        {
            let _outer = ExposePlaceholders::new().unwrap();
            assert_eq!(placeholder_mode(), 2);
            let other = std::thread::spawn(placeholder_mode).join().unwrap();
            assert_ne!(other, 2, "other threads keep their mode");
            drop(ExposePlaceholders::new().unwrap());
            assert_eq!(placeholder_mode(), 2, "a nested guard puts back 2");
        }
        assert_eq!(placeholder_mode(), before);
    }

    #[test]
    fn now_is_after_2026() {
        // 2026-01-01T00:00:00Z as a FILETIME.
        assert!(now_filetime() > 134_116_992_000_000_000);
    }

    #[test]
    fn running_processes_include_this_test() {
        let me = std::env::current_exe().unwrap();
        let me = me.file_name().unwrap().to_string_lossy().to_lowercase();
        assert!(running_processes().contains(&me));
    }

    #[test]
    fn free_bytes_of_system_drive() {
        let drive = std::env::var("SystemDrive").unwrap();
        assert!(free_bytes(&drive).unwrap() > 0);
    }
}
