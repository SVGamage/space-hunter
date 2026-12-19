//! Recycling through the shell, the Recycle Bin, and DISM.
//!
//! Recycling re-checks a target exactly like permanent delete does (see
//! [`super::delete`]): the root is opened without following links, its final
//! path is checked against the Protected Paths, and every folder that is
//! listed is re-checked the same way. Only then are plain paths, each under
//! `MAX_PATH`, handed to `SHFileOperationW` in batches.

use std::io;
use std::os::windows::process::CommandExt;
use std::process::Command;
use std::ptr::{null, null_mut};
use std::sync::atomic::AtomicBool;

use windows_sys::Win32::Foundation::{
    ERROR_FILE_NOT_FOUND, ERROR_PATH_NOT_FOUND, ERROR_SUCCESS, GetLastError,
};
use windows_sys::Win32::Storage::FileSystem::{
    DELETE, FILE_READ_ATTRIBUTES, GetFileAttributesW, GetVolumeNameForVolumeMountPointW,
    INVALID_FILE_ATTRIBUTES, SYNCHRONIZE,
};
use windows_sys::Win32::System::Registry::{HKEY_CURRENT_USER, RRF_RT_REG_DWORD, RegGetValueW};
use windows_sys::Win32::System::SystemInformation::GetWindowsDirectoryW;
use windows_sys::Win32::UI::Shell::{
    FO_DELETE, FOF_ALLOWUNDO, FOF_NOCONFIRMATION, FOF_NOERRORUI, FOF_SILENT, SHERB_NOCONFIRMATION,
    SHERB_NOPROGRESSUI, SHERB_NOSOUND, SHEmptyRecycleBinW, SHFILEOPSTRUCTW, SHFileOperationW,
    SHQUERYRBINFO, SHQueryRecycleBinW,
};

use crate::cleanup::Scope;
use crate::cleanup::delete::{open_folder, open_root, os_code, report};
use crate::cleanup::plan::{PlanTarget, RecycleCapacity, capacity};
use crate::cleanup::protect::{Cursor, ProtectionIndex};
use crate::cleanup::run::{CleanupError, SkipReason, TargetOutcome};
use crate::fs::dirlist::Lister;
use crate::fs::{open_entry, verbatim};
use crate::scan::CancelToken;
use crate::scan::walk_policy::{FILE_ATTRIBUTE_DIRECTORY, is_cloud, is_name_surrogate};
use crate::volume::VolumeInfo;

const BACKSLASH: u16 = b'\\' as u16;
/// The shell's path limit in UTF-16 units, terminating NUL included.
const MAX_PATH: usize = 260;
/// Paths handed to one `SHFileOperationW` call.
const BATCH: usize = 64;
/// FILETIME ticks per day.
const TICKS_PER_DAY: i64 = 864_000_000_000;
/// `E_UNEXPECTED`: what `SHEmptyRecycleBinW` returns for an empty bin.
const E_UNEXPECTED: i32 = 0x8000_FFFF_u32 as i32;
const CREATE_NO_WINDOW: u32 = 0x0800_0000;
const BITBUCKET: &str = r"Software\Microsoft\Windows\CurrentVersion\Explorer\BitBucket\Volume\";

/// What the current user's Recycle Bin holds on one Volume.
#[derive(Copy, Clone, Debug, Default, Eq, PartialEq)]
pub struct RecycleBinInfo {
    pub bytes: u64,
    pub items: u64,
}

/// The current user's Recycle Bin on the Volume at `volume_root` (`C:\`).
pub fn query_recycle_bin(volume_root: &str) -> io::Result<RecycleBinInfo> {
    let root = wide(volume_root);
    let mut info = SHQUERYRBINFO {
        cbSize: size_of::<SHQUERYRBINFO>() as u32,
        ..Default::default()
    };
    // SAFETY: `root` is NUL terminated and `info` has `cbSize` set.
    let hr = unsafe { SHQueryRecycleBinW(root.as_ptr(), &mut info) };
    if hr < 0 {
        return Err(hresult_error(hr));
    }
    Ok(RecycleBinInfo {
        bytes: info.i64Size.max(0) as u64,
        items: info.i64NumItems.max(0) as u64,
    })
}

