//! Shared Windows file helpers used by Walk Scan and cleanup.

pub(crate) mod dirlist;

use std::io;
use std::ptr;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use windows_sys::Wdk::Storage::FileSystem::{
    FileProcessIdsUsingFileInformation, NtQueryInformationFile,
};
use windows_sys::Win32::Foundation::{
    CloseHandle, ERROR_HANDLE_EOF, ERROR_INVALID_PARAMETER, ERROR_MORE_DATA, ERROR_NOT_SUPPORTED,
    FILETIME, HANDLE, INVALID_HANDLE_VALUE, RtlNtStatusToDosError,
};
use windows_sys::Win32::Storage::FileSystem::{
    BY_HANDLE_FILE_INFORMATION, CREATE_NEW, CreateFileW, DELETE, FILE_ATTRIBUTE_HIDDEN,
    FILE_ATTRIBUTE_REPARSE_POINT, FILE_ATTRIBUTE_TAG_INFO, FILE_ATTRIBUTE_TEMPORARY,
    FILE_BASIC_INFO, FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_DELETE_ON_CLOSE,
    FILE_FLAG_OPEN_REPARSE_POINT, FILE_ID_INFO, FILE_INFO_BY_HANDLE_CLASS, FILE_LIST_DIRECTORY,
    FILE_NAME_NORMALIZED, FILE_READ_ATTRIBUTES, FILE_READ_DATA, FILE_SHARE_DELETE, FILE_SHARE_READ,
    FILE_SHARE_WRITE, FILE_STANDARD_INFO, FILE_STREAM_INFO, FileAttributeTagInfo, FileBasicInfo,
    FileIdInfo, FileStandardInfo, FileStreamInfo, GetFileInformationByHandle,
    GetFileInformationByHandleEx, GetFinalPathNameByHandleW, GetLongPathNameW, OPEN_EXISTING,
    SYNCHRONIZE, SetFileTime, VOLUME_NAME_DOS,
};

use windows_sys::Win32::System::IO::IO_STATUS_BLOCK;

use crate::cleanup::path::{eq_ignore_case, normalize};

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
    open_verbatim(p, access, LINK_ITSELF, SHARE_ALL)
}

/// Opens the folder at `path` (a link itself, never its target) so that it
/// stays where it is: while the handle is open, NTFS refuses to rename or
/// delete the folder, because deleting is not shared, and refuses to rename
/// any folder above it, because something below that one is open. Entries
/// in the folder can still be renamed, moved out and deleted, and once it
/// is empty the folder can be made a junction where it stands: [`pin_dir`]
/// prevents that.
///
/// The handle must have data access (`FILE_LIST_DIRECTORY`): Windows
/// ignores the share mode of a handle that only reads attributes.
pub(crate) fn hold_dir(path: &[u16]) -> io::Result<Handle> {
    let mut p = verbatim(path);
    if p.last() != Some(&BACKSLASH) {
        p.push(BACKSLASH);
    }
    let access = FILE_LIST_DIRECTORY | FILE_READ_ATTRIBUTES | SYNCHRONIZE;
    open_verbatim(p, access, LINK_ITSELF, FILE_SHARE_READ | FILE_SHARE_WRITE)
}

/// Keeps the folder at `path` from becoming empty, and so from being made a
/// junction or symlink in place, which NTFS only allows for an empty
/// folder. It does so with a hidden, empty file that nobody else can open,
/// move or delete, and that Windows removes when the handle is closed, even
/// by a crash. Returns the handle and the path the file should have: the
/// caller must check it landed there, since `path` may already be a link.
pub(crate) fn pin_dir(path: &[u16]) -> io::Result<(Handle, Vec<u16>)> {
    static NEXT: AtomicU32 = AtomicU32::new(0);
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    let name = format!(
        "~space-hunter-{:x}-{:x}-{nanos:x}.tmp",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    );
    let mut file = path.to_vec();
    if file.last() != Some(&BACKSLASH) {
        file.push(BACKSLASH);
    }
    file.extend(name.encode_utf16());
    let h = create_file(
        verbatim(&file),
        DELETE | FILE_READ_ATTRIBUTES | SYNCHRONIZE,
        FILE_FLAG_DELETE_ON_CLOSE
            | FILE_FLAG_OPEN_REPARSE_POINT
            | FILE_ATTRIBUTE_HIDDEN
            | FILE_ATTRIBUTE_TEMPORARY,
        0,
        CREATE_NEW,
    )?;
    Ok((h, file))
}

