//! Folder listing shared by Walk Scan and deletion.
//!
//! A folder handle is listed with `FileIdExtdDirectoryInfo`, which yields
//! name, file id, sizes, attributes, reparse tag and times in one call. File
//! systems without that class (FAT, exFAT, some SMB servers) are listed with
//! `FileIdBothDirectoryInfo`; once a first call is rejected, a shared flag
//! makes every later listing use the older class.

use std::io;
use std::mem::offset_of;
use std::sync::atomic::{AtomicBool, Ordering};

use windows_sys::Win32::Foundation::GetLastError;
use windows_sys::Win32::Storage::FileSystem::{
    FILE_ID_BOTH_DIR_INFO, FILE_ID_EXTD_DIR_INFO, FileIdBothDirectoryInfo, FileIdExtdDirectoryInfo,
    GetFileInformationByHandleEx,
};

use super::Handle;
use crate::scan::walk_policy::{both_reparse_tag, extd_listing_unsupported, listing_ended};

const BUF_BYTES: usize = 64 * 1024;

/// One entry of a folder listing (never `.` or `..`).
pub(crate) struct DirEntry<'b> {
    pub name: &'b [u16],
    pub attributes: u32,
    /// Only meaningful when `attributes` has `FILE_ATTRIBUTE_REPARSE_POINT`.
    pub reparse_tag: u32,
    /// Allocation size from the directory index, clamped at 0.
    pub allocated: u64,
    /// End of file, clamped at 0.
    pub logical: u64,
    /// `LastWriteTime` as a FILETIME.
    pub modified: i64,
    /// `None` when the file system reports no id (0).
    pub file_id: Option<u128>,
}

/// Lists folders through one reused, 8-byte aligned 64 KiB buffer.
#[derive(Default)]
pub(crate) struct Lister {
    buf: Vec<u64>,
}

impl Lister {
    /// Calls `f` for every entry of `dir`, in the order the file system
    /// returns them. `both_class` selects `FileIdBothDirectoryInfo` and is
    /// set (for this and every later listing that shares it) when the file
    /// system rejects `FileIdExtdDirectoryInfo`; it is re-read before every
    /// call. An error after some entries were passed to `f` is a partial
    /// listing; the error carries the raw OS code.
    pub(crate) fn list(
        &mut self,
        dir: &Handle,
        both_class: &AtomicBool,
        mut f: impl FnMut(DirEntry<'_>),
    ) -> io::Result<()> {
        if self.buf.len() < BUF_BYTES / 8 {
            self.buf.resize(BUF_BYTES / 8, 0);
        }
        let buf = &mut self.buf[..];
        let mut first_call = true;
        loop {
            let both = both_class.load(Ordering::Relaxed);
            let class = if both {
                FileIdBothDirectoryInfo
            } else {
                FileIdExtdDirectoryInfo
            };
            // SAFETY: `buf` is a live, writable, 8-byte aligned buffer of the
            // stated length. The first call starts the listing; later ones resume.
            let r = unsafe {
                GetFileInformationByHandleEx(
                    dir.raw(),
                    class,
                    buf.as_mut_ptr().cast(),
                    (buf.len() * 8) as u32,
                )
            };
            if r == 0 {
                // SAFETY: trivially safe.
                let err = unsafe { GetLastError() };
                if !both && extd_listing_unsupported(first_call, err) {
                    // Nothing was listed yet; retry this folder (and list every
                    // later one) with the older class.
                    both_class.store(true, Ordering::Relaxed);
                    continue;
                }
                if !listing_ended(first_call, err) {
                    return Err(io::Error::from_raw_os_error(err as i32));
                }
                return Ok(());
            }
            first_call = false;
            let mut off = 0usize;
            loop {
                // SAFETY: the OS wrote a chain of records of this class into
                // `buf`; `off` always lands on a record start within it.
                let raw = unsafe { read_raw(buf, off, both) };
                let name = raw.name;
                let dot = u16::from(b'.');
                let skip = name == [dot] || name == [dot, dot];
                if !skip {
                    f(DirEntry {
                        name,
                        attributes: raw.attrs,
                        reparse_tag: raw.tag,
                        allocated: raw.alloc.max(0) as u64,
                        logical: raw.end.max(0) as u64,
                        modified: raw.written,
                        file_id: (raw.file_id != 0).then_some(raw.file_id),
                    });
                }
                if raw.next == 0 {
                    break;
                }
                off += raw.next as usize;
            }
        }
    }
}

/// One listing record, whichever information class produced it.
struct Raw<'b> {
    next: u32,
    attrs: u32,
    tag: u32,
    name: &'b [u16],
    file_id: u128,
    end: i64,
    alloc: i64,
    written: i64,
}