/// How much more the Recycle Bin on `volume` takes before it overflows
/// (R19). The settings come from the current user's `BitBucket` key for the
/// Volume; without it the cap is 5% of the Volume. A bin that cannot be
/// queried counts as empty.
pub fn recycle_capacity(volume: &VolumeInfo) -> RecycleCapacity {
    let (max_mb, nuke) = match volume_guid_of(&volume.root) {
        Some(guid) => {
            let key = format!("{BITBUCKET}{guid}");
            (
                registry_dword(&key, "MaxCapacity"),
                registry_dword(&key, "NukeOnDelete"),
            )
        }
        None => (None, None),
    };
    let bin = query_recycle_bin(&volume.root).map_or(0, |i| i.bytes);
    capacity(max_mb, nuke, volume.total_bytes, bin)
}

/// Empties the current user's Recycle Bin on the Volume at `volume_root`,
/// without confirmation, progress UI or sound.
pub(crate) fn empty_recycle_bin(volume_root: &str) -> io::Result<()> {
    #[cfg(test)]
    tests::check_shell_allowed("SHEmptyRecycleBinW");
    let root = wide(volume_root);
    // SAFETY: no owner window; `root` is NUL terminated.
    let hr = unsafe {
        SHEmptyRecycleBinW(
            null_mut(),
            root.as_ptr(),
            SHERB_NOCONFIRMATION | SHERB_NOPROGRESSUI | SHERB_NOSOUND,
        )
    };
    if hr >= 0 {
        return Ok(());
    }
    // An empty bin is reported as E_UNEXPECTED.
    if hr == E_UNEXPECTED && query_recycle_bin(volume_root).is_ok_and(|i| i.items == 0) {
        return Ok(());
    }
    Err(hresult_error(hr))
}

/// Sends `paths` (plain `C:\…` paths, each shorter than `MAX_PATH`) to the
/// Recycle Bin, silently. Paths the shell could not recycle stay in place;
/// the caller checks which.
#[cfg_attr(not(test), allow(dead_code))]
pub(crate) fn recycle(paths: &[Vec<u16>]) -> io::Result<()> {
    shell_delete(paths)
        .map_err(|rc| io::Error::other(format!("SHFileOperationW failed with 0x{rc:X}")))
}

/// `SHFileOperationW` `FO_DELETE` with undo, returning its (non-Win32)
/// result code on failure.
fn shell_delete(paths: &[Vec<u16>]) -> Result<(), i32> {
    if paths.is_empty() {
        return Ok(());
    }
    #[cfg(test)]
    tests::check_shell_allowed("SHFileOperationW");
    let from = shell_list(paths);
    let mut op = SHFILEOPSTRUCTW {
        hwnd: null_mut(),
        wFunc: FO_DELETE,
        pFrom: from.as_ptr(),
        pTo: null(),
        fFlags: (FOF_ALLOWUNDO | FOF_NOCONFIRMATION | FOF_NOERRORUI | FOF_SILENT) as u16,
        fAnyOperationsAborted: 0,
        hNameMappings: null_mut(),
        lpszProgressTitle: null(),
    };
    // SAFETY: `from` is a double-NUL-terminated list that outlives the call;
    // the other pointers are null as FO_DELETE allows.
    let rc = unsafe { SHFileOperationW(&mut op) };
    if rc != 0 {
        Err(rc)
    } else if op.fAnyOperationsAborted != 0 {
        Err(-1)
    } else {
        Ok(())
    }
}

/// `paths` as `SHFileOperationW` wants them: each NUL terminated, then one
/// more NUL.
fn shell_list(paths: &[Vec<u16>]) -> Vec<u16> {
    let mut v = Vec::with_capacity(paths.iter().map(|p| p.len() + 1).sum::<usize>() + 1);
    for p in paths {
        v.extend_from_slice(p);
        v.push(0);
    }
    v.push(0);
    v
}

