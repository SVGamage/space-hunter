//! Permanent delete of one plan target, by handle.
//!
//! Nothing here trusts the Scan or the plan's path. The target is opened
//! (never following a link), its final path is taken from the OS, which must
//! be the planned one, and checked against the Protected Paths, and every folder below it is re-listed and
//! re-checked the same way. Links are deleted as links, cloud placeholders
//! are never opened, and files are removed with POSIX semantics so a file
//! held open by someone who shares delete disappears at once.
//!
//! Children are opened by path, and only the last path component is opened
//! without following a link. So every handle that is about to delete
//! something is first checked: the OS's final path for it must be exactly
//! the path that was listed, and that path must still be deletable. A
//! junction swapped into the parent chain mid-walk makes the paths differ,
//! and the entry is left as [`SkipReason::Changed`].

use std::io;
use std::mem::size_of;
use std::sync::atomic::{AtomicBool, Ordering};

use windows_sys::Win32::Foundation::{
    ERROR_ACCESS_DENIED, ERROR_DIR_NOT_EMPTY, ERROR_FILE_NOT_FOUND, ERROR_INVALID_PARAMETER,
    ERROR_LOCK_VIOLATION, ERROR_NOT_SUPPORTED, ERROR_PATH_NOT_FOUND, ERROR_SHARING_VIOLATION,
    GetLastError,
};
use windows_sys::Win32::Storage::FileSystem::{
    DELETE, FILE_ATTRIBUTE_NORMAL, FILE_ATTRIBUTE_READONLY, FILE_ATTRIBUTE_TAG_INFO,
    FILE_BASIC_INFO, FILE_DISPOSITION_FLAG_DELETE, FILE_DISPOSITION_FLAG_IGNORE_READONLY_ATTRIBUTE,
    FILE_DISPOSITION_FLAG_POSIX_SEMANTICS, FILE_DISPOSITION_INFO, FILE_DISPOSITION_INFO_EX,
    FILE_INFO_BY_HANDLE_CLASS, FILE_LIST_DIRECTORY, FILE_READ_ATTRIBUTES, FILE_STANDARD_INFO,
    FILE_WRITE_ATTRIBUTES, FileAttributeTagInfo, FileBasicInfo, FileDispositionInfo,
    FileDispositionInfoEx, FileStandardInfo, GetFileAttributesW, GetFileInformationByHandleEx,
    INVALID_FILE_ATTRIBUTES, SYNCHRONIZE, SetFileInformationByHandle,
};

use crate::cleanup::path::{eq_ignore_case, normalize, segments};
use crate::cleanup::pattern::{NamePattern, child_names};
use crate::cleanup::plan::{Filter, PlanTarget};
use crate::cleanup::protect::{Cursor, ProtectionIndex};
use crate::cleanup::run::{CleanupError, CleanupProgress, SkipReason, TargetOutcome};
use crate::cleanup::{KindFilter, Scope};
use crate::fs::dirlist::Lister;
use crate::fs::{Handle, final_path, long_path, open_dir, open_entry, verbatim};
use crate::scan::CancelToken;
use crate::scan::walk_policy::{
    FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_REPARSE_POINT, is_cloud, is_name_surrogate,
};
use crate::tree::Sizes;

const BACKSLASH: u16 = b'\\' as u16;
/// FILETIME ticks per day.
const TICKS_PER_DAY: i64 = 864_000_000_000;
/// Progress counters are published every this many entries.
const PROGRESS_EVERY: u64 = 256;

/// Deletes `t` permanently, adding what was freed, removed and skipped to
/// `out`. Entries that cannot be deleted are skipped and recorded; only
/// cancellation stops early, with `out` holding what was done so far.
///
/// `now` is the current FILETIME, against which `min_age_days` is measured.
pub(crate) fn delete_target(
    t: &PlanTarget,
    protection: &ProtectionIndex,
    now: i64,
    cancel: &CancelToken,
    progress: &CleanupProgress,
    out: &mut TargetOutcome,
) -> Result<(), CleanupError> {
    if cancel.is_cancelled() {
        return Err(CleanupError::Cancelled);
    }
    let mut w = Deleter {
        cancel,
        protection,
        progress,
        flushed_files: out.files,
        flushed_bytes: out.freed,
        out,
        newest_kept: t
            .filter
            .min_age_days
            .map(|d| now.saturating_sub(i64::from(d).saturating_mul(TICKS_PER_DAY))),
        folders_only: t.filter.still_empty,
        entries: 0,
        lister: Lister::default(),
        both_class: AtomicBool::new(false),
    };
    let r = w.target(t);
    w.flush();
    r
}

/// Why one entry could not be deleted.
#[derive(Debug, Eq, PartialEq)]
enum Fail {
    Os(u32),
    /// It is no longer the kind of entry the listing said, or the handle
    /// landed somewhere other than the listed path.
    Changed,
    /// The handle's final path is a Protected Path.
    Protected,
    /// Written after the age cutoff: left alone and not reported.
    Young,
}

pub(crate) fn os_code(e: &io::Error) -> u32 {
    e.raw_os_error().unwrap_or(0) as u32
}

/// One folder still to be listed, or one whose children are done and that
/// is now removed through the handle that listed it.
enum Work<'p> {
    Enter {
        path: Vec<u16>,
        cursor: Cursor<'p>,
        delete_self: bool,
    },
    Leave {
        dir: Handle,
        path: Vec<u16>,
    },
}

/// One entry of a folder, copied out of the listing buffer.
struct Entry {
    name: Vec<u16>,
    attributes: u32,
    reparse_tag: u32,
    modified: i64,
}

struct Deleter<'a> {
    cancel: &'a CancelToken,
    protection: &'a ProtectionIndex,
    progress: &'a CleanupProgress,
    out: &'a mut TargetOutcome,
    /// Files written at or after this FILETIME are left alone.
    newest_kept: Option<i64>,
    /// The target was picked as empty: whatever else turns up in it stays.
    folders_only: bool,
    entries: u64,
    flushed_files: u64,
    flushed_bytes: u64,
    lister: Lister,
    both_class: AtomicBool,
}

impl<'a> Deleter<'a> {
    fn target(&mut self, t: &PlanTarget) -> Result<(), CleanupError> {
        let protection = self.protection;
        let Some(root) = open_root(t, protection, self.out) else {
            return Ok(());
        };
        match t.scope {
            Scope::Whole if root.link || !root.is_dir => {
                if !self.too_young(root.modified) {
                    self.delete_entry(root.path, root.is_dir);
                }
                Ok(())
            }
            Scope::Whole => self.walk(root.path, root.cursor, true),
            Scope::Contents => self.walk(root.path, root.cursor, false),
        }
    }

