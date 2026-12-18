//! Walk Scan: parallel folder walk used when the app is not elevated or the
//! Volume is not NTFS. Windows only.
//!
//! Folders are opened (never files, so cloud placeholders stay un-hydrated)
//! and listed with `FileIdExtdDirectoryInfo`, which yields name, file id,
//! sizes, attributes and times in one call; file systems without that class
//! (FAT, exFAT, some SMB servers) are listed with `FileIdBothDirectoryInfo`.
//! Worker tasks on a rayon scope walk one folder each and ship entries in
//! batches to a single builder thread that owns the `TreeBuilder`. The
//! pure policy (what to descend, flags, fallbacks) lives in `walk_policy`.

use std::cell::RefCell;
use std::collections::HashSet;
use std::io;
use std::mem::offset_of;
use std::path::Path;
use std::ptr;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, SyncSender, sync_channel};

use windows_sys::Win32::Foundation::{CloseHandle, GetLastError, HANDLE, INVALID_HANDLE_VALUE};
use windows_sys::Win32::Storage::FileSystem::{
    CreateFileW, FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT, FILE_ID_BOTH_DIR_INFO,
    FILE_ID_EXTD_DIR_INFO, FILE_LIST_DIRECTORY, FILE_SHARE_DELETE, FILE_SHARE_READ,
    FILE_SHARE_WRITE, FileIdBothDirectoryInfo, FileIdExtdDirectoryInfo, GetCompressedFileSizeW,
    GetFileInformationByHandleEx, GetVolumeInformationByHandleW, INVALID_FILE_SIZE, OPEN_EXISTING,
};

use super::walk_policy::{
    FILE_ATTRIBUTE_DIRECTORY, FILE_SUPPORTS_HARD_LINKS, both_reparse_tag, classify,
    extd_listing_unsupported, link_id, listing_ended, needs_allocation_query,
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
    /// What hard links are grouped by; `None` when unknown.
    link_id: Option<u128>,
}

#[derive(Default)]
struct Batch {
    ents: Vec<Ent>,
    pool: Vec<u16>,
    /// Folders that could not be listed.
    denied: Vec<u64>,
}

/// State every folder task shares.
struct Shared<'a> {
    tx: SyncSender<Batch>,
    next_key: AtomicU64,
    cancel: &'a CancelToken,
    /// Set once `FileIdExtdDirectoryInfo` turns out to be unsupported.
    both_class: AtomicBool,
    /// The volume has hard links, so file ids group them.
    hard_links: bool,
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
    let (tx, rx) = sync_channel::<Batch>(64);
    let shared = Shared {
        tx,
        next_key: AtomicU64::new(1),
        cancel,
        both_class: AtomicBool::new(false),
        hard_links: volume_has_hard_links(&root_handle),
    };

    let mut root_result = Ok(());
    let tree = std::thread::scope(|ts| {
        let builder = ts.spawn(move || build(&root_name, rx, progress, cancel));
        let shared = shared;
        rayon::scope(|s| {
            root_result = walk_dir(s, root_handle, 0, &base, &shared);
        });
        // Dropping the last sender ends the builder's loop.
        drop(shared);
        builder.join().expect("builder thread panicked")
    });
    // The root has no node to flag, so an unreadable root is an error.
    if let Err(code) = root_result {
        return Err(ScanError::Io(io::Error::from_raw_os_error(code as i32)));
    }
    match tree {
        Some(tree) if !cancel.is_cancelled() => Ok(tree),
        _ => Err(ScanError::Cancelled),
    }
}