/// Recycles `t`, adding what was sent to the bin and what was skipped to
/// `out`. It re-checks the target like `delete_target` does.
///
/// - [`Scope::Whole`] without an age filter recycles the root itself.
/// - [`Scope::Contents`] recycles the root's children; a child folder that
///   holds a Protected Path is entered instead and its children recycled.
/// - With `min_age_days`, only files (and links) old enough are recycled,
///   found recursively; folders stay.
///
/// Links are recycled as entries and never entered. Paths too long for the
/// shell are skipped as [`SkipReason::TooLong`]. Recycling frees nothing on
/// the Volume, so `out.freed` is not changed; a folder recycled whole counts
/// as one in `out.dirs`.
pub(crate) fn recycle_target(
    t: &PlanTarget,
    protection: &ProtectionIndex,
    now: i64,
    cancel: &CancelToken,
    out: &mut TargetOutcome,
) -> Result<(), CleanupError> {
    if cancel.is_cancelled() {
        return Err(CleanupError::Cancelled);
    }
    let Some(root) = open_root(t, protection, out) else {
        return Ok(());
    };
    let mut r = Recycler {
        cancel,
        out,
        newest_kept: t
            .filter
            .min_age_days
            .map(|d| now.saturating_sub(i64::from(d).saturating_mul(TICKS_PER_DAY))),
        batch: Vec::new(),
        lister: Lister::default(),
        both_class: AtomicBool::new(false),
    };
    let whole_entry = t.scope == Scope::Whole && (root.link || !root.is_dir);
    if t.scope == Scope::Whole && r.newest_kept.is_none() {
        r.add(root.path, root.is_dir && !root.link);
    } else if whole_entry {
        if !r.too_young(root.modified) {
            r.add(root.path, false);
        }
    } else {
        r.walk(root.path, root.cursor)?;
    }
    r.flush()
}

/// One path waiting for the shell.
struct Pending {
    path: Vec<u16>,
    /// A real folder (not a link), counted in `dirs`.
    is_dir: bool,
}

struct Recycler<'a> {
    cancel: &'a CancelToken,
    out: &'a mut TargetOutcome,
    /// Files written at or after this FILETIME are left alone.
    newest_kept: Option<i64>,
    batch: Vec<Pending>,
    lister: Lister,
    both_class: AtomicBool,
}

