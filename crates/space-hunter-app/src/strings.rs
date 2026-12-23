//! Every text the user reads.

use std::time::Duration;

use space_hunter_core::cleanup::{PlanError, PlanWarning, RiskLevel};
use space_hunter_core::config::{CONFIG_FILE, ConfigProblem};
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
pub const TAB_CLEANUP: &str = "Clean up";

pub const CLEANUP_TABLE: &str = "What can be cleaned";
pub const FINDING: &str = "Looking for what can be cleaned…";
pub const FIND_BROKE_OFF: &str = "The search stopped unexpectedly.";
pub const TRY_AGAIN: &str = "Try again";
pub const SELECT_ALL_SAFE: &str = "Select all Safe";
pub const CUSTOM_RULES: &str = "Custom Rules";
pub const PICKED_BY_HAND: &str = "Picked by hand";
pub const RISK: &str = "Risk";
pub const ESTIMATE: &str = "Estimate";
pub const WHAT_HAPPENS: &str = "What happens";
pub const NOTE: &str = "Note";
pub const UNKNOWN: &str = "Unknown";
pub const TICKED: &str = "ticked";
pub const PARTLY_TICKED: &str = "partly ticked";
pub const NOT_TICKED: &str = "not ticked";
pub const DELETED: &str = "Deleted for good";
pub const RECYCLED: &str = "Recycle Bin";
pub const EMPTIES_BIN: &str = "Empties the bin";
pub const RUNS_COMMAND: &str = "Runs a Windows tool";
pub const ABOUT_CUSTOM_RULE: &str = "One of your own rules in space-hunter.toml.";
pub const ABOUT_PICKED: &str = "You picked this in the list of files. Only you know if it can go.";
pub const CHECK_AGAIN: &str = "Check again";
pub const CLEAN_ANYWAY: &str = "Clean anyway";
pub const DELETE_INSTEAD: &str = "Delete for good instead";
pub const RECYCLE_INSTEAD: &str = "Use the Recycle Bin instead";
pub const CLEANUP_PLAN: &str = "Cleanup Plan";
pub const PLAN_EMPTY: &str = "Nothing is chosen yet.";
pub const PLAN_WAITS: &str = "The plan isn't worked out yet.";
pub const FREED_NOW: &str = "Freed at once";
pub const FREED_AFTER_EMPTYING: &str = "Freed after emptying the bin";
pub const FREED_AFTER_RESTART: &str = "Freed after a restart";
pub const NOT_KNOWN: &str = "Not known";
pub const RESTART_LOSES_PLAN: &str =
    "The Cleanup Plan isn't carried over to the new window. Restart anyway?";
pub const RESTART_ANYWAY: &str = "Restart anyway";
pub const STAY: &str = "Stay here";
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

pub fn find_failed(e: &std::io::Error) -> String {
    format!("Could not look for what can be cleaned: {e}")
}

pub fn risk(risk: RiskLevel) -> &'static str {
    match risk {
        RiskLevel::Safe => "Safe",
        RiskLevel::Review => "Review",
        RiskLevel::Expert => "Expert",
    }
}

pub fn left_out(n: &str) -> String {
    match n {
        "1" => "1 protected item was left out".into(),
        n => format!("{n} protected items were left out"),
    }
}

pub fn config_problem(p: &ConfigProblem) -> String {
    match p.line {
        Some(line) => format!("{CONFIG_FILE}, line {line}: {}", p.message),
        None => format!("{CONFIG_FILE}: {}", p.message),
    }
}

pub fn more_problems(n: usize) -> String {
    format!("and {n} more")
}

/// Why something chosen is not in the Cleanup Plan.
pub fn refused(why: &PlanError) -> &'static str {
    match why {
        PlanError::Protected => "Protected, so it stays",
        PlanError::IsRoot => "A whole drive can't be cleaned",
        PlanError::AlreadyIncluded => "Already part of another item",
        PlanError::NotADirectory => "Not a folder",
        PlanError::DisposalFixed => "Can't be recycled",
        PlanError::NoSuchItem => "Not there any more",
        PlanError::DisposalConflict => "Overlaps an item that is recycled or deleted differently",
        PlanError::NotOffered => "Not possible here",
    }
}

/// In a few words, for a table.
pub fn warning_note(w: &PlanWarning) -> String {
    match w {
        PlanWarning::AppRunning { exe, .. } => format!("Close {exe} first"),
        PlanWarning::NeedsElevation { .. } => "Needs administrator rights".into(),
        PlanWarning::RecycleOverflow { .. } => "Too big for the Recycle Bin".into(),
        PlanWarning::RecycleDisabled { .. } => "The Recycle Bin is off".into(),
        PlanWarning::NeedsConfirmation { .. } => "Asks before it is deleted".into(),
        PlanWarning::NotCancellable { .. } => "Can't be cancelled".into(),
        PlanWarning::NeedsRestart { .. } => "Needs a restart".into(),
    }
}

pub fn warning(w: &PlanWarning) -> String {
    match w {
        PlanWarning::AppRunning { exe, .. } => {
            format!("{exe} is running. Close it first, or some files will be skipped.")
        }
        PlanWarning::NeedsElevation { .. } => {
            "Only an administrator can clean this. Until then it won't run.".into()
        }
        PlanWarning::RecycleOverflow { bytes, .. } => {
            let bytes = size(*bytes);
            format!("{bytes} don't fit in the Recycle Bin any more, so this won't run.")
        }
        PlanWarning::RecycleDisabled { .. } => {
            "The Recycle Bin is off on this drive, so this won't run.".into()
        }
        PlanWarning::NeedsConfirmation { .. } => {
            "This can't be brought back. You are asked again before it is deleted.".into()
        }
        PlanWarning::NotCancellable { .. } => "Once started, this can't be cancelled.".into(),
        PlanWarning::NeedsRestart { .. } => "This takes effect when Windows restarts.".into(),
    }
}

pub fn plus_unknown(n: usize) -> String {
    format!("+ {n} unknown")
}

pub fn blocked_items(n: usize, bytes: u64) -> String {
    let bytes = size(bytes);
    match n {
        1 => format!("1 item won't run as things are ({bytes} of the above)"),
        n => format!("{n} items won't run as things are ({bytes} of the above)"),
    }
}

pub fn take_out(name: &str) -> String {
    format!("Take out: {name}")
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
