//! Recycling through the shell, the Recycle Bin, and DISM.
//!
//! Recycling re-checks a target exactly like permanent delete does (see
//! [`super::delete`]): the root is opened without following links, its final
//! path is checked against the Protected Paths, and every folder that is
//! listed is re-checked the same way. Only then are plain paths, each under
//! `MAX_PATH`, handed to `SHFileOperationW` in batches.
//!
//! `SHFileOperationW` with `FOF_NOCONFIRMATION` quietly deletes for good
//! what does not fit in the bin. So what is sent is measured first and
//! refused ([`SkipReason::WouldNotFitInBin`]) when it would not fit in the
//! room left, and the bin is queried around every shell call: when it grew
//! by less than was sent, beyond what how it counts sizes explains, the
//! missing bytes are reported as unverified ([`RecycleTally`]).
//!
//! The shell takes paths, not handles, so a junction swapped in above one
//! would redirect it. During every shell call each path's parent folder is
//! therefore held open without sharing delete ([`hold_dir`]), after which
//! neither it nor any folder above it can be renamed or deleted, and kept
//! from becoming empty ([`pin_dir`]), after which it cannot be made a
//! junction in place either. Folders above it are never empty, since they
//! hold it. Only then are the parent and the path checked to be where they
//! should. Holding a parent does not stop the shell from moving its
//! children, the same way a console's current folder, held alike, does not.
//!
//! The path itself is not held, so what stands at it can still be replaced
//! after the check, but only from inside the held parent.
//!
//! Paths with a component Win32 would re-parse (a trailing `.` or space, a
//! device name) never reach the shell ([`SkipReason::UnsafeName`]).

use std::io;
use std::path::PathBuf;
use std::ptr::{null, null_mut};
use std::sync::atomic::AtomicBool;

use windows_sys::Win32::Foundation::{
    ERROR_FILE_NOT_FOUND, ERROR_PATH_NOT_FOUND, ERROR_SUCCESS, GetLastError,
};
use windows_sys::Win32::Storage::FileSystem::{
    DELETE, FILE_LIST_DIRECTORY, FILE_READ_ATTRIBUTES, GetFileAttributesW,
    GetVolumeNameForVolumeMountPointW, INVALID_FILE_ATTRIBUTES, SYNCHRONIZE,
};
use windows_sys::Win32::System::Registry::{
    HKEY, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, RRF_RT_REG_DWORD, RegGetValueW,
};
use windows_sys::Win32::UI::Shell::{
    FO_DELETE, FOF_ALLOWUNDO, FOF_NO_CONNECTED_ELEMENTS, FOF_NOCONFIRMATION, FOF_NOERRORUI,
    FOF_SILENT, SHERB_NOCONFIRMATION, SHERB_NOPROGRESSUI, SHERB_NOSOUND, SHEmptyRecycleBinW,
    SHFILEOPSTRUCTW, SHFileOperationW, SHQUERYRBINFO, SHQueryRecycleBinW,
};

use crate::cleanup::Scope;
use crate::cleanup::delete::{entry_sizes, open_folder, open_root, os_code, report, verify_landed};
use crate::cleanup::path::{MAX_PATH, is_unsafe_name, segments};
use crate::cleanup::plan::{PlanTarget, RecycleCapacity, capacity};
use crate::cleanup::protect::{Cursor, ProtectionIndex};
use crate::cleanup::run::{CleanupError, SkipReason, TargetOutcome};
use crate::fs::dirlist::Lister;
use crate::fs::{
    Handle, attribute_tag, file_id, hold_dir, open_dir, open_entry, pin_dir, verbatim,
};
use crate::scan::CancelToken;
use crate::scan::walk_policy::{FILE_ATTRIBUTE_DIRECTORY, is_cloud, is_name_surrogate};
use crate::tree::Sizes;
use crate::tunable::command::{run_system, system32};
use crate::volume::VolumeInfo;

const BACKSLASH: u16 = b'\\' as u16;
/// Paths handed to one `SHFileOperationW` call.
const BATCH: usize = 64;
/// FILETIME ticks per day.
const TICKS_PER_DAY: i64 = 864_000_000_000;
/// `E_UNEXPECTED`: what `SHEmptyRecycleBinW` returns for an empty bin.
const E_UNEXPECTED: i32 = 0x8000_FFFF_u32 as i32;
pub(crate) const BITBUCKET: &str =
    r"Software\Microsoft\Windows\CurrentVersion\Explorer\BitBucket\Volume\";
pub(crate) const EXPLORER_POLICIES: &str =
    r"Software\Microsoft\Windows\CurrentVersion\Policies\Explorer";
/// Above this many bytes sent, a bin that grew by less than half of them is
/// remarked on whatever the files' smaller sizes say.
const UNVERIFIED_MIN_BYTES: u64 = 1 << 20;
/// How much less than its size the bin may count for a file: one small
/// enough to live in its MFT record takes no clusters of its own.
const SLACK_PER_FILE: u64 = 1024;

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
/// Volume; without it the cap is 5% of the Volume. The Explorer policies
/// `NoRecycleFiles` and `RecycleBinSize` (the machine's before the user's)
/// override both. A Volume that is not a fixed disk has no bin, and a bin
/// that cannot be queried is not trusted to be there: both are
/// [`RecycleCapacity::Disabled`].
pub fn recycle_capacity(volume: &VolumeInfo) -> RecycleCapacity {
    capacity_with(volume, query_recycle_bin)
}

fn capacity_with(
    volume: &VolumeInfo,
    query: fn(&str) -> io::Result<RecycleBinInfo>,
) -> RecycleCapacity {
    if !volume.is_fixed() {
        return RecycleCapacity::Disabled;
    }
    let Ok(bin) = query(&volume.root) else {
        return RecycleCapacity::Disabled;
    };
    let (max_mb, nuke) = match volume_guid_of(&volume.root) {
        Some(guid) => {
            let key = format!("{BITBUCKET}{guid}");
            (
                registry_dword(HKEY_CURRENT_USER, &key, "MaxCapacity"),
                registry_dword(HKEY_CURRENT_USER, &key, "NukeOnDelete"),
            )
        }
        None => (None, None),
    };
    let policy = |value: &str| {
        registry_dword(HKEY_LOCAL_MACHINE, EXPLORER_POLICIES, value)
            .or_else(|| registry_dword(HKEY_CURRENT_USER, EXPLORER_POLICIES, value))
    };
    let disabled = policy("NoRecycleFiles").is_some_and(|v| v != 0);
    let percent = policy("RecycleBinSize");
    capacity(
        max_mb,
        nuke,
        percent,
        disabled,
        volume.total_bytes,
        bin.bytes,
    )
}

/// The Recycle Bin as a run sees it while recycling: the room left, and how
/// to read its size to check that what was sent arrived.
pub(crate) struct BinBudget<'a> {
    /// Bytes the bin can still take; lowered as paths are sent.
    pub room: u64,
    /// The bin's Volume root (`C:\`), passed to `query`.
    pub root: &'a str,
    pub query: fn(&str) -> io::Result<RecycleBinInfo>,
    /// What became of the bytes sent so far by this plan item.
    pub tally: RecycleTally,
    /// The Volume and number of the file that was compared, if the target is
    /// an extra copy. Another one at its path is not sent.
    pub compared: Option<(u64, u128)>,
}

/// What some files put in the Recycle Bin. How the bin counts a file's size
/// is not documented, so both ends are kept.
#[derive(Copy, Clone, Debug, Default, Eq, PartialEq)]
pub(crate) struct Load {
    /// The larger of allocated and logical size, summed: the room needed.
    pub most: u64,
    /// The smaller of the two, summed: the least the bin should grow.
    pub least: u64,
    pub files: u64,
}

impl Load {
    /// One file or link.
    fn of(s: Sizes) -> Self {
        Load {
            most: s.allocated.max(s.logical),
            least: s.allocated.min(s.logical),
            files: 1,
        }
    }

    fn add(&mut self, other: Load) {
        self.most = self.most.saturating_add(other.most);
        self.least = self.least.saturating_add(other.least);
        self.files += other.files;
    }

