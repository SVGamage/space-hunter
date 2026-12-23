//! Every text the user reads.

use std::time::Duration;

use space_hunter_core::scan::{ScanError, ScanMethod};
use space_hunter_core::view::format::{count, size};
use space_hunter_core::view::kinds::FileKind;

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

pub const RESTART_AS_ADMIN: &str = "Restart as administrator";
pub const RESTARTING: &str = "Waiting for Windows…";
pub const FASTER_AS_ADMIN: &str = "As administrator, Scans of NTFS Volumes are much faster.";
pub const OTHER_ACCOUNT: &str = "Running as a different account from the one signed in. \
    Custom Rules and other settings are that account's, and the Windows settings for the \
    Recycle Bin and virtual disks can't be changed.";
pub const ALLOCATED: &str = "Allocated Size";
pub const FILES: &str = "Files";
pub const UNACCOUNTED: &str = "Unaccounted Space";
pub const NAME: &str = "Name";
pub const LOGICAL: &str = "Logical Size";
pub const SHARE: &str = "Of folder";
pub const MODIFIED: &str = "Last modified";
pub const KIND: &str = "Kind";
pub const KIND_OPEN: &str = "open kind";
pub const KIND_CLOSED: &str = "kind";
pub const NO_EXTENSION: &str = "No extension";
pub const TYPES_TABLE: &str = "Kinds of files";
pub const TAB_FILES: &str = "Files";
pub const TAB_TYPES: &str = "Types";
pub const WHAT_IS_THIS: &str = "What is this?";
pub const TREEMAP: &str = "Treemap of the files, by size";
pub const TREE_TABLE: &str = "Files and folders";
pub const FOLDER: &str = "folder";
pub const FOLDER_OPEN: &str = "open folder";

/// Marks on a name: in a word, and in full.
pub const MARK_PICKED: (&str, &str) = ("Cleanup", "In the Cleanup Plan");
pub const MARK_NO_ACCESS: (&str, &str) =
    ("No access", "Could not be read, so its size is not known");
pub const MARK_LINK: (&str, &str) = ("Link", "Leads to another place, and is not counted here");
pub const MARK_HARD_LINK: (&str, &str) = (
    "Hard link",
    "A further name of a file that is counted elsewhere",
);
pub const MARK_CLOUD: (&str, &str) = ("Cloud", "Only in the cloud, not on this computer");
pub const MARK_COMPRESSED: (&str, &str) = ("Compressed", "Compressed by Windows");

pub const ADD_TO_PLAN: &str = "Add to Cleanup Plan";
pub const REMOVE_FROM_PLAN: &str = "Remove from Cleanup Plan";
pub const SHOW_IN_EXPLORER: &str = "Show in File Explorer";
pub const COPY_PATH: &str = "Copy path";
pub const CANNOT_COPY: &str = "This path holds characters that can't be copied as text.";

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

pub fn kind(kind: FileKind) -> &'static str {
    match kind {
        FileKind::Video => "Video",
        FileKind::Image => "Pictures",
        FileKind::Audio => "Audio",
        FileKind::Document => "Documents",
        FileKind::Archive => "Archives",
        FileKind::Code => "Code",
        FileKind::App => "Apps",
        FileKind::System => "System",
        FileKind::Other => "Other",
    }
}

pub fn smaller_items(items: &str, folder: &str) -> String {
    format!("{items} smaller items in {folder}")
}

pub fn takes_nothing(folder: &str) -> String {
    format!("Nothing in {folder} takes up space")
}

/// What Unaccounted Space is: `denied` folders could not be opened, and
/// `more` can be seen as administrator.
pub fn about_unaccounted(denied: usize, more: bool) -> Vec<String> {
    let mut lines = vec![
        "Windows counts this space as used, but no file that the Scan found takes it up. It can be:"
            .into(),
        "•  what the file system notes down about its files".into(),
        "•  restore points and other shadow copies".into(),
    ];
    match denied {
        0 => {}
        1 => lines.push("•  files in 1 folder that could not be opened".into()),
        n => {
            let n = count(n as u64);
            lines.push(format!("•  files in {n} folders that could not be opened"));
        }
    }
    if more {
        lines.push("Restart as administrator to see more of it.".into());
    }
    lines
}

pub fn picked(n: usize) -> String {
    match n {
        1 => "1 item in the Cleanup Plan".into(),
        n => format!("{n} items in the Cleanup Plan"),
    }
}

pub fn explorer_failed(e: &std::io::Error) -> String {
    format!("File Explorer could not show it: {e}")
}

pub fn restart_failed(e: &std::io::Error) -> String {
    format!(
        "Windows could not start Space Hunter as administrator: {e} \
         If it is on a network drive, copy it to this computer and start it from there."
    )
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
