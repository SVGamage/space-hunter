//! The check right before an extra copy goes: another one is there, holds
//! the same bytes, and can't change until this one is gone.

use std::fs::File;
use std::io;
use std::mem::ManuallyDrop;
use std::os::windows::fs::FileExt;
use std::os::windows::io::{FromRawHandle, RawHandle};
use std::sync::atomic::Ordering;

use windows_sys::Win32::Storage::FileSystem::{
    FILE_FLAG_OPEN_NO_RECALL, FILE_FLAG_SEQUENTIAL_SCAN, FILE_READ_ATTRIBUTES, FILE_SHARE_DELETE,
    FILE_SHARE_READ, FILE_WRITE_ATTRIBUTES, SYNCHRONIZE,
};

use super::path::eq_ignore_case;
use super::plan::CopyOf;
use super::run::{CleanupProgress, SkipReason};
use crate::duplicates::Unread;
use crate::duplicates::read::{may_read, why};
use crate::fs::{
    FileFacts, Handle, file_facts, final_path, has_more_streams, keep_access_time, open_contents,
    open_entry,
};
use crate::scan::CancelToken;
use crate::system::ExposePlaceholders;

/// While it exists, neither the file that goes nor the copy that stays can
/// be written to, and the latter can't be moved or deleted either.
pub(crate) struct Held {
    /// Where the copy is that stays.
    pub(crate) staying: Vec<u16>,
    /// The Volume and number of the file that goes.
    pub(crate) file: (u64, u128),
    target: Handle,
    _staying: Handle,
}

impl Held {
    /// Whether the file that goes is in a Recycle Bin now. Only the file
    /// itself can tell: its path is free after a permanent delete too, or
    /// when another file was sent that had taken its place.
    pub(crate) fn is_in_bin(&self) -> io::Result<bool> {
        let bin: Vec<u16> = "$Recycle.Bin".encode_utf16().collect();
        let path = final_path(&self.target)?;
        let mut folders = path.split(|&u| u == u16::from(b'\\'));
        folders.next_back();
        Ok(folders.any(|f| eq_ignore_case(f, &bin)))
    }
}

/// Why a copy may not go.
#[derive(Debug, Eq, PartialEq)]
pub(crate) enum NotHeld {
    /// It isn't there any more.
    Gone,
    Skip(SkipReason),
    Cancelled,
}

impl From<Unread> for NotHeld {
    fn from(u: Unread) -> Self {
        NotHeld::Skip(match u {
            Unread::Gone => return NotHeld::Gone,
            Unread::Cancelled => return NotHeld::Cancelled,
            Unread::InUse => SkipReason::Locked,
            Unread::AccessDenied => SkipReason::AccessDenied,
            Unread::Cloud => SkipReason::Cloud,
            // The search would not have taken it.
            Unread::Changed | Unread::Encrypted | Unread::System => SkipReason::Changed,
            Unread::Other(code) => SkipReason::Other(code),
        })
    }
}

/// Finds the first of the copies in `of` that is byte for byte the same as
/// the file at `target`, and holds both. One that is `going` in the same run
/// doesn't count. `block` is how much of one file is read before the other.
///
/// What the search found doesn't matter here: if both are the same now,
/// nothing is lost.
pub(crate) fn hold_copy(
    target: &[u16],
    of: &CopyOf,
    going: &dyn Fn(&[u16]) -> bool,
    block: usize,
    cancel: &CancelToken,
    progress: &CleanupProgress,
) -> Result<Held, NotHeld> {
    // The run has done that already, but goes on where it fails.
    let _expose = ExposePlaceholders::new().map_err(|e| why(&e))?;
    let (file, facts) = open(target, FILE_SHARE_READ | FILE_SHARE_DELETE)?;
    // Another name for it, or something that only this copy has.
    if facts.links != 1 || has_more_streams(&file).map_err(|e| why(&e))? {
        return Err(NotHeld::Skip(SkipReason::Changed));
    }
    for path in of.staying.iter() {
        if going(path) {
            continue;
        }
        let Ok((copy, its)) = open(path, FILE_SHARE_READ) else {
            continue;
        };
        if (its.volume, its.id) == (facts.volume, facts.id) || its.logical != facts.logical {
            continue;
        }
        if !same(&file, &copy, facts.logical, block, cancel, progress)? {
            continue;
        }
        // It could be renamed meanwhile, and another file put there.
        if !is_at(&file, target) {
            return Err(NotHeld::Skip(SkipReason::Changed));
        }
        return Ok(Held {
            staying: path.clone(),
            file: (facts.volume, facts.id),
            target: file,
            _staying: copy,
        });
    }
    Err(NotHeld::Skip(SkipReason::LastCopy))
}

fn is_at(file: &Handle, path: &[u16]) -> bool {
    final_path(file).is_ok_and(|real| eq_ignore_case(&real, path))
}

/// Opens the regular file at `path` to read, if it is there itself, not
/// somewhere a link leads to.
fn open(path: &[u16], share: u32) -> Result<(Handle, FileFacts), Unread> {
    // Asking what it is touches no data, whatever it is.
    let entry = open_entry(path, FILE_READ_ATTRIBUTES | SYNCHRONIZE).map_err(|e| why(&e))?;
    let seen = file_facts(&entry).map_err(|e| why(&e))?;
    may_read(&seen)?;
    drop(entry);
    let flags = FILE_FLAG_OPEN_NO_RECALL | FILE_FLAG_SEQUENTIAL_SCAN;
    let file = match open_contents(path, FILE_WRITE_ATTRIBUTES, flags, share) {
        Ok(file) => {
            keep_access_time(&file);
            file
        }
        // Reading may be allowed where changing attributes is not.
        Err(_) => open_contents(path, 0, flags, share).map_err(|e| why(&e))?,
    };
    // It can be another one by now.
    let facts = file_facts(&file).map_err(|e| why(&e))?;
    may_read(&facts)?;
    if (facts.volume, facts.id) != (seen.volume, seen.id) || !is_at(&file, path) {
        return Err(Unread::Changed);
    }
    Ok((file, facts))
}

/// Whether both have the same `size` bytes. An error is one of `target`: a
/// copy that can't be read is not the same.
fn same(
    target: &Handle,
    copy: &Handle,
    size: u64,
    block: usize,
    cancel: &CancelToken,
    progress: &CleanupProgress,
) -> Result<bool, NotHeld> {
    let block = size.min(block as u64) as usize;
    let (mut a, mut b) = (vec![0; block], vec![0; block]);
    let mut at = 0;
    while at < size {
        if cancel.is_cancelled() {
            return Err(NotHeld::Cancelled);
        }
        let len = (size - at).min(block as u64) as usize;
        read_at(target, at, &mut a[..len]).map_err(|e| why(&e))?;
        if read_at(copy, at, &mut b[..len]).is_err() || a[..len] != b[..len] {
            return Ok(false);
        }
        at += len as u64;
        progress.compared.fetch_add(len as u64, Ordering::Relaxed);
    }
    Ok(true)
}

/// Fills `into`, or it is an error.
fn read_at(file: &Handle, mut at: u64, mut into: &mut [u8]) -> io::Result<()> {
    // SAFETY: the handle is open for as long as `file` is borrowed, and
    // never closed through this one.
    let file = ManuallyDrop::new(unsafe { File::from_raw_handle(file.raw() as RawHandle) });
    while !into.is_empty() {
        match file.seek_read(into, at)? {
            0 => return Err(io::ErrorKind::UnexpectedEof.into()),
            n => {
                at += n as u64;
                into = &mut into[n..];
            }
        }
    }
    Ok(())
}