    /// How many of these bytes may have been deleted for good, given that
    /// the bin grew by `grown`: all that is missing when it did not grow at
    /// all or by much less than expected, else what it is short of the
    /// least it should have grown. A shortfall of up to
    /// [`SLACK_PER_FILE`], but never half of what was sent, is put down to
    /// how the bin counts small files.
    fn missing(&self, grown: u64) -> u64 {
        if grown >= self.most {
            return 0;
        }
        if grown == 0 || (self.most > UNVERIFIED_MIN_BYTES && grown < self.most / 2) {
            return self.most - grown;
        }
        let short = self.least.saturating_sub(grown);
        let slack = self
            .files
            .saturating_mul(SLACK_PER_FILE)
            .min(self.least / 2);
        if short > slack { short } else { 0 }
    }
}

/// Where the bytes one plan item sent to the Recycle Bin went. Every shell
/// call is judged by itself, so one large file that never arrived shows,
/// and what passes is judged again over the whole item, so many small ones
/// show too.
#[derive(Debug, Default)]
pub(crate) struct RecycleTally {
    arrived: u64,
    unverified: u64,
    /// Sent by calls that passed by themselves, and the bin's growth then.
    passed: Load,
    passed_grown: u64,
}

impl RecycleTally {
    /// Records one shell call that took `sent` away while the bin grew by
    /// `grown` (`None` when the bin could not be queried).
    pub(crate) fn add(&mut self, sent: Load, grown: Option<u64>) {
        let Some(grown) = grown else {
            self.unverified += sent.most;
            return;
        };
        // Growth beyond what was sent is someone else's.
        let grown = grown.min(sent.most);
        self.arrived += grown;
        match sent.missing(grown) {
            0 => {
                self.passed.add(sent);
                self.passed_grown += grown;
            }
            missing => self.unverified += missing,
        }
    }

    /// Bytes that arrived in the bin, never counting any of
    /// [`RecycleTally::unverified`].
    pub(crate) fn arrived(&self) -> u64 {
        self.arrived
    }

    /// Bytes sent that may have been deleted for good.
    pub(crate) fn unverified(&self) -> u64 {
        self.unverified + self.passed.missing(self.passed_grown)
    }
}

