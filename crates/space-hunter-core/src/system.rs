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
    AdjustTokenPrivileges, GetTokenInformation, LUID_AND_ATTRIBUTES, LookupAccountSidW,
    LookupPrivilegeValueW, SE_BACKUP_NAME, SE_CREATE_PAGEFILE_NAME, SE_PRIVILEGE_ENABLED,
    SE_RESTORE_NAME, TOKEN_ADJUST_PRIVILEGES, TOKEN_PRIVILEGES, TOKEN_QUERY, TOKEN_USER, TokenUser,
};
use windows_sys::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;
use windows_sys::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS,
};
use windows_sys::Win32::System::RemoteDesktop::{
    WTS_CURRENT_SESSION, WTSDomainName, WTSFreeMemory, WTSQuerySessionInformationW, WTSUserName,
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

/// Whether this process runs as the user signed in to its session, rather
/// than as an administrator whose password they typed (R33). False when
/// that cannot be told.
pub fn is_session_user() -> bool {
    match (process_account(), session_account()) {
        (Some(a), Some(b)) => {
            a.0.to_lowercase() == b.0.to_lowercase() && a.1.to_lowercase() == b.1.to_lowercase()
        }
        _ => false,
    }
}

/// Domain and name of the account this process runs as.
fn process_account() -> Option<(String, String)> {
    let mut token: HANDLE = ptr::null_mut();
    // SAFETY: the pseudo-handle is always valid; `token` is an out-pointer.
    if unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) } == 0 {
        return None;
    }
    // TOKEN_USER and its SID, aligned for the pointer in it.
    let mut buf = [0u64; 32];
    let mut len = 0u32;
    // SAFETY: `token` is open and `buf` is writable for the stated size.
    let ok = unsafe {
        GetTokenInformation(
            token,
            TokenUser,
            buf.as_mut_ptr().cast(),
            size_of_val(&buf) as u32,
            &mut len,
        )
    };
    // SAFETY: opened above, closed once.
    unsafe { CloseHandle(token) };
    if ok == 0 {
        return None;
    }
    // SAFETY: on success `buf` starts with a TOKEN_USER.
    let sid = unsafe { (*buf.as_ptr().cast::<TOKEN_USER>()).User.Sid };
    let (mut name, mut domain) = ([0u16; 257], [0u16; 257]);
    let (mut name_len, mut domain_len) = (name.len() as u32, domain.len() as u32);
    let mut kind = 0;
    // SAFETY: `sid` points into `buf`; the buffers have the stated lengths.
    let ok = unsafe {
        LookupAccountSidW(
            ptr::null(),
            sid,
            name.as_mut_ptr(),
            &mut name_len,
            domain.as_mut_ptr(),
            &mut domain_len,
            &mut kind,
        )
    };
    (ok != 0).then(|| {
        (
            String::from_utf16_lossy(&domain[..domain_len as usize]),
            String::from_utf16_lossy(&name[..name_len as usize]),
        )
    })
}

/// Domain and name of the user signed in to this session.
fn session_account() -> Option<(String, String)> {
    let read = |what| {
        let mut p: *mut u16 = ptr::null_mut();
        let mut bytes = 0u32;
        // SAFETY: a null server is this machine; the outs are valid.
        let ok = unsafe {
            WTSQuerySessionInformationW(
                ptr::null_mut(),
                WTS_CURRENT_SESSION,
                what,
                &mut p,
                &mut bytes,
            )
        };
        if ok == 0 || p.is_null() {
            return None;
        }
        // SAFETY: on success `p` holds `bytes` bytes.
        let units = unsafe { std::slice::from_raw_parts(p, bytes as usize / 2) };
        let end = units.iter().position(|&c| c == 0).unwrap_or(units.len());
        let s = String::from_utf16_lossy(&units[..end]);
        // SAFETY: allocated by the call above, freed once.
        unsafe { WTSFreeMemory(p.cast()) };
        (!s.is_empty()).then_some(s)
    };
    Some((read(WTSDomainName)?, read(WTSUserName)?))
}

/// `TOKEN_PRIVILEGES` with room for up to two privileges.
#[repr(C)]
struct TwoPrivileges {
    count: u32,
    privileges: [LUID_AND_ATTRIBUTES; 2],
}

/// Enables privileges for this process while it lives, and puts back their
/// previous state when dropped.
pub(crate) struct PrivilegeGuard {
    token: HANDLE,
    previous: Box<TwoPrivileges>,
}

impl PrivilegeGuard {
    /// `SeBackupPrivilege` and `SeRestorePrivilege`. Only used around a
    /// `system_owned` item such as `Windows.old` (R18).
    pub(crate) fn backup_restore() -> io::Result<Self> {
        Self::enable(&[SE_BACKUP_NAME, SE_RESTORE_NAME])
    }

    /// What writing the pagefile setting needs.
    pub(crate) fn create_pagefile() -> io::Result<Self> {
        Self::enable(&[SE_CREATE_PAGEFILE_NAME])
    }

    /// Enables one or two privileges. Fails, changing nothing, when the
    /// process is not elevated or the token lacks one of them.
    fn enable(names: &[windows_sys::core::PCWSTR]) -> io::Result<Self> {
        assert!(matches!(names.len(), 1 | 2));
        if !is_elevated() {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "these privileges need an elevated process",
            ));
        }
        let mut new = TwoPrivileges {
            count: names.len() as u32,
            privileges: [LUID_AND_ATTRIBUTES {
                Luid: LUID {
                    LowPart: 0,
                    HighPart: 0,
                },
                Attributes: SE_PRIVILEGE_ENABLED,
            }; 2],
        };
        for (slot, name) in new.privileges.iter_mut().zip(names.iter().copied()) {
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
        // SAFETY: opened in `enable`, closed once.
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
