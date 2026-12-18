//! Walk Scan: parallel folder walk used when the app is not elevated or the
//! Volume is not NTFS. Windows only.
//!
//! Folders are opened (never files, so cloud placeholders stay un-hydrated)
//! and listed with `FileIdExtdDirectoryInfo`, which yields name, file id,
//! sizes, attributes and times in one call. Worker tasks on a rayon scope
//! walk one folder each and ship entries in batches to a single builder
//! thread that owns the `TreeBuilder` and the hard-link set.

use std::cell::RefCell;
use std::collections::HashSet;
use std::io;
use std::mem::offset_of;
use std::path::Path;
use std::ptr;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, SyncSender, sync_channel};

use windows_sys::Win32::Foundation::{
    CloseHandle, ERROR_NO_MORE_FILES, GetLastError, HANDLE, INVALID_HANDLE_VALUE,
};
use windows_sys::Win32::Storage::FileSystem::{
    CreateFileW, FILE_ATTRIBUTE_COMPRESSED, FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_OFFLINE,
    FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS, FILE_ATTRIBUTE_RECALL_ON_OPEN,
    FILE_ATTRIBUTE_REPARSE_POINT, FILE_ATTRIBUTE_SPARSE_FILE, FILE_FLAG_BACKUP_SEMANTICS,
    FILE_FLAG_OPEN_REPARSE_POINT, FILE_ID_EXTD_DIR_INFO, FILE_LIST_DIRECTORY, FILE_SHARE_DELETE,
    FILE_SHARE_READ, FILE_SHARE_WRITE, FileIdExtdDirectoryInfo, GetCompressedFileSizeW,
    GetFileInformationByHandleEx, INVALID_FILE_SIZE, OPEN_EXISTING,
};

use crate::scan::{CancelToken, ScanError, ScanProgress};
use crate::tree::{NodeFlags, Sizes, Tree, TreeBuilder};

const BUF_BYTES: usize = 64 * 1024;
const BATCH_ENTRIES: usize = 4096;
const BACKSLASH: u16 = b'\\' as u16;

/// A file or folder seen while listing; names live in the batch's pool.
struct Ent {
    parent: u64,
    /// Folder key; unused for files.
    key: u64,
    is_dir: bool,
    name: (u32, u32),
    sizes: Sizes,
    modified: i64,
    flags: NodeFlags,
    /// FILE_ID_128 as an integer; 0 means "no id".
    file_id: u128,
}

#[derive(Default)]
struct Batch {
    ents: Vec<Ent>,
    pool: Vec<u16>,
    /// Folders that could not be listed.
    denied: Vec<u64>,
}

/// Scans `root` without following junctions or symlinks and without opening
/// any file. The Tree's root name is `root` without a trailing backslash.
pub fn walk_scan(
    root: &Path,
    progress: &ScanProgress,
    cancel: &CancelToken,
) -> Result<Tree, ScanError> {
    if cancel.is_cancelled() {
        return Err(ScanError::Cancelled);
    }
    let abs = std::path::absolute(root)?;
    let wide: Vec<u16> = {
        use std::os::windows::ffi::OsStrExt;
        abs.as_os_str().encode_wide().collect()
    };
    let (root_name, base) = split_root(&wide);

    // The root must open; everything below it is best effort.
    let root_handle = open_dir(&base)?;
    let next_key = AtomicU64::new(1);
    let (tx, rx) = sync_channel::<Batch>(64);

    let mut root_result = Ok(());
    let tree = std::thread::scope(|ts| {
        let builder = ts.spawn(move || build(&root_name, rx, progress));
        rayon::scope(|s| {
            root_result = walk_dir(s, root_handle, 0, &base, &tx, &next_key, cancel);
        });
        drop(tx);
        builder.join().expect("builder thread panicked")
    });
    // The root has no node to flag, so an unreadable root is an error.
    if let Err(code) = root_result {
        return Err(ScanError::Io(io::Error::from_raw_os_error(code as i32)));
    }
    if cancel.is_cancelled() {
        return Err(ScanError::Cancelled);
    }
    Ok(tree)
}