impl Recycler<'_> {
    /// Collects what to recycle below `root` (never `root` itself), depth
    /// first with an explicit stack.
    fn walk(&mut self, root: Vec<u16>, cursor: Cursor<'_>) -> Result<(), CleanupError> {
        let mut stack = vec![(root, cursor)];
        let mut entries: Vec<(Vec<u16>, u32, u32, i64)> = Vec::new();
        while let Some((path, cursor)) = stack.pop() {
            self.tick()?;
            let Some((dir, _)) = open_folder(self.out, &path, false) else {
                continue;
            };
            entries.clear();
            let listed = self.lister.list(&dir, &self.both_class, |e| {
                entries.push((e.name.to_vec(), e.attributes, e.reparse_tag, e.modified));
            });
            drop(dir);
            if let Err(e) = listed {
                report(self.out, path.clone(), os_code(&e));
            }
            for (name, attrs, tag, modified) in entries.drain(..) {
                self.tick()?;
                let mut child = Vec::with_capacity(path.len() + 1 + name.len());
                child.extend_from_slice(&path);
                child.push(BACKSLASH);
                child.extend_from_slice(&name);
                let c = cursor.child(&name);
                if !c.may_delete() {
                    self.out.skip(child, SkipReason::Protected);
                    continue;
                }
                if is_cloud(attrs, tag) {
                    self.out.skip(child, SkipReason::Cloud);
                    continue;
                }
                let is_dir = attrs & FILE_ATTRIBUTE_DIRECTORY != 0;
                if is_dir && !is_name_surrogate(attrs, tag) {
                    if self.newest_kept.is_none() && c.may_delete_subtree() {
                        self.add(child, true);
                    } else {
                        stack.push((child, c));
                    }
                    continue;
                }
                if !self.too_young(modified) {
                    self.add(child, false);
                }
            }
        }
        Ok(())
    }

    /// Queues one path, sending a full batch to the shell.
    fn add(&mut self, path: Vec<u16>, is_dir: bool) {
        if path.len() + 1 >= MAX_PATH {
            self.out.skip(path, SkipReason::TooLong);
            return;
        }
        self.batch.push(Pending { path, is_dir });
        if self.batch.len() >= BATCH {
            self.send();
        }
    }

    /// Sends what is queued, unless cancelled.
    fn flush(&mut self) -> Result<(), CleanupError> {
        if self.cancel.is_cancelled() {
            return Err(CleanupError::Cancelled);
        }
        self.send();
        Ok(())
    }

    /// Recycles the queued batch, then checks every path: one that is gone
    /// was recycled. After a failed batch the paths left are retried one by
    /// one, since the shell stops at the first failure.
    fn send(&mut self) {
        if self.batch.is_empty() || self.cancel.is_cancelled() {
            return;
        }
        let batch = std::mem::take(&mut self.batch);
        let paths: Vec<Vec<u16>> = batch.iter().map(|p| p.path.clone()).collect();
        let rc = shell_delete(&paths);
        let mut left = Vec::new();
        for p in batch {
            if gone(&p.path) {
                self.count(&p);
            } else {
                left.push(p);
            }
        }
        let retry = rc.is_err() && left.len() > 1;
        for p in left {
            let rc = if retry && !self.cancel.is_cancelled() {
                let r = shell_delete(std::slice::from_ref(&p.path));
                if gone(&p.path) {
                    self.count(&p);
                    continue;
                }
                r
            } else {
                rc
            };
            self.failed(p, rc);
        }
    }

    fn count(&mut self, p: &Pending) {
        if p.is_dir {
            self.out.dirs += 1;
        } else {
            self.out.files += 1;
        }
    }

    /// Records why a path the shell left in place could not go, from an
    /// attempt to open it for deletion.
    fn failed(&mut self, p: Pending, rc: Result<(), i32>) {
        match open_entry(&p.path, DELETE | FILE_READ_ATTRIBUTES | SYNCHRONIZE) {
            Err(e) => report(self.out, p.path, os_code(&e)),
            // It could be opened for deletion, so the reason is the shell's.
            Ok(_) => {
                let code = rc.err().unwrap_or(0) as u32;
                self.out.skip(p.path, SkipReason::Other(code));
            }
        }
    }

    fn too_young(&self, modified: i64) -> bool {
        self.newest_kept.is_some_and(|limit| modified >= limit)
    }

    fn tick(&self) -> Result<(), CleanupError> {
        if self.cancel.is_cancelled() {
            Err(CleanupError::Cancelled)
        } else {
            Ok(())
        }
    }
}

/// Whether nothing exists at `path` any more. Errors other than "not
/// found" count as still there.
fn gone(path: &[u16]) -> bool {
    let mut p = verbatim(path);
    p.push(0);
    // SAFETY: `p` is NUL terminated.
    if unsafe { GetFileAttributesW(p.as_ptr()) } != INVALID_FILE_ATTRIBUTES {
        return false;
    }
    // SAFETY: trivially safe; read right after the failed call.
    let err = unsafe { GetLastError() };
    err == ERROR_FILE_NOT_FOUND || err == ERROR_PATH_NOT_FOUND
}

/// Runs DISM's component store cleanup and waits for it. It cannot be
/// cancelled (R21). A non-zero exit is an error carrying the code.
pub(crate) fn component_store_cleanup() -> Result<(), CleanupError> {
    #[cfg(test)]
    tests::check_shell_allowed("dism.exe");
    let cmd = dism_command();
    let status = Command::new(&cmd[0])
        .args(&cmd[1..])
        .creation_flags(CREATE_NO_WINDOW)
        .status()?;
    if status.success() {
        Ok(())
    } else {
        let code = status.code().map_or_else(
            || "none".to_string(),
            |c| format!("{c} (0x{:08X})", c as u32),
        );
        Err(CleanupError::Io(io::Error::other(format!(
            "dism.exe /StartComponentCleanup exited with code {code}"
        ))))
    }
}