/// Keeps a folder where it is: it can neither be moved nor become a link.
pub(crate) struct Held {
    _pin: Handle,
    _dir: Handle,
}

/// Holds the folder at `path`, or gives `None` if it is a link.
pub(crate) fn hold(path: &[u16]) -> io::Result<Option<Held>> {
    // Opens a link itself, so a link has its own path here, ...
    let dir = hold_dir(path)?;
    // ... while a file made through it has that of the target.
    let (pin, name) = pin_dir(path)?;
    let mut expected = final_path(&dir)?;
    // A Volume's own folder ends in one.
    if expected.last() == Some(&BACKSLASH) {
        expected.pop();
    }
    let last = name.iter().rposition(|&u| u == BACKSLASH);
    expected.extend_from_slice(&name[last.unwrap_or(0)..]);
    let real = eq_ignore_case(&final_path(&pin)?, &expected);
    Ok(real.then_some(Held {
        _pin: pin,
        _dir: dir,
    }))
}

/// Opens a file or folder like [`open_dir`] (the link itself, never its
/// target) but adds no trailing backslash, so `path` may name a file.
/// `path` must not be a bare drive such as `C:`, which names the volume
/// device.
pub(crate) fn open_entry(path: &[u16], access: u32) -> io::Result<Handle> {
    open_verbatim(verbatim(path), access, LINK_ITSELF, SHARE_ALL)
}

/// Whether another process has the file behind `h` open. Asking needs no
/// more than [`FILE_READ_ATTRIBUTES`], so it never gets in anyone's way.
pub(crate) fn used_by_others(h: &Handle) -> io::Result<bool> {
    // FILE_PROCESS_IDS_USING_FILE_INFORMATION: a count, then the ids.
    let mut buf = vec![0usize; 1025];
    let mut status = IO_STATUS_BLOCK::default();
    // SAFETY: the handle is open and `buf` is writable for its length.
    let rc = unsafe {
        NtQueryInformationFile(
            h.0,
            &mut status,
            buf.as_mut_ptr().cast(),
            size_of_val(buf.as_slice()) as u32,
            FileProcessIdsUsingFileInformation,
        )
    };
    if rc < 0 {
        // SAFETY: only translates a code.
        let code = unsafe { RtlNtStatusToDosError(rc) };
        return Err(io::Error::from_raw_os_error(code as i32));
    }
    let count = (buf[0] as u32 as usize).min(buf.len() - 1);
    let me = std::process::id() as usize;
    Ok(buf[1..=count].iter().any(|&id| id != me))
}

/// Opens the file at `path` (a link itself) to read, sharing nothing: a
/// sharing violation means someone else has it open.
pub(crate) fn open_exclusive(path: &[u16]) -> io::Result<Handle> {
    let access = FILE_READ_DATA | FILE_READ_ATTRIBUTES | SYNCHRONIZE;
    open_verbatim(verbatim(path), access, LINK_ITSELF, 0)
}

/// Opens a file or folder *following* links: a junction or symlink at
/// `path` (or above it) opens its target, so [`final_path`] gives where it
/// leads. Only for finding where something is; never for deletion. `path`
/// must not be a bare drive.
pub(crate) fn open_following(path: &[u16], access: u32) -> io::Result<Handle> {
    open_verbatim(
        verbatim(path),
        access,
        FILE_FLAG_BACKUP_SEMANTICS,
        SHARE_ALL,
    )
}

/// Open flags that open a link itself, never its target.
const LINK_ITSELF: u32 = FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT;
pub(crate) const SHARE_ALL: u32 = FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE;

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

fn open_verbatim(p: Vec<u16>, access: u32, flags: u32, share: u32) -> io::Result<Handle> {
    create_file(p, access, flags, share, OPEN_EXISTING)
}