/// Reads the record at `off` in `buf`.
///
/// # Safety
/// `off` must be the start of a record the OS wrote into `buf` with the
/// `FileIdBothDirectoryInfo` class when `both` is true, else with
/// `FileIdExtdDirectoryInfo`.
unsafe fn read_raw(buf: &[u64], off: usize, both: bool) -> Raw<'_> {
    let base: *const u8 = buf.as_ptr().cast();
    // SAFETY (whole body): per the contract, a complete, 8-byte aligned
    // record of the stated class starts at `off`, and its FileName holds
    // FileNameLength bytes of UTF-16 right after the fixed header.
    unsafe {
        if both {
            let rec = base.add(off).cast::<FILE_ID_BOTH_DIR_INFO>();
            let attrs = (*rec).FileAttributes;
            Raw {
                next: (*rec).NextEntryOffset,
                attrs,
                tag: both_reparse_tag(attrs, (*rec).EaSize),
                name: std::slice::from_raw_parts(
                    base.add(off + offset_of!(FILE_ID_BOTH_DIR_INFO, FileName))
                        .cast::<u16>(),
                    (*rec).FileNameLength as usize / 2,
                ),
                file_id: u128::from((*rec).FileId as u64),
                end: (*rec).EndOfFile,
                alloc: (*rec).AllocationSize,
                written: (*rec).LastWriteTime,
            }
        } else {
            let rec = base.add(off).cast::<FILE_ID_EXTD_DIR_INFO>();
            Raw {
                next: (*rec).NextEntryOffset,
                attrs: (*rec).FileAttributes,
                tag: (*rec).ReparsePointTag,
                name: std::slice::from_raw_parts(
                    base.add(off + offset_of!(FILE_ID_EXTD_DIR_INFO, FileName))
                        .cast::<u16>(),
                    (*rec).FileNameLength as usize / 2,
                ),
                file_id: u128::from_le_bytes((*rec).FileId.Identifier),
                end: (*rec).EndOfFile,
                alloc: (*rec).AllocationSize,
                written: (*rec).LastWriteTime,
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cleanup::path::{eq_ignore_case, normalize};
    use crate::fs::{final_path, open_dir};
    use std::fs;
    use std::path::{Path, PathBuf};
    use std::process::Command;
    use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};

    const FILE_ATTRIBUTE_DIRECTORY: u32 = 0x10;
    const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;
    const REPARSE_TAG_NAME_SURROGATE: u32 = 0x2000_0000;
    const FILE_LIST_DIRECTORY: u32 = 0x1;

    static COUNTER: AtomicU32 = AtomicU32::new(0);

    /// Unique temp folder, removed on drop (junctions first, unfollowed).
    struct Fixture {
        dir: PathBuf,
    }

    impl Fixture {
        fn new(tag: &str) -> Self {
            let n = COUNTER.fetch_add(1, Ordering::Relaxed);
            let dir =
                std::env::temp_dir().join(format!("sh-dirlist-{}-{tag}-{n}", std::process::id()));
            fs::create_dir_all(&dir).unwrap();
            Self { dir }
        }
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            // Removing a junction with remove_dir never touches its target.
            let _ = fs::remove_dir(self.dir.join("j"));
            let _ = fs::remove_dir_all(&self.dir);
        }
    }

    fn junction(link: &Path, target: &Path) {
        let out = Command::new("cmd")
            .arg("/C")
            .arg("mklink")
            .arg("/J")
            .arg(link)
            .arg(target)
            .output()
            .unwrap();
        assert!(out.status.success(), "mklink /J failed: {out:?}");
    }

    fn verbatim(p: &Path) -> Vec<u16> {
        format!(r"\\?\{}", p.display()).encode_utf16().collect()
    }

    #[test]
    fn dirlist_lists_names_and_attributes() {
        let f = Fixture::new("list");
        fs::write(f.dir.join("a.txt"), [1u8; 10]).unwrap();
        fs::create_dir(f.dir.join("sub")).unwrap();
        junction(&f.dir.join("j"), &f.dir.join("sub"));

        let h = open_dir(&verbatim(&f.dir), FILE_LIST_DIRECTORY).unwrap();
        let both = AtomicBool::new(false);
        let mut lister = Lister::default();
        let mut got: Vec<(String, u32, u32, u64, i64)> = Vec::new();
        lister
            .list(&h, &both, |e| {
                got.push((
                    String::from_utf16(e.name).unwrap(),
                    e.attributes,
                    e.reparse_tag,
                    e.logical,
                    e.modified,
                ))
            })
            .unwrap();
        got.sort();
        let names: Vec<&str> = got.iter().map(|g| g.0.as_str()).collect();
        assert_eq!(names, ["a.txt", "j", "sub"]);

        let (_, attrs, _, logical, modified) = got[0];
        assert_eq!(attrs & FILE_ATTRIBUTE_DIRECTORY, 0);
        assert_eq!(logical, 10);
        assert!(modified > 0);

        let (_, attrs, tag, _, _) = got[1];
        assert_ne!(attrs & FILE_ATTRIBUTE_REPARSE_POINT, 0);
        assert_ne!(tag & REPARSE_TAG_NAME_SURROGATE, 0, "tag {tag:#x}");

        let (_, attrs, _, _, _) = got[2];
        assert_ne!(attrs & FILE_ATTRIBUTE_DIRECTORY, 0);
        assert_eq!(attrs & FILE_ATTRIBUTE_REPARSE_POINT, 0);
    }

    #[test]
    fn final_path_resolves_junction_parent() {
        let f = Fixture::new("final");
        let real = f.dir.join("real");
        fs::create_dir_all(real.join("inner")).unwrap();
        junction(&f.dir.join("j"), &real);

        let h = open_dir(
            &verbatim(&f.dir.join("j").join("inner")),
            FILE_LIST_DIRECTORY,
        )
        .unwrap();
        let got = final_path(&h).unwrap();

        let want = fs::canonicalize(real.join("inner")).unwrap();
        let want: Vec<u16> = want.as_os_str().to_string_lossy().encode_utf16().collect();
        let want = normalize(&want).unwrap();
        assert!(
            eq_ignore_case(&got, &want),
            "{} != {}",
            String::from_utf16_lossy(&got),
            String::from_utf16_lossy(&want)
        );
        // Already normalized: no `\\?\` prefix.
        assert_ne!(got[0], u16::from(b'\\'));
    }
}