/// Whether the volume holding `handle` supports hard links. A failed query
/// counts as "no": ids are then not used for grouping.
fn volume_has_hard_links(handle: &Handle) -> bool {
    let mut flags = 0u32;
    // SAFETY: the handle is open; `flags` is a valid out pointer and every
    // other buffer is null with a zero length, which the API permits.
    let ok = unsafe {
        GetVolumeInformationByHandleW(
            handle.0,
            ptr::null_mut(),
            0,
            ptr::null_mut(),
            ptr::null_mut(),
            &mut flags,
            ptr::null_mut(),
            0,
        )
    };
    ok != 0 && flags & FILE_SUPPORTS_HARD_LINKS != 0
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

/// Lists one folder, sending its entries and spawning a task per subfolder.
fn walk_dir<'s>(
    scope: &rayon::Scope<'s>,
    handle: Handle,
    key: u64,
    path: &[u16],
    shared: &'s Shared<'s>,
) -> Result<(), u32> {
    if shared.cancel.is_cancelled() {
        return Ok(());
    }
    let mut batch = Batch::default();
    let ok = BUF.with(|b| {
        let mut buf = b.take();
        if buf.len() < BUF_BYTES / 8 {
            buf.resize(BUF_BYTES / 8, 0);
        }
        let ok = list(scope, &handle, key, path, shared, &mut buf, &mut batch);
        b.replace(buf);
        ok
    });
    drop(handle);
    if ok.is_err() {
        batch.denied.push(key);
    }
    if !batch.ents.is_empty() || !batch.denied.is_empty() {
        let _ = shared.tx.send(batch);
    }
    ok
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

fn list<'s>(
    scope: &rayon::Scope<'s>,
    handle: &Handle,
    key: u64,
    path: &[u16],
    shared: &'s Shared<'s>,
    buf: &mut [u64],
    batch: &mut Batch,
) -> Result<(), u32> {
    let mut subdirs: Vec<(u64, Vec<u16>)> = Vec::new();
    let mut first_call = true;
    loop {
        let both = shared.both_class.load(Ordering::Relaxed);
        let class = if both {
            FileIdBothDirectoryInfo
        } else {
            FileIdExtdDirectoryInfo
        };
        // SAFETY: `buf` is a live, writable, 8-byte aligned buffer of the
        // stated length. The first call starts the listing; later ones resume.
        let r = unsafe {
            GetFileInformationByHandleEx(
                handle.0,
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
                shared.both_class.store(true, Ordering::Relaxed);
                continue;
            }
            if !listing_ended(first_call, err) {
                // Partial listing: keep what we have but flag the folder.
                spawn_subdirs(scope, subdirs, shared);
                return Err(err);
            }
            break;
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
                let start = batch.pool.len() as u32;
                batch.pool.extend_from_slice(name);
                let span = (start, name.len() as u32);
                let is_dir = raw.attrs & FILE_ATTRIBUTE_DIRECTORY != 0;
                let (descend, flags) = classify(raw.attrs, raw.tag, is_dir);
                if is_dir {
                    let k = shared.next_key.fetch_add(1, Ordering::Relaxed);
                    batch.ents.push(Ent {
                        parent: key,
                        key: k,
                        is_dir: true,
                        name: span,
                        sizes: Sizes::default(),
                        modified: raw.written,
                        flags,
                        link_id: None,
                    });
                    if descend {
                        let mut p = path.to_vec();
                        p.push(BACKSLASH);
                        p.extend_from_slice(name);
                        subdirs.push((k, p));
                    }
                } else {
                    let mut allocated = raw.alloc.max(0) as u64;
                    let logical = raw.end.max(0) as u64;
                    if needs_allocation_query(raw.attrs, raw.tag, allocated, logical) {
                        // A successful query wins, even when it says 0.
                        allocated = query_allocation(path, name).unwrap_or(allocated);
                    }
                    batch.ents.push(Ent {
                        parent: key,
                        key: 0,
                        is_dir: false,
                        name: span,
                        sizes: Sizes { allocated, logical },
                        modified: raw.written,
                        flags,
                        link_id: link_id(raw.file_id, shared.hard_links),
                    });
                }
                if batch.ents.len() >= BATCH_ENTRIES {
                    let full = std::mem::take(batch);
                    let _ = shared.tx.send(full);
                }
            }
            if raw.next == 0 {
                break;
            }
            off += raw.next as usize;
        }
    }
    spawn_subdirs(scope, subdirs, shared);
    Ok(())
}

fn spawn_subdirs<'s>(
    scope: &rayon::Scope<'s>,
    subdirs: Vec<(u64, Vec<u16>)>,
    shared: &'s Shared<'s>,
) {
    for (k, p) in subdirs {
        scope.spawn(move |s| {
            if shared.cancel.is_cancelled() {
                return;
            }
            match open_dir(&p) {
                Ok(h) => {
                    let _ = walk_dir(s, h, k, &p, shared);
                }
                Err(_) => {
                    let _ = shared.tx.send(Batch {
                        denied: vec![k],
                        ..Batch::default()
                    });
                }
            }
        });
    }
}

/// Owns the `TreeBuilder`: pushes files as they arrive, holds folders until
/// the end so late "could not open" reports can flag them. Returns `None`
/// without building when the scan was cancelled.
fn build(
    root_name: &[u16],
    rx: Receiver<Batch>,
    progress: &ScanProgress,
    cancel: &CancelToken,
) -> Option<Tree> {
    let mut tb = TreeBuilder::new(0, root_name);
    let mut dirs: Vec<(u64, u64, Vec<u16>, i64, NodeFlags)> = Vec::new();
    let mut denied: HashSet<u64> = HashSet::new();
    for batch in rx {
        if cancel.is_cancelled() {
            // Keep draining so senders never block.
            continue;
        }
        let mut entries = 0u64;
        let mut bytes = 0u64;
        denied.extend(batch.denied.iter().copied());
        for e in &batch.ents {
            let name = &batch.pool[e.name.0 as usize..(e.name.0 + e.name.1) as usize];
            entries += 1;
            if e.is_dir {
                dirs.push((e.key, e.parent, name.to_vec(), e.modified, e.flags));
            } else {
                // Progress counts every link; the Tree counts one.
                bytes += e.sizes.allocated;
                tb.push_file(e.parent, name, e.sizes, e.modified, e.flags, e.link_id);
            }
        }
        progress.add(entries, bytes);
    }
    if cancel.is_cancelled() {
        return None;
    }
    for (key, parent, name, modified, mut flags) in dirs {
        if denied.contains(&key) {
            flags |= NodeFlags::ACCESS_DENIED;
        }
        tb.push_dir(key, parent, &name, modified, flags);
    }
    Some(tb.build())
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
        // "a.bin" sorts before "d\a2", so it is the counted link.
        let n1 = child(&t, t.root(), "a.bin");
        let d = child(&t, t.root(), "d");
        let n2 = child(&t, d, "a2");
        assert!(!t.flags(n1).contains(NodeFlags::EXTRA_LINK));
        assert!(t.flags(n2).contains(NodeFlags::EXTRA_LINK));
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