fn create_file(
    mut p: Vec<u16>,
    access: u32,
    flags: u32,
    share: u32,
    disposition: u32,
) -> io::Result<Handle> {
    p.push(0);
    // SAFETY: `p` is NUL terminated; no security attributes or template.
    let h = unsafe {
        CreateFileW(
            p.as_ptr(),
            access,
            share,
            ptr::null(),
            disposition,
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

/// Reads a fixed-size information class from an open handle.
pub(crate) fn query<T>(h: &Handle, class: FILE_INFO_BY_HANDLE_CLASS) -> io::Result<T> {
    let mut v = std::mem::MaybeUninit::<T>::zeroed();
    // SAFETY: the buffer is writable for `size_of::<T>()` bytes and `T` is
    // the plain-data struct the class fills.
    let ok = unsafe {
        GetFileInformationByHandleEx(h.raw(), class, v.as_mut_ptr().cast(), size_of::<T>() as u32)
    };
    if ok == 0 {
        Err(io::Error::last_os_error())
    } else {
        // SAFETY: filled by the OS (and zeroed before, so fully initialized).
        Ok(unsafe { v.assume_init() })
    }
}

/// The attributes of an open entry, and its tag if it is a reparse point.
pub(crate) fn attribute_tag(h: &Handle) -> io::Result<FILE_ATTRIBUTE_TAG_INFO> {
    let e = match query(h, FileAttributeTagInfo) {
        Ok(info) => return Ok(info),
        Err(e) => e,
    };
    // FAT and exFAT have no reparse points, and don't know the question.
    if e.raw_os_error() == Some(ERROR_INVALID_PARAMETER as i32) {
        let basic: FILE_BASIC_INFO = query(h, FileBasicInfo)?;
        if basic.FileAttributes & FILE_ATTRIBUTE_REPARSE_POINT == 0 {
            return Ok(FILE_ATTRIBUTE_TAG_INFO {
                FileAttributes: basic.FileAttributes,
                ReparseTag: 0,
            });
        }
    }
    Err(e)
}

/// What there is to know about an open file.
#[derive(Copy, Clone, Debug, Eq, PartialEq)]
pub(crate) struct FileFacts {
    pub(crate) attributes: u32,
    /// Of a reparse point.
    pub(crate) tag: u32,
    pub(crate) volume: u64,
    pub(crate) id: u128,
    pub(crate) logical: u64,
    pub(crate) links: u32,
    pub(crate) is_folder: bool,
    /// FILETIMEs. The second one also notices what sets the first one back.
    pub(crate) written: i64,
    pub(crate) changed: i64,
}

/// Needs no more than [`FILE_READ_ATTRIBUTES`].
pub(crate) fn file_facts(h: &Handle) -> io::Result<FileFacts> {
    let tag = attribute_tag(h)?;
    let basic: FILE_BASIC_INFO = query(h, FileBasicInfo)?;
    let standard: FILE_STANDARD_INFO = query(h, FileStandardInfo)?;
    let (volume, id) = file_id(h)?;
    Ok(FileFacts {
        attributes: tag.FileAttributes,
        tag: tag.ReparseTag,
        volume,
        id,
        logical: standard.EndOfFile.max(0) as u64,
        links: standard.NumberOfLinks,
        is_folder: standard.Directory != 0,
        written: basic.LastWriteTime,
        changed: basic.ChangeTime,
    })
}

/// The Volume and the number of the file on it.
pub(crate) fn file_id(h: &Handle) -> io::Result<(u64, u128)> {
    if let Ok(info) = query::<FILE_ID_INFO>(h, FileIdInfo) {
        let id = u128::from_le_bytes(info.FileId.Identifier);
        return Ok((info.VolumeSerialNumber, id));
    }
    // FAT and exFAT have only the short form.
    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    // SAFETY: the handle is open and `info` is writable.
    if unsafe { GetFileInformationByHandle(h.0, &mut info) } == 0 {
        return Err(io::Error::last_os_error());
    }
    let id = u128::from(info.nFileIndexHigh) << 32 | u128::from(info.nFileIndexLow);
    Ok((info.dwVolumeSerialNumber.into(), id))
}

/// Whether a file has streams other than its contents and the mark that it
/// was downloaded.
pub(crate) fn has_more_streams(h: &Handle) -> io::Result<bool> {
    // In u64, because the entries are aligned to that.
    let mut buf = vec![0u64; 512];
    loop {
        // SAFETY: the handle is open and `buf` is writable for its length.
        let ok = unsafe {
            GetFileInformationByHandleEx(
                h.0,
                FileStreamInfo,
                buf.as_mut_ptr().cast(),
                size_of_val(buf.as_slice()) as u32,
            )
        };
        if ok != 0 {
            break;
        }
        let e = io::Error::last_os_error();
        match e.raw_os_error().map(|c| c as u32) {
            Some(ERROR_MORE_DATA) => buf = vec![0; buf.len() * 4],
            // None at all, or a file system that has none.
            Some(ERROR_HANDLE_EOF | ERROR_INVALID_PARAMETER | ERROR_NOT_SUPPORTED) => {
                return Ok(false);
            }
            _ => return Err(e),
        }
    }
    let usual = ["::$DATA", ":Zone.Identifier:$DATA"].map(|n| n.encode_utf16().collect::<Vec<_>>());
    let bytes = buf.as_ptr().cast::<u8>();
    let mut at = 0;
    loop {
        // SAFETY: Windows filled `buf` with entries, each at the offset the
        // one before names, and its name lies behind it.
        let (next, name) = unsafe {
            let entry = bytes.add(at).cast::<FILE_STREAM_INFO>();
            let units = (*entry).StreamNameLength as usize / 2;
            let name = ptr::addr_of!((*entry).StreamName).cast::<u16>();
            let name = std::slice::from_raw_parts(name, units);
            ((*entry).NextEntryOffset as usize, name)
        };
        if !usual.iter().any(|u| eq_ignore_case(u, name)) {
            return Ok(true);
        }
        if next == 0 {
            return Ok(false);
        }
        at += next;
    }
}

/// Opens the file at `path` (a link itself) to read its contents, with
/// `more` flags. Unlike the others it can't open a folder, and doesn't use
/// the right to read what the user may not.
pub(crate) fn open_contents(
    path: &[u16],
    access: u32,
    more: u32,
    share: u32,
) -> io::Result<Handle> {
    let access = access | FILE_READ_DATA | FILE_READ_ATTRIBUTES | SYNCHRONIZE;
    open_verbatim(
        verbatim(path),
        access,
        FILE_FLAG_OPEN_REPARSE_POINT | more,
        share,
    )
}

/// Reading through this handle leaves the time of last access alone. Needs
/// the right to write attributes.
pub(crate) fn keep_access_time(h: &Handle) {
    // Documented for SetFileTime: no operation on the handle changes it.
    let never = FILETIME {
        dwLowDateTime: u32::MAX,
        dwHighDateTime: u32::MAX,
    };
    // SAFETY: the handle is open; the times that are null stay as they are.
    unsafe { SetFileTime(h.0, ptr::null(), &never, ptr::null()) };
}

/// The path the OS reports for an open handle, with every junction and
/// symlink in its parent chain resolved and short names expanded, brought
/// to the normalized `C:\a\b` form of [`normalize`]. Paths that are not on
/// a drive letter (UNC, volume GUID) are an `InvalidData` error.
pub(crate) fn final_path(h: &Handle) -> io::Result<Vec<u16>> {
    // `normalize` strips the `\\?\` prefix and rejects non-drive forms.
    normalize(&final_form(h.0)?).map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))
}

/// Like [`final_path`], but also for `\\server\share\…`, and for a handle
/// of the standard library. Without the `\\?\` prefix.
pub(crate) fn real_path(h: HANDLE) -> io::Result<Vec<u16>> {
    let path = final_form(h)?;
    let wide = |s: &str| s.encode_utf16().collect::<Vec<u16>>();
    if let Some(rest) = path.strip_prefix(&wide(r"\\?\UNC\")[..]) {
        return Ok([&wide(r"\\"), rest].concat());
    }
    let rest = path.strip_prefix(&wide(r"\\?\")[..]);
    Ok(rest.map_or_else(|| path.clone(), <[u16]>::to_vec))
}

fn final_form(h: HANDLE) -> io::Result<Vec<u16>> {
    let mut buf: Vec<u16> = vec![0; 512];
    loop {
        // SAFETY: the handle is open and `buf` is writable for its length.
        let n = unsafe {
            GetFinalPathNameByHandleW(
                h,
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
            return Ok(buf);
        }
        // Too small: `n` is the size needed, NUL included.
        buf.resize(n, 0);
    }
}

/// `path` (normalized) with its short (8.3) names expanded. Links are not
/// resolved: a junction in the path keeps its own name. `None` when the path
/// cannot be read.
pub(crate) fn long_path(path: &[u16]) -> Option<Vec<u16>> {
    let mut input = verbatim(path);
    input.push(0);
    let mut buf: Vec<u16> = vec![0; 512];
    loop {
        // SAFETY: `input` is NUL terminated and `buf` is writable for its
        // length.
        let n = unsafe { GetLongPathNameW(input.as_ptr(), buf.as_mut_ptr(), buf.len() as u32) };
        let n = n as usize;
        if n == 0 {
            return None;
        }
        if n < buf.len() {
            buf.truncate(n);
            return normalize(&buf).ok();
        }
        // Too small: `n` is the size needed, NUL included.
        buf.resize(n + 1, 0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cleanup::delete::tests::{Fixture, norm};
    use std::path::Path;
    use windows_sys::Win32::Storage::FileSystem::{
        DELETE, FILE_RENAME_INFO, FileRenameInfoEx, SetFileInformationByHandle,
    };

    /// Renames with POSIX semantics, the most permissive rename there is.
    fn posix_rename(from: &Path, to: &Path) -> io::Result<()> {
        const REPLACE_IF_EXISTS_AND_POSIX: u32 = 0x3;
        let h = open_entry(&norm(from), DELETE | SYNCHRONIZE)?;
        let to = verbatim(&norm(to));
        let size = size_of::<FILE_RENAME_INFO>() + to.len() * 2;
        let mut buf = vec![0u64; size.div_ceil(8)];
        let info = buf.as_mut_ptr().cast::<FILE_RENAME_INFO>();
        // SAFETY: `buf` is aligned and has room for the header and the name,
        // and is zeroed past it.
        let ok = unsafe {
            (*info).Anonymous.Flags = REPLACE_IF_EXISTS_AND_POSIX;
            (*info).FileNameLength = (to.len() * 2) as u32;
            let name = ptr::addr_of_mut!((*info).FileName).cast::<u16>();
            ptr::copy_nonoverlapping(to.as_ptr(), name, to.len());
            SetFileInformationByHandle(h.raw(), FileRenameInfoEx, info.cast(), size as u32)
        };
        if ok == 0 {
            Err(io::Error::last_os_error())
        } else {
            Ok(())
        }
    }

    #[test]
    fn a_held_folder_and_its_ancestors_cannot_be_moved() {
        let f = Fixture::new("hold");
        let child = f.file(r"g\p\c.txt", 10);
        let sub = f.mkdir(r"g\p\sub");
        let (g, p) = (f.path("g"), f.path(r"g\p"));
        let (g2, p2) = (f.path("g2"), f.path(r"g\p2"));
        let rename = |a: &Path, b: &Path| std::fs::rename(a, b);

        let held = hold_dir(&norm(&p)).unwrap();
        assert!(rename(&p, &p2).is_err(), "parent");
        assert!(posix_rename(&p, &p2).is_err(), "parent, POSIX");
        assert!(rename(&g, &g2).is_err(), "grandparent");
        assert!(posix_rename(&g, &g2).is_err(), "grandparent, POSIX");
        assert!(p.is_dir() && !g2.exists());
        // What recycling does to the children, a move on the same Volume,
        // still works.
        rename(&child, &f.path("moved.txt")).unwrap();
        rename(&sub, &f.path("moved")).unwrap();

        drop(held);
        rename(&p, &p2).unwrap();
        rename(&g, &g2).unwrap();
        posix_rename(&g2, &g).unwrap();
    }
}

/// Real cloud files, for tests.
#[cfg(test)]
pub(crate) mod cloud {
    use std::os::windows::ffi::OsStrExt;
    use std::os::windows::fs::OpenOptionsExt;
    use std::path::Path;

    use windows_sys::Win32::Storage::FileSystem::{FILE_ATTRIBUTE_NORMAL, FILE_BASIC_INFO};

    /// A temp folder registered as a cloud sync root, so files in it can be
    /// made real, fully downloaded cloud files. Unregistered on drop.
    pub(crate) struct SyncRoot(Vec<u16>);

    impl SyncRoot {
        /// Fails the test where Windows has no cloud files filter: skipping
        /// it there would look like a pass in the CI log.
        pub(crate) fn new(dir: &Path) -> Self {
            use windows_sys::Win32::Storage::CloudFilters::{
                CF_HYDRATION_POLICY_PROGRESSIVE, CF_POPULATION_POLICY_ALWAYS_FULL,
                CF_REGISTER_FLAG_DISABLE_ON_DEMAND_POPULATION_ON_ROOT, CF_SYNC_POLICIES,
                CF_SYNC_REGISTRATION, CfRegisterSyncRoot,
            };
            let mut root = dir.as_os_str().encode_wide().collect::<Vec<u16>>();
            root.push(0);
            let name: Vec<u16> = "SpaceHunterTest\0".encode_utf16().collect();
            let registration = CF_SYNC_REGISTRATION {
                StructSize: size_of::<CF_SYNC_REGISTRATION>() as u32,
                ProviderName: name.as_ptr(),
                ProviderVersion: name.as_ptr(),
                ProviderId: windows_sys::core::GUID::from_u128(
                    0x5aace0de_0b1e_4c57_9d0a_2f6b7c1d3e4f,
                ),
                ..Default::default()
            };
            let mut policies = CF_SYNC_POLICIES {
                StructSize: size_of::<CF_SYNC_POLICIES>() as u32,
                ..Default::default()
            };
            // Allows files that are only online.
            policies.Hydration.Primary = CF_HYDRATION_POLICY_PROGRESSIVE;
            policies.Population.Primary = CF_POPULATION_POLICY_ALWAYS_FULL;
            // SAFETY: the strings are NUL terminated and, like the structs,
            // outlive the call.
            let hr = unsafe {
                CfRegisterSyncRoot(
                    root.as_ptr(),
                    &registration,
                    &policies,
                    CF_REGISTER_FLAG_DISABLE_ON_DEMAND_POPULATION_ON_ROOT,
                )
            };
            assert!(hr >= 0, "no sync root, CfRegisterSyncRoot: {hr:#x}");
            SyncRoot(root)
        }

        /// Makes a file in it that has only a name and a size. No provider is
        /// there to give it more.
        pub(crate) fn online_only(&self, name: &str, size: i64) {
            use windows_sys::Win32::Storage::CloudFilters::{
                CF_CREATE_FLAG_STOP_ON_ERROR, CF_FS_METADATA,
                CF_PLACEHOLDER_CREATE_FLAG_MARK_IN_SYNC, CF_PLACEHOLDER_CREATE_INFO,
                CfCreatePlaceholders,
            };
            let name: Vec<u16> = name.encode_utf16().chain([0]).collect();
            let id = *b"test";
            let mut file = CF_PLACEHOLDER_CREATE_INFO {
                RelativeFileName: name.as_ptr(),
                FsMetadata: CF_FS_METADATA {
                    BasicInfo: FILE_BASIC_INFO {
                        FileAttributes: FILE_ATTRIBUTE_NORMAL,
                        ..Default::default()
                    },
                    FileSize: size,
                },
                FileIdentity: id.as_ptr().cast(),
                FileIdentityLength: id.len() as u32,
                Flags: CF_PLACEHOLDER_CREATE_FLAG_MARK_IN_SYNC,
                ..Default::default()
            };
            // SAFETY: the folder is NUL terminated; `file` and what it points
            // to outlive the call; the count is not asked for.
            let hr = unsafe {
                CfCreatePlaceholders(
                    self.0.as_ptr(),
                    &mut file,
                    1,
                    CF_CREATE_FLAG_STOP_ON_ERROR,
                    std::ptr::null_mut(),
                )
            };
            assert!(hr >= 0, "CfCreatePlaceholders: 0x{hr:08X}");
        }

        /// Makes `path` a placeholder that is in sync and fully downloaded.
        pub(crate) fn convert(&self, path: &Path) {
            use std::os::windows::io::AsRawHandle;
            use windows_sys::Win32::Storage::CloudFilters::{
                CF_CONVERT_FLAG_MARK_IN_SYNC, CfConvertToPlaceholder,
            };
            let file = std::fs::OpenOptions::new()
                .read(true)
                .write(true)
                .custom_flags(0x0200_0000) // FILE_FLAG_BACKUP_SEMANTICS
                .open(path)
                .unwrap();
            let id = *b"test";
            // SAFETY: the handle is open with write access; `id` is readable
            // for its length; no USN and no overlapped call.
            let hr = unsafe {
                CfConvertToPlaceholder(
                    file.as_raw_handle().cast(),
                    id.as_ptr().cast(),
                    id.len() as u32,
                    CF_CONVERT_FLAG_MARK_IN_SYNC,
                    std::ptr::null_mut(),
                    std::ptr::null_mut(),
                )
            };
            assert!(hr >= 0, "CfConvertToPlaceholder: 0x{hr:08X}");
        }
    }

    impl Drop for SyncRoot {
        fn drop(&mut self) {
            use windows_sys::Win32::Storage::CloudFilters::CfUnregisterSyncRoot;
            // SAFETY: the path is NUL terminated.
            unsafe { CfUnregisterSyncRoot(self.0.as_ptr()) };
        }
    }
}