    /// Deletes everything below `root` (and `root` itself when
    /// `delete_root`), depth first with an explicit stack.
    fn walk(
        &mut self,
        root: Vec<u16>,
        cursor: Cursor<'a>,
        delete_root: bool,
    ) -> Result<(), CleanupError> {
        let mut stack: Vec<Work<'a>> = vec![Work::Enter {
            path: root,
            cursor,
            delete_self: delete_root,
        }];
        let mut entries: Vec<Entry> = Vec::new();
        while let Some(work) = stack.pop() {
            self.tick()?;
            let (path, cursor, delete_self) = match work {
                Work::Leave { dir, path } => {
                    self.remove_dir(&dir, path);
                    continue;
                }
                Work::Enter {
                    path,
                    cursor,
                    delete_self,
                } => (path, cursor, delete_self),
            };
            let Some((dir, can_delete)) = open_folder(self.out, &path, delete_self) else {
                continue;
            };

            entries.clear();
            let listed = self.lister.list(&dir, &self.both_class, |e| {
                entries.push(Entry {
                    name: e.name.to_vec(),
                    attributes: e.attributes,
                    reparse_tag: e.reparse_tag,
                    modified: e.modified,
                })
            });
            if let Err(e) = listed {
                self.report(path.clone(), os_code(&e));
            }
            #[cfg(test)]
            tests::after_listing(&path);
            // With an age filter a folder written after the cutoff stays,
            // even once empty. Its time is read now, before its children
            // go (removing them updates it).
            let young_dir = self.newest_kept.is_some()
                && basic_info(&dir)
                    .ok()
                    .is_none_or(|b| self.too_young(b.LastWriteTime));
            if delete_self && can_delete && !young_dir {
                stack.push(Work::Leave {
                    dir,
                    path: path.clone(),
                });
            } else {
                drop(dir);
            }

            for e in entries.drain(..) {
                self.tick()?;
                let mut child = Vec::with_capacity(path.len() + 1 + e.name.len());
                child.extend_from_slice(&path);
                child.push(BACKSLASH);
                child.extend_from_slice(&e.name);
                let c = cursor.child(&e.name);
                if !c.may_delete() {
                    self.out.skip(child, SkipReason::Protected);
                    continue;
                }
                if is_cloud(e.attributes, e.reparse_tag) {
                    self.out.skip(child, SkipReason::Cloud);
                    continue;
                }
                let is_dir = e.attributes & FILE_ATTRIBUTE_DIRECTORY != 0;
                if is_dir && !is_name_surrogate(e.attributes, e.reparse_tag) {
                    stack.push(Work::Enter {
                        path: child,
                        cursor: c,
                        delete_self: true,
                    });
                    continue;
                }
                if self.folders_only {
                    self.out.skip(child, SkipReason::Changed);
                    continue;
                }
                if self.too_young(e.modified) {
                    continue;
                }
                self.delete_entry(child, is_dir);
            }
        }
        Ok(())
    }

    /// Deletes one file or link at `path`, counting it.
    fn delete_entry(&mut self, path: Vec<u16>, expect_dir: bool) {
        match delete_one(&path, expect_dir, self.protection, self.newest_kept) {
            Ok(info) => {
                self.out.files += 1;
                if info.NumberOfLinks == 1 {
                    self.out.freed += info.AllocationSize.max(0) as u64;
                }
            }
            Err(f) => self.failed(path, f),
        }
    }

    /// Removes a folder whose children were handled, through the handle
    /// that listed it, once that handle is confirmed to still be at `path`.
    /// A folder left non-empty by a skip stays silently.
    fn remove_dir(&mut self, dir: &Handle, path: Vec<u16>) {
        let r =
            landed(dir, &path, self.protection).and_then(|()| dispose(dir, &path, self.protection));
        match r {
            Ok(()) => self.out.dirs += 1,
            Err(Fail::Os(ERROR_DIR_NOT_EMPTY)) => {}
            Err(f) => self.failed(path, f),
        }
    }

    fn failed(&mut self, path: Vec<u16>, f: Fail) {
        match f {
            Fail::Changed => self.out.skip(path, SkipReason::Changed),
            Fail::Protected => self.out.skip(path, SkipReason::Protected),
            Fail::Young => {}
            Fail::Os(code) => self.report(path, code),
        }
    }

    fn too_young(&self, modified: i64) -> bool {
        self.newest_kept.is_some_and(|limit| modified >= limit)
    }

    /// Records a failed open or delete by its Win32 error.
    fn report(&mut self, path: Vec<u16>, code: u32) {
        report(self.out, path, code);
    }

    /// Between entries: stops when cancelled, publishes progress now and then.
    fn tick(&mut self) -> Result<(), CleanupError> {
        if self.cancel.is_cancelled() {
            return Err(CleanupError::Cancelled);
        }
        self.entries += 1;
        if self.entries % PROGRESS_EVERY == 0 {
            self.flush();
        }
        Ok(())
    }

    fn flush(&mut self) {
        let files = self.out.files - self.flushed_files;
        let bytes = self.out.freed - self.flushed_bytes;
        self.progress.files.fetch_add(files, Ordering::Relaxed);
        self.progress.bytes.fetch_add(bytes, Ordering::Relaxed);
        self.flushed_files = self.out.files;
        self.flushed_bytes = self.out.freed;
    }
}

/// A plan target's root after its re-checks: the OS-reported final path
/// and what the root is now.
pub(super) struct Root<'p> {
    /// Normalized final path (`C:\a\b`).
    pub path: Vec<u16>,
    pub is_dir: bool,
    /// A name-surrogate reparse point (junction or symlink).
    pub link: bool,
    /// `LastWriteTime` as a FILETIME.
    pub modified: i64,
    /// The protection cursor at `path`.
    pub cursor: Cursor<'p>,
}

/// Opens `t`'s root without following a link and re-checks it against the
/// plan: final path the planned one (a Scan never descends links, so a
/// different one means a link was put in the way since), kind, markers, cloud
/// state, for [`Scope::Whole`] that the whole subtree may go, and that a
/// folder that was picked as empty still is. Anything
/// that fails is recorded in `out` and gives `None`; a root that is gone
/// gives `None` with nothing recorded.
pub(super) fn open_root<'p>(
    t: &PlanTarget,
    protection: &'p ProtectionIndex,
    out: &mut TargetOutcome,
) -> Option<Root<'p>> {
    let Ok(path) = normalize(&t.path) else {
        out.skip(t.path.clone(), SkipReason::Changed);
        return None;
    };
    if segments(&path).count() < 2 {
        // A bare drive: never a target, and `\\?\C:` names the device.
        out.skip(path, SkipReason::Protected);
        return None;
    }
    // The root itself, never what it may link to.
    let root = match open_entry(&path, FILE_READ_ATTRIBUTES | SYNCHRONIZE) {
        Ok(h) => h,
        Err(e) => {
            report(out, path, os_code(&e));
            return None;
        }
    };
    let (tag_info, basic) = match (attribute_tag(&root), basic_info(&root)) {
        (Ok(a), Ok(b)) => (a, b),
        (Err(e), _) | (_, Err(e)) => {
            report(out, path, os_code(&e));
            return None;
        }
    };
    let final_root = match final_path(&root) {
        Ok(f) if is_planned_path(&f, &path) => f,
        _ => {
            out.skip(path, SkipReason::Changed);
            return None;
        }
    };
    drop(root);

    let attrs = tag_info.FileAttributes;
    let is_dir = attrs & FILE_ATTRIBUTE_DIRECTORY != 0;
    let link = is_name_surrogate(attrs, tag_info.ReparseTag);
    let kind_changed = match t.filter.kind {
        KindFilter::Any => false,
        KindFilter::File => is_dir,
        KindFilter::Dir => !is_dir,
    };
    let contents_of_non_folder = t.scope == Scope::Contents && (link || !is_dir);
    if kind_changed || contents_of_non_folder {
        out.skip(final_root, SkipReason::Changed);
        return None;
    }
    let inside_matters = !t.filter.requires_child.is_empty()
        || !t.filter.without_child.is_empty()
        || !t.filter.nothing_but.is_empty();
    if (inside_matters && (link || !is_dir)) || !markers_hold(&final_root, &t.filter) {
        out.skip(final_root, SkipReason::Changed);
        return None;
    }
    if is_cloud(attrs, tag_info.ReparseTag) {
        out.skip(final_root, SkipReason::Cloud);
        return None;
    }

    let mut cursor = protection.cursor();
    for seg in segments(&final_root) {
        cursor = cursor.child(seg);
    }
    if t.scope == Scope::Whole && !cursor.may_delete_subtree() {
        out.skip(final_root, SkipReason::Protected);
        return None;
    }
    if t.filter.still_empty && (link || !is_dir || !still_empty(&final_root, out)?) {
        out.skip(final_root, SkipReason::Changed);
        return None;
    }
    Some(Root {
        path: final_root,
        is_dir,
        link,
        modified: basic.LastWriteTime,
        cursor,
    })
}

/// Whether there is nothing but plain folders below `root`, whose own state
/// was checked. `None` when a folder could not be looked into, which is
/// recorded in `out`. A folder that is gone meanwhile holds nothing.
fn still_empty(root: &[u16], out: &mut TargetOutcome) -> Option<bool> {
    let mut lister = Lister::default();
    let both_class = AtomicBool::new(false);
    let mut folders = vec![root.to_vec()];
    while let Some(path) = folders.pop() {
        let skipped = out.skipped_count;
        let Some((dir, _)) = open_folder(out, &path, false) else {
            if out.skipped_count > skipped {
                return None;
            }
            continue;
        };
        let mut only_folders = true;
        let listed = lister.list(&dir, &both_class, |e| {
            let plain = e.attributes & FILE_ATTRIBUTE_DIRECTORY != 0
                && e.attributes & FILE_ATTRIBUTE_REPARSE_POINT == 0
                && !is_cloud(e.attributes, e.reparse_tag);
            only_folders &= plain;
            if plain {
                let mut child = path.clone();
                child.push(BACKSLASH);
                child.extend_from_slice(e.name);
                folders.push(child);
            }
        });
        if !only_folders {
            return Some(false);
        }
        if let Err(e) = listed {
            // Gone is no reason here to call it empty: it was just open.
            out.skip(path, skip_reason(os_code(&e)));
            return None;
        }
    }
    Some(true)
}