/// Splits an absolute path into the Tree root name (no trailing `\`, no
/// `\\?\` prefix) and the `\\?\` form used for all Win32 calls (no trailing
/// `\`).
fn split_root(wide: &[u16]) -> (Vec<u16>, Vec<u16>) {
    let s: Vec<u16> = wide
        .iter()
        .map(|&c| if c == u16::from(b'/') { BACKSLASH } else { c })
        .collect();
    let mut name = s.clone();
    while name.len() > 1 && name.last() == Some(&BACKSLASH) {
        name.pop();
    }
    let verbatim: Vec<u16> = r"\\?\".encode_utf16().collect();
    let unc_verbatim: Vec<u16> = r"\\?\UNC\".encode_utf16().collect();
    let base = if name.starts_with(&verbatim) {
        name.clone()
    } else if name.starts_with(&[BACKSLASH, BACKSLASH]) {
        let mut b = unc_verbatim;
        b.extend_from_slice(&name[2..]);
        b
    } else {
        let mut b = verbatim;
        b.extend_from_slice(&name);
        b
    };
    (name, base)
}

/// Opens a folder for listing. `path` has no trailing backslash.
fn open_dir(path: &[u16]) -> Result<Handle, ScanError> {
    let mut p = path.to_vec();
    // A trailing backslash keeps `\\?\C:` from naming the volume device.
    p.push(BACKSLASH);
    p.push(0);
    // SAFETY: `p` is NUL terminated; no security attributes or template.
    let h = unsafe {
        CreateFileW(
            p.as_ptr(),
            FILE_LIST_DIRECTORY,
            FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
            ptr::null(),
            OPEN_EXISTING,
            FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT,
            ptr::null_mut(),
        )
    };
    if h == INVALID_HANDLE_VALUE {
        Err(ScanError::Io(io::Error::last_os_error()))
    } else {
        Ok(Handle(h))
    }
}

struct Handle(HANDLE);

// SAFETY: a directory handle may be used from any thread.
unsafe impl Send for Handle {}

impl Drop for Handle {
    fn drop(&mut self) {
        // SAFETY: the handle is valid and closed exactly once.
        unsafe { CloseHandle(self.0) };
    }
}

thread_local! {
    /// 8-byte aligned listing buffer, reused by every folder a thread walks.
    static BUF: RefCell<Vec<u64>> = const { RefCell::new(Vec::new()) };
}

const REPARSE_TAG_NAME_SURROGATE: u32 = 0x2000_0000;
const ERROR_FILE_NOT_FOUND: u32 = 2;

/// Directory-index allocation can be stale for sparse and compressed files,
/// so those get a metadata query. Never for cloud placeholders: the query
/// must not recall them. Any reparse file is skipped too: the query follows
/// symlinks, and non-surrogate reparse files (dedup, WOF) keep their
/// directory-index value.
fn needs_allocation_query(attrs: u32) -> bool {
    const CLOUD: u32 = FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS
        | FILE_ATTRIBUTE_RECALL_ON_OPEN
        | FILE_ATTRIBUTE_OFFLINE
        | FILE_ATTRIBUTE_REPARSE_POINT;
    attrs & (FILE_ATTRIBUTE_SPARSE_FILE | FILE_ATTRIBUTE_COMPRESSED) != 0 && attrs & CLOUD == 0
}

/// `GetCompressedFileSizeW` on `dir\name`; `None` on failure.
fn query_allocation(dir: &[u16], name: &[u16]) -> Option<u64> {
    let mut p = dir.to_vec();
    p.push(BACKSLASH);
    p.extend_from_slice(name);
    p.push(0);
    let mut high = 0u32;
    // SAFETY: `p` is NUL terminated and `high` is a valid out pointer.
    let low = unsafe { GetCompressedFileSizeW(p.as_ptr(), &mut high) };
    // SAFETY: trivially safe.
    if low == INVALID_FILE_SIZE && unsafe { GetLastError() } != 0 {
        return None;
    }
    Some((u64::from(high) << 32) | u64::from(low))
}

