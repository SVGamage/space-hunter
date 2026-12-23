//! Every text the user reads.

use std::time::Duration;

use space_hunter_core::scan::{ScanError, ScanMethod};
use space_hunter_core::view::format::{count, size};

pub const APP_NAME: &str = "Space Hunter";
pub const VOLUMES: &str = "Volumes";
pub const BACK_TO_VOLUMES: &str = "‹ Volumes";

pub const LOOKING_FOR_VOLUMES: &str = "Looking for Volumes…";
pub const NO_VOLUMES: &str = "No Volumes were found.";
pub const WAITING_FOR_ANSWER: &str = "Waiting for an answer…";
pub const NOT_ANSWERING: &str = "Not answering. It may be disconnected.";

pub const SCAN: &str = "Scan";
pub const SCAN_AGAIN: &str = "Scan again";
pub const SCAN_ALL: &str = "Scan all";
pub const OPEN: &str = "Open";
pub const CANCEL: &str = "Cancel";
pub const CANCEL_ALL: &str = "Cancel all";
pub const QUEUED: &str = "Waiting for the other Scan to finish";
pub const BUILDING: &str = "Almost done: adding up the sizes";
pub const NOT_SCANNED: &str = "Not scanned.";
pub const SCAN_BROKE_OFF: &str = "The Scan stopped unexpectedly. Please try again.";

pub const FASTER_AS_ADMIN: &str =
    "Restart as administrator for a much faster Scan of NTFS Volumes.";
pub const ALLOCATED: &str = "Allocated Size";
pub const FILES: &str = "Files";
pub const UNACCOUNTED: &str = "Unaccounted Space";

pub fn used_of(used: u64, total: u64) -> String {
    format!("{} of {} used", size(used), size(total))
}

/// For screen readers, which read a button without what is around it.
pub fn on_volume(action: &str, volume: &str) -> String {
    format!("{action}: {volume}")
}

pub fn scan_progress(entries: u64, bytes: u64, elapsed: Duration) -> String {
    let (entries, bytes) = (count(entries), size(bytes));
    format!("{entries} entries, {bytes}, {} s", elapsed.as_secs())
}

pub fn scanned_in(method: ScanMethod, elapsed: Duration) -> String {
    let method = match method {
        ScanMethod::Mft => "MFT Scan",
        ScanMethod::Walk => "Walk Scan",
    };
    format!("{method}, {:.1} s", elapsed.as_secs_f32())
}

pub fn scan_error(e: &ScanError) -> String {
    match e {
        ScanError::Cancelled => "The Scan was cancelled.".into(),
        ScanError::NeedsElevation => "This Scan needs administrator rights.".into(),
        ScanError::NotNtfs => "This Volume does not use NTFS.".into(),
        ScanError::Io(e) => format!("The Volume could not be read: {e}"),
        ScanError::Both { mft, walk } => {
            format!(
                "{} Before that, MFT Scan failed. {}",
                scan_error(walk),
                scan_error(mft)
            )
        }
    }
}

pub fn fell_back(why: &ScanError) -> String {
    format!(
        "The faster MFT Scan did not work, so every folder was read instead. {}",
        scan_error(why)
    )
}