/// Opens a folder for listing (and for deletion when `delete_self`),
/// and confirms it is still a real, local folder at exactly `path`.
/// Returns the handle and whether it may be used to delete the folder.
pub(super) fn open_folder(
    out: &mut TargetOutcome,
    path: &[u16],
    delete_self: bool,
) -> Option<(Handle, bool)> {
    let list = FILE_LIST_DIRECTORY | FILE_READ_ATTRIBUTES | SYNCHRONIZE;
    let (dir, can_delete) = if delete_self {
        match open_dir(path, list | DELETE) {
            Ok(h) => (h, true),
            Err(e) if os_code(&e) == ERROR_ACCESS_DENIED => {
                // The folder stays, but its contents may still go.
                out.skip(path.to_vec(), SkipReason::AccessDenied);
                match open_dir(path, list) {
                    Ok(h) => (h, false),
                    Err(e) => {
                        report(out, path.to_vec(), os_code(&e));
                        return None;
                    }
                }
            }
            Err(e) => {
                report(out, path.to_vec(), os_code(&e));
                return None;
            }
        }
    } else {
        match open_dir(path, list) {
            Ok(h) => (h, false),
            Err(e) => {
                report(out, path.to_vec(), os_code(&e));
                return None;
            }
        }
    };
    let info = match attribute_tag(&dir) {
        Ok(i) => i,
        Err(e) => {
            report(out, path.to_vec(), os_code(&e));
            return None;
        }
    };
    let attrs = info.FileAttributes;
    if attrs & FILE_ATTRIBUTE_DIRECTORY == 0 || is_name_surrogate(attrs, info.ReparseTag) {
        // Replaced since it was listed (by a link, say): leave it.
        out.skip(path.to_vec(), SkipReason::Changed);
        return None;
    }
    if is_cloud(attrs, info.ReparseTag) {
        out.skip(path.to_vec(), SkipReason::Cloud);
        return None;
    }
    match final_path(&dir) {
        Ok(f) if eq_ignore_case(&f, path) => Some((dir, can_delete)),
        _ => {
            out.skip(path.to_vec(), SkipReason::Changed);
            None
        }
    }
}

/// Records a failed open or delete by its Win32 error. Not found is not a
/// failure: the entry is already gone.
pub(super) fn report(out: &mut TargetOutcome, path: Vec<u16>, code: u32) {
    if !matches!(code, ERROR_FILE_NOT_FOUND | ERROR_PATH_NOT_FOUND) {
        out.skip(path, skip_reason(code));
    }
}

fn skip_reason(code: u32) -> SkipReason {
    match code {
        ERROR_SHARING_VIOLATION | ERROR_LOCK_VIOLATION => SkipReason::Locked,
        ERROR_ACCESS_DENIED => SkipReason::AccessDenied,
        other => SkipReason::Other(other),
    }
}

/// Whether `found`, the OS's final path for what was opened at `planned`, is
/// the planned path itself: equal apart from case and short (8.3) names.
fn is_planned_path(found: &[u16], planned: &[u16]) -> bool {
    eq_ignore_case(found, planned)
        || (planned.contains(&u16::from(b'~'))
            && long_path(planned).is_some_and(|l| eq_ignore_case(found, &l)))
}

/// Whether what proved in the Scan that `path` is what its name says is
/// still so. In doubt it isn't.
fn markers_hold(path: &[u16], filter: &Filter) -> bool {
    let sibling = filter.requires_sibling.as_deref();
    sibling.is_none_or(|name| sibling_exists(path, name))
        && filter.requires_child.iter().all(|child| {
            child_names(child).is_ok_and(|names| child_attributes(path, &names).is_ok())
        })
        && filter.without_child.iter().all(|child| {
            child_names(child).is_ok_and(|names| {
                matches!(
                    child_attributes(path, &names),
                    Err(ERROR_FILE_NOT_FOUND | ERROR_PATH_NOT_FOUND)
                )
            })
        })
        && (filter.nothing_but.is_empty() || holds_nothing_but(path, &filter.nothing_but))
}

/// Whether each name directly in `path` matches one of `patterns`. Any error
/// counts as something else being there.
fn holds_nothing_but(path: &[u16], patterns: &[String]) -> bool {
    let patterns: Result<Vec<_>, _> = patterns.iter().map(|p| NamePattern::parse(p)).collect();
    let (Ok(patterns), Ok(dir)) = (patterns, open_dir(path, FILE_LIST_DIRECTORY | SYNCHRONIZE))
    else {
        return false;
    };
    let mut only = true;
    let listed = Lister::default().list(&dir, &AtomicBool::new(false), |e| {
        only &= patterns.iter().any(|p| p.matches(e.name));
    });
    only && listed.is_ok()
}

/// Whether a name that `pattern` matches exists next to `path` (in the same
/// folder). Any error, not only "not found", counts as missing.
fn sibling_exists(path: &[u16], pattern: &str) -> bool {
    let (Some(cut), Ok(want)) = (
        path.iter().rposition(|&u| u == BACKSLASH),
        NamePattern::parse(pattern),
    ) else {
        return false;
    };
    let (parent, own) = (&path[..cut], &path[cut + 1..]);
    if want.literal() {
        return attributes(parent, &pattern.encode_utf16().collect::<Vec<_>>()).is_ok();
    }
    let Ok(dir) = open_dir(parent, FILE_LIST_DIRECTORY | SYNCHRONIZE) else {
        return false;
    };
    let mut found = false;
    let listed = Lister::default().list(&dir, &AtomicBool::new(false), |e| {
        found |= want.matches(e.name) && !eq_ignore_case(e.name, own);
    });
    found && listed.is_ok()
}

/// The attributes of what is at `names` below `path`, or the Win32 error. A
/// link anywhere on the way, or at the end, is an error too, and not "not
/// found".
fn child_attributes(path: &[u16], names: &[Vec<u16>]) -> Result<u32, u32> {
    let mut at = path.to_vec();
    let mut last = Err(ERROR_INVALID_PARAMETER);
    for name in names {
        let found = attributes(&at, name)?;
        if found & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
            return Err(ERROR_NOT_SUPPORTED);
        }
        at.push(BACKSLASH);
        at.extend_from_slice(name);
        last = Ok(found);
    }
    last
}

/// The attributes of `name` in `folder`, of a link itself, or the Win32 error.
fn attributes(folder: &[u16], name: &[u16]) -> Result<u32, u32> {
    let mut p = verbatim(folder);
    p.push(BACKSLASH);
    p.extend_from_slice(name);
    p.push(0);
    // SAFETY: `p` is NUL terminated.
    let found = unsafe { GetFileAttributesW(p.as_ptr()) };
    if found == INVALID_FILE_ATTRIBUTES {
        // SAFETY: trivially safe; read right after the failed call.
        return Err(unsafe { GetLastError() });
    }
    Ok(found)
}