/// Walk policy for an entry: whether to descend (folders only) and the flags
/// it carries. Only name-surrogate reparse points (junctions, symlinks, mount
/// points) are flagged REPARSE and never descended; other reparse folders
/// (cloud sync roots, dedup, ...) are walked like normal folders.
fn classify(attrs: u32, tag: u32, is_dir: bool) -> (bool, NodeFlags) {
    let mut f = NodeFlags::empty();
    let surrogate =
        attrs & FILE_ATTRIBUTE_REPARSE_POINT != 0 && tag & REPARSE_TAG_NAME_SURROGATE != 0;
    if surrogate {
        f |= NodeFlags::REPARSE;
    }
    if attrs
        & (FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS
            | FILE_ATTRIBUTE_RECALL_ON_OPEN
            | FILE_ATTRIBUTE_OFFLINE)
        != 0
    {
        f |= NodeFlags::CLOUD;
    }
    if !is_dir {
        if attrs & FILE_ATTRIBUTE_COMPRESSED != 0 {
            f |= NodeFlags::COMPRESSED;
        }
        if attrs & FILE_ATTRIBUTE_SPARSE_FILE != 0 {
            f |= NodeFlags::SPARSE;
        }
    }
    (is_dir && !surrogate, f)
}

/// Whether a failed listing call just means "no more entries". An empty
/// folder may report FILE_NOT_FOUND on the first call.
fn listing_ended(first_call: bool, err: u32) -> bool {
    err == ERROR_NO_MORE_FILES || (first_call && err == ERROR_FILE_NOT_FOUND)
}

/// Lists one folder, sending its entries and spawning a task per subfolder.
fn walk_dir<'s>(
    scope: &rayon::Scope<'s>,
    handle: Handle,
    key: u64,
    path: &[u16],
    tx: &'s SyncSender<Batch>,
    next_key: &'s AtomicU64,
    cancel: &'s CancelToken,
) -> Result<(), u32> {
    if cancel.is_cancelled() {
        return Ok(());
    }
    let mut batch = Batch::default();
    let ok = BUF.with(|b| {
        let mut buf = b.take();
        if buf.len() < BUF_BYTES / 8 {
            buf.resize(BUF_BYTES / 8, 0);
        }
        let ok = list(
            scope, &handle, key, path, tx, next_key, cancel, &mut buf, &mut batch,
        );
        b.replace(buf);
        ok
    });
    drop(handle);
    if ok.is_err() {
        batch.denied.push(key);
    }
    if !batch.ents.is_empty() || !batch.denied.is_empty() {
        let _ = tx.send(batch);
    }
    ok
}