/// Whether any component of `path` after the drive is [`is_unsafe_name`].
fn has_unsafe_component(path: &[u16]) -> bool {
    segments(path).skip(1).any(is_unsafe_name)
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

/// To the Recycle Bin, silently, and only what is named: without the last
/// one, `page.htm` takes the folder `page_files` along, and the other way
/// round.
const RECYCLE: u32 =
    FOF_ALLOWUNDO | FOF_NOCONFIRMATION | FOF_NOERRORUI | FOF_SILENT | FOF_NO_CONNECTED_ELEMENTS;

/// `SHFileOperationW` `FO_DELETE` with undo, returning its (non-Win32)
/// result code on failure.
fn shell_delete(paths: &[Vec<u16>]) -> Result<(), i32> {
    if paths.is_empty() {
        return Ok(());
    }
    #[cfg(test)]
    if let Some(rc) = tests::capture(paths) {
        return rc;
    }
    #[cfg(test)]
    tests::check_shell_allowed("SHFileOperationW");
    let from = shell_list(paths);
    let mut op = SHFILEOPSTRUCTW {
        hwnd: null_mut(),
        wFunc: FO_DELETE,
        pFrom: from.as_ptr(),
        pTo: null(),
        fFlags: RECYCLE as u16,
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
/// - A folder that would go whole (the root or a child) but has a cloud
///   entry anywhere below it is entered the same way: the cloud entries
///   stay ([`SkipReason::Cloud`]) and everything around them is recycled.
/// - A folder that would go whole but holds, anywhere below it, a path too
///   long for the bin, a name Win32 would re-parse or a folder that cannot
///   be read is left alone as a whole, skipped under the offending path.
/// - With `min_age_days`, only files (and links) old enough are recycled,
///   found recursively; folders stay.
///
/// Links are recycled as entries and never entered. Paths too long for the
/// shell are skipped as [`SkipReason::TooLong`], paths Win32 would re-parse
/// as [`SkipReason::UnsafeName`]. Each path's real size is measured before
/// it is queued (a folder recycled whole is walked for it, never following
/// links); one that does not fit in `bin.room` is skipped as
/// [`SkipReason::WouldNotFitInBin`] and never reaches the shell. `bin.room`
/// goes down by what was sent, and `bin.tally` records whether it arrived.
/// A path whose parent folder cannot be held in place during the shell call,
/// or that is no longer where it was listed, is not sent.
///
/// Recycling frees nothing on the Volume, so `out.freed` is not changed; a
/// folder recycled whole counts as one in `out.dirs`.
pub(crate) fn recycle_target(
    t: &PlanTarget,
    protection: &ProtectionIndex,
    now: i64,
    cancel: &CancelToken,
    bin: &mut BinBudget<'_>,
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
        bin,
        newest_kept: t
            .filter
            .min_age_days
            .map(|d| now.saturating_sub(i64::from(d).saturating_mul(TICKS_PER_DAY))),
        batch: Vec::new(),
        lister: Lister::default(),
        both_class: AtomicBool::new(false),
    };
    let real_dir = root.is_dir && !root.link;
    let whole_entry = t.scope == Scope::Whole && !real_dir;
    if t.scope == Scope::Whole && r.newest_kept.is_none() {
        let size = if real_dir { Size::Tree } else { Size::Entry };
        if let Some(path) = r.add(root.path, real_dir, size)? {
            // Something below must stay (a cloud file): recycle around it.
            r.walk(path, root.cursor)?;
        }
    } else if whole_entry {
        if !r.too_young(root.modified) {
            r.add(root.path, false, Size::Entry)?;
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
    /// What it puts in the bin; `most` is reserved from the budget's room.
    load: Load,
}

/// How to find what a path puts in the bin.
enum Size {
    /// Already known (from the folder listing).
    Known(Sizes),
    /// A file or link: read from the entry itself.
    Entry,
    /// A real folder: the sum over everything below it.
    Tree,
}

struct Recycler<'a, 'b> {
    cancel: &'a CancelToken,
    out: &'a mut TargetOutcome,
    bin: &'a mut BinBudget<'b>,
    /// Files written at or after this FILETIME are left alone.
    newest_kept: Option<i64>,
    batch: Vec<Pending>,
    lister: Lister,
    both_class: AtomicBool,
}

impl Recycler<'_, '_> {
    /// Collects what to recycle below `root` (never `root` itself), depth
    /// first with an explicit stack.
    fn walk(&mut self, root: Vec<u16>, cursor: Cursor<'_>) -> Result<(), CleanupError> {
        let mut stack = vec![(root, cursor)];
        let mut entries: Vec<(Vec<u16>, u32, u32, i64, Sizes)> = Vec::new();
        while let Some((path, cursor)) = stack.pop() {
            self.tick()?;
            let Some((dir, _)) = open_folder(self.out, &path, false) else {
                continue;
            };
            entries.clear();
            let listed = self.lister.list(&dir, &self.both_class, |e| {
                entries.push((
                    e.name.to_vec(),
                    e.attributes,
                    e.reparse_tag,
                    e.modified,
                    Sizes {
                        allocated: e.allocated,
                        logical: e.logical,
                    },
                ));
            });
            drop(dir);
            if let Err(e) = listed {
                report(self.out, path.clone(), os_code(&e));
            }
            for (name, attrs, tag, modified, sizes) in entries.drain(..) {
                self.tick()?;
                let child = child_path(&path, &name);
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
                        if let Some(child) = self.add(child, true, Size::Tree)? {
                            stack.push((child, c));
                        }
                    } else {
                        stack.push((child, c));
                    }
                    continue;
                }
                if !self.too_young(modified) {
                    self.add(child, false, Size::Known(sizes))?;
                }
            }
        }
        Ok(())
    }

    /// Queues one path, sending a full batch to the shell. A path the shell
    /// would misread, that is too long for it, or that would not fit in the
    /// bin is skipped instead. A folder ([`Size::Tree`]) with a cloud file
    /// anywhere below it is not queued but given back, for the caller to
    /// enter and recycle around what must stay.
    fn add(
        &mut self,
        path: Vec<u16>,
        is_dir: bool,
        size: Size,
    ) -> Result<Option<Vec<u16>>, CleanupError> {
        if has_unsafe_component(&path) {
            self.out.skip(path, SkipReason::UnsafeName);
            return Ok(None);
        }
        if path.len() + 1 >= MAX_PATH {
            self.out.skip(path, SkipReason::TooLong);
            return Ok(None);
        }
        let measured = match size {
            Size::Known(s) => Ok(Load::of(s)),
            Size::Entry => entry_sizes(&path)
                .map(Load::of)
                .map_err(|e| Measure::Os(path.clone(), os_code(&e))),
            Size::Tree => self.tree_load(&path),
        };
        let load = match measured {
            Ok(l) => l,
            Err(Measure::Cancelled) => return Err(CleanupError::Cancelled),
            Err(Measure::HoldsCloud) => return Ok(Some(path)),
            Err(Measure::Os(at, code)) => {
                report(self.out, at, code);
                return Ok(None);
            }
            Err(Measure::Holds(at, reason)) => {
                self.out.skip(at, reason);
                return Ok(None);
            }
        };
        if load.most > self.bin.room {
            self.out.skip(path, SkipReason::WouldNotFitInBin);
            return Ok(None);
        }
        self.bin.room -= load.most;
        self.batch.push(Pending { path, is_dir, load });
        if self.batch.len() >= BATCH {
            self.flush()?;
        }
        Ok(None)
    }

    /// What recycling the folder at `root` whole puts in the bin: every
    /// file and link below it. Links are counted as entries, never entered. A folder
    /// below `root` that is gone by the time it is measured counts nothing.
    ///
    /// Recycling the folder whole would take everything in it along, so it
    /// is an error when something below must not go that way: a path too
    /// long for the bin (which the shell would delete for good) or a name
    /// Win32 would re-parse gives [`Measure::Holds`], a folder that cannot
    /// be read [`Measure::Os`], and only when there is none of those, a
    /// cloud entry gives [`Measure::HoldsCloud`].
    fn tree_load(&mut self, root: &[u16]) -> Result<Load, Measure> {
        let mut total = Load::default();
        let mut cloud = false;
        let mut stack = vec![root.to_vec()];
        let mut subdirs: Vec<Vec<u16>> = Vec::new();
        while let Some(dir) = stack.pop() {
            if self.cancel.is_cancelled() {
                return Err(Measure::Cancelled);
            }
            let is_root = dir.len() == root.len();
            let h = match open_dir(&dir, FILE_LIST_DIRECTORY | SYNCHRONIZE) {
                Ok(h) => h,
                Err(e) if !is_root && not_found(os_code(&e)) => continue,
                Err(e) => return Err(Measure::Os(dir, os_code(&e))),
            };
            subdirs.clear();
            let mut holds = None;
            let listed = self.lister.list(&h, &self.both_class, |e| {
                let attrs = e.attributes;
                let bad = if is_unsafe_name(e.name) {
                    Some(SkipReason::UnsafeName)
                } else if dir.len() + 1 + e.name.len() + 1 >= MAX_PATH {
                    Some(SkipReason::TooLong)
                } else {
                    None
                };
                if let Some(reason) = bad {
                    holds.get_or_insert_with(|| (child_path(&dir, e.name), reason));
                }
                if is_cloud(attrs, e.reparse_tag) {
                    cloud = true;
                } else if attrs & FILE_ATTRIBUTE_DIRECTORY != 0
                    && !is_name_surrogate(attrs, e.reparse_tag)
                {
                    subdirs.push(child_path(&dir, e.name));
                } else {
                    total.add(Load::of(Sizes {
                        allocated: e.allocated,
                        logical: e.logical,
                    }));
                }
            });
            drop(h);
            #[cfg(test)]
            crate::cleanup::delete::tests::after_listing(&dir);
            if let Some((at, reason)) = holds {
                return Err(Measure::Holds(at, reason));
            }
            match listed {
                Err(e) if is_root || !not_found(os_code(&e)) => {
                    return Err(Measure::Os(dir, os_code(&e)));
                }
                _ => {}
            }
            stack.append(&mut subdirs);
        }
        if cloud {
            return Err(Measure::HoldsCloud);
        }
        Ok(total)
    }

    /// Recycles the queued batch, then checks every path: one that is gone
    /// was recycled. After a failed batch the paths left are retried one by
    /// one, since the shell stops at the first failure. What did not go is
    /// given back to the bin's room. Then the bin is asked how much it grew.
    /// The paths' parent folders are held in place until it is all done.
    ///
    /// Cancelled before the shell call, nothing is sent; cancelled during
    /// the retries, the paths not retried are recorded as left in place.
    /// Both are an error, so the item is not taken for finished.
    fn flush(&mut self) -> Result<(), CleanupError> {
        self.tick()?;
        if self.batch.is_empty() {
            return Ok(());
        }
        #[cfg(test)]
        tests::before_send();
        let before = (self.bin.query)(self.bin.root).ok();
        let queued = std::mem::take(&mut self.batch);
        let (batch, _held) = self.hold_parents(queued);
        if batch.is_empty() {
            return Ok(());
        }
        let paths: Vec<Vec<u16>> = batch.iter().map(|p| p.path.clone()).collect();
        let rc = shell_delete(&paths);
        let mut sent = Load::default();
        let mut left = Vec::new();
        for p in batch {
            if gone(&p.path) {
                sent.add(p.load);
                self.count(&p);
            } else {
                left.push(p);
            }
        }
        let retry = rc.is_err() && left.len() > 1;
        let mut interrupted = false;
        for p in left {
            let rc = if retry && self.cancel.is_cancelled() {
                interrupted = true;
                rc
            } else if retry {
                // The first call may have taken a while.
                if let Err(why) = still_as_listed(&p, self.bin.compared) {
                    self.refuse(p, why);
                    continue;
                }
                let r = shell_delete(std::slice::from_ref(&p.path));
                if gone(&p.path) {
                    sent.add(p.load);
                    self.count(&p);
                    continue;
                }
                r
            } else {
                rc
            };
            self.bin.room += p.load.most;
            self.failed(p, rc);
        }
        let after = (self.bin.query)(self.bin.root).ok();
        let grown = match (before, after) {
            (Some(b), Some(a)) => Some(a.bytes.saturating_sub(b.bytes)),
            _ => None,
        };
        self.bin.tally.add(sent, grown);
        if interrupted {
            return Err(CleanupError::Cancelled);
        }
        Ok(())
    }

    /// Records a path that was not sent, giving its bytes back to the bin's
    /// room.
    fn refuse(&mut self, p: Pending, why: Unsent) {
        self.bin.room += p.load.most;
        match why {
            Unsent::Os(code) => report(self.out, p.path, code),
            Unsent::Skip(reason) => self.out.skip(p.path, reason),
        }
    }

    /// Fixes every queued path's parent folder in place ([`hold_in_place`])
    /// and with that in force checks that the path is where it was listed
    /// and still the same kind of entry. Returns the paths that passed and
    /// the handles, to be kept until the shell is done. The others are
    /// recorded and their bytes given back to the bin's room.
    fn hold_parents(&mut self, queued: Vec<Pending>) -> (Vec<Pending>, Vec<Handle>) {
        let mut parents: Vec<(Vec<u16>, Result<(), Unsent>)> = Vec::new();
        let mut held = Vec::new();
        let mut ready = Vec::with_capacity(queued.len());
        for p in queued {
            let cut = p.path.iter().rposition(|&u| u == BACKSLASH).unwrap_or(0);
            let parent = &p.path[..cut];
            let known = parents.iter().position(|(k, _)| k == parent);
            let i = known.unwrap_or_else(|| {
                let r = hold_in_place(parent, &mut held);
                parents.push((parent.to_vec(), r));
                parents.len() - 1
            });
            let still = || still_as_listed(&p, self.bin.compared);
            match parents[i].1.clone().and_then(|()| still()) {
                Ok(()) => ready.push(p),
                Err(why) => self.refuse(p, why),
            }
        }
        (ready, held)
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

/// Why a queued path was not sent to the shell.
#[derive(Clone)]
pub(crate) enum Unsent {
    Os(u32),
    Skip(SkipReason),
}

/// Fixes the folder at `parent` in place until the handles added to `held`
/// are closed: neither it nor any folder above it can be renamed, deleted or
/// made a link. Checks that it is where it should be, not somewhere a link
/// leads to.
pub(crate) fn hold_in_place(parent: &[u16], held: &mut Vec<Handle>) -> Result<(), Unsent> {
    let failed = |e: io::Error| match os_code(&e) {
        // Not simply gone: it was there when it was listed.
        code if not_found(code) => Unsent::Skip(SkipReason::Changed),
        code => Unsent::Os(code),
    };
    let dir = hold_dir(parent).map_err(failed)?;
    if !verify_landed(&dir, parent) {
        return Err(Unsent::Skip(SkipReason::Changed));
    }
    // A Volume root cannot be made a link, and creating a file there needs
    // rights that recycling from it does not.
    if segments(parent).count() >= 2 {
        let (pin, at) = pin_dir(parent).map_err(failed)?;
        // `dir` is the link itself if the folder became one, so it is the
        // file inside that shows it.
        if !verify_landed(&pin, &at) {
            return Err(Unsent::Skip(SkipReason::Changed));
        }
        held.push(pin);
    }
    held.push(dir);
    Ok(())
}

/// Whether `p` is at its path, not somewhere a link leads to, and is still
/// what was queued: a real folder or not, the file that was `compared` if
/// one was, and not a cloud entry.
fn still_as_listed(p: &Pending, compared: Option<(u64, u128)>) -> Result<(), Unsent> {
    let h = open_entry(&p.path, FILE_READ_ATTRIBUTES | SYNCHRONIZE)
        .map_err(|e| Unsent::Os(os_code(&e)))?;
    let info = attribute_tag(&h).map_err(|e| Unsent::Os(os_code(&e)))?;
    let (attrs, tag) = (info.FileAttributes, info.ReparseTag);
    let real_dir = attrs & FILE_ATTRIBUTE_DIRECTORY != 0 && !is_name_surrogate(attrs, tag);
    if real_dir != p.is_dir || !verify_landed(&h, &p.path) {
        return Err(Unsent::Skip(SkipReason::Changed));
    }
    if let Some(file) = compared {
        if file_id(&h).map_err(|e| Unsent::Os(os_code(&e)))? != file {
            return Err(Unsent::Skip(SkipReason::Changed));
        }
    }
    if is_cloud(attrs, tag) {
        return Err(Unsent::Skip(SkipReason::Cloud));
    }
    Ok(())
}

fn child_path(dir: &[u16], name: &[u16]) -> Vec<u16> {
    let mut p = Vec::with_capacity(dir.len() + 1 + name.len());
    p.extend_from_slice(dir);
    p.push(BACKSLASH);
    p.extend_from_slice(name);
    p
}

fn not_found(code: u32) -> bool {
    code == ERROR_FILE_NOT_FOUND || code == ERROR_PATH_NOT_FOUND
}

/// Why a path could not be measured.
enum Measure {
    /// The entry at this path could not be read.
    Os(Vec<u16>, u32),
    Cancelled,
    /// A folder holding this path, which the shell must not be given.
    Holds(Vec<u16>, SkipReason),
    /// A folder with a cloud entry below it: never recycled whole.
    HoldsCloud,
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
    not_found(unsafe { GetLastError() })
}

/// Runs DISM's component store cleanup and waits for it. It cannot be
/// cancelled (R21). A non-zero exit is an error carrying the code.
pub(crate) fn component_store_cleanup() -> Result<(), CleanupError> {
    #[cfg(test)]
    tests::check_shell_allowed("dism.exe");
    let code = run_system("dism.exe", &dism_command()[1..])?;
    if code == 0 {
        Ok(())
    } else {
        Err(CleanupError::Io(io::Error::other(format!(
            "dism.exe /StartComponentCleanup exited with code {code} (0x{:08X})",
            code as u32
        ))))
    }
}

/// The DISM command line, executable path first.
pub(crate) fn dism_command() -> Vec<String> {
    let dism =
        system32("dism.exe").unwrap_or_else(|_| PathBuf::from(r"C:\Windows\System32\dism.exe"));
    vec![
        dism.display().to_string(),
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
pub(crate) fn volume_guid_of(root: &str) -> Option<String> {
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

/// A `REG_DWORD` value under `hive\key`.
fn registry_dword(hive: HKEY, key: &str, value: &str) -> Option<u32> {
    let key = wide(key);
    let value = wide(value);
    let mut data = 0u32;
    let mut size = size_of::<u32>() as u32;
    // SAFETY: the names are NUL terminated and `data` holds `size` bytes.
    let rc = unsafe {
        RegGetValueW(
            hive,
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
    use crate::cleanup::delete::tests::{
        Fixture, HookGuard, junction, norm, picked_empty, protection, reasons, set_attributes,
        target, text, u16s,
    };
    use crate::cleanup::protect::Protect;
    use crate::cleanup::run::SkipReason;
    use crate::system::now_filetime;
    use std::cell::{Cell, RefCell};
    use std::path::Path;
    use std::rc::Rc;
    use windows_sys::Win32::Storage::FileSystem::FILE_WRITE_ATTRIBUTES;
    use windows_sys::Win32::System::IO::DeviceIoControl;

    impl Load {
        /// One file whose sizes agree.
        pub(crate) fn exact(bytes: u64) -> Self {
            Load::of(Sizes {
                allocated: bytes,
                logical: bytes,
            })
        }
    }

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

    thread_local! {
        /// While set, `shell_delete` records its paths here and fails
        /// without calling the shell.
        static CAPTURED: RefCell<Option<Vec<Vec<u16>>>> = const { RefCell::new(None) };
    }

    /// While alive, what would be sent to the shell on this thread is
    /// recorded instead, and every send fails, so nothing moves.
    pub(crate) struct CaptureShell;

    impl CaptureShell {
        pub(crate) fn new() -> Self {
            CAPTURED.with(|c| *c.borrow_mut() = Some(Vec::new()));
            CaptureShell
        }

        /// Every path that would have been sent so far, once each.
        pub(crate) fn sent(&self) -> Vec<Vec<u16>> {
            let mut v = CAPTURED.with(|c| c.borrow().clone().unwrap_or_default());
            v.sort();
            v.dedup();
            v
        }
    }

    impl Drop for CaptureShell {
        fn drop(&mut self) {
            CAPTURED.with(|c| *c.borrow_mut() = None);
            ON_SHELL.with(|h| *h.borrow_mut() = None);
            BEFORE_SEND.with(|h| *h.borrow_mut() = None);
        }
    }

    /// Records `paths` when a [`CaptureShell`] is alive, returning the
    /// failure the caller then reports.
    pub(super) fn capture(paths: &[Vec<u16>]) -> Option<Result<(), i32>> {
        CAPTURED.with(|c| {
            let mut c = c.borrow_mut();
            let v = c.as_mut()?;
            v.extend(paths.iter().cloned());
            Some(())
        })?;
        Some(ON_SHELL.with(|h| match h.borrow_mut().as_mut() {
            Some(f) => f(paths),
            None => Err(-2),
        }))
    }

    type ShellHook = Box<dyn FnMut(&[Vec<u16>]) -> Result<(), i32>>;

    thread_local! {
        /// What a captured shell call does instead of failing.
        static ON_SHELL: RefCell<Option<ShellHook>> = const { RefCell::new(None) };
        /// Runs once, when a batch is about to be sent.
        static BEFORE_SEND: RefCell<Option<Box<dyn FnOnce()>>> = const { RefCell::new(None) };
    }

    pub(super) fn before_send() {
        if let Some(f) = BEFORE_SEND.with(|h| h.borrow_mut().take()) {
            f();
        }
    }

    impl CaptureShell {
        /// Captured calls run `f` and return what it returns.
        pub(crate) fn with(f: impl FnMut(&[Vec<u16>]) -> Result<(), i32> + 'static) -> Self {
            ON_SHELL.with(|h| *h.borrow_mut() = Some(Box::new(f)));
            Self::new()
        }

        /// Runs `f` once, when a batch is about to be sent.
        pub(crate) fn before_send(&self, f: impl FnOnce() + 'static) {
            BEFORE_SEND.with(|h| *h.borrow_mut() = Some(Box::new(f)));
        }
    }

    fn run(t: &PlanTarget, idx: &ProtectionIndex) -> (Result<(), CleanupError>, TargetOutcome) {
        run_room(t, idx, u64::MAX)
    }

    /// A bin that is never there: these tests never reach the shell.
    fn no_bin(_: &str) -> io::Result<RecycleBinInfo> {
        Err(io::Error::other("no Recycle Bin in ungated tests"))
    }

    fn budget(room: u64) -> BinBudget<'static> {
        BinBudget {
            room,
            root: "C:\\",
            query: no_bin,
            tally: RecycleTally::default(),
            compared: None,
        }
    }

    /// Recycles `t` with `room` bytes left in the bin; any shell call panics.
    fn run_room(
        t: &PlanTarget,
        idx: &ProtectionIndex,
        room: u64,
    ) -> (Result<(), CleanupError>, TargetOutcome) {
        let _guard = NoShell::new();
        let mut out = TargetOutcome::default();
        let mut bin = budget(room);
        let r = recycle_target(
            t,
            idx,
            now_filetime(),
            &CancelToken::default(),
            &mut bin,
            &mut out,
        );
        (r, out)
    }

    /// Windows takes `page.htm` and `page_files` for one thing, and would
    /// send the other along, which nobody has checked or measured.
    #[test]
    fn a_web_page_and_its_folder_go_one_by_one() {
        assert_ne!(RECYCLE & FOF_NO_CONNECTED_ELEMENTS, 0);
        if std::env::var_os("SPACE_HUNTER_SYSTEM_TESTS").is_none() {
            eprintln!("only the flag was looked at: set SPACE_HUNTER_SYSTEM_TESTS to recycle");
            return;
        }
        let f = Fixture::new("recycle-page");
        for (page, folder) in [("page.htm", "page_files"), ("other.html", "other.files")] {
            let html = f.file(&format!(r"a\{page}"), 100);
            let inside = f.file(&format!(r"a\{folder}\only.jpg"), 100);
            recycle(&[norm(&html)]).unwrap();
            assert!(!html.exists() && inside.exists(), "{page}");

            let html = f.file(&format!(r"b\{page}"), 100);
            f.file(&format!(r"b\{folder}\only.jpg"), 100);
            let folder = f.path(&format!(r"b\{folder}"));
            recycle(&[norm(&folder)]).unwrap();
            assert!(!folder.exists() && html.exists(), "{page}");
        }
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

        // Through `recycle_target`, which holds the parent folder open
        // during the shell call: the shell can still take its children.
        let file = f.file(r"held\a.bin", 8192);
        let inner = f.file(r"held\dir\b.bin", 8192);
        let mut bin = BinBudget {
            room: u64::MAX,
            root: &root,
            query: query_recycle_bin,
            tally: RecycleTally::default(),
            compared: None,
        };
        let mut out = TargetOutcome::default();
        recycle_target(
            &target(&f.path("held"), Scope::Contents),
            &protection(&[]),
            now_filetime(),
            &CancelToken::default(),
            &mut bin,
            &mut out,
        )
        .unwrap();
        assert_eq!(out.skipped_count, 0, "{:?}", reasons(&out));
        assert!(!file.exists() && !inner.exists());
        assert_eq!((out.files, out.dirs), (1, 1));
        assert!(bin.tally.arrived() > 0, "{:?}", bin.tally);
        assert_eq!(bin.tally.unverified(), 0, "{:?}", bin.tally);

        // Files so small that how the bin counts them matters are not taken
        // for deleted.
        for i in 0..200 {
            f.file(&format!(r"tiny\{i}.bin"), 1000);
        }
        bin.tally = RecycleTally::default();
        let mut out = TargetOutcome::default();
        recycle_target(
            &target(&f.path("tiny"), Scope::Contents),
            &protection(&[]),
            now_filetime(),
            &CancelToken::default(),
            &mut bin,
            &mut out,
        )
        .unwrap();
        assert_eq!((out.files, out.skipped_count), (200, 0));
        eprintln!("200 files of 1000 bytes: {:?}", bin.tally);
        assert_eq!(bin.tally.unverified(), 0, "{:?}", bin.tally);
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

        // Through a junction it is not the planned folder any more.
        for scope in [Scope::Whole, Scope::Contents] {
            let (r, out) = run(&target(&f.path(r"t\j\sub"), scope), &idx);
            r.unwrap();
            assert_eq!(out.skipped_count, 1);
            assert_eq!(out.skipped[0].reason, SkipReason::Changed);
            assert!(inner.exists());
        }

        let (r, out) = run(&target(&f.path(r"prot\sub"), Scope::Whole), &idx);
        r.unwrap();
        assert_eq!(out.skipped_count, 1);
        assert_eq!(out.skipped[0].reason, SkipReason::Protected);
        assert!(inner.exists());

        let (r, out) = run(&target(&f.path(r"prot\sub"), Scope::Contents), &idx);
        r.unwrap();
        let name = String::from_utf16_lossy(&norm(&inner));
        assert_eq!(reasons(&out), vec![(name, SkipReason::Protected)]);
        assert!(inner.exists());

        let mut aged = target(&f.path(r"prot\sub"), Scope::Whole);
        aged.filter.min_age_days = Some(0);
        let (r, out) = run(&aged, &idx);
        r.unwrap();
        assert_eq!(out.skipped[0].reason, SkipReason::Protected);
        assert!(inner.exists());
    }

    #[test]
    fn no_longer_empty_stays() {
        for inside in [r"t\f.txt", r"t\a\b\f.txt"] {
            let f = Fixture::new("rnotempty");
            f.mkdir(r"t\a\b");
            let file = f.file(inside, 0);
            // `run` panics should anything be sent.
            let (r, out) = run(&picked_empty(&f.path("t")), &protection(&[]));
            r.unwrap();
            assert_eq!(reasons(&out), [(text(&f.path("t")), SkipReason::Changed)]);
            assert!(file.exists());
        }
    }

    #[test]
    fn nested_empty_folders_are_sent_whole() {
        let f = Fixture::new("rstillempty");
        f.mkdir(r"t\a\b");
        let shell = CaptureShell::new();
        let mut out = TargetOutcome::default();
        let _ = recycle_target(
            &picked_empty(&f.path("t")),
            &protection(&[]),
            now_filetime(),
            &CancelToken::default(),
            &mut budget(u64::MAX),
            &mut out,
        );
        assert_eq!(shell.sent(), [norm(&f.path("t"))]);
    }

    #[test]
    fn recycling_checks_children_too() {
        let f = Fixture::new("rchild");
        let file = f.file(r"p\t\f.txt", 10);
        let mut t = target(&f.path(r"p\t"), Scope::Whole);
        t.filter.requires_child = vec!["marker".into()];
        // `run` panics should anything be sent.
        let (r, out) = run(&t, &protection(&[]));
        r.unwrap();
        assert_eq!(
            reasons(&out),
            [(text(&f.path(r"p\t")), SkipReason::Changed)]
        );
        assert!(file.exists());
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
    fn recycle_never_sends_a_folder_holding_cloud_files_whole() {
        const FILE_ATTRIBUTE_OFFLINE: u32 = 0x1000;
        let f = Fixture::new("rcloudtree");
        let offline = f.file(r"t\s\deep\a.txt", 10);
        let b = f.file(r"t\b.txt", 10);
        let c = f.file(r"t\s\c.txt", 10);
        let d = f.file(r"t\other\d.txt", 10);
        let mut w = u16s(&offline);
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
        let cloud = (String::from_utf16_lossy(&norm(&offline)), SkipReason::Cloud);
        // Whole, then Contents: the folders on the way to the offline file
        // are entered, never sent; a folder without one still goes whole.
        for scope in [Scope::Whole, Scope::Contents] {
            let capture = CaptureShell::new();
            let (r, out) = run(&target(&f.path("t"), scope), &protection(&[]));
            r.unwrap();
            let sent: Vec<String> = capture
                .sent()
                .iter()
                .map(|p| String::from_utf16_lossy(p))
                .collect();
            drop(capture);
            let mut expected: Vec<String> = [&b, &c, &f.path(r"t\other")]
                .iter()
                .map(|p| String::from_utf16_lossy(&norm(p)))
                .collect();
            expected.sort();
            assert_eq!(sent, expected, "{scope:?}");
            let cloud_skips: Vec<_> = reasons(&out)
                .into_iter()
                .filter(|(_, r)| *r == SkipReason::Cloud)
                .collect();
            assert_eq!(cloud_skips, vec![cloud.clone()], "{scope:?}");
        }
        assert!(offline.exists() && b.exists() && c.exists() && d.exists());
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
            &mut budget(u64::MAX),
            &mut out,
        );
        assert!(matches!(r, Err(CleanupError::Cancelled)));
        assert!(a.exists());
    }

    #[test]
    fn recycle_refuses_what_would_not_fit_in_the_bin() {
        let f = Fixture::new("rnofit");
        // A file: measured from the entry itself.
        let file = f.file("big.bin", 64 * 1024);
        let (r, out) = run_room(&target(&file, Scope::Whole), &protection(&[]), 4096);
        r.unwrap();
        let name = String::from_utf16_lossy(&norm(&file));
        assert_eq!(reasons(&out), vec![(name, SkipReason::WouldNotFitInBin)]);
        assert!(file.exists());

        // A folder recycled whole: measured by walking it, so a plan
        // estimate of 0 does not matter.
        f.file(r"d\a.bin", 40 * 1024);
        f.file(r"d\s\b.bin", 40 * 1024);
        let dir = f.path("d");
        let (r, out) = run_room(&target(&dir, Scope::Whole), &protection(&[]), 64 * 1024);
        r.unwrap();
        let name = String::from_utf16_lossy(&norm(&dir));
        assert_eq!(reasons(&out), vec![(name, SkipReason::WouldNotFitInBin)]);
        assert!(dir.join(r"s\b.bin").exists());

        // Contents: each child is measured from the listing.
        let (r, out) = run_room(&target(&dir, Scope::Contents), &protection(&[]), 1024);
        r.unwrap();
        assert_eq!(out.skipped_count, 2, "{:?}", reasons(&out));
        assert!(
            out.skipped
                .iter()
                .all(|s| s.reason == SkipReason::WouldNotFitInBin)
        );
        assert_eq!(out.files + out.dirs, 0);
    }

    #[test]
    fn recycle_skips_names_the_shell_would_reparse() {
        let f = Fixture::new("rnames");
        f.mkdir("c");
        let names = [
            "trailing.",
            "trailing ",
            "NUL.txt",
            "con",
            "Com1.log",
            "lpt9",
        ];
        let make = |n: &str| {
            let p = format!(r"\\?\{}", f.path("c").join(n).display());
            std::fs::write(&p, b"x").unwrap();
            p
        };
        let made: Vec<String> = names.iter().map(|n| make(n)).collect();
        let (r, out) = run(&target(&f.path("c"), Scope::Contents), &protection(&[]));
        r.unwrap();
        assert_eq!(out.skipped_count, names.len() as u64, "{:?}", reasons(&out));
        assert!(
            out.skipped
                .iter()
                .all(|s| s.reason == SkipReason::UnsafeName),
            "{:?}",
            reasons(&out)
        );
        for p in &made {
            assert!(std::fs::metadata(p).is_ok(), "{p}");
            std::fs::remove_file(p).unwrap();
        }

        // An odd name above the target makes every path under it unsafe.
        let dir = format!(r"\\?\{}", f.path("odd.").display());
        std::fs::create_dir(&dir).unwrap();
        std::fs::write(format!(r"{dir}\inner.txt"), b"x").unwrap();
        let t = PlanTarget {
            path: dir.encode_utf16().collect(),
            ..target(&f.path("x"), Scope::Contents)
        };
        let (r, out) = run(&t, &protection(&[]));
        r.unwrap();
        assert_eq!(
            out.skipped[0].reason,
            SkipReason::UnsafeName,
            "{:?}",
            reasons(&out)
        );
        std::fs::remove_file(format!(r"{dir}\inner.txt")).unwrap();
        std::fs::remove_dir(&dir).unwrap();
    }

    #[test]
    fn unsafe_names_anywhere_in_a_path_are_recognized() {
        let w = |s: &str| s.encode_utf16().collect::<Vec<u16>>();
        assert!(has_unsafe_component(&w(r"C:\a\b.\c")));
        assert!(has_unsafe_component(&w(r"C:\a\AUX\c")));
        assert!(!has_unsafe_component(&w(r"C:\a\b\c.txt")));
    }

    const KIB: u64 = 1 << 10;
    const MIB: u64 = 1 << 20;

    fn load(least: u64, most: u64, files: u64) -> Load {
        Load { most, least, files }
    }

    #[test]
    fn bin_growth_check_has_slack() {
        // A bin that did not grow at all took nothing, however little.
        assert_eq!(Load::exact(1).missing(0), 1);
        assert_eq!(load(0, 0, 1).missing(0), 0);
        // Whichever size the bin counts, all of it arrived.
        let l = load(1000, 4096, 1);
        assert_eq!((l.missing(1000), l.missing(4096)), (0, 0));
        // Up to 1 KiB for each file, but never half, is how the bin counts.
        let l = load(64 * 100 * KIB, 64 * 100 * KIB, 64);
        assert_eq!(l.missing(64 * 99 * KIB), 0);
        assert_eq!(l.missing(64 * 99 * KIB - 1), 64 * KIB + 1);
        let l = load(64_000, 64_000, 64);
        assert_eq!((l.missing(32_000), l.missing(31_999)), (0, 32_001));
        // Compressed files say little by their smaller size.
        assert_eq!(load(0, 10 * MIB, 1).missing(4 * MIB), 6 * MIB);
    }

    #[test]
    fn a_large_file_that_never_arrived_shows_among_others() {
        const GIB: u64 = 1 << 30;
        // More than half arrived, but one 3 GiB file did not.
        let mut t = RecycleTally::default();
        t.add(load(7 * GIB, 7 * GIB, 5), Some(4 * GIB));
        assert_eq!((t.arrived(), t.unverified()), (4 * GIB, 3 * GIB));
    }

    #[test]
    fn tally_judges_each_call_and_the_whole_item() {
        // A large file that never arrived, among calls that were fine.
        let mut t = RecycleTally::default();
        t.add(Load::exact(10 * MIB), Some(10 * MIB));
        t.add(Load::exact(3 * MIB), Some(MIB));
        assert_eq!((t.arrived(), t.unverified()), (11 * MIB, 2 * MIB));

        // Many calls too small to judge by themselves.
        let mut t = RecycleTally::default();
        for _ in 0..8 {
            t.add(load(0, MIB / 2, 1), Some(MIB / 8));
        }
        assert_eq!((t.arrived(), t.unverified()), (MIB, 3 * MIB));

        // A bin that cannot be queried vouches for nothing, and growth past
        // what was sent is not this run's.
        let mut t = RecycleTally::default();
        t.add(Load::exact(7), None);
        t.add(Load::exact(5), Some(100));
        assert_eq!((t.arrived(), t.unverified()), (5, 7));
    }

    thread_local! {
        static FAKE_BIN: Cell<u64> = const { Cell::new(0) };
    }

    fn fake_bin(_: &str) -> io::Result<RecycleBinInfo> {
        Ok(RecycleBinInfo {
            bytes: FAKE_BIN.with(Cell::get),
            items: 0,
        })
    }

    /// Recycles 640 files of 15 000 bytes with a stand-in shell that deletes
    /// them, the bin growing by `grows` for each. Returns what is unverified.
    fn recycle_many(tag: &str, grows: u64, query: fn(&str) -> io::Result<RecycleBinInfo>) -> u64 {
        let f = Fixture::new(tag);
        for i in 0..640 {
            f.file(&format!(r"t\{i}.bin"), 15_000);
        }
        FAKE_BIN.with(|b| b.set(0));
        let _shell = CaptureShell::with(move |paths| {
            for p in paths {
                std::fs::remove_file(String::from_utf16_lossy(p)).unwrap();
                FAKE_BIN.with(|b| b.set(b.get() + grows));
            }
            Ok(())
        });
        let mut bin = BinBudget {
            query,
            ..budget(u64::MAX)
        };
        let mut out = TargetOutcome::default();
        recycle_target(
            &target(&f.path("t"), Scope::Contents),
            &protection(&[]),
            now_filetime(),
            &CancelToken::default(),
            &mut bin,
            &mut out,
        )
        .unwrap();
        assert_eq!(out.files, 640, "{:?}", reasons(&out));
        assert_eq!(bin.tally.arrived(), 640 * grows);
        bin.tally.unverified()
    }

    #[test]
    fn many_small_files_the_bin_did_not_take_are_unverified() {
        // The 64 files of one call are less than 1 MiB.
        assert!(recycle_many("unv-none", 0, fake_bin) >= 640 * 15_000);
        assert!(recycle_many("unv-some", 1000, fake_bin) >= 640 * 14_000);
        assert!(recycle_many("unv-noquery", 0, no_bin) >= 640 * 15_000);
        assert_eq!(recycle_many("unv-fine", 15_000, fake_bin), 0);
    }

    #[test]
    fn capacity_is_disabled_without_a_usable_bin() {
        let drive = std::env::var("SystemDrive").unwrap();
        let mut v = VolumeInfo {
            root: format!("{drive}\\"),
            label: String::new(),
            file_system: "NTFS".into(),
            total_bytes: 1 << 40,
            free_bytes: 1 << 30,
            bytes_per_cluster: 4096,
            kind: crate::volume::VolumeKind::Fixed,
            serial: None,
        };
        assert_eq!(capacity_with(&v, no_bin), RecycleCapacity::Disabled);
        v.kind = crate::volume::VolumeKind::Removable;
        assert_eq!(capacity_with(&v, fake_bin), RecycleCapacity::Disabled);
    }

    /// Recycles `t` with a captured shell; what was sent, and the outcome.
    fn captured(t: &PlanTarget) -> (Vec<Vec<u16>>, TargetOutcome) {
        let shell = CaptureShell::new();
        let mut out = TargetOutcome::default();
        recycle_target(
            t,
            &protection(&[]),
            now_filetime(),
            &CancelToken::default(),
            &mut budget(u64::MAX),
            &mut out,
        )
        .unwrap();
        (shell.sent(), out)
    }

    #[test]
    fn recycle_leaves_folders_holding_overlong_or_unsafe_names_whole() {
        let f = Fixture::new("rdeep");
        f.file(r"t\ok.txt", 10);
        let deep = long_dir(&f, MAX_PATH + 40);
        // The first folder on the way down whose path is too long.
        let long = deep
            .ancestors()
            .filter(|a| u16s(a).len() + 1 >= MAX_PATH)
            .last()
            .unwrap();
        let name = String::from_utf16_lossy(&norm(long));
        let (sent, out) = captured(&target(&f.path("t"), Scope::Whole));
        assert!(sent.is_empty());
        assert_eq!(reasons(&out), vec![(name.clone(), SkipReason::TooLong)]);

        // A cloud file next to it does not make the folder be split up.
        let offline = f.file(r"t\cloud.txt", 10);
        set_attributes(&offline, 0x1000);
        let (sent, out) = captured(&target(&f.path("t"), Scope::Whole));
        assert!(sent.is_empty());
        assert_eq!(reasons(&out), vec![(name, SkipReason::TooLong)]);

        // As a child of the target, only that child stays.
        f.file(r"c\fine\a.txt", 10);
        let sub = f.mkdir(r"c\odd\sub");
        let odd = format!(r"{}\nul.txt", sub.display());
        std::fs::write(format!(r"\\?\{odd}"), b"x").unwrap();
        let (sent, out) = captured(&target(&f.path("c"), Scope::Contents));
        std::fs::remove_file(format!(r"\\?\{odd}")).unwrap();
        assert_eq!(sent, vec![norm(&f.path(r"c\fine"))]);
        assert!(
            reasons(&out).contains(&(odd, SkipReason::UnsafeName)),
            "{:?}",
            reasons(&out)
        );
    }

    #[test]
    fn recycle_ignores_a_subfolder_that_vanishes_while_measuring() {
        let f = Fixture::new("rvanish");
        f.file(r"t\a.txt", 10);
        let sub = f.mkdir(r"t\sub");
        let root = norm(&f.path("t"));
        let gone = sub.clone();
        let _hook = HookGuard::new(move |listed| {
            if listed == root.as_slice() {
                std::fs::remove_dir(&gone).unwrap();
            }
        });
        let (sent, _) = captured(&target(&f.path("t"), Scope::Whole));
        assert!(!sub.exists(), "the hook ran");
        assert_eq!(sent, vec![norm(&f.path("t"))]);
    }

    #[test]
    fn recycle_names_the_subfolder_it_could_not_read() {
        let f = Fixture::new("rdenied");
        f.file(r"t\a\x", 10);
        f.file(r"t\b\y", 10);
        let denied = f.path(r"t\b");
        let icacls = |args: &[&str]| {
            let out = std::process::Command::new("icacls")
                .arg(&denied)
                .args(args)
                .output()
                .unwrap();
            assert!(out.status.success(), "{out:?}");
        };
        // Everyone may not list it.
        icacls(&["/deny", "*S-1-1-0:(RD)"]);
        let (sent, out) = captured(&target(&f.path("t"), Scope::Whole));
        icacls(&["/remove:d", "*S-1-1-0"]);
        assert!(sent.is_empty());
        let name = String::from_utf16_lossy(&norm(&denied));
        assert_eq!(reasons(&out), vec![(name, SkipReason::AccessDenied)]);
    }

    #[test]
    fn recycle_refuses_a_folder_swapped_before_the_shell_call() {
        // The swapped folder is the path's parent, then its grandparent.
        for (planned, swap, victim) in [
            (r"bob\Temp", r"bob\Temp", r"alice\f"),
            (r"bob\Local\Temp", r"bob\Local", r"alice\Temp\f"),
        ] {
            let mut f = Fixture::new("rswap");
            let file = f.file(&format!(r"{planned}\f"), 10);
            let victim = f.file(victim, 10);
            let (from, aside, alice) = (f.path(swap), f.path("aside"), f.path("alice"));
            f.add_link(from.clone());
            let shell = CaptureShell::new();
            BEFORE_SEND.with(|h| {
                *h.borrow_mut() = Some(Box::new(move || {
                    std::fs::rename(&from, &aside).unwrap();
                    junction(&from, &alice);
                }));
            });
            let mut out = TargetOutcome::default();
            let mut bin = budget(1 << 20);
            recycle_target(
                &target(&f.path(planned), Scope::Contents),
                &protection(&[]),
                now_filetime(),
                &CancelToken::default(),
                &mut bin,
                &mut out,
            )
            .unwrap();
            assert!(f.path("aside").exists(), "the hook ran");
            assert!(shell.sent().is_empty());
            let name = String::from_utf16_lossy(&norm(&file));
            assert_eq!(reasons(&out), vec![(name, SkipReason::Changed)]);
            assert_eq!(bin.room, 1 << 20, "given back");
            assert!(victim.exists());
        }
    }

    #[test]
    fn recycle_holds_parents_during_the_shell_call() {
        let f = Fixture::new("rhold");
        let file = f.file(r"g\p\f", 10);
        let (g, p) = (f.path("g"), f.path(r"g\p"));
        let moved = f.path("moved");
        let shell = {
            let (file, g, p, moved) = (file.clone(), g.clone(), p.clone(), moved.clone());
            CaptureShell::with(move |_| {
                assert!(std::fs::rename(&p, p.with_file_name("p2")).is_err());
                assert!(std::fs::rename(&g, g.with_file_name("g2")).is_err());
                // What the shell does: move the child within the Volume.
                std::fs::rename(&file, &moved).unwrap();
                Ok(())
            })
        };
        let (mut out, mut bin) = (TargetOutcome::default(), budget(u64::MAX));
        recycle_target(
            &target(&p, Scope::Contents),
            &protection(&[]),
            now_filetime(),
            &CancelToken::default(),
            &mut bin,
            &mut out,
        )
        .unwrap();
        assert_eq!(shell.sent(), vec![norm(&file)]);
        assert_eq!((out.files, out.skipped_count), (1, 0));
        assert!(moved.exists());
        // Released afterwards.
        std::fs::rename(&p, p.with_file_name("p2")).unwrap();
        std::fs::rename(&g, g.with_file_name("g2")).unwrap();
    }

    /// Makes the empty folder `dir` a junction to `to`, in place.
    fn set_junction(dir: &Path, to: &Path) -> io::Result<()> {
        const FSCTL_SET_REPARSE_POINT: u32 = 0x0009_00A4;
        const IO_REPARSE_TAG_MOUNT_POINT: u32 = 0xA000_0003;
        let sub: Vec<u16> = format!(r"\??\{}", to.display()).encode_utf16().collect();
        let print = u16s(to);
        let (sl, pl) = (sub.len() as u16 * 2, print.len() as u16 * 2);
        let mut b = IO_REPARSE_TAG_MOUNT_POINT.to_le_bytes().to_vec();
        for n in [8 + sl + 2 + pl + 2, 0, 0, sl, sl + 2, pl] {
            b.extend(n.to_le_bytes());
        }
        for u in sub.iter().chain(&[0]).chain(&print).chain(&[0]) {
            b.extend(u.to_le_bytes());
        }
        let h = open_entry(&norm(dir), FILE_WRITE_ATTRIBUTES | SYNCHRONIZE)?;
        let mut n = 0u32;
        // SAFETY: `b` is a complete mount point buffer of the given length.
        let ok = unsafe {
            DeviceIoControl(
                h.raw(),
                FSCTL_SET_REPARSE_POINT,
                b.as_ptr().cast(),
                b.len() as u32,
                null_mut(),
                0,
                &mut n,
                null_mut(),
            )
        };
        if ok == 0 {
            Err(io::Error::last_os_error())
        } else {
            Ok(())
        }
    }

    #[test]
    fn recycle_parent_cannot_become_a_junction_during_the_shell_call() {
        let mut f = Fixture::new("rinplace");
        f.file(r"bob\Temp\f", 10);
        let victim = f.file(r"alice\f", 10);
        let (parent, alice, aside) = (f.path(r"bob\Temp"), f.path("alice"), f.path("aside"));
        f.add_link(parent.clone());
        let shell = {
            let (parent, alice) = (parent.clone(), alice.clone());
            CaptureShell::with(move |_| {
                // The attack: empty the held parent, then turn it around.
                std::fs::rename(parent.join("f"), &aside).unwrap();
                let left: Vec<_> = std::fs::read_dir(&parent).unwrap().flatten().collect();
                assert_eq!(left.len(), 1, "only the pin is left");
                let pin = left[0].path();
                assert!(std::fs::remove_file(&pin).is_err());
                assert!(std::fs::rename(&pin, parent.with_file_name("pin")).is_err());
                assert!(set_junction(&parent, &alice).is_err());
                Ok(())
            })
        };
        let (mut out, mut bin) = (TargetOutcome::default(), budget(u64::MAX));
        recycle_target(
            &target(&parent, Scope::Contents),
            &protection(&[]),
            now_filetime(),
            &CancelToken::default(),
            &mut bin,
            &mut out,
        )
        .unwrap();
        assert_eq!(shell.sent().len(), 1);
        assert!(victim.exists());
        // The pin is gone, and with it the obstacle: the attack is real.
        assert_eq!(std::fs::read_dir(&parent).unwrap().count(), 0);
        set_junction(&parent, &alice).unwrap();
        assert!(parent.join("f").exists());
    }

    #[test]
    fn recycle_refuses_a_parent_made_a_junction_before_it_is_held() {
        let mut f = Fixture::new("rinplace2");
        f.file(r"bob\Temp\f", 10);
        let victim = f.file(r"alice\f", 10);
        let (parent, alice, aside) = (f.path(r"bob\Temp"), f.path("alice"), f.path("aside"));
        f.add_link(parent.clone());
        let shell = CaptureShell::new();
        {
            let (parent, alice) = (parent.clone(), alice.clone());
            BEFORE_SEND.with(|h| {
                *h.borrow_mut() = Some(Box::new(move || {
                    std::fs::rename(parent.join("f"), &aside).unwrap();
                    set_junction(&parent, &alice).unwrap();
                }));
            });
        }
        let mut out = TargetOutcome::default();
        recycle_target(
            &target(&parent, Scope::Contents),
            &protection(&[]),
            now_filetime(),
            &CancelToken::default(),
            &mut budget(u64::MAX),
            &mut out,
        )
        .unwrap();
        assert!(shell.sent().is_empty());
        let name = String::from_utf16_lossy(&norm(&parent.join("f")));
        assert_eq!(reasons(&out), vec![(name, SkipReason::Changed)]);
        assert!(victim.exists());
        // Nothing of ours stays where the junction led.
        assert_eq!(std::fs::read_dir(&alice).unwrap().count(), 1);

        // The pin alone shows it, for a parent with nothing left to check.
        let mut held = Vec::new();
        assert!(matches!(
            hold_in_place(&norm_link(&parent), &mut held),
            Err(Unsent::Skip(SkipReason::Changed))
        ));
        assert!(held.is_empty());
    }

    /// The normalized path of a link itself.
    fn norm_link(p: &Path) -> Vec<u16> {
        child_path(
            &norm(p.parent().unwrap()),
            &u16s(Path::new(p.file_name().unwrap())),
        )
    }

    #[test]
    fn recycle_cancelled_late_is_not_taken_for_finished() {
        let f = Fixture::new("rlate");
        for n in ["a", "b", "c"] {
            f.file(&format!(r"t\{n}"), 10);
        }
        let cancel = CancelToken::default();
        let shell = {
            // The batch fails, and the user cancels meanwhile.
            let cancel = cancel.clone();
            CaptureShell::with(move |_| {
                cancel.cancel();
                Err(-2)
            })
        };
        let (mut out, mut bin) = (TargetOutcome::default(), budget(1000));
        let r = recycle_target(
            &target(&f.path("t"), Scope::Contents),
            &protection(&[]),
            now_filetime(),
            &cancel,
            &mut bin,
            &mut out,
        );
        assert!(matches!(r, Err(CleanupError::Cancelled)));
        assert_eq!(shell.sent().len(), 3);
        assert_eq!((out.files, out.skipped_count, bin.room), (0, 3, 1000));
    }

    #[test]
    fn recycle_rechecks_each_path_before_retrying_it() {
        let f = Fixture::new("rretry");
        for n in ["a", "b"] {
            f.file(&format!(r"t\{n}"), 10);
        }
        let b = f.path(r"t\b");
        let calls = Rc::new(Cell::new(0));
        let _shell = {
            let (b, calls) = (b.clone(), calls.clone());
            CaptureShell::with(move |_| {
                calls.set(calls.get() + 1);
                if calls.get() == 1 {
                    // A folder takes the file's place.
                    std::fs::remove_file(&b).unwrap();
                    std::fs::create_dir(&b).unwrap();
                }
                Err(-2)
            })
        };
        let mut out = TargetOutcome::default();
        recycle_target(
            &target(&f.path("t"), Scope::Contents),
            &protection(&[]),
            now_filetime(),
            &CancelToken::default(),
            &mut budget(u64::MAX),
            &mut out,
        )
        .unwrap();
        // The batch, then `a` alone.
        assert_eq!(calls.get(), 2);
        let name = String::from_utf16_lossy(&norm(&b));
        assert!(reasons(&out).contains(&(name, SkipReason::Changed)));
    }

    #[test]
    fn recycle_skips_paths_whose_parent_cannot_be_held() {
        let f = Fixture::new("rnohold");
        let file = f.file(r"p\f", 10);
        // Someone has the parent open for deletion.
        let _other = open_entry(&norm(&f.path("p")), DELETE | SYNCHRONIZE).unwrap();
        let (sent, out) = captured(&target(&f.path("p"), Scope::Contents));
        assert!(sent.is_empty());
        let name = String::from_utf16_lossy(&norm(&file));
        assert_eq!(reasons(&out), vec![(name, SkipReason::Locked)]);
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