/// Reads a fixed-size information class from an open handle.
fn query<T>(h: &Handle, class: FILE_INFO_BY_HANDLE_CLASS) -> io::Result<T> {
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

pub(crate) fn attribute_tag(h: &Handle) -> io::Result<FILE_ATTRIBUTE_TAG_INFO> {
    query(h, FileAttributeTagInfo)
}

fn basic_info(h: &Handle) -> io::Result<FILE_BASIC_INFO> {
    query(h, FileBasicInfo)
}

/// The sizes of the file or link at `path`, opened without following a link.
pub(crate) fn entry_sizes(path: &[u16]) -> io::Result<Sizes> {
    let h = open_entry(path, FILE_READ_ATTRIBUTES | SYNCHRONIZE)?;
    let info: FILE_STANDARD_INFO = query(&h, FileStandardInfo)?;
    Ok(Sizes {
        allocated: info.AllocationSize.max(0) as u64,
        logical: info.EndOfFile.max(0) as u64,
    })
}

/// Whether `h` is open on exactly `expected` (a normalized path), going by
/// the final path the OS reports for it. A junction or symlink swapped into
/// the parent chain after `expected` was listed makes them differ.
pub(super) fn verify_landed(h: &Handle, expected: &[u16]) -> bool {
    final_path(h).is_ok_and(|f| eq_ignore_case(&f, expected))
}

/// [`verify_landed`], then the protection re-check on the final path.
fn landed(h: &Handle, expected: &[u16], protection: &ProtectionIndex) -> Result<(), Fail> {
    if !verify_landed(h, expected) {
        return Err(Fail::Changed);
    }
    // `expected` equals the final path, case aside.
    if !protection.may_delete(expected) {
        return Err(Fail::Protected);
    }
    Ok(())
}

/// Opens one file or link (never following it), checks it is still the
/// kind the listing said, that the handle is at `path` and `path` may be
/// deleted, and (with an age filter, `newest_kept`) that it was not written
/// since it was listed. Then deletes it.
fn delete_one(
    path: &[u16],
    expect_dir: bool,
    protection: &ProtectionIndex,
    newest_kept: Option<i64>,
) -> Result<FILE_STANDARD_INFO, Fail> {
    let h = open_entry(path, DELETE | FILE_READ_ATTRIBUTES | SYNCHRONIZE)
        .map_err(|e| Fail::Os(os_code(&e)))?;
    landed(&h, path, protection)?;
    let info: FILE_STANDARD_INFO =
        query(&h, FileStandardInfo).map_err(|e| Fail::Os(os_code(&e)))?;
    if (info.Directory != 0) != expect_dir {
        return Err(Fail::Changed);
    }
    if let Some(limit) = newest_kept {
        // The listing's time can be stale for a file held open.
        let basic = basic_info(&h).map_err(|e| Fail::Os(os_code(&e)))?;
        if basic.LastWriteTime >= limit {
            return Err(Fail::Young);
        }
    }
    dispose(&h, path, protection)?;
    Ok(info)
}

/// Marks an open entry for deletion with POSIX semantics, ignoring the
/// read-only attribute. File systems without the extended class (FAT,
/// exFAT) get the read-only bit cleared and the classic disposition,
/// through a second handle that is checked like the first.
fn dispose(h: &Handle, path: &[u16], protection: &ProtectionIndex) -> Result<(), Fail> {
    let ex = FILE_DISPOSITION_INFO_EX {
        Flags: FILE_DISPOSITION_FLAG_DELETE
            | FILE_DISPOSITION_FLAG_POSIX_SEMANTICS
            | FILE_DISPOSITION_FLAG_IGNORE_READONLY_ATTRIBUTE,
    };
    if set_info(h, FileDispositionInfoEx, &ex) {
        return Ok(());
    }
    // SAFETY: trivially safe; read right after the failed call.
    let err = unsafe { GetLastError() };
    if err != ERROR_INVALID_PARAMETER && err != ERROR_NOT_SUPPORTED {
        return Err(Fail::Os(err));
    }
    // A second handle, still the entry itself, that may write attributes.
    let w = open_entry(
        path,
        DELETE | FILE_READ_ATTRIBUTES | FILE_WRITE_ATTRIBUTES | SYNCHRONIZE,
    )
    .map_err(|e| Fail::Os(os_code(&e)))?;
    landed(&w, path, protection)?;
    let basic = basic_info(&w).map_err(|e| Fail::Os(os_code(&e)))?;
    if basic.FileAttributes & FILE_ATTRIBUTE_READONLY != 0 {
        let mut attrs = basic.FileAttributes & !FILE_ATTRIBUTE_READONLY;
        if attrs == 0 {
            attrs = FILE_ATTRIBUTE_NORMAL;
        }
        // Zero times mean "leave unchanged".
        let clear = FILE_BASIC_INFO {
            CreationTime: 0,
            LastAccessTime: 0,
            LastWriteTime: 0,
            ChangeTime: 0,
            FileAttributes: attrs,
        };
        if !set_info(&w, FileBasicInfo, &clear) {
            // SAFETY: trivially safe.
            return Err(Fail::Os(unsafe { GetLastError() }));
        }
    }
    let classic = FILE_DISPOSITION_INFO { DeleteFile: 1 };
    if set_info(&w, FileDispositionInfo, &classic) {
        Ok(())
    } else {
        // SAFETY: trivially safe.
        Err(Fail::Os(unsafe { GetLastError() }))
    }
}

fn set_info<T>(h: &Handle, class: FILE_INFO_BY_HANDLE_CLASS, value: &T) -> bool {
    // SAFETY: `value` is the plain-data struct `class` expects, readable
    // for its size.
    unsafe {
        SetFileInformationByHandle(
            h.raw(),
            class,
            (value as *const T).cast(),
            size_of::<T>() as u32,
        ) != 0
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::cleanup::path::normalize;
    use crate::cleanup::protect::{Protect, ProtectedPaths};
    use crate::cleanup::run::SkipReason;
    use crate::cleanup::{KindFilter, Scope};
    use crate::system::{PrivilegeGuard, is_elevated, now_filetime};
    use std::fs;
    use std::os::windows::ffi::OsStrExt;
    use std::os::windows::fs::OpenOptionsExt;
    use std::path::{Path, PathBuf};
    use std::process::Command;
    use std::sync::atomic::{AtomicU32, Ordering};
    use std::time::{Duration, SystemTime};

    static COUNTER: AtomicU32 = AtomicU32::new(0);

    type ListingHook = Box<dyn FnMut(&[u16])>;

    thread_local! {
        /// Called by the walk after a folder is listed, before its children
        /// are opened: lets a test change the disk at exactly that moment.
        static AFTER_LISTING: std::cell::RefCell<Option<ListingHook>> =
            const { std::cell::RefCell::new(None) };
    }

    pub(crate) fn after_listing(path: &[u16]) {
        AFTER_LISTING.with(|h| {
            if let Some(f) = h.borrow_mut().as_mut() {
                f(path);
            }
        });
    }

    /// Installs `f` as the after-listing hook until the guard drops.
    pub(crate) struct HookGuard;

    impl HookGuard {
        pub(crate) fn new(f: impl FnMut(&[u16]) + 'static) -> Self {
            AFTER_LISTING.with(|h| *h.borrow_mut() = Some(Box::new(f)));
            HookGuard
        }
    }

    impl Drop for HookGuard {
        fn drop(&mut self) {
            AFTER_LISTING.with(|h| *h.borrow_mut() = None);
        }
    }

    pub(crate) fn junction(link: &Path, target: &Path) {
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

    fn set_modified(p: &Path, t: SystemTime) {
        const FILE_FLAG_BACKUP_SEMANTICS: u32 = 0x0200_0000;
        const FILE_WRITE_ATTRIBUTES: u32 = 0x100;
        fs::OpenOptions::new()
            .access_mode(FILE_WRITE_ATTRIBUTES)
            .custom_flags(FILE_FLAG_BACKUP_SEMANTICS)
            .open(p)
            .unwrap()
            .set_modified(t)
            .unwrap();
    }

    /// A unique folder under the temp directory. Every test deletes only
    /// inside it. On drop the links it made are removed first (as links),
    /// then the rest.
    pub(crate) struct Fixture {
        dir: PathBuf,
        links: Vec<PathBuf>,
    }

    impl Fixture {
        pub(crate) fn new(tag: &str) -> Self {
            let n = COUNTER.fetch_add(1, Ordering::Relaxed);
            let dir =
                std::env::temp_dir().join(format!("sh-delete-{}-{tag}-{n}", std::process::id()));
            fs::create_dir_all(&dir).unwrap();
            // Canonical form, so expected paths match the OS final paths.
            let dir = PathBuf::from(
                fs::canonicalize(&dir)
                    .unwrap()
                    .to_string_lossy()
                    .trim_start_matches(r"\\?\")
                    .to_string(),
            );
            Self {
                dir,
                links: Vec::new(),
            }
        }

        pub(crate) fn path(&self, rel: &str) -> PathBuf {
            self.dir.join(rel)
        }

        pub(crate) fn file(&self, rel: &str, bytes: usize) -> PathBuf {
            let p = self.path(rel);
            fs::create_dir_all(p.parent().unwrap()).unwrap();
            fs::write(&p, vec![7u8; bytes]).unwrap();
            p
        }

        /// Has `link`, a link made by other means, removed first on drop.
        pub(crate) fn add_link(&mut self, link: PathBuf) {
            self.links.push(link);
        }

        pub(crate) fn mkdir(&self, rel: &str) -> PathBuf {
            let p = self.path(rel);
            fs::create_dir_all(&p).unwrap();
            p
        }

        /// `cmd /c mklink <flag> link target`; false when it failed.
        pub(crate) fn mklink(&mut self, flag: &str, link: &str, target: &Path) -> bool {
            let link = self.path(link);
            let out = Command::new("cmd")
                .arg("/C")
                .arg("mklink")
                .arg(flag)
                .arg(&link)
                .arg(target)
                .output()
                .unwrap();
            if out.status.success() {
                self.links.push(link);
                true
            } else {
                false
            }
        }
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            // remove_dir on a junction or directory symlink removes the link
            // only, never what it points to.
            for l in self.links.iter().rev() {
                let _ = fs::remove_dir(l);
            }
            let _ = fs::remove_dir_all(&self.dir);
        }
    }

    pub(crate) fn u16s(p: &Path) -> Vec<u16> {
        p.as_os_str().encode_wide().collect()
    }

    pub(crate) fn norm(p: &Path) -> Vec<u16> {
        normalize(&u16s(p)).unwrap()
    }

    pub(crate) fn target(p: &Path, scope: Scope) -> PlanTarget {
        PlanTarget {
            path: u16s(p),
            scope,
            filter: Filter::default(),
            estimate: Sizes::default(),
        }
    }

    pub(crate) fn protection(marks: &[(&Path, Protect)]) -> ProtectionIndex {
        let mut p = ProtectedPaths::default();
        for (path, how) in marks {
            p.add(&norm(path), *how);
        }
        ProtectionIndex::new(&p)
    }

    /// `p`, picked while it was empty.
    pub(crate) fn picked_empty(p: &Path) -> PlanTarget {
        let mut t = target(p, Scope::Whole);
        t.filter.still_empty = true;
        t
    }

    pub(crate) fn text(p: &Path) -> String {
        String::from_utf16_lossy(&norm(p))
    }

    #[test]
    fn no_longer_empty_stays() {
        for inside in [r"t\f.txt", r"t\a\b\f.txt"] {
            let f = Fixture::new("notempty");
            f.mkdir(r"t\a\b");
            f.mkdir(r"t\c");
            // Nothing in it counts as something, too.
            let file = f.file(inside, 0);
            let (r, out) = run(&picked_empty(&f.path("t")), &protection(&[]));
            r.unwrap();
            assert_eq!(reasons(&out), [(text(&f.path("t")), SkipReason::Changed)]);
            assert_eq!((out.files, out.dirs), (0, 0));
            assert!(file.exists() && f.path(r"t\c").exists());
        }
    }

    #[test]
    fn a_link_inside_stays() {
        let mut f = Fixture::new("emptylink");
        let kept = f.file(r"other\kept.txt", 5);
        f.mkdir(r"t\a");
        assert!(f.mklink("/J", r"t\a\j", &f.path("other")));
        let (r, out) = run(&picked_empty(&f.path("t")), &protection(&[]));
        r.unwrap();
        assert_eq!(reasons(&out), [(text(&f.path("t")), SkipReason::Changed)]);
        assert!(kept.exists() && f.path(r"t\a\j\kept.txt").exists());
    }

    #[test]
    fn nested_empty_folders_go() {
        let f = Fixture::new("stillempty");
        f.mkdir(r"t\a\b");
        f.mkdir(r"t\c");
        let (r, out) = run(&picked_empty(&f.path("t")), &protection(&[]));
        r.unwrap();
        assert_eq!((out.dirs, out.skipped_count), (4, 0));
        assert!(!f.path("t").exists());
        // Gone already is no failure.
        let (r, out) = run(&picked_empty(&f.path("t")), &protection(&[]));
        r.unwrap();
        assert_eq!((out.dirs, out.skipped_count), (0, 0));
    }

    #[test]
    fn a_folder_with_files_is_picked_as_before() {
        let f = Fixture::new("notpickedempty");
        f.file(r"t\a\f.txt", 5);
        let (r, out) = run(&target(&f.path("t"), Scope::Whole), &protection(&[]));
        r.unwrap();
        assert_eq!((out.files, out.dirs), (1, 2));
        assert!(!f.path("t").exists());
    }

    /// Deleting for good looks once more at every folder it enters.
    #[test]
    fn a_file_that_comes_after_the_look_stays() {
        let f = Fixture::new("latefile");
        f.mkdir(r"t\a");
        let late = f.path(r"t\a\late.txt");
        let (root, file) = (norm(&f.path("t")), late.clone());
        let _hook = HookGuard::new(move |listed| {
            if listed == root {
                fs::write(&file, b"new").unwrap();
            }
        });
        let (r, out) = run(&picked_empty(&f.path("t")), &protection(&[]));
        r.unwrap();
        assert_eq!(reasons(&out), [(text(&late), SkipReason::Changed)]);
        assert!(late.exists());
    }

    fn run(t: &PlanTarget, idx: &ProtectionIndex) -> (Result<(), CleanupError>, TargetOutcome) {
        let mut out = TargetOutcome::default();
        let progress = CleanupProgress::default();
        let r = delete_target(
            t,
            idx,
            now_filetime(),
            &CancelToken::default(),
            &progress,
            &mut out,
        );
        (r, out)
    }

    pub(crate) fn reasons(out: &TargetOutcome) -> Vec<(String, SkipReason)> {
        out.skipped
            .iter()
            .map(|s| (String::from_utf16_lossy(&s.path), s.reason.clone()))
            .collect()
    }

    pub(crate) fn set_attributes(p: &Path, attrs: u32) {
        use windows_sys::Win32::Storage::FileSystem::SetFileAttributesW;
        let mut w = u16s(p);
        w.push(0);
        // SAFETY: `w` is NUL terminated.
        assert_ne!(unsafe { SetFileAttributesW(w.as_ptr(), attrs) }, 0);
    }

    #[test]
    fn delete_whole_removes_tree_and_reports_freed() {
        let f = Fixture::new("whole");
        f.file(r"t\a.txt", 5000);
        f.file(r"t\s\b.txt", 5000);
        f.file(r"t\s\d\c.txt", 5000);
        let (r, out) = run(&target(&f.path("t"), Scope::Whole), &protection(&[]));
        r.unwrap();
        assert!(!f.path("t").exists());
        assert!(out.freed > 0, "{out:?}");
        assert_eq!(out.files, 3);
        assert_eq!(out.dirs, 3);
        assert_eq!(out.skipped_count, 0, "{:?}", reasons(&out));
    }

    #[test]
    fn delete_contents_keeps_folder() {
        let f = Fixture::new("contents");
        f.file(r"t\a.txt", 10);
        f.file(r"t\s\b.txt", 10);
        let (r, out) = run(&target(&f.path("t"), Scope::Contents), &protection(&[]));
        r.unwrap();
        assert!(f.path("t").is_dir());
        assert_eq!(fs::read_dir(f.path("t")).unwrap().count(), 0);
        assert_eq!(out.files, 2);
        assert_eq!(out.dirs, 1);
    }

    #[test]
    fn delete_removes_junction_not_target() {
        let mut f = Fixture::new("junction");
        let keep = f.file(r"outside\keep.txt", 10);
        f.file(r"t\x.txt", 10);
        assert!(f.mklink("/J", r"t\j", &f.path("outside")));
        let (r, out) = run(&target(&f.path("t"), Scope::Whole), &protection(&[]));
        r.unwrap();
        assert!(!f.path("t").exists(), "{:?}", reasons(&out));
        assert!(keep.exists());
        assert_eq!(fs::read(&keep).unwrap().len(), 10);
    }

    #[test]
    fn delete_removes_symlink_not_target() {
        let mut f = Fixture::new("symlink");
        let keep = f.file(r"outside\keep.txt", 10);
        f.mkdir("t");
        if !f.mklink("/D", r"t\s", &f.path("outside")) {
            eprintln!("skipped: creating a symlink needs Developer Mode or elevation");
            return;
        }
        let (r, out) = run(&target(&f.path("t"), Scope::Whole), &protection(&[]));
        r.unwrap();
        assert!(!f.path("t").exists(), "{:?}", reasons(&out));
        assert!(keep.exists());
    }

    #[test]
    fn delete_root_junction_removes_link_only() {
        let mut f = Fixture::new("rootlink");
        let keep = f.file(r"outside\keep.txt", 10);
        assert!(f.mklink("/J", "j", &f.path("outside")));
        // Contents of a link: the plan no longer matches.
        let (r, out) = run(&target(&f.path("j"), Scope::Contents), &protection(&[]));
        r.unwrap();
        assert_eq!(out.skipped[0].reason, SkipReason::Changed);
        assert!(keep.exists());
        // Whole: the link goes, its target stays.
        let (r, out) = run(&target(&f.path("j"), Scope::Whole), &protection(&[]));
        r.unwrap();
        assert!(fs::symlink_metadata(f.path("j")).is_err(), "{out:?}");
        assert!(keep.exists());
    }

    #[test]
    fn delete_checks_final_path() {
        let mut f = Fixture::new("final");
        let inner = f.file(r"prot\sub\f.txt", 10);
        f.mkdir("t");
        assert!(f.mklink("/J", r"t\j", &f.path("prot")));
        let idx = protection(&[(&f.path("prot"), Protect::Subtree)]);
        let (r, out) = run(&target(&f.path(r"t\j\sub"), Scope::Whole), &idx);
        r.unwrap();
        assert_eq!(out.skipped_count, 1);
        assert_eq!(out.skipped[0].reason, SkipReason::Changed);
        assert!(inner.exists());
        let (r, out) = run(&target(&f.path(r"t\j\sub"), Scope::Contents), &idx);
        r.unwrap();
        assert_eq!(out.skipped[0].reason, SkipReason::Changed);
        assert!(inner.exists());
        // Reached by its own path, it is protected.
        let (r, out) = run(&target(&f.path(r"prot\sub"), Scope::Whole), &idx);
        r.unwrap();
        assert_eq!(out.skipped[0].reason, SkipReason::Protected);
        assert!(inner.exists());
    }

    #[test]
    fn delete_refuses_a_junction_swapped_in_above_the_root() {
        let mut f = Fixture::new("rootswap");
        let junk = f.file(r"bob\Local\Temp\junk.txt", 10);
        let victim = f.file(r"alice\Temp\f", 10);
        let planned = f.path(r"bob\Local\Temp");
        fs::rename(f.path(r"bob\Local"), f.path(r"bob\Local2")).unwrap();
        assert!(f.mklink("/J", r"bob\Local", &f.path("alice")));
        for scope in [Scope::Contents, Scope::Whole] {
            let (r, out) = run(&target(&planned, scope), &protection(&[]));
            r.unwrap();
            let name = String::from_utf16_lossy(&norm(&planned));
            assert_eq!(reasons(&out), vec![(name, SkipReason::Changed)]);
            assert_eq!(out.files + out.dirs, 0);
            assert!(victim.exists());
        }
        assert!(!junk.exists(), "moved along with bob's folder");
    }

    /// `p` with every name that has a short (8.3) form in that form, or
    /// `None` where the Volume makes no short names.
    fn short_form(p: &Path) -> Option<PathBuf> {
        use std::os::windows::ffi::OsStringExt;
        use windows_sys::Win32::Storage::FileSystem::GetShortPathNameW;
        let mut w = u16s(p);
        w.push(0);
        let mut buf = vec![0u16; 1024];
        // SAFETY: `w` is NUL terminated and `buf` is writable for its length.
        let n = unsafe { GetShortPathNameW(w.as_ptr(), buf.as_mut_ptr(), 1024) } as usize;
        assert!(n > 0 && n < buf.len());
        let short = PathBuf::from(std::ffi::OsString::from_wide(&buf[..n]));
        (short.file_name() != p.file_name()).then_some(short)
    }

    #[test]
    fn delete_accepts_short_names_but_not_through_a_link() {
        let mut f = Fixture::new("shortname");
        let a = f.file(r"a long folder name\another long name\a.txt", 10);
        let dir = f.path(r"a long folder name\another long name");
        let Some(short) = short_form(&dir) else {
            eprintln!("skipped: this Volume makes no short names");
            return;
        };
        let (r, out) = run(&target(&short, Scope::Contents), &protection(&[]));
        r.unwrap();
        assert_eq!(out.skipped_count, 0, "{:?}", reasons(&out));
        assert!(!a.exists());

        // The same short path with a junction in place of its first folder.
        let victim = f.file(r"alice\another long name\f", 10);
        let first = f.path("a long folder name");
        fs::rename(&first, f.path("aside")).unwrap();
        assert!(f.mklink("/J", "a long folder name", &f.path("alice")));
        let (r, out) = run(&target(&short, Scope::Contents), &protection(&[]));
        r.unwrap();
        assert!(victim.exists());
        // (Nothing is skipped if the junction got another short name.)
        assert_eq!(out.files, 0, "{:?}", reasons(&out));
        assert!(out.skipped.iter().all(|s| s.reason == SkipReason::Changed));
    }

    #[test]
    fn delete_skips_protected_descendant() {
        let f = Fixture::new("protdesc");
        let kept = f.file(r"t\keep\k.txt", 10);
        f.file(r"t\a.txt", 10);
        f.file(r"t\s\b.txt", 10);
        let idx = protection(&[(&f.path(r"t\keep"), Protect::Subtree)]);

        // Whole needs the whole subtree to be deletable: nothing goes.
        let (r, out) = run(&target(&f.path("t"), Scope::Whole), &idx);
        r.unwrap();
        assert_eq!(out.skipped[0].reason, SkipReason::Protected);
        assert!(f.path(r"t\a.txt").exists());

        let (r, out) = run(&target(&f.path("t"), Scope::Contents), &idx);
        r.unwrap();
        assert!(kept.exists());
        assert!(!f.path(r"t\a.txt").exists());
        assert!(!f.path(r"t\s").exists());
        let keep = String::from_utf16_lossy(&norm(&f.path(r"t\keep")));
        assert_eq!(reasons(&out), vec![(keep, SkipReason::Protected)]);
    }

    #[test]
    fn delete_skips_locked_and_continues() {
        let f = Fixture::new("locked");
        f.file(r"t\a.txt", 10);
        let b = f.file(r"t\b.txt", 10);
        f.file(r"t\c.txt", 10);
        let held = fs::OpenOptions::new()
            .read(true)
            .share_mode(0)
            .open(&b)
            .unwrap();
        let (r, out) = run(&target(&f.path("t"), Scope::Whole), &protection(&[]));
        r.unwrap();
        drop(held);
        let b_name = String::from_utf16_lossy(&norm(&b));
        assert_eq!(reasons(&out), vec![(b_name, SkipReason::Locked)]);
        assert!(b.exists());
        assert!(!f.path(r"t\a.txt").exists());
        assert!(!f.path(r"t\c.txt").exists());
        assert_eq!(out.files, 2);
    }

    #[test]
    fn delete_skips_offline_files() {
        const FILE_ATTRIBUTE_OFFLINE: u32 = 0x1000;
        let f = Fixture::new("offline");
        let a = f.file(r"t\a.txt", 10);
        f.file(r"t\b.txt", 10);
        set_attributes(&a, FILE_ATTRIBUTE_OFFLINE);
        let (r, out) = run(&target(&f.path("t"), Scope::Whole), &protection(&[]));
        r.unwrap();
        let a_name = String::from_utf16_lossy(&norm(&a));
        assert_eq!(reasons(&out), vec![(a_name, SkipReason::Cloud)]);
        assert!(a.exists());
        assert!(!f.path(r"t\b.txt").exists());
    }

    #[test]
    fn delete_counts_freed_only_for_last_link() {
        let f = Fixture::new("hardlink");
        let a = f.file(r"t\a", 8192);
        f.mkdir("outside");
        fs::hard_link(&a, f.path(r"outside\a2")).unwrap();
        let (r, out) = run(&target(&f.path("t"), Scope::Whole), &protection(&[]));
        r.unwrap();
        assert!(!f.path("t").exists());
        assert_eq!(out.files, 1);
        assert_eq!(out.freed, 0);
        assert_eq!(fs::read(f.path(r"outside\a2")).unwrap(), vec![7u8; 8192]);
    }

    #[test]
    fn delete_handles_readonly_and_long_paths() {
        const FILE_ATTRIBUTE_READONLY: u32 = 0x1;
        let f = Fixture::new("longro");
        let ro = f.file(r"t\ro.txt", 10);
        set_attributes(&ro, FILE_ATTRIBUTE_READONLY);
        let seg = "d".repeat(60);
        let mut rel = String::from("t");
        for _ in 0..5 {
            rel.push('\\');
            rel.push_str(&seg);
        }
        rel.push_str(r"\long.txt");
        let long = f.file(&rel, 10);
        assert!(long.as_os_str().len() > 300);
        let (r, out) = run(&target(&f.path("t"), Scope::Whole), &protection(&[]));
        r.unwrap();
        assert!(!f.path("t").exists(), "{:?}", reasons(&out));
        assert_eq!(out.files, 2);
    }

    #[test]
    fn delete_respects_min_age() {
        let f = Fixture::new("age");
        let old = f.file(r"t\old.txt", 10);
        let new = f.file(r"t\new.txt", 10);
        let three_days_ago = SystemTime::now() - Duration::from_secs(3 * 86_400);
        fs::OpenOptions::new()
            .write(true)
            .open(&old)
            .unwrap()
            .set_modified(three_days_ago)
            .unwrap();
        let mut t = target(&f.path("t"), Scope::Whole);
        t.filter.min_age_days = Some(1);
        let (r, out) = run(&t, &protection(&[]));
        r.unwrap();
        assert!(!old.exists());
        assert!(new.exists());
        assert!(f.path("t").is_dir());
        assert_eq!(out.skipped_count, 0, "{:?}", reasons(&out));
    }

    #[test]
    fn delete_rechecks_target() {
        let f = Fixture::new("recheck");
        // The plan says Dir, the path is now a file.
        let file = f.file("t", 10);
        let mut t = target(&file, Scope::Whole);
        t.filter.kind = KindFilter::Dir;
        let (r, out) = run(&t, &protection(&[]));
        r.unwrap();
        assert_eq!(out.skipped[0].reason, SkipReason::Changed);
        assert!(file.exists());

        // The required sibling is gone.
        let nm = f.file(r"p\node_modules\x.js", 10);
        let mut t = target(&f.path(r"p\node_modules"), Scope::Whole);
        t.filter.kind = KindFilter::Dir;
        t.filter.requires_sibling = Some("package.json".into());
        let (r, out) = run(&t, &protection(&[]));
        r.unwrap();
        assert_eq!(out.skipped[0].reason, SkipReason::Changed);
        assert!(nm.exists());

        // With the sibling back it is deleted.
        f.file(r"p\package.json", 2);
        let (r, out) = run(&t, &protection(&[]));
        r.unwrap();
        assert!(!f.path(r"p\node_modules").exists(), "{:?}", reasons(&out));
        assert!(f.path(r"p\package.json").exists());
    }

    #[test]
    fn run_checks_children_again() {
        let mut f = Fixture::new("child");
        let inside = f.file(r"p\t\f.txt", 10);
        let mut t = target(&f.path(r"p\t"), Scope::Whole);
        t.filter.requires_child = vec!["CMakeCache.txt".into(), r"a\b".into()];
        t.filter.without_child = vec!["src".into()];
        let changed = [(text(&f.path(r"p\t")), SkipReason::Changed)];
        let stays = |t: &PlanTarget, why: &str| {
            let (r, out) = run(t, &protection(&[]));
            r.unwrap();
            assert_eq!(reasons(&out), changed, "{why}");
            assert!(inside.exists(), "{why}");
        };
        stays(&t, "no marker");
        f.file(r"p\t\CMakeCache.txt", 1);
        stays(&t, "one of two");
        // A marker behind a link is none.
        f.file(r"other\b", 1);
        assert!(f.mklink("/J", r"p\t\a", &f.path("other")));
        stays(&t, "behind a link");
        fs::remove_dir(f.path(r"p\t\a")).unwrap();
        f.file(r"p\t\a\b", 1);
        let src = f.mkdir(r"p\t\src");
        stays(&t, "a forbidden one");
        fs::remove_dir(src).unwrap();

        let (r, out) = run(&t, &protection(&[]));
        r.unwrap();
        assert!(!f.path(r"p\t").exists(), "{:?}", reasons(&out));
        assert!(f.path(r"other\b").exists());
    }

    #[test]
    fn run_checks_a_sibling_pattern_again() {
        let f = Fixture::new("siblingpattern");
        let inside = f.file(r"p\obj\f.txt", 10);
        let mut t = target(&f.path(r"p\obj"), Scope::Whole);
        t.filter.requires_sibling = Some("*.{cs,vb}proj".into());
        f.file(r"p\App.sln", 1);
        let (r, out) = run(&t, &protection(&[]));
        r.unwrap();
        assert_eq!(out.skipped[0].reason, SkipReason::Changed);
        assert!(inside.exists());
        // It is no sibling of its own.
        let mut own = t.clone();
        own.filter.requires_sibling = Some("ob*".into());
        run(&own, &protection(&[])).0.unwrap();
        assert!(inside.exists());

        f.file(r"p\App.csproj", 1);
        let (r, out) = run(&t, &protection(&[]));
        r.unwrap();
        assert!(!f.path(r"p\obj").exists(), "{:?}", reasons(&out));
        assert!(f.path(r"p\App.csproj").exists());
    }

    #[test]
    fn run_checks_again_that_nothing_else_is_there() {
        let f = Fixture::new("nothingbut");
        let store = f.file(r"t\blobs\f", 10);
        let mut t = target(&f.path("t"), Scope::Contents);
        t.filter.nothing_but = vec!["blobs".into(), "manifests*".into()];
        let other = f.file(r"t\holiday.jpg", 10);
        let (r, out) = run(&t, &protection(&[]));
        r.unwrap();
        assert_eq!(out.skipped[0].reason, SkipReason::Changed);
        assert!(store.exists() && other.exists());
        fs::remove_file(other).unwrap();
        let (r, out) = run(&t, &protection(&[]));
        r.unwrap();
        assert!(
            !store.exists() && f.path("t").exists(),
            "{:?}",
            reasons(&out)
        );
    }

    /// Hugging Face keeps files once and links to them from each model.
    #[test]
    fn deleting_a_model_leaves_what_its_links_point_to() {
        let mut f = Fixture::new("model");
        let blob = f.file(r"hub\blobs\ab\1", 10);
        f.file(r"hub\models--m\blobs\own", 10);
        f.mkdir(r"hub\models--m\snapshots");
        assert!(f.mklink("/J", r"hub\models--m\folder", &f.path(r"hub\blobs\ab")));
        // Links to files need Developer Mode or an administrator.
        if !f.mklink("/H", r"hub\models--m\hard", &blob) {
            eprintln!("no hard link here");
        }
        let link = f.path(r"hub\models--m\snapshots\w");
        let made = std::os::windows::fs::symlink_file(&blob, &link).is_ok();
        eprintln!("with a symbolic link: {made}");
        let t = target(&f.path(r"hub\models--m"), Scope::Whole);
        let (r, out) = run(&t, &protection(&[]));
        r.unwrap();
        assert!(!f.path(r"hub\models--m").exists(), "{:?}", reasons(&out));
        assert_eq!(fs::read(&blob).unwrap().len(), 10);
    }

    /// Only "not found" says that something isn't there.
    #[test]
    fn in_doubt_a_forbidden_child_counts() {
        let mut f = Fixture::new("doubt");
        let inside = f.file(r"t\f.txt", 10);
        f.mkdir("other");
        assert!(f.mklink("/J", r"t\src", &f.path("other")));
        for child in ["src", r"src\deeper", "not?a name"] {
            let mut t = target(&f.path("t"), Scope::Whole);
            t.filter.without_child = vec![child.into()];
            let (r, out) = run(&t, &protection(&[]));
            r.unwrap();
            assert_eq!(out.skipped[0].reason, SkipReason::Changed, "{child}");
            assert!(inside.exists(), "{child}");
        }
    }

    #[test]
    fn delete_stops_when_cancelled() {
        let f = Fixture::new("cancel");
        let a = f.file(r"t\a.txt", 10);
        let cancel = CancelToken::default();
        cancel.cancel();
        let mut out = TargetOutcome::default();
        let r = delete_target(
            &target(&f.path("t"), Scope::Whole),
            &protection(&[]),
            now_filetime(),
            &cancel,
            &CleanupProgress::default(),
            &mut out,
        );
        assert!(matches!(r, Err(CleanupError::Cancelled)));
        assert!(a.exists());
        assert_eq!(out.files, 0);
    }

    #[test]
    fn delete_reports_progress() {
        let f = Fixture::new("progress");
        for i in 0..300 {
            f.file(&format!(r"t\{i}.txt"), 1);
        }
        let progress = CleanupProgress::default();
        let mut out = TargetOutcome::default();
        delete_target(
            &target(&f.path("t"), Scope::Whole),
            &protection(&[]),
            now_filetime(),
            &CancelToken::default(),
            &progress,
            &mut out,
        )
        .unwrap();
        assert_eq!(out.files, 300);
        assert_eq!(progress.files.load(Ordering::Relaxed), 300);
        assert_eq!(progress.bytes.load(Ordering::Relaxed), out.freed);
    }

    #[test]
    fn verify_landed_detects_junction_in_parent_chain() {
        let mut f = Fixture::new("landed");
        let a = f.file(r"a\f", 10);
        f.file(r"b\f", 10);
        assert!(f.mklink("/J", "j", &f.path("b")));
        let read = FILE_READ_ATTRIBUTES | SYNCHRONIZE;

        let direct = open_entry(&norm(&a), read).unwrap();
        assert!(verify_landed(&direct, &norm(&a)));

        // Opened as `j\f`, which lands on `b\f`: neither `a\f` nor the path
        // used to open it.
        let through = open_entry(&norm(&f.path(r"j\f")), read).unwrap();
        assert!(!verify_landed(&through, &norm(&a)));
        assert!(!verify_landed(&through, &norm(&f.path(r"j\f"))));
        assert!(verify_landed(&through, &norm(&f.path(r"b\f"))));
    }

    #[test]
    fn delete_never_follows_a_junction_swapped_in_mid_walk() {
        let mut f = Fixture::new("swap");
        f.file(r"t\a\f", 10);
        let victim = f.file(r"outside\f", 10);
        let a = f.path(r"t\a");
        let moved = f.path(r"t\a-moved");
        let outside = f.path("outside");
        let want = norm(&a);
        let swapped = std::rc::Rc::new(std::cell::Cell::new(false));
        let flag = swapped.clone();
        let _hook = HookGuard::new(move |listed| {
            if eq_ignore_case(listed, &want) && !flag.get() {
                // `t\a` is listed (and held open); put a junction in its place.
                fs::rename(&a, &moved).unwrap();
                junction(&a, &outside);
                flag.set(true);
            }
        });
        let (r, out) = run(&target(&f.path("t"), Scope::Whole), &protection(&[]));
        f.links.push(f.path(r"t\a"));
        r.unwrap();
        assert!(swapped.get(), "the hook ran");
        assert_eq!(fs::read(&victim).unwrap(), vec![7u8; 10]);
        let child = String::from_utf16_lossy(&norm(&f.path(r"t\a\f")));
        let rs = reasons(&out);
        assert!(rs.contains(&(child, SkipReason::Changed)), "{rs:?}");
        // The listed folder, now elsewhere, is not removed through its handle.
        assert!(f.path(r"t\a-moved\f").exists());
    }

    #[test]
    fn delete_rechecks_age_on_the_open_handle() {
        let f = Fixture::new("stale-age");
        let a = f.file(r"t\a.txt", 10);
        let old = SystemTime::now() - Duration::from_secs(3 * 86_400);
        set_modified(&a, old);
        let touched = a.clone();
        let _hook = HookGuard::new(move |_| {
            // Written after the listing read its time.
            set_modified(&touched, SystemTime::now());
        });
        let mut t = target(&f.path("t"), Scope::Contents);
        t.filter.min_age_days = Some(1);
        let (r, out) = run(&t, &protection(&[]));
        r.unwrap();
        assert!(a.exists());
        assert_eq!(out.files, 0);
        assert_eq!(out.skipped_count, 0, "{:?}", reasons(&out));
    }

    #[test]
    fn delete_keeps_young_empty_folders_under_age_filter() {
        let f = Fixture::new("young-dir");
        let young = f.mkdir(r"t\young");
        let old = f.mkdir(r"t\old");
        set_modified(&old, SystemTime::now() - Duration::from_secs(3 * 86_400));
        let mut t = target(&f.path("t"), Scope::Contents);
        t.filter.min_age_days = Some(1);
        let (r, out) = run(&t, &protection(&[]));
        r.unwrap();
        assert!(young.is_dir());
        assert!(!old.exists(), "{:?}", reasons(&out));
        assert_eq!(out.dirs, 1);
        assert_eq!(out.skipped_count, 0, "{:?}", reasons(&out));

        // Without an age filter both go.
        let (r, _) = run(&target(&f.path("t"), Scope::Contents), &protection(&[]));
        r.unwrap();
        assert!(!young.exists());
    }

    /// Whether `name` is enabled in this process's token.
    fn privilege_enabled(name: &str) -> bool {
        use windows_sys::Win32::Foundation::{CloseHandle, HANDLE, LUID};
        use windows_sys::Win32::Security::{
            GetTokenInformation, LUID_AND_ATTRIBUTES, LookupPrivilegeValueW, SE_PRIVILEGE_ENABLED,
            TOKEN_PRIVILEGES, TOKEN_QUERY, TokenPrivileges,
        };
        use windows_sys::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};
        let wide: Vec<u16> = name.encode_utf16().chain([0]).collect();
        let mut luid = LUID {
            LowPart: 0,
            HighPart: 0,
        };
        // SAFETY: valid NUL-terminated name and out-pointer.
        assert_ne!(
            unsafe { LookupPrivilegeValueW(std::ptr::null(), wide.as_ptr(), &mut luid) },
            0
        );
        let mut token: HANDLE = std::ptr::null_mut();
        // SAFETY: pseudo-handle and valid out-pointer.
        assert_ne!(
            unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) },
            0
        );
        let mut buf = vec![0u64; 1024];
        let mut len = 0u32;
        // SAFETY: the buffer is writable for its stated size.
        let ok = unsafe {
            GetTokenInformation(
                token,
                TokenPrivileges,
                buf.as_mut_ptr().cast(),
                (buf.len() * 8) as u32,
                &mut len,
            )
        };
        // SAFETY: opened above, closed once.
        unsafe { CloseHandle(token) };
        assert_ne!(ok, 0);
        // SAFETY: the OS wrote a TOKEN_PRIVILEGES with PrivilegeCount entries.
        unsafe {
            let tp = buf.as_ptr().cast::<TOKEN_PRIVILEGES>();
            let first = std::ptr::addr_of!((*tp).Privileges).cast::<LUID_AND_ATTRIBUTES>();
            (0..(*tp).PrivilegeCount as usize).any(|i| {
                let p = &*first.add(i);
                p.Luid.LowPart == luid.LowPart
                    && p.Luid.HighPart == luid.HighPart
                    && p.Attributes & SE_PRIVILEGE_ENABLED != 0
            })
        }
    }

    #[test]
    fn privilege_guard_restores_state() {
        if !is_elevated() {
            assert!(PrivilegeGuard::backup_restore().is_err());
            eprintln!("skipped: privilege_guard_restores_state needs elevation");
            return;
        }
        let before = privilege_enabled("SeRestorePrivilege");
        {
            let _guard = PrivilegeGuard::backup_restore().unwrap();
            assert!(privilege_enabled("SeRestorePrivilege"));
            assert!(privilege_enabled("SeBackupPrivilege"));
        }
        assert_eq!(privilege_enabled("SeRestorePrivilege"), before);
    }
}