#[allow(clippy::too_many_arguments)]
fn list<'s>(
    scope: &rayon::Scope<'s>,
    handle: &Handle,
    key: u64,
    path: &[u16],
    tx: &'s SyncSender<Batch>,
    next_key: &'s AtomicU64,
    cancel: &'s CancelToken,
    buf: &mut [u64],
    batch: &mut Batch,
) -> Result<(), u32> {
    let mut subdirs: Vec<(u64, Vec<u16>)> = Vec::new();
    let mut first_call = true;
    loop {
        // SAFETY: `buf` is a live, writable, 8-byte aligned buffer of the
        // stated length. The first call restarts the scan; later ones resume.
        let r = unsafe {
            GetFileInformationByHandleEx(
                handle.0,
                FileIdExtdDirectoryInfo,
                buf.as_mut_ptr().cast(),
                (buf.len() * 8) as u32,
            )
        };
        if r == 0 {
            // SAFETY: trivially safe.
            let err = unsafe { GetLastError() };
            if !listing_ended(first_call, err) {
                // Partial listing: keep what we have but flag the folder.
                spawn_subdirs(scope, subdirs, tx, next_key, cancel);
                return Err(err);
            }
            break;
        }
        first_call = false;
        let base: *const u8 = buf.as_ptr().cast();
        let mut off = 0usize;
        loop {
            // SAFETY: the OS wrote a chain of FILE_ID_EXTD_DIR_INFO records
            // into `buf`; `off` always lands on a record start within it.
            let rec = unsafe { base.add(off) }.cast::<FILE_ID_EXTD_DIR_INFO>();
            // SAFETY: records are 8-byte aligned and fully initialised.
            let (next, attrs, tag, name_len, file_id, end, alloc, written) = unsafe {
                (
                    (*rec).NextEntryOffset,
                    (*rec).FileAttributes,
                    (*rec).ReparsePointTag,
                    (*rec).FileNameLength as usize,
                    (*rec).FileId.Identifier,
                    (*rec).EndOfFile,
                    (*rec).AllocationSize,
                    (*rec).LastWriteTime,
                )
            };
            // SAFETY: FileName holds `name_len` bytes of UTF-16 after the
            // fixed header; the record is unaligned-safe to read as u16s.
            let name: &[u16] = unsafe {
                std::slice::from_raw_parts(
                    base.add(off + offset_of!(FILE_ID_EXTD_DIR_INFO, FileName))
                        .cast::<u16>(),
                    name_len / 2,
                )
            };
            let dot = u16::from(b'.');
            let skip = name == [dot] || name == [dot, dot];
            if !skip {
                let start = batch.pool.len() as u32;
                batch.pool.extend_from_slice(name);
                let span = (start, name.len() as u32);
                let is_dir = attrs & FILE_ATTRIBUTE_DIRECTORY != 0;
                let (descend, flags) = classify(attrs, tag, is_dir);
                if is_dir {
                    let k = next_key.fetch_add(1, Ordering::Relaxed);
                    batch.ents.push(Ent {
                        parent: key,
                        key: k,
                        is_dir: true,
                        name: span,
                        sizes: Sizes::default(),
                        modified: written,
                        flags,
                        file_id: 0,
                    });
                    if descend {
                        let mut p = path.to_vec();
                        p.push(BACKSLASH);
                        p.extend_from_slice(name);
                        subdirs.push((k, p));
                    }
                } else {
                    let mut allocated = alloc.max(0) as u64;
                    if needs_allocation_query(attrs) {
                        allocated = query_allocation(path, name).unwrap_or(allocated);
                    }
                    batch.ents.push(Ent {
                        parent: key,
                        key: 0,
                        is_dir: false,
                        name: span,
                        sizes: Sizes {
                            allocated,
                            logical: end.max(0) as u64,
                        },
                        modified: written,
                        flags,
                        file_id: u128::from_le_bytes(file_id),
                    });
                }
                if batch.ents.len() >= BATCH_ENTRIES {
                    let full = std::mem::take(batch);
                    let _ = tx.send(full);
                }
            }
            if next == 0 {
                break;
            }
            off += next as usize;
        }
    }
    spawn_subdirs(scope, subdirs, tx, next_key, cancel);
    Ok(())
}

fn spawn_subdirs<'s>(
    scope: &rayon::Scope<'s>,
    subdirs: Vec<(u64, Vec<u16>)>,
    tx: &'s SyncSender<Batch>,
    next_key: &'s AtomicU64,
    cancel: &'s CancelToken,
) {
    for (k, p) in subdirs {
        scope.spawn(move |s| {
            if cancel.is_cancelled() {
                return;
            }
            match open_dir(&p) {
                Ok(h) => {
                    let _ = walk_dir(s, h, k, &p, tx, next_key, cancel);
                }
                Err(_) => {
                    let _ = tx.send(Batch {
                        denied: vec![k],
                        ..Batch::default()
                    });
                }
            }
        });
    }
}