/// The DISM command line, executable path first.
pub(crate) fn dism_command() -> Vec<String> {
    let mut buf = vec![0u16; 260];
    // SAFETY: `buf` is writable for its length.
    let n = unsafe { GetWindowsDirectoryW(buf.as_mut_ptr(), buf.len() as u32) } as usize;
    if n > buf.len() {
        buf.resize(n, 0);
        // SAFETY: as above, with the size asked for.
        let m = unsafe { GetWindowsDirectoryW(buf.as_mut_ptr(), buf.len() as u32) } as usize;
        buf.truncate(if m < buf.len() { m } else { 0 });
    } else {
        buf.truncate(n);
    }
    let windir = if buf.is_empty() {
        r"C:\Windows".to_string()
    } else {
        String::from_utf16_lossy(&buf)
    };
    let windir = windir.trim_end_matches('\\');
    vec![
        format!(r"{windir}\System32\dism.exe"),
        "/Online".into(),
        "/Cleanup-Image".into(),
        "/StartComponentCleanup".into(),
        "/Quiet".into(),
    ]
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain([0]).collect()
}

fn hresult_error(hr: i32) -> io::Error {
    let u = hr as u32;
    if u & 0xFFFF_0000 == 0x8007_0000 {
        io::Error::from_raw_os_error((u & 0xFFFF) as i32)
    } else {
        io::Error::other(format!("HRESULT 0x{u:08X}"))
    }
}

/// The `{guid}` of the Volume mounted at `root` (`C:\`).
fn volume_guid_of(root: &str) -> Option<String> {
    let mut mount: Vec<u16> = root.encode_utf16().collect();
    if mount.last() != Some(&BACKSLASH) {
        mount.push(BACKSLASH);
    }
    mount.push(0);
    let mut name = [0u16; 64];
    // SAFETY: `mount` is NUL terminated and `name` is writable for its length.
    let ok = unsafe {
        GetVolumeNameForVolumeMountPointW(mount.as_ptr(), name.as_mut_ptr(), name.len() as u32)
    };
    if ok == 0 {
        return None;
    }
    let end = name.iter().position(|&c| c == 0).unwrap_or(name.len());
    volume_guid(&name[..end])
}

/// `{…}` out of a Volume name such as `\\?\Volume{…}\`.
fn volume_guid(name: &[u16]) -> Option<String> {
    let s = String::from_utf16(name).ok()?;
    let rest = s.strip_prefix(r"\\?\Volume")?;
    let end = rest.find('}')?;
    rest.starts_with('{').then(|| rest[..=end].to_string())
}

