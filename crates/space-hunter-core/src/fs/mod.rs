//! Shared Windows file helpers used by Walk Scan and cleanup.

pub(crate) mod dirlist;

use std::io;
use std::ptr;

use windows_sys::Win32::Foundation::{CloseHandle, HANDLE, INVALID_HANDLE_VALUE};
use windows_sys::Win32::Storage::FileSystem::{
    CreateFileW, FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT, FILE_NAME_NORMALIZED,
    FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE, GetFinalPathNameByHandleW, OPEN_EXISTING,
    VOLUME_NAME_DOS,
};

use crate::cleanup::path::normalize;

const BACKSLASH: u16 = b'\\' as u16;

/// An open file or folder handle, closed on drop.
pub(crate) struct Handle(HANDLE);

// SAFETY: a file or directory handle may be used from any thread.
unsafe impl Send for Handle {}

impl Handle {
    pub(crate) fn raw(&self) -> HANDLE {
        self.0
    }
}

impl Drop for Handle {
    fn drop(&mut self) {
        // SAFETY: the handle is valid and closed exactly once.
        unsafe { CloseHandle(self.0) };
    }
}

/// Opens a folder with `access` (for example `FILE_LIST_DIRECTORY`), sharing
/// read, write and delete, with `FILE_FLAG_BACKUP_SEMANTICS |
/// FILE_FLAG_OPEN_REPARSE_POINT` so a link is opened itself, never followed.
///
/// `path` should be in `\\?\` form; a plain `C:\…` or `\\server\…` path gets
/// the matching prefix. A trailing backslash is added when missing, which
/// keeps `\\?\C:` from naming the volume device.
pub(crate) fn open_dir(path: &[u16], access: u32) -> io::Result<Handle> {
    let mut p = verbatim(path);
    if p.last() != Some(&BACKSLASH) {
        p.push(BACKSLASH);
    }
    open_verbatim(p, access, LINK_ITSELF)
}

/// Opens a file or folder like [`open_dir`] (the link itself, never its
/// target) but adds no trailing backslash, so `path` may name a file.
/// `path` must not be a bare drive such as `C:`, which names the volume
/// device.
pub(crate) fn open_entry(path: &[u16], access: u32) -> io::Result<Handle> {
    open_verbatim(verbatim(path), access, LINK_ITSELF)
}

/// Opens a file or folder *following* links: a junction or symlink at
/// `path` (or above it) opens its target, so [`final_path`] gives where it
/// leads. Only for finding where something is; never for deletion. `path`
/// must not be a bare drive.
pub(crate) fn open_following(path: &[u16], access: u32) -> io::Result<Handle> {
    open_verbatim(verbatim(path), access, FILE_FLAG_BACKUP_SEMANTICS)
}

/// Open flags that open a link itself, never its target.
const LINK_ITSELF: u32 = FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT;

/// `path` in `\\?\` form: a plain `C:\…` or `\\server\…` path gets the
/// matching prefix.
pub(crate) fn verbatim(path: &[u16]) -> Vec<u16> {
    let prefix: Vec<u16> = r"\\?\".encode_utf16().collect();
    let mut p: Vec<u16> = Vec::with_capacity(path.len() + 10);
    if path.starts_with(&prefix) {
        p.extend_from_slice(path);
    } else if path.starts_with(&[BACKSLASH, BACKSLASH]) {
        p.extend(r"\\?\UNC\".encode_utf16());
        p.extend_from_slice(&path[2..]);
    } else {
        p.extend_from_slice(&prefix);
        p.extend_from_slice(path);
    }
    p
}

fn open_verbatim(mut p: Vec<u16>, access: u32, flags: u32) -> io::Result<Handle> {
    p.push(0);
    // SAFETY: `p` is NUL terminated; no security attributes or template.
    let h = unsafe {
        CreateFileW(
            p.as_ptr(),
            access,
            FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
            ptr::null(),
            OPEN_EXISTING,
            flags,
            ptr::null_mut(),
        )
    };
    if h == INVALID_HANDLE_VALUE {
        Err(io::Error::last_os_error())
    } else {
        Ok(Handle(h))
    }
}

/// The path the OS reports for an open handle, with every junction and
/// symlink in its parent chain resolved and short names expanded, brought
/// to the normalized `C:\a\b` form of [`normalize`]. Paths that are not on
/// a drive letter (UNC, volume GUID) are an `InvalidData` error.
pub(crate) fn final_path(h: &Handle) -> io::Result<Vec<u16>> {
    let mut buf: Vec<u16> = vec![0; 512];
    loop {
        // SAFETY: the handle is open and `buf` is writable for its length.
        let n = unsafe {
            GetFinalPathNameByHandleW(
                h.0,
                buf.as_mut_ptr(),
                buf.len() as u32,
                FILE_NAME_NORMALIZED | VOLUME_NAME_DOS,
            )
        } as usize;
        if n == 0 {
            return Err(io::Error::last_os_error());
        }
        if n < buf.len() {
            // Success: `n` excludes the terminating NUL.
            buf.truncate(n);
            break;
        }
        // Too small: `n` is the size needed, NUL included.
        buf.resize(n, 0);
    }
    // `normalize` strips the `\\?\` prefix and rejects non-drive forms.
    normalize(&buf).map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))
}