/// Owns the `TreeBuilder`: pushes files as they arrive, holds folders until
/// the end so late "could not open" reports can flag them.
fn build(root_name: &[u16], rx: Receiver<Batch>, progress: &ScanProgress) -> Tree {
    let mut tb = TreeBuilder::new(0, root_name);
    let mut seen: HashSet<u128> = HashSet::new();
    let mut dirs: Vec<(u64, u64, Vec<u16>, i64, NodeFlags)> = Vec::new();
    let mut denied: HashSet<u64> = HashSet::new();
    for batch in rx {
        let mut entries = 0u64;
        let mut bytes = 0u64;
        denied.extend(batch.denied.iter().copied());
        for e in &batch.ents {
            let name = &batch.pool[e.name.0 as usize..(e.name.0 + e.name.1) as usize];
            entries += 1;
            if e.is_dir {
                dirs.push((e.key, e.parent, name.to_vec(), e.modified, e.flags));
            } else {
                let mut flags = e.flags;
                if e.file_id != 0 && !seen.insert(e.file_id) {
                    flags |= NodeFlags::EXTRA_LINK;
                } else {
                    bytes += e.sizes.allocated;
                }
                tb.push_file(e.parent, name, e.sizes, e.modified, flags);
            }
        }
        progress.add(entries, bytes);
    }
    for (key, parent, name, modified, mut flags) in dirs {
        if denied.contains(&key) {
            flags |= NodeFlags::ACCESS_DENIED;
        }
        tb.push_dir(key, parent, &name, modified, flags);
    }
    tb.build()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scan::{CancelToken, ScanError, ScanProgress};
    use crate::tree::{NodeFlags, NodeId, Tree};
    use std::fs;
    use std::path::{Path, PathBuf};
    use std::process::Command;
    use std::sync::atomic::{AtomicU32, Ordering};

    const ATTR_DIR: u32 = FILE_ATTRIBUTE_DIRECTORY;
    const ATTR_REPARSE_DIR: u32 = FILE_ATTRIBUTE_DIRECTORY | FILE_ATTRIBUTE_REPARSE_POINT;

    #[test]
    fn classify_name_surrogates_are_flagged_and_not_descended() {
        // Junction and symlink folders.
        for tag in [0xA000_0003, 0xA000_000C] {
            let (descend, flags) = classify(ATTR_REPARSE_DIR, tag, true);
            assert!(!descend);
            assert!(flags.contains(NodeFlags::REPARSE));
        }
        // Symlink to a file.
        let (_, flags) = classify(FILE_ATTRIBUTE_REPARSE_POINT, 0xA000_000C, false);
        assert!(flags.contains(NodeFlags::REPARSE));
    }

    #[test]
    fn classify_cloud_reparse_folder_is_descended_without_reparse_flag() {
        let attrs = ATTR_REPARSE_DIR | FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS;
        let (descend, flags) = classify(attrs, 0x9000_001A, true);
        assert!(descend);
        assert!(!flags.contains(NodeFlags::REPARSE));
        assert!(flags.contains(NodeFlags::CLOUD));
    }

    #[test]
    fn classify_plain_entries() {
        assert_eq!(classify(ATTR_DIR, 0, true), (true, NodeFlags::empty()));
        assert_eq!(classify(0, 0, false), (false, NodeFlags::empty()));
        let (_, f) = classify(
            FILE_ATTRIBUTE_SPARSE_FILE | FILE_ATTRIBUTE_COMPRESSED,
            0,
            false,
        );
        assert_eq!(f, NodeFlags::SPARSE | NodeFlags::COMPRESSED);
    }

    #[test]
    fn allocation_query_only_for_local_sparse_or_compressed() {
        assert!(needs_allocation_query(FILE_ATTRIBUTE_SPARSE_FILE));
        assert!(needs_allocation_query(FILE_ATTRIBUTE_COMPRESSED));
        assert!(!needs_allocation_query(0));
        for a in [FILE_ATTRIBUTE_COMPRESSED, FILE_ATTRIBUTE_SPARSE_FILE] {
            assert!(!needs_allocation_query(a | FILE_ATTRIBUTE_REPARSE_POINT));
        }
        for cloud in [
            FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS,
            FILE_ATTRIBUTE_RECALL_ON_OPEN,
            FILE_ATTRIBUTE_OFFLINE,
        ] {
            assert!(!needs_allocation_query(FILE_ATTRIBUTE_SPARSE_FILE | cloud));
            assert!(!needs_allocation_query(FILE_ATTRIBUTE_COMPRESSED | cloud));
        }
    }

    #[test]
    fn walk_reports_real_allocation_of_a_sparse_file() {
        let f = Fixture::new("sparse");
        let p = f.dir.join("sparse.bin");
        fs::write(&p, [1u8; 4096]).unwrap();
        for args in [vec!["sparse", "setflag"], vec!["file", "seteof"]] {
            let mut c = Command::new("fsutil");
            c.args(&args).arg(&p);
            if args[0] == "file" {
                c.arg("1073741824");
            }
            assert!(c.output().unwrap().status.success(), "fsutil {args:?}");
        }
        let t = scan(&f.dir);
        let s = t.sizes(child(&t, t.root(), "sparse.bin"));
        assert_eq!(s.logical, 1 << 30);
        assert!(s.allocated > 0 && s.allocated <= 65536, "{}", s.allocated);
    }

    #[test]
    fn listing_errors_are_not_swallowed() {
        assert!(listing_ended(false, ERROR_NO_MORE_FILES));
        assert!(listing_ended(true, ERROR_NO_MORE_FILES));
        // FILE_NOT_FOUND means empty only on the first call.
        assert!(listing_ended(true, ERROR_FILE_NOT_FOUND));
        assert!(!listing_ended(false, ERROR_FILE_NOT_FOUND));
        // ACCESS_DENIED (5) and anything else is a failure.
        assert!(!listing_ended(true, 5));
        assert!(!listing_ended(false, 5));
    }

    static COUNTER: AtomicU32 = AtomicU32::new(0);

    /// Unique temp folder, removed (ACLs reset first) on drop.
    struct Fixture {
        dir: PathBuf,
    }

    impl Fixture {
        fn new(tag: &str) -> Self {
            let n = COUNTER.fetch_add(1, Ordering::Relaxed);
            let dir =
                std::env::temp_dir().join(format!("sh-test-{}-{tag}-{n}", std::process::id()));
            fs::create_dir_all(&dir).unwrap();
            Self { dir }
        }
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = Command::new("icacls")
                .arg(&self.dir)
                .args(["/reset", "/T", "/C", "/Q"])
                .output();
            // Remove a junction without touching its target.
            let _ = Command::new("cmd")
                .arg("/C")
                .arg("rmdir")
                .arg(self.dir.join("j"))
                .output();
            let verbatim = format!(r"\\?\{}", self.dir.display());
            let _ = fs::remove_dir_all(verbatim);
        }
    }

    fn scan(root: &Path) -> Tree {
        walk_scan(root, &ScanProgress::default(), &CancelToken::default()).unwrap()
    }

    fn child(t: &Tree, parent: NodeId, name: &str) -> NodeId {
        t.children(parent)
            .find(|&c| t.name_lossy(c) == name)
            .unwrap_or_else(|| panic!("no child {name}"))
    }

    #[test]
    fn walk_counts_files_and_sizes() {
        let f = Fixture::new("sizes");
        fs::write(f.dir.join("a.bin"), vec![7u8; 10_000]).unwrap();
        fs::create_dir(f.dir.join("d")).unwrap();
        fs::write(f.dir.join("d").join("b.bin"), [1u8]).unwrap();
        let t = scan(&f.dir);
        let root = t.root();
        assert_eq!(t.file_count(root), 2);
        let s = t.sizes(root);
        assert_eq!(s.logical, 10_001);
        assert!(s.allocated >= s.logical);
        let names: Vec<String> = t.children(root).map(|c| t.name_lossy(c)).collect();
        assert_eq!(names, ["a.bin", "d"]);
    }

    #[test]
    fn walk_counts_hard_links_once() {
        let f = Fixture::new("links");
        let a = f.dir.join("a.bin");
        fs::write(&a, vec![7u8; 10_000]).unwrap();
        fs::create_dir(f.dir.join("d")).unwrap();
        let t0 = scan(&f.dir);
        let before = t0.sizes(t0.root()).allocated;
        fs::hard_link(&a, f.dir.join("d").join("a2")).unwrap();
        let t = scan(&f.dir);
        assert_eq!(t.sizes(t.root()).allocated, before);
        let n1 = child(&t, t.root(), "a.bin");
        let d = child(&t, t.root(), "d");
        let n2 = child(&t, d, "a2");
        let extra = [n1, n2]
            .iter()
            .filter(|&&n| t.flags(n).contains(NodeFlags::EXTRA_LINK))
            .count();
        assert_eq!(extra, 1);
    }

    #[test]
    fn walk_does_not_follow_junctions() {
        let f = Fixture::new("junction");
        let target = f.dir.join("target");
        fs::create_dir(&target).unwrap();
        fs::write(target.join("big.bin"), vec![1u8; 1 << 20]).unwrap();
        let link = f.dir.join("j");
        let out = Command::new("cmd")
            .arg("/C")
            .arg("mklink")
            .arg("/J")
            .arg(&link)
            .arg(&target)
            .output()
            .unwrap();
        assert!(out.status.success(), "mklink failed");
        let t = scan(&f.dir);
        let j = child(&t, t.root(), "j");
        assert!(t.flags(j).contains(NodeFlags::REPARSE));
        assert_eq!(t.children(j).len(), 0);
        assert_eq!(t.sizes(j).logical, 0);
        assert_eq!(t.sizes(t.root()).logical, 1 << 20);
    }

    #[test]
    fn walk_flags_access_denied_and_continues() {
        let f = Fixture::new("denied");
        let locked = f.dir.join("locked");
        fs::create_dir(&locked).unwrap();
        fs::write(locked.join("secret.bin"), [1u8; 100]).unwrap();
        fs::write(f.dir.join("sibling.bin"), [1u8; 50]).unwrap();
        let out = Command::new("icacls")
            .arg(&locked)
            .args(["/deny", "*S-1-1-0:(RX)"])
            .output()
            .unwrap();
        assert!(out.status.success(), "icacls failed");
        let t = walk_scan(&f.dir, &ScanProgress::default(), &CancelToken::default())
            .expect("scan must succeed");
        let l = child(&t, t.root(), "locked");
        assert!(t.flags(l).contains(NodeFlags::ACCESS_DENIED));
        assert_eq!(t.sizes(child(&t, t.root(), "sibling.bin")).logical, 50);
        assert_eq!(t.file_count(t.root()), 1);
    }

    #[test]
    fn walk_handles_long_paths() {
        let f = Fixture::new("long");
        let mut deep = PathBuf::from(format!(r"\\?\{}", f.dir.display()));
        let mut comps = Vec::new();
        while deep.as_os_str().len() < 320 {
            let c = "x".repeat(40);
            deep.push(&c);
            comps.push(c);
        }
        fs::create_dir_all(&deep).unwrap();
        fs::write(deep.join("leaf.txt"), [1u8; 5]).unwrap();
        let t = scan(&f.dir);
        let mut node = t.root();
        for c in &comps {
            node = child(&t, node, c);
        }
        let leaf = child(&t, node, "leaf.txt");
        let got = String::from_utf16(&t.path_utf16(leaf)).unwrap();
        let want = deep.join("leaf.txt").display().to_string();
        let want = want.strip_prefix(r"\\?\").unwrap();
        assert_eq!(got, want);
        assert!(got.len() > 300);
    }

    #[test]
    fn walk_stops_when_cancelled() {
        let f = Fixture::new("cancel");
        fs::write(f.dir.join("a"), [1u8]).unwrap();
        let cancel = CancelToken::default();
        cancel.cancel();
        let r = walk_scan(&f.dir, &ScanProgress::default(), &cancel);
        assert!(matches!(r, Err(ScanError::Cancelled)));
    }

    #[test]
    fn walk_reports_progress() {
        let f = Fixture::new("progress");
        fs::write(f.dir.join("a"), [1u8]).unwrap();
        fs::create_dir(f.dir.join("d")).unwrap();
        fs::write(f.dir.join("d").join("b"), [1u8]).unwrap();
        let p = ScanProgress::default();
        walk_scan(&f.dir, &p, &CancelToken::default()).unwrap();
        assert!(p.entries() >= 3);
    }
}
