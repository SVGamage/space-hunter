//! Drive (Volume) enumeration and elevation check. Windows only.

use std::mem::size_of;

use windows_sys::Win32::Foundation::{CloseHandle, FALSE, HANDLE};
use windows_sys::Win32::Security::{
    GetTokenInformation, TOKEN_ELEVATION, TOKEN_QUERY, TokenElevation,
};
use windows_sys::Win32::Storage::FileSystem::{
    GetDiskFreeSpaceExW, GetDiskFreeSpaceW, GetDriveTypeW, GetLogicalDrives, GetVolumeInformationW,
};
use windows_sys::Win32::System::Diagnostics::Debug::SetThreadErrorMode;
use windows_sys::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};

const DRIVE_FIXED: u32 = 3;
const SEM_FAILCRITICALERRORS: u32 = 0x0001;

#[derive(Clone, Debug)]
pub struct VolumeInfo {
    /// Root path such as `C:\`.
    pub root: String,
    pub label: String,
    /// "NTFS", "exFAT", ...
    pub file_system: String,
    pub total_bytes: u64,
    pub free_bytes: u64,
    pub bytes_per_cluster: u32,
    /// `DRIVE_FIXED`.
    pub is_fixed: bool,
}

impl VolumeInfo {
    pub fn used_bytes(&self) -> u64 {
        self.total_bytes.saturating_sub(self.free_bytes)
    }

    pub fn is_ntfs(&self) -> bool {
        self.file_system.eq_ignore_ascii_case("NTFS")
    }
}

fn utf16_until_nul(buf: &[u16]) -> String {
    let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    String::from_utf16_lossy(&buf[..end])
}

fn probe(letter: char) -> Option<VolumeInfo> {
    let root = format!("{letter}:\\");
    let wide: Vec<u16> = root.encode_utf16().chain(Some(0)).collect();

    // SAFETY: `wide` is a valid NUL-terminated UTF-16 string.
    let drive_type = unsafe { GetDriveTypeW(wide.as_ptr()) };

    let mut label = [0u16; 261];
    let mut fs = [0u16; 261];
    // SAFETY: `wide` is NUL-terminated; buffers are valid for the lengths
    // passed; unused out-parameters are null, which the API permits.
    let ok = unsafe {
        GetVolumeInformationW(
            wide.as_ptr(),
            label.as_mut_ptr(),
            label.len() as u32,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            fs.as_mut_ptr(),
            fs.len() as u32,
        )
    };
    if ok == 0 {
        return None;
    }

    let (mut free_to_caller, mut total, mut total_free) = (0u64, 0u64, 0u64);
    // SAFETY: `wide` is NUL-terminated and the out-pointers are valid u64s.
    let ok = unsafe {
        GetDiskFreeSpaceExW(
            wide.as_ptr(),
            &mut free_to_caller,
            &mut total,
            &mut total_free,
        )
    };
    if ok == 0 {
        return None;
    }

    let (mut sectors_per_cluster, mut bytes_per_sector) = (0u32, 0u32);
    let (mut free_clusters, mut total_clusters) = (0u32, 0u32);
    // SAFETY: `wide` is NUL-terminated and the out-pointers are valid u32s.
    let ok = unsafe {
        GetDiskFreeSpaceW(
            wide.as_ptr(),
            &mut sectors_per_cluster,
            &mut bytes_per_sector,
            &mut free_clusters,
            &mut total_clusters,
        )
    };
    let bytes_per_cluster = if ok == 0 {
        0
    } else {
        sectors_per_cluster.saturating_mul(bytes_per_sector)
    };

    Some(VolumeInfo {
        root,
        label: utf16_until_nul(&label),
        file_system: utf16_until_nul(&fs),
        total_bytes: total,
        free_bytes: total_free,
        bytes_per_cluster,
        is_fixed: drive_type == DRIVE_FIXED,
    })
}

/// Lists mounted drives. Drives that cannot be queried (such as empty
/// removable drives) are skipped silently, without "insert disk" dialogs.
pub fn list_volumes() -> Vec<VolumeInfo> {
    let mut old_mode = 0u32;
    // SAFETY: `old_mode` is a valid out-pointer.
    unsafe { SetThreadErrorMode(SEM_FAILCRITICALERRORS, &mut old_mode) };

    // SAFETY: no arguments; plain query.
    let mask = unsafe { GetLogicalDrives() };
    let volumes = (0..26u32)
        .filter(|bit| mask & (1 << bit) != 0)
        .filter_map(|bit| probe((b'A' + bit as u8) as char))
        .collect();

    // SAFETY: restoring the mode previously returned; null old-mode is allowed.
    unsafe { SetThreadErrorMode(old_mode, std::ptr::null_mut()) };
    volumes
}

/// True when the current process runs with an elevated token.
pub fn is_elevated() -> bool {
    let mut token: HANDLE = std::ptr::null_mut();
    // SAFETY: the pseudo-handle from GetCurrentProcess is always valid and
    // `token` is a valid out-pointer.
    if unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) } == FALSE {
        return false;
    }
    let mut elevation = TOKEN_ELEVATION { TokenIsElevated: 0 };
    let mut returned = 0u32;
    // SAFETY: `token` is open; the buffer and its size match TOKEN_ELEVATION.
    let ok = unsafe {
        GetTokenInformation(
            token,
            TokenElevation,
            (&mut elevation as *mut TOKEN_ELEVATION).cast(),
            size_of::<TOKEN_ELEVATION>() as u32,
            &mut returned,
        )
    };
    // SAFETY: `token` was opened above and is closed exactly once.
    unsafe { CloseHandle(token) };
    ok != FALSE && elevation.TokenIsElevated != 0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn system_volume_is_listed() {
        let drive = std::env::var("SystemDrive").unwrap();
        let root = format!("{drive}\\");
        let vols = list_volumes();
        let sys = vols
            .iter()
            .find(|v| v.root.eq_ignore_ascii_case(&root))
            .unwrap_or_else(|| panic!("{root} not in {vols:?}"));
        assert!(sys.is_ntfs());
        assert!(sys.is_fixed);
        assert!(sys.total_bytes > sys.free_bytes && sys.free_bytes > 0);
        assert!(sys.used_bytes() > 0);
    }
}