/// A `REG_DWORD` value under `HKEY_CURRENT_USER\key`.
fn registry_dword(key: &str, value: &str) -> Option<u32> {
    let key = wide(key);
    let value = wide(value);
    let mut data = 0u32;
    let mut size = size_of::<u32>() as u32;
    // SAFETY: the names are NUL terminated and `data` holds `size` bytes.
    let rc = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            key.as_ptr(),
            value.as_ptr(),
            RRF_RT_REG_DWORD,
            null_mut(),
            (&mut data as *mut u32).cast(),
            &mut size,
        )
    };
    (rc == ERROR_SUCCESS).then_some(data)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::cleanup::Scope;
    use crate::cleanup::delete::tests::{Fixture, norm, protection, reasons, target, u16s};
    use crate::cleanup::protect::Protect;
    use crate::cleanup::run::SkipReason;
    use crate::system::now_filetime;
    use std::cell::Cell;
    use std::path::Path;

    thread_local! {
        static NO_SHELL: Cell<bool> = const { Cell::new(false) };
    }

    /// While alive, any shell call on this thread panics: ungated tests
    /// must never reach the real Recycle Bin.
    pub(crate) struct NoShell;

    impl NoShell {
        pub(crate) fn new() -> Self {
            NO_SHELL.with(|c| c.set(true));
            NoShell
        }
    }

    impl Drop for NoShell {
        fn drop(&mut self) {
            NO_SHELL.with(|c| c.set(false));
        }
    }

    pub(super) fn check_shell_allowed(what: &str) {
        assert!(!NO_SHELL.with(Cell::get), "an ungated test reached {what}");
    }

    fn run(t: &PlanTarget, idx: &ProtectionIndex) -> (Result<(), CleanupError>, TargetOutcome) {
        let _guard = NoShell::new();
        let mut out = TargetOutcome::default();
        let r = recycle_target(t, idx, now_filetime(), &CancelToken::default(), &mut out);
        (r, out)
    }

    /// A folder path of at least `len` UTF-16 units under the fixture.
    fn long_dir(f: &Fixture, len: usize) -> std::path::PathBuf {
        let mut rel = String::from("t");
        while u16s(&f.path(&rel)).len() < len {
            rel.push('\\');
            rel.push_str(&"d".repeat(40));
        }
        f.mkdir(&rel)
    }

    #[test]
    fn dism_command_is_exact() {
        let cmd = dism_command();
        let windir = std::env::var("SystemRoot").unwrap();
        assert!(
            cmd[0].eq_ignore_ascii_case(&format!(r"{windir}\System32\dism.exe")),
            "{cmd:?}"
        );
        assert_eq!(
            &cmd[1..],
            [
                "/Online",
                "/Cleanup-Image",
                "/StartComponentCleanup",
                "/Quiet"
            ]
        );
    }

    #[test]
    fn recycle_moves_file_to_bin() {
        if std::env::var_os("SPACE_HUNTER_SYSTEM_TESTS").is_none() {
            eprintln!("skipped: set SPACE_HUNTER_SYSTEM_TESTS to use the real Recycle Bin");
            return;
        }
        let f = Fixture::new("recycle");
        let unique = format!(
            "space-hunter recycle test {} {}",
            std::process::id(),
            now_filetime()
        );
        let p = f.path("recycle-me.txt");
        std::fs::write(&p, unique).unwrap();
        let root = format!("{}\\", &p.to_string_lossy()[..2]);
        let before = query_recycle_bin(&root).unwrap();
        recycle(&[norm(&p)]).unwrap();
        assert!(!p.exists());
        let after = query_recycle_bin(&root).unwrap();
        assert!(
            after.items > before.items,
            "{} -> {}",
            before.items,
            after.items
        );
    }

    #[test]
    fn recycle_skips_too_long_paths() {
        let f = Fixture::new("toolong");

        // Whole: the root itself is too long.
        let deep = long_dir(&f, MAX_PATH + 40);
        let file = deep.join("x.txt");
        std::fs::write(&file, b"x").unwrap();
        let (r, out) = run(&target(&deep, Scope::Whole), &protection(&[]));
        r.unwrap();
        assert_eq!(
            out.skipped[0].reason,
            SkipReason::TooLong,
            "{:?}",
            reasons(&out)
        );
        assert!(file.exists());

        // Contents: the folder fits, its only child does not.
        let short = f.mkdir("c");
        let room = MAX_PATH - u16s(&short).len();
        let child = short.join("n".repeat(room + 5));
        std::fs::write(&child, b"x").unwrap();
        let (r, out) = run(&target(&short, Scope::Contents), &protection(&[]));
        r.unwrap();
        assert_eq!(out.skipped_count, 1);
        assert_eq!(out.skipped[0].reason, SkipReason::TooLong);
        assert!(child.exists());
    }

    #[test]
    fn recycle_target_checks_protection() {
        let mut f = Fixture::new("rprot");
        let inner = f.file(r"prot\sub\f.txt", 10);
        f.mkdir("t");
        assert!(f.mklink("/J", r"t\j", &f.path("prot")));
        let idx = protection(&[(&f.path("prot"), Protect::Subtree)]);

        let (r, out) = run(&target(&f.path(r"t\j\sub"), Scope::Whole), &idx);
        r.unwrap();
        assert_eq!(out.skipped_count, 1);
        assert_eq!(out.skipped[0].reason, SkipReason::Protected);
        assert!(inner.exists());

        let (r, out) = run(&target(&f.path(r"t\j\sub"), Scope::Contents), &idx);
        r.unwrap();
        let name = String::from_utf16_lossy(&norm(&inner));
        assert_eq!(reasons(&out), vec![(name, SkipReason::Protected)]);
        assert!(inner.exists());

        let mut aged = target(&f.path(r"t\j\sub"), Scope::Whole);
        aged.filter.min_age_days = Some(0);
        let (r, out) = run(&aged, &idx);
        r.unwrap();
        assert_eq!(out.skipped[0].reason, SkipReason::Protected);
        assert!(inner.exists());
    }

    #[test]
    fn recycle_target_checks_kind_and_cloud() {
        const FILE_ATTRIBUTE_OFFLINE: u32 = 0x1000;
        let f = Fixture::new("rkind");
        let file = f.file("t", 10);
        let mut t = target(&file, Scope::Whole);
        t.filter.kind = crate::cleanup::KindFilter::Dir;
        let (r, out) = run(&t, &protection(&[]));
        r.unwrap();
        assert_eq!(out.skipped[0].reason, SkipReason::Changed);
        assert!(file.exists());

        // An offline file among the children is never sent to the shell.
        let a = f.file(r"c\a.txt", 10);
        let mut w = u16s(&a);
        w.push(0);
        // SAFETY: `w` is NUL terminated.
        assert_ne!(
            unsafe {
                windows_sys::Win32::Storage::FileSystem::SetFileAttributesW(
                    w.as_ptr(),
                    FILE_ATTRIBUTE_OFFLINE,
                )
            },
            0
        );
        let (r, out) = run(&target(&f.path("c"), Scope::Contents), &protection(&[]));
        r.unwrap();
        let name = String::from_utf16_lossy(&norm(&a));
        assert_eq!(reasons(&out), vec![(name, SkipReason::Cloud)]);
        assert!(a.exists());
    }

    #[test]
    fn recycle_target_leaves_young_files() {
        let f = Fixture::new("ryoung");
        let a = f.file(r"t\s\a.txt", 10);
        let mut t = target(&f.path("t"), Scope::Contents);
        t.filter.min_age_days = Some(1);
        let (r, out) = run(&t, &protection(&[]));
        r.unwrap();
        assert_eq!(out.skipped_count, 0, "{:?}", reasons(&out));
        assert_eq!(out.files + out.dirs, 0);
        assert!(a.exists());
    }

    #[test]
    fn recycle_stops_when_cancelled() {
        let f = Fixture::new("rcancel");
        let a = f.file(r"t\a.txt", 10);
        let cancel = CancelToken::default();
        cancel.cancel();
        let _guard = NoShell::new();
        let mut out = TargetOutcome::default();
        let r = recycle_target(
            &target(&f.path("t"), Scope::Whole),
            &protection(&[]),
            now_filetime(),
            &cancel,
            &mut out,
        );
        assert!(matches!(r, Err(CleanupError::Cancelled)));
        assert!(a.exists());
    }

    #[test]
    fn shell_list_is_double_nul_terminated() {
        let list = shell_list(&[u16s(Path::new(r"C:\a")), u16s(Path::new(r"C:\bb"))]);
        let expected: Vec<u16> = "C:\\a\0C:\\bb\0\0".encode_utf16().collect();
        assert_eq!(list, expected);
    }

    #[test]
    fn volume_guid_is_extracted() {
        let name: Vec<u16> = r"\\?\Volume{0a1b2c3d-0000-0000-0000-100000000000}\"
            .encode_utf16()
            .collect();
        assert_eq!(
            volume_guid(&name).as_deref(),
            Some("{0a1b2c3d-0000-0000-0000-100000000000}")
        );
        assert_eq!(volume_guid(&u16s(Path::new(r"C:\"))), None);
    }
}
