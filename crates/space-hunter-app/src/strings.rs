//! Every text the user reads.

use std::os::windows::ffi::OsStrExt;
use std::time::Duration;

use space_hunter_core::cleanup::{
    CannotTick, CleanupError, ItemStatus, PlanError, PlanWarning, RevertError, RiskLevel,
    SkipReason,
};
use space_hunter_core::config::{CONFIG_FILE, ConfigProblem, ThemeSetting};
use space_hunter_core::duplicates::{Phase, Place, SearchState, Stays, Unread, Why};
use space_hunter_core::export::{Format, PlaceError, Separator, Which, Words};
use space_hunter_core::scan::{PartKind, ScanError, ScanMethod, Sureness};
use space_hunter_core::search::{Found, What};
use space_hunter_core::snapshot::{Months, SaveError, SnapshotError};
use space_hunter_core::tunable::{Blocked, Choice, Loss, Reversible, TunableValue};
use space_hunter_core::update::web::WebError;
use space_hunter_core::update::{
    CannotUpdate, NoticeError, Offered, PrepareError, StartError, SwapError, Version,
};
use space_hunter_core::view::format::{count, display_name, size};
use space_hunter_core::view::kinds::FileKind;
use space_hunter_core::view::rows::SortKey;

use crate::session::{Age, CheckError, Subject, View, Wanted};

pub const APP_NAME: &str = "Space Hunter";
pub const VOLUMES: &str = "Volumes";
/// Below the one that is open.
pub const OTHER_VOLUMES: &str = "Other Volumes";
pub const CHOOSE_VOLUME: &str = "Open another Volume";
pub const ALL_VOLUMES: &str = "All Volumes";
/// The field in the title bar, and the list behind it.
pub const GO_TO: &str = "Go to a page or a Volume";
pub const GO_TO_KEYS: &str = "Ctrl+K";
pub const WHERE_TO: &str = "Go to a page, or start a Scan";
/// The two parts of that list, and the key that closes it.
pub const GROUP_GO_TO: &str = "Go to";
pub const GROUP_SCAN: &str = "Scan";
pub const ESCAPE: &str = "Esc";
pub const NOTHING_FOUND: &str = "Nothing here has that name.";
pub const CANCEL_SCAN: &str = "Cancel the Scan";
pub const NEXT_PAGE: &str = "Next page of this Volume";
pub const DETAILS_PANEL: &str = "Show or hide details";
pub const BACK: &str = "Back";
pub const CTRL_TAB: &str = "Ctrl+Tab";
pub const CTRL_I: &str = "Ctrl+I";
pub const CTRL_F: &str = "Ctrl+F";
pub const ALT_LEFT: &str = "Alt+Left";
pub const THIS_PAGE: &str = "This page is open";

/// For what can say only one thing to a screen reader.
pub fn this_page(name: &str) -> String {
    format!("{name}. {THIS_PAGE}")
}

pub const ALMOST_FULL: &str = "Almost full";
pub const SCANNING: &str = "Being scanned";
pub const SCAN_FAILED: &str = "The Scan failed";

pub const SETTINGS_AND_ABOUT: &str = "Settings and About";
pub const SETTINGS: &str = "Settings";
pub const ABOUT: &str = "About";
/// The parts of the settings; the others are named after what they are about.
pub const GENERAL: &str = "General";
pub const PROTECTION: &str = "Protection and rules";
pub const THEME: &str = "Theme";
/// As the comments in the file put it.
pub const THEME_IN_FILE: &str =
    "Set in the settings file, under [ui]: theme = \"system\", \"light\" or \"dark\".";
pub const IN_USE: &str = "In use";
pub const FILES_PART: &str = "Files";
pub const SETTINGS_FILE: &str = "Settings file";
pub const LOG_OF_CLEANUPS: &str = "Log of all cleanups";
pub const PATHS_AND_RULES: &str = "Protected Paths and rules";
pub const OWN_PROTECTED_PATHS: &str = "Protected Paths of your own";
pub const CUSTOM_RULES_ROW: &str = "Custom Rules";
pub const CHANGED_SETTINGS: &str = "Windows settings that were changed";
pub const HOW_TO_PUT_BACK: &str = "They are listed under Clean up of a scanned Volume. What Space Hunter \
     changed can be put back there.";
pub const REVERT_FILE: &str = "What is needed to put them back";
pub const HOW_TO_CHANGE: &str = "All settings are changed in the settings file. Load it again \
     afterwards.";
pub const PROBLEMS_IN_FILE: &str = "Not all of the settings file could be used";
pub const COPY: &str = "Copy";
pub const NO_SETTINGS_FILE: &str = "There is no settings file, and none is needed. In one you can choose the theme, protect \
     folders, and add rules of your own for what to clean.";
pub const CREATE_FILE: &str = "Create the file";
pub const OPEN_IN_NOTEPAD: &str = "Open in Notepad";
pub const SHOW_IN_FOLDER: &str = "Show in its folder";
pub const LOAD_AGAIN: &str = "Load again";
pub const LOADING_SETTINGS: &str = "Loading…";
pub const WHEN_IT_CONNECTS: &str =
    "Space Hunter connects to the internet only when you check for updates or download one.";
pub const BUILT_WITH: &str = "Free to use under the MIT or Apache 2.0 licence. The window is \
     made with GPUI and gpui-component, both under Apache 2.0.";
pub const NEW_VERSIONS: &str = "To update by hand, download the new version from this page:";
pub const RELEASES: &str = "https://github.com/SVGamage/space-hunter/releases";
pub const COPY_ADDRESS: &str = "Copy the address";
pub const SHOW_LICENSES: &str = "Show all that is built in";
pub const HIDE_LICENSES: &str = "Hide what is built in";
pub const LICENSE_TEXTS: &str = "Licences";
pub const BUILT_IN: &str = "What is built in";

pub const UPDATES: &str = "Updates";
pub const CHECK_FOR_UPDATES: &str = "Check for updates";
pub const WHAT_CHECKING_DOES: &str = "This connects to github.com, which then sees your IP address, \
     as with any website. Nothing about this PC is sent.";
pub const NO_UPDATE_AS_ADMIN: &str = "As administrator, Space Hunter doesn't connect to the \
     internet. Start it normally to update it.";
pub const ASKING_GITHUB: &str = "Asking GitHub…";
pub const DOWNLOAD: &str = "Download";
/// Above the number of a version.
pub const INSTALLED: &str = "Installed";
pub const NEW_VERSION: &str = "New version";
pub const DOWNLOADING: &str = "Downloading";
pub const READY_TO_INSTALL: &str = "Ready to install";
pub const SIGNATURE_RIGHT: &str = "Downloaded, and its signature is right.";
pub const CLOSES_AND_STARTS: &str = "Space Hunter closes and starts again.";
pub const WHAT_IS_NEW: &str = "What is new";
pub const STOPPING_DOWNLOAD: &str = "Stopping…";
pub const RESTART_AND_UPDATE: &str = "Restart and update";
pub const NOT_NOW: &str = "Not now";
pub const UPDATE_LOSES: &str = "Space Hunter closes and starts again. Your Scans and the ticks in \
     the Cleanup Plan are lost.";
pub const CHANGING_VERSION: &str = "The new version is starting…";
pub const VERSION_CHANGED: &str = "The new version is running. You can close this window.";
pub const UPDATE_WAITS_FOR_CLEANUP: &str = "This has to wait until the cleanup is done.";
pub const UPDATE_WAITS_FOR_EXPORT: &str = "This has to wait until your file is saved.";
pub const UPDATE_WAITS_FOR_RESTART: &str = "Space Hunter is restarting already.";
pub const UPDATE_BROKE_OFF: &str = "That stopped unexpectedly. Nothing was changed.";
pub const UPDATE_WAITS: &str = "A new version is ready";
pub const UPDATE_FAILED: &str = "The update didn't work";
pub const SETTINGS_MISTAKE: &str = "Something is wrong with the settings file";
pub const NOT_GENUINE: &str = "This is not from the makers of Space Hunter, so it wasn't installed. \
     Nothing was changed. Please report it: README and SECURITY.md on GitHub say how.";

/// `date` is that of the newest release.
pub fn newest(date: &str) -> String {
    format!("You have the newest version. The last release was on {date}.")
}

pub fn available(version: &Version, file: &Offered) -> String {
    format!("Version {version} is available ({})", size(file.size))
}

pub fn downloading(version: &Version, done: u64, file: &Offered) -> String {
    let (done, all) = (size(done), size(file.size));
    format!("Downloading version {version}: {done} of {all}")
}

pub fn size_and_installed(file: &Offered, installed: &str) -> String {
    format!("{}, you have {installed}", size(file.size))
}

pub fn part_done(done: u64, file: &Offered) -> String {
    format!("{} of {}", size(done), size(file.size))
}

/// For a screen reader, which need not hear every step.
pub fn downloading_now(version: &Version) -> String {
    format!("Downloading version {version}")
}

pub fn update_ready(version: &Version) -> String {
    format!("Version {version} is downloaded, and its signature is right.")
}

fn web_error(e: &WebError) -> String {
    match e {
        WebError::Administrator => NO_UPDATE_AS_ADMIN.into(),
        WebError::NoConnection => {
            "GitHub can't be reached. Check that this PC is online, then try again.".into()
        }
        WebError::NotTrusted => "The connection to GitHub is not secure, so it wasn't used. The \
             date of this PC may be wrong, or a proxy or virus scanner reads secure connections."
            .into(),
        WebError::TimedOut => "GitHub didn't answer in time.".into(),
        WebError::NotFound => "The newest release can't be installed from here. Download it by \
             hand from the address under About."
            .into(),
        WebError::Status(407) => "The proxy of this network wants a password. Download the new \
             version by hand from the address under About."
            .into(),
        WebError::Status(code) => format!("GitHub answered with an error ({code})."),
        WebError::WrongPlace => {
            "GitHub sent Space Hunter to an address that isn't GitHub's, so it stopped.".into()
        }
        WebError::TooLong | WebError::TooShort => {
            "The download has the wrong size. The connection may have ended too early.".into()
        }
        WebError::Cancelled => "It was stopped.".into(),
        WebError::Io(e) => sentence(format!("The connection failed: {e}")),
    }
}

/// Windows' own messages have a full stop, others don't.
fn sentence(text: String) -> String {
    match text.ends_with('.') {
        true => text,
        false => text + ".",
    }
}

pub fn check_failed(e: &CheckError) -> String {
    match e {
        CheckError::Web(e) => web_error(e),
        CheckError::Notice(NoticeError::Unreadable) => "This version is too old to update \
             itself. Download the new one by hand from the address under About."
            .into(),
        CheckError::Notice(_) => NOT_GENUINE.into(),
    }
}

pub const UPDATED_ELSEWHERE: &str = "Space Hunter was updated from another window. Close this \
     window and start it again.";

/// Why the app can't be replaced where it is.
pub fn cannot_update(e: &CannotUpdate) -> String {
    match e {
        CannotUpdate::Administrator => NO_UPDATE_AS_ADMIN.into(),
        CannotUpdate::Replaced => UPDATED_ELSEWHERE.into(),
        CannotUpdate::NoRight { folder } => format!(
            "Space Hunter can't replace itself, because you may not change files in {}. \
             Download the new version by hand from the address under About.",
            folder.display()
        ),
        CannotUpdate::LittleSpace { needs } => format!(
            "There is too little free space where Space Hunter is. It needs {}.",
            size(needs.saturating_mul(2))
        ),
        CannotUpdate::Io(e) => sentence(format!("Space Hunter can't replace itself here: {e}")),
    }
}

pub fn download_failed(e: &PrepareError) -> String {
    match e {
        PrepareError::Cannot(e) => cannot_update(e),
        PrepareError::Web(e) => format!("{} Nothing was changed.", web_error(e)),
        PrepareError::NotGenuine => NOT_GENUINE.into(),
    }
}

pub fn update_failed(e: &SwapError) -> String {
    match e {
        SwapError::Changed => "The downloaded file was changed on the disk, so it wasn't used. \
             Nothing else was changed."
            .into(),
        SwapError::Replaced => UPDATED_ELSEWHERE.into(),
        SwapError::NothingChanged(e) => {
            let why = sentence(format!("The new version could not be put in place: {e}"));
            format!("{why} You still have the old one.")
        }
        SwapError::PutBack(StartError::Refused(e)) => {
            let why = sentence(format!("Windows didn't start the new version: {e}"));
            format!("{why} You still have the old one.")
        }
        SwapError::PutBack(StartError::Ended(_)) => {
            "The new version closed right after it started. You still have the old one.".into()
        }
        SwapError::Broken { old } => format!(
            "The update went wrong halfway. This window still works, but to start Space Hunter \
             again, first remove everything after .exe from the name of this file: {}.",
            old.display()
        ),
    }
}

/// The lines of the changelog without its marks for bold, code and the like.
pub fn notes(text: &str) -> Vec<String> {
    let lines = text.lines().filter(|l| !l.trim().is_empty());
    lines
        .map(|l| without_marks(l.trim_start_matches('#').trim()))
        .collect()
}

fn without_marks(line: &str) -> String {
    let line = line.replace("**", "").replace('`', "");
    let mut out = String::new();
    let mut rest = line.as_str();
    while let Some(at) = rest.find('*') {
        let (before, after) = (&rest[..at], &rest[at + 1..]);
        out.push_str(before);
        // `*Find*` is a word between marks; `*.iso` and `2 * 3` are not.
        let opens =
            !before.ends_with(char::is_alphanumeric) && after.starts_with(char::is_alphanumeric);
        match after.find('*').filter(|_| opens) {
            Some(end) => {
                out.push_str(&after[..end]);
                rest = &after[end + 1..];
            }
            None => {
                out.push('*');
                rest = after;
            }
        }
    }
    out + rest
}

pub const SNAPSHOT_BROKE_OFF: &str =
    "No Snapshot of this Scan was saved: that stopped unexpectedly.";
pub const COMPARING_BROKE_OFF: &str = "Comparing stopped unexpectedly. Scan again to repeat it.";

pub fn snapshot_not_saved(e: &SaveError) -> String {
    match e {
        SaveError::LittleSpace => "No Snapshot of this Scan was saved, because less than 1 GiB \
             is free where they are kept."
            .into(),
        SaveError::Io(e) => format!("No Snapshot of this Scan was saved: {e}"),
    }
}

pub fn not_compared(e: &SnapshotError) -> String {
    match e {
        SnapshotError::Io(e) => format!("The Snapshot could not be read: {e}"),
        _ => "The Snapshot is damaged and can't be used. Choose another one.".into(),
    }
}

pub const LOOKING_FOR_VOLUMES: &str = "Looking for Volumes…";
pub const NO_VOLUMES: &str = "No Volumes were found.";
pub const NO_VOLUMES_HELP: &str =
    "Connect a drive. Space Hunter looks again when you come back to this window.";
pub const WAITING_FOR_ANSWER: &str = "Waiting for an answer…";
pub const NOT_ANSWERING: &str = "Not answering. It may be disconnected.";

pub const SCAN: &str = "Scan";
pub const SCAN_AGAIN: &str = "Scan again";
pub const SCAN_ALL: &str = "Scan all";
pub const OPEN: &str = "Open";
pub const CANCEL: &str = "Cancel";
pub const CANCEL_ALL: &str = "Cancel all";
pub const QUEUED: &str = "Next in line";
pub const CAN_CANCEL: &str = "You can cancel at any time";
pub const BUILDING: &str = "Almost done: adding up the sizes";
pub const FIND_OUT: &str = "Find out what fills your drives";
pub const ABOUT_SCANS: &str = "A Scan looks up the names and sizes of all files. It only reads: \
     nothing is changed, and nothing leaves this PC.";
pub const ENTRIES_FOUND: &str = "Files and folders found";
pub const FOUND: &str = "found";
pub const READING: &str = "Reading the names and sizes. Nothing is changed.";
pub const STILL_SCANNING: &str = "Still scanning. Nothing is changed.";
pub const NOT_SCANNED: &str = "Not scanned";
pub const SCAN_BROKE_OFF: &str = "The Scan stopped unexpectedly. Please try again.";

pub const RESTART_AS_ADMIN: &str = "Restart as administrator";
pub const RESTARTING: &str = "Waiting for Windows…";
pub const NORMAL_USER: &str = "Normal user";
pub const SCAN_FASTER: &str = "Scan faster";
/// A card on the page with all Volumes.
pub const MUCH_FASTER: &str = "Scan much faster as administrator";
pub const WHY_FASTER: &str = "Space Hunter can then read the file table of NTFS Volumes in one go.";
pub const FASTER_AS_ADMIN: &str = "As administrator, Scans of NTFS Volumes are much faster.";
pub const OTHER_ACCOUNT: &str = "Running as a different account from the one signed in. \
    Custom Rules and other settings are that account's, and the Windows settings for the \
    Recycle Bin and virtual disks can't be changed.";
/// Heads of columns have no room for "Size".
pub const ALLOCATED: &str = "Allocated";
pub const FILES: &str = "Files";
pub const NAME: &str = "Name";
pub const LOGICAL: &str = "Logical";
pub const SHARE: &str = "Share of folder";
pub const MODIFIED: &str = "Last modified";
pub const KIND: &str = "Kind";
pub const KIND_OPEN: &str = "open kind";
pub const KIND_CLOSED: &str = "kind";
pub const NO_EXTENSION: &str = "No extension";
pub const TYPES_TABLE: &str = "Kinds of files";
/// The pages of a Volume.
pub const PLACE_OVERVIEW: &str = "Overview";
pub const PLACE_FILES: &str = "Files";
pub const PLACE_FIND: &str = "Find";
pub const PLACE_GROWTH: &str = "What grew";
pub const PLACE_DUPLICATES: &str = "Duplicates";
pub const PLACE_CLEANUP: &str = "Clean up";
pub const BY_FOLDER: &str = "By folder";
pub const BY_KIND: &str = "By kind";

pub const TAKES_MOST: &str = "Takes the most space";
pub const ABOUT_MOST: &str = "The folders and files that hold most of it";
pub const ABOUT_GROWTH: &str = "Since an earlier Scan";
pub const ALL_FILES: &str = "All files";
pub const ALL_CHANGES: &str = "All changes";
pub const EMPTY_VOLUME: &str = "The Scan found no files here.";
pub const UNACCOUNTED_SPACE: &str = "Unaccounted Space";
pub const FREE: &str = "Free";
pub const USED: &str = "Used";
/// Below a percentage.
pub const FULL: &str = "full";
pub const SIZE_NOT_KNOWN: &str = "Size not known";
pub const CAN_BE_FREED: &str = "Can be freed";
/// While it is not known yet.
pub const FINDING_FREEABLE: &str = "Looking for what can go…";
pub const ABOUT_SAFE: &str = "What nobody misses, such as caches and temporary files.";
pub const NOTHING_SAFE: &str = "Nothing here can go without a look at it first.";
pub const NOTHING_TO_CLEAN: &str = "Nothing was found that could be cleaned.";
pub const SCAN_TO_KNOW: &str = "Scan again to see what can be freed now.";
pub const CHOOSE: &str = "Choose what to clean";
pub const NOTHING_TICKED: &str = "Nothing is ticked for you.";

/// Of things that are not named.
pub fn more(n: usize) -> String {
    format!("{n} more")
}

pub fn is_full(share: f32) -> String {
    format!("{} full", full(share))
}

pub fn grew(bytes: i64) -> String {
    let by = size(bytes.unsigned_abs());
    match bytes {
        1.. => format!("Grew by {by}"),
        0 => "As full as before".into(),
        ..0 => format!("Shrank by {by}"),
    }
}

/// `passed` is what [`in_time`] says.
pub fn since(date: &str, passed: &str) -> String {
    format!("Since {date}, {passed}")
}

/// About one entry.
pub fn grew_since(bytes: i64, date: &str) -> String {
    format!("{} since {date}", grew(bytes))
}

pub fn new_since(date: &str) -> String {
    format!("New since {date}")
}

pub fn after_a_look(bytes: &str) -> String {
    format!("{bytes} more, only after you look at it")
}

pub fn sizes_unknown(n: usize) -> String {
    match n {
        1 => "The size of 1 more is not known.".into(),
        n => format!("The sizes of {n} more are not known."),
    }
}

pub fn settings_changed(n: usize) -> String {
    match n {
        1 => "1 setting".into(),
        n => format!("{n} settings"),
    }
}

/// What a Risk Level means.
pub fn about_risk(risk: RiskLevel) -> &'static str {
    match risk {
        RiskLevel::Safe => ABOUT_SAFE,
        RiskLevel::Review => "This may be yours. Look at it before you tick it.",
        RiskLevel::Expert => "Changes how Windows works. Read what is lost first.",
    }
}

/// About the tab of a Risk Level, for screen readers.
pub fn about_level(risk: RiskLevel, entries: usize, ticked: usize) -> String {
    let entries = entries_ticked(entries, ticked);
    format!("{entries}. {}", about_risk(risk))
}

/// What is in the tab of a Risk Level, in one line.
pub fn in_level(risk: RiskLevel, entries: usize) -> String {
    let things = match entries {
        0 => return "Nothing found".into(),
        1 => "1 thing".into(),
        n => format!("{n} things"),
    };
    match risk {
        RiskLevel::Safe => format!("{things} nobody misses"),
        RiskLevel::Review => format!("{things} only you can judge"),
        RiskLevel::Expert if entries == 1 => "1 that changes Windows".into(),
        RiskLevel::Expert => format!("{entries} that change Windows"),
    }
}

pub fn ticked(n: usize) -> String {
    format!("{n} ticked")
}

pub fn select_all_safe(bytes: u64) -> String {
    format!("{SELECT_ALL_SAFE}, {}", size(bytes))
}

/// So many entries of the plan, and what they take. The size of `unknown` of
/// them isn't in it.
pub fn so_many(n: usize, bytes: Option<u64>, unknown: usize) -> String {
    match bytes {
        None => format!("{n}  ·  {UNKNOWN}"),
        Some(bytes) if unknown == 0 => format!("{n}  ·  {}", size(bytes)),
        Some(bytes) => format!("{n}  ·  {} {}", size(bytes), plus_unknown(unknown)),
    }
}

pub fn see_all(n: usize) -> String {
    format!("See all {n}")
}

/// Below a heading inside a Risk Level.
pub fn entries_ticked(entries: usize, ticked: usize) -> String {
    let entries = match entries {
        1 => "1 entry".into(),
        n => format!("{n} entries"),
    };
    match ticked {
        0 => entries,
        n => format!("{entries}, {n} ticked"),
    }
}

pub fn in_the_plan(n: usize) -> String {
    format!("{n} in the Cleanup Plan")
}

pub fn frees_at_once(bytes: &str) -> String {
    format!("Frees {bytes} at once")
}

pub fn chosen(n: usize) -> String {
    format!("{n} chosen so far")
}

/// A line of the Overview, for screen readers.
pub fn line_in_list(name: &str, figure: &str, note: Option<&str>, folder: &str) -> String {
    let note = note.map(|n| format!(", {n}")).unwrap_or_default();
    format!("{name}, {figure}{note}. {folder}")
}

pub const GROWTH_TABLE: &str = "What grew or shrank";
pub const CHANGE: &str = "Change";
pub const NOW: &str = "Now";
pub const BEFORE: &str = "Before";
pub const SMALLER_CHANGES: &str = "Smaller changes";
pub const SHOW_IN_FILES: &str = "Show in Files";
pub const COMPARED_WITH: &str = "Compared with";
pub const COMPARING: &str = "Comparing…";
pub const ONLY_SMALL_CHANGES: &str = "Nothing changed by 1 MiB or more since then.";
pub const FIRST_SNAPSHOT: &str = "There is no earlier Snapshot of this Volume. After the next Scan, \
     you'll see here what grew.";
pub const NOTHING_TO_COMPARE: &str = "There is no earlier Snapshot of this Volume to compare with.";
pub const SAVING_IS_OFF: &str = "There is no earlier Snapshot of this Volume, and no new ones are \
     saved: the settings file turns that off, or has a mistake in it.";
pub const NO_SNAPSHOTS_HERE: &str = "Snapshots are only saved of drives in this PC or plugged into \
     it, so there is nothing to compare with.";
pub const NO_SERIAL: &str = "This Volume has no serial number, so it could not be recognised the \
     next time. No Snapshots are saved of it, and there is nothing to compare with.";
pub const OTHER_METHOD: &str =
    "Unaccounted Space is not compared, because that Scan was made another way";
/// The same below the words "Unaccounted Space".
pub const OTHER_METHOD_SHORT: &str = "Not compared, because that Scan was made another way";
pub const NOTE_NEW: &str = "New";
pub const NOTE_NEW_OR_SMALL: &str = "New, or was under 1 MiB";
pub const NOTE_GONE: &str = "Gone";
pub const NOTE_SMALL: &str = "Many small changes";
pub const SNAPSHOTS_DELETED: &str = "All Snapshots were deleted. The next Scan saves a new one, \
     and the Scans after that are compared with it.";

pub const SNAPSHOTS: &str = "Snapshots";
pub const ABOUT_SNAPSHOTS: &str = "A Snapshot holds the names and sizes of all folders, and of the \
     files from 1 MiB, as a Scan found them. What grew is worked out from it. One that was made as \
     administrator also lists what other users of this PC have. They never leave this PC.";
pub const SAVED_BY_ITSELF: &str = "Saved after each Scan";
pub const YES: &str = "Yes";
pub const HOW_THEY_ARE_KEPT: &str = "How they are kept";
pub const NO_SAVING: &str = "No: the settings file turns it off, or has a mistake in it";
pub const KEPT_NOW: &str = "Kept now";
pub const COUNTING: &str = "Counting…";
pub const SNAPSHOT_FOLDER: &str = "Folder of the Snapshots";
pub const DELETE_SNAPSHOTS: &str = "Delete all Snapshots…";
pub const ABOUT_DELETING: &str =
    "After that, what grew can only be shown again after two more Scans.";
pub const DELETE_FOR_GOOD: &str = "Delete for good";
pub const SNAPSHOTS_BROKE_OFF: &str = "That stopped unexpectedly. Some Snapshots may be left.";

pub fn snapshots_kept(count: usize, bytes: u64) -> String {
    match count {
        0 => "None".into(),
        1 => format!("1 Snapshot, {}", size(bytes)),
        n => format!("{n} Snapshots, {}", size(bytes)),
    }
}

pub fn ask_delete_snapshots(count: usize) -> String {
    let what = match count {
        1 => "the Snapshot".into(),
        n => format!("all {n} Snapshots"),
    };
    format!(
        "Delete {what}? What grew until now can't be shown any more. This can't be undone, and \
         they don't go to the Recycle Bin."
    )
}

pub fn snapshots_unknown(e: &std::io::Error) -> String {
    format!("The Snapshots could not be read: {e}")
}

pub fn snapshots_not_deleted(e: &std::io::Error) -> String {
    format!("The Snapshots could not be deleted: {e}")
}

pub fn snapshots_left(failed: usize) -> String {
    match failed {
        1 => "1 Snapshot could not be deleted. It may be in use.".into(),
        n => format!("{n} Snapshots could not be deleted. They may be in use."),
    }
}

/// In a few words, and in a sentence.
pub const NOTE_LINK_MOVED: (&str, &str) = (
    "Hard link",
    "This file has several paths, and is counted at only one of them, which is another one now",
);
pub const NOTE_NOT_COMPARED: (&str, &str) = (
    "Not compared",
    "Not compared, because only one of the two Scans could look into it, or neither",
);

pub fn say(what: &str, value: &str) -> String {
    format!("{what}: {value}")
}

/// The button at the top of a column, and how the rows are sorted by it.
pub fn sort_by(column: &str, descending: Option<bool>) -> String {
    match descending {
        None => format!("Sort by {column}"),
        Some(true) => format!("{column}, sorted descending"),
        Some(false) => format!("{column}, sorted ascending"),
    }
}

/// Screen readers skip signs, or call them something else.
pub fn say_change(change: &str) -> String {
    let words = change.replace('+', "plus ").replace('\u{2212}', "minus ");
    say(CHANGE, &words)
}

/// How long it took, after what changed in that time.
pub fn in_time(ticks: i64) -> String {
    format!("in {}", passed(ticks))
}

/// The same above what changed.
pub fn within(ticks: i64) -> String {
    format!("In {}", passed(ticks))
}

/// A Snapshot, and how old it is.
pub fn aged(date: &str, ticks: i64) -> String {
    format!("{date}, {} ago", passed(ticks))
}

fn passed(ticks: i64) -> String {
    match ticks / (60 * 60 * 10_000_000) {
        ..1 => "less than an hour".into(),
        1 => "1 hour".into(),
        hours @ 2..48 => format!("{hours} hours"),
        hours => format!("{} days", hours / 24),
    }
}

/// Which Snapshot it is compared with, on the button for the others.
pub fn since_date(date: &str) -> String {
    format!("Since {date}")
}

/// What would come of it if nothing changed. It is no promise.
pub fn pace(root: &str, months: Months) -> String {
    let when = match months {
        Months::LessThanOne => "less than a month".into(),
        Months::About(1) => "about 1 month".into(),
        Months::About(n) => format!("about {n} months"),
    };
    let volume = root.trim_end_matches('\\');
    format!("At this pace {volume} is full in {when}")
}

/// Above the bars, at the side that they go to.
pub const SHRANK: &str = "Shrank";
pub const GREW: &str = "Grew";

pub fn files_changed(change: &str) -> String {
    format!("Files {change}")
}

pub fn unaccounted_changed(change: &str) -> String {
    format!("Unaccounted Space {change}")
}

/// One part of Unaccounted Space, or what isn't explained of it. Without a
/// `change` only one of the two Scans has a figure for it.
pub fn part_changed(part: Option<PartKind>, change: Option<&str>) -> String {
    let name = part.map_or(NOT_EXPLAINED, part_name);
    match change {
        Some(change) => format!("{name} {change}"),
        None => format!("{name}: not compared, because only one of the two Scans has a figure"),
    }
}

pub const NOT_EXPLAINED: &str = "Not explained";

/// A part of Unaccounted Space.
pub fn part_name(part: PartKind) -> &'static str {
    match part {
        PartKind::FileTable => "File table",
        PartKind::FolderIndexes => "Folder indexes",
        PartKind::Journals => "File system journals",
        PartKind::OtherRecords => "Other file system records",
        PartKind::ExtraStreams => "Extra data streams",
        PartKind::DeletedOpen => "Deleted files that are still open",
        PartKind::UpdateReserve => "Kept free for Windows updates",
        PartKind::SetAside => "Set aside by the file system",
        PartKind::ShadowCopies => "Restore points",
    }
}

pub fn not_compared_part(bytes: u64) -> String {
    format!("{} not compared", size(bytes))
}

pub fn about_not_compared() -> Vec<String> {
    vec![
        "One of the two Scans could not look into some folders. What is in them is left out of \
         the change of the files, or it would look as if all of it was new or gone."
            .into(),
        "As administrator, a Scan can open more folders than without.".into(),
    ]
}

pub const CLEANUP_TABLE: &str = "What can be cleaned";
pub const FINDING: &str = "Looking for what can be cleaned…";
pub const FIND_BROKE_OFF: &str = "The search stopped unexpectedly.";
pub const TRY_AGAIN: &str = "Try again";
pub const SELECT_ALL_SAFE: &str = "Select all Safe";
pub const CUSTOM_RULES: &str = "Custom Rules";
pub const PICKED_BY_HAND: &str = "Picked by hand";
pub const ESTIMATE: &str = "Estimate";
pub const WHAT_HAPPENS: &str = "What happens";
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
pub const EXTRA_COPIES: &str = "Extra copies";
pub const ABOUT_COPIES: &str = "Files that you have more than once. Of each, one copy stays: it is compared with the one that goes right before that.";
pub const CHECK_AGAIN: &str = "Check again";
/// In place of a warning. They are not longer than the warnings, so that
/// nothing below them moves.
pub const SOLVED: &str = "This is solved.";
pub const GOES_ANYWAY: &str = "You chose to clean this anyway.";
pub const CLEAN_ANYWAY: &str = "Clean anyway";
pub const DELETE_INSTEAD: &str = "Delete for good instead";
pub const RECYCLE_INSTEAD: &str = "Use the Recycle Bin instead";
pub const CLEANUP_PLAN: &str = "Cleanup Plan";
pub const NOTHING_TO_REVIEW: &str = "Nothing was found that needs a look at it.";
pub const RISK_LEVELS: &str = "Risk Levels";
pub const TICK_WHAT_CAN_GO: &str = "Tick what can go. You see everything once more before it does.";
pub const SHOW_FIGURES: &str = "Show the figures";
pub const CANT_BE_CLEANED: &str = "Can't be cleaned";
pub const NONE: &str = "None";
pub const AFTERWARDS: &str = "Afterwards";
pub const AFTERWARDS_RECOMMENDED: &str = "Afterwards, recommended";
pub const PLAN_EMPTY: &str = "Nothing is chosen yet.";
pub const PLAN_WAITS: &str = "The plan isn't worked out yet.";
pub const FREED_NOW: &str = "Freed at once";
pub const FREED_AFTER_EMPTYING: &str = "Freed after emptying the bin";
pub const FREED_AFTER_RESTART: &str = "Freed after a restart";
pub const NOT_KNOWN: &str = "Not known";
pub const WINDOWS_SETTINGS: &str = "Windows settings";
pub const CHECKING_SETTINGS: &str = "Checking… This can take half a minute.";
pub const SETTINGS_FAILED: &str = "The settings could not be checked.";
pub const CHANGES_SETTING: &str = "Changes a Windows setting";
pub const NOTHING_TO_GAIN: &str = "Nothing to gain";
pub const REVERT_NEEDS_ADMIN: &str = "Only an administrator can put it back.";
pub const REVERT_ASK: &str = "Put back…";
pub const REVERT: &str = "Put back";
pub const REVERTING: &str = "Putting it back…";
pub const AGREE_FIRST: &str = "Tick every box first.";
pub const REVERT_BROKE_OFF: &str =
    "This stopped unexpectedly. The value shown may not be right any more.";
pub const WHAT_WILL_HAPPEN: &str = "What will happen";
pub const FREE_BEFORE: &str = "Free space before";
pub const OPEN_PLAN: &str = "Open the plan";
pub const FREE_NOW: &str = "Free space now";
pub const FREE_AFTERWARDS: &str = "Free space afterwards";
pub const REVIEW_AND_RUN: &str = "Review and run…";
pub const SOLVE_FIRST: &str = "Has to be solved first";
pub const ALL_SOLVED: &str = "Solved";
/// When all below a heading is solved, but not all of the plan.
pub const SOLVE_BELOW: &str = "These are solved. Still to be solved further below";
pub const CONFIRM_FIRST: &str = "Needs your confirmation";
pub const IN_THE_PLAN: &str = "In the Cleanup Plan";
pub const REST_OF_PLAN: &str = "The rest of the Cleanup Plan";
pub const NOT_ALL_DONE: &str = "Not cleaned completely";
pub const SHOW_CLEANED: &str = "Show what was cleaned";
pub const HIDE_CLEANED: &str = "Hide what was cleaned";
pub const CHECKING: &str = "Checking what can be cleaned now…";
pub const CLEAN_NOW: &str = "Clean now";
pub const TAKE_OUT: &str = "Take out";
pub const TAKEN_OUT: &str = "Taken out";
pub const NOTHING_LEFT: &str = "Nothing is left to clean.";
pub const PLAN_CHANGED: &str = "Something on this PC changed. Look at the list again.";
pub const I_HAVE_LOOKED: &str = "I've looked";
pub const CLEANING: &str = "Cleaning";
pub const FREED_SO_FAR: &str = "Freed so far";
pub const STEPS: &str = "Steps";
pub const ABOUT_STEPS: &str = "The sizes are estimates. The result says what was freed.";
/// Of a step, for screen readers. Whether it went well is in the result.
pub const STEP_ENDED: &str = "ended";
pub const STEP_NOW: &str = "now";
pub const STEP_WAITS: &str = "still to come";
pub const STOPPING: &str = "Stops as soon as it can.";
pub const CANT_STOP_THIS: &str = "Windows does this step, and it can't be cancelled.";
pub const CLOSE_QUESTION: &str = "A cleanup is running. Stop it and close Space Hunter?";
pub const CLOSE_WAITS_FOR_WINDOWS: &str =
    "The component store cleanup can't be cancelled once it has started, so that may take a while.";
pub const GO_ON: &str = "Keep cleaning";
pub const STOP_AND_CLOSE: &str = "Stop and close";
pub const CLOSES_SOON: &str = "Space Hunter closes when the current step has ended.";
pub const CLEANUP_DONE: &str = "Cleanup finished";
pub const CLEANUP_CANCELLED: &str = "Cleanup cancelled";
pub const NOT_CLEANED: &str = "Cleanup stopped";
pub const RUN_BROKE_OFF: &str =
    "The cleanup stopped unexpectedly. Some of it may be done; the log says how far it got.";
pub const FREED: &str = "Freed";
pub const SENT_TO_BIN: &str = "Sent to the Recycle Bin";
pub const FREE_SPACE_CHANGE: &str = "Change in free space";
pub const RESTART_WINDOWS: &str = "Some of it takes effect when you restart Windows.";
pub const TOO_MANY: &str = "Too many to list";
pub const OPEN_LOG: &str = "Open log";
pub const CLOSE: &str = "Close";
pub const SCAN_IS_OLD: &str = "This Scan is from before the cleanup, so its sizes are out of date.";
pub const SCAN_TO_CLEAN_MORE: &str = "Scan again to clean more, or to put a setting back.";
pub const RESTART_LOSES_PLAN: &str =
    "The Cleanup Plan isn't carried over to the new window. Restart anyway?";
pub const RESTART_ANYWAY: &str = "Restart anyway";
pub const STAY: &str = "Stay here";
pub const WHAT_IS_THIS: &str = "What is this?";
pub const TREEMAP: &str = "Map of folders and files, by size";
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
/// Adding and removing where there is less room. Screen readers get the long
/// ones.
pub const ADD: &str = "Add to plan";
pub const REMOVE: &str = "Remove from plan";
/// The kind of file that takes up more than half.
pub const MOST_OF_IT: &str = "Most of it";
/// About several items that share a part of the map.
pub const SHOW_IN_LIST: &str = "Show in the list";
pub const CANNOT_COPY: &str = "This path holds characters that can't be copied as text.";

pub const LARGEST_KINDS: &str = "Largest kinds";
/// The kinds that are not named.
pub const REST: &str = "Rest";
pub const SHOW_DETAILS: &str = "Show details (Ctrl+I)";
pub const HIDE_DETAILS: &str = "Hide details (Ctrl+I)";

/// What is free, and of how much.
pub fn free_of(free: u64, total: u64) -> (String, String) {
    (
        format!("{} free", size(free)),
        format!("of {}", size(total)),
    )
}

pub fn used_of(used: u64, total: u64) -> String {
    format!("{} of {} used", size(used), size(total))
}

/// The same in three lines for the middle of a ring: what it is, a large
/// number, and what it is of. The unit is only said once if it is the same.
pub fn used_in_lines(used: u64, total: u64) -> (String, String, String) {
    let ((number, unit), (of, of_unit)) = (short_size(used), short_size(total));
    let above = match unit == of_unit {
        true => USED.into(),
        false => format!("{unit} used"),
    };
    (above, number, format!("of {of} {of_unit}"))
}

/// The number and the unit. From 1000 on there is no room for tenths.
pub fn short_size(bytes: u64) -> (String, String) {
    let size = size(bytes);
    let (number, unit) = size.split_once(' ').unwrap_or((&size, ""));
    let number = match number.split_once('.') {
        Some((whole, _)) if whole.len() > 3 => whole,
        _ => number,
    };
    (number.into(), unit.into())
}

/// Beside figures that are as of now.
pub const PARTS_OF_SCAN: &str = "Parts are as of the Scan";

/// A share of 0 to 1 in whole percent. Only what is full says so.
pub fn full(share: f32) -> String {
    format!("{}%", (share * 100.).clamp(0., 100.) as u32)
}

pub fn percent_full(share: f32) -> String {
    format!("{} {FULL}", full(share))
}

/// Below the free space of all Volumes.
pub fn free_on(volumes: usize) -> String {
    format!("free on {volumes} Volumes")
}

/// What a Volume in the sidebar says when it is read out.
pub fn volume_in_sidebar(
    volume: &str,
    share: f32,
    almost_full: bool,
    state: Option<&str>,
) -> String {
    let mut parts = vec![volume.to_string(), format!("{} used", full(share))];
    if almost_full {
        parts.push(ALMOST_FULL.into());
    }
    parts.extend(state.map(str::to_string));
    parts.join(", ")
}

/// What a scanned Volume holds, but for what is unaccounted for.
pub fn volume_facts(
    (used, total): (u64, u64),
    (allocated, files): (u64, u64),
    (method, elapsed): (ScanMethod, Duration),
) -> [String; 3] {
    [
        used_of(used, total),
        format!("{} in {} files", size(allocated), count(files)),
        scanned_in(method, elapsed),
    ]
}

pub fn unaccounted(bytes: u64) -> String {
    format!("{} unaccounted", size(bytes))
}

/// The way to Clean up says how much is chosen, so it is known on the other
/// pages too.
pub fn place_cleanup(chosen: usize) -> String {
    match chosen {
        0 => PLACE_CLEANUP.into(),
        n => format!("{PLACE_CLEANUP} ({n})"),
    }
}

/// For screen readers, which read a button without what is around it.
pub fn ctrl(n: usize) -> String {
    format!("Ctrl+{n}")
}

pub fn on_volume(action: &str, volume: &str) -> String {
    format!("{action}: {volume}")
}

pub fn scanning(volume: &str) -> String {
    format!("Scanning {volume}")
}

/// The same, with how many wait for it.
pub fn scanning_and(volume: &str, waiting: usize) -> String {
    match waiting {
        0 => scanning(volume),
        n => format!("Scanning {volume}, {n} more in line"),
    }
}

pub fn scanned_of(scanned: usize, volumes: usize) -> String {
    format!("{scanned} of {volumes} scanned")
}

/// Which Volumes the free space of all of them leaves out, by their letter,
/// and why.
pub fn not_counted(those: &[(String, String)]) -> String {
    let each: Vec<String> = those
        .iter()
        .map(|(letter, why)| format!("{letter} ({why})"))
        .collect();
    format!("Not counted: {}", each.join(", "))
}

pub const NO_ANSWER: &str = "not answering";
pub const NO_SIZE: &str = "size not known";

pub fn again(letter: &str) -> String {
    format!("seems to be {letter} again")
}

/// While a Scan runs.
pub fn so_far(bytes: u64, elapsed: Duration) -> String {
    format!("{}, {} s", size(bytes), elapsed.as_secs())
}

pub fn scan_done(volume: &str) -> String {
    format!("The Scan of {volume} is done.")
}

pub fn scan_failed(volume: &str, why: &str) -> String {
    format!("The Scan of {volume} failed. {why}")
}

pub fn method(method: ScanMethod) -> &'static str {
    match method {
        ScanMethod::Mft => "MFT Scan",
        ScanMethod::Walk => "Walk Scan",
    }
}

pub fn scanned_in(by: ScanMethod, elapsed: Duration) -> String {
    format!("{}, {:.1} s", method(by), elapsed.as_secs_f32())
}

/// Of a Scan whose sizes are not right any more.
pub fn scanned_before_cleanup(scan: &str) -> String {
    format!("{scan}, from before the cleanup")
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

/// On their part of the map, where it is known which folder that is.
pub fn small_ones(items: &str) -> String {
    match items {
        "1" => "1 smaller item".into(),
        n => format!("{n} smaller items"),
    }
}

/// The files that lie directly in a folder.
pub fn files_in(folder: &str) -> String {
    format!("Files in {folder}")
}

pub fn so_many_files_in(files: &str, folder: &str) -> String {
    match files {
        "1" => format!("1 file in {folder}"),
        n => format!("{n} files in {folder}"),
    }
}

/// Which folder something is in.
pub fn inside(folder: &str) -> String {
    format!("in {folder}")
}

/// How much several items take up.
pub fn together(size: &str) -> String {
    format!("together {size}")
}

/// What takes up the most of a folder.
pub fn mostly(kind: &str) -> String {
    format!("Mostly {kind}")
}

/// At a part of the map, about something too small to have one.
pub fn is_in_here(name: &str) -> String {
    format!("{name} is in here")
}

/// Which kind is chosen in the map, by its name.
pub fn stands_out(kind: &str) -> String {
    format!("{kind} stands out where it takes the most space.")
}

pub fn nothing_mostly(kind: &str) -> String {
    format!("{kind} takes the most space in no part shown on its own.")
}

/// The first extensions of a kind of file, and how many more there are.
pub fn extensions(first: &[String], more: usize) -> String {
    let first = first.join(", ");
    match more {
        0 => first,
        n => format!("{first} and {n} more"),
    }
}

pub fn modified(date: &str) -> String {
    format!("{MODIFIED} {date}")
}

/// Beside a name where there is little room.
pub fn size_and_files(bytes: u64, files: u64) -> String {
    let files = match files {
        1 => "1 file".into(),
        n => format!("{} files", count(n)),
    };
    format!("{}, {files}", size(bytes))
}

pub fn takes_nothing(folder: &str) -> String {
    format!("Nothing in {folder} takes up space")
}

/// The page about Unaccounted Space.
pub const UNACCOUNTED_IS: &str =
    "Windows counts this space as used, but no file that the Scan found takes it up.";
pub const WHAT_IT_CONSISTS_OF: &str = "Show what it consists of";
pub const SHOW_IN_CLEAN_UP: &str = "Show in Clean up";
pub const ABOUT_NOT_EXPLAINED: &str = "What is left of the total without the parts above.";
pub const COUNTED_TOO_MUCH: &str = "Counted too much";
pub const ABOUT_TOO_MUCH: &str = "The parts come to more than the total. Files may have \
                                  changed while the Scan ran, or something was counted twice.";
/// Above what it can be.
pub fn so_much_not_explained(bytes: &str) -> String {
    format!("{bytes} not explained")
}

/// `letter` is that of the Volume.
pub fn used_in_all(used: u64, letter: &str) -> String {
    format!("{} used on {letter} in all", size(used))
}

pub const SEE_WHAT_IT_IS: &str = "See what it really is";
pub const WHY_RESTART_FOR_REST: &str = "As administrator, Space Hunter can read more of these \
    figures from the file system itself, and Scans of NTFS Volumes are much faster.";
pub const IT_CAN_BE: &str = "It can be:";
pub const MAYBE_RESTORE_POINTS: &str = "restore points and other shadow copies";
pub const MAYBE_STREAMS: &str = "extra data streams of files";
pub const MAYBE_DELETED: &str = "deleted files that a program still has open";
pub const MAYBE_RECORDS: &str = "more of what the file system notes down about its files";
pub const MAYBE_CHANGED: &str = "files that changed while the Scan ran";
pub const NOTHING_ABOUT_NETWORK: &str = "Windows says nothing more about a network Volume.";
pub const HAS_QUOTA: &str = "You have a quota on this Volume, so what Windows says about its \
                             space may not be about all of it.";

pub fn how_sure(sureness: Sureness, bytes: u64) -> String {
    match sureness {
        Sureness::Exact => size(bytes),
        Sureness::AtLeast => format!("at least {}", size(bytes)),
        Sureness::About => format!("about {}", size(bytes)),
    }
}

/// With a minus if it is one.
pub fn signed(bytes: i64) -> String {
    let sign = if bytes < 0 { "\u{2212}" } else { "" };
    format!("{sign}{}", size(bytes.unsigned_abs()))
}

/// What a part of Unaccounted Space is.
pub fn about_part(part: PartKind) -> &'static str {
    match part {
        PartKind::FileTable => {
            "The list of all files and folders. The small files that are stored inside it are not \
             counted here, but with the files."
        }
        PartKind::FolderIndexes => "The lists of names that the file system keeps for each folder.",
        PartKind::Journals => {
            "Notes about the latest changes. They help Windows after a crash, and Windows Search \
             and backup programs to find what is new."
        }
        PartKind::OtherRecords => {
            "What else the file system notes down, such as which space is free and who may open \
             what."
        }
        PartKind::ExtraStreams => {
            "Data that programs attach to files besides what is in them. Explorer does not count \
             it either."
        }
        PartKind::DeletedOpen => {
            "Files that were deleted while a program had them open. Their space gets free when \
             the program closes them."
        }
        PartKind::UpdateReserve => {
            "Reserved Storage that is still empty. Windows keeps it for updates and temporary \
             files."
        }
        PartKind::SetAside => "Free space that the file system keeps for its own work.",
        PartKind::ShadowCopies => {
            "Earlier versions of files that Windows keeps for System Restore and backups."
        }
    }
}

pub fn maybe_denied(folders: u64) -> String {
    match folders {
        1 => "files in 1 folder that could not be opened".into(),
        n => format!("files in {} folders that could not be opened", count(n)),
    }
}

pub fn maybe_damaged(records: u64) -> String {
    match records {
        1 => "files in 1 damaged record of the file table".into(),
        n => format!("files in {} damaged records of the file table", count(n)),
    }
}

pub fn files_are_more(bytes: u64) -> String {
    format!(
        "The files that the Scan found take up {} more than Windows counts as used, so there is \
         no Unaccounted Space.",
        size(bytes)
    )
}

pub fn changed_during_scan(by: i64) -> String {
    let (how, bytes) = (if by < 0 { "shrank" } else { "grew" }, by.unsigned_abs());
    let bytes = size(bytes);
    format!("The used space {how} by {bytes} during the Scan, so the figures can be off by that.")
}

pub fn restore_points_are_files(bytes: u64) -> String {
    format!(
        "Restore points are not in this list, because the Scan found their files. The folder \
         System Volume Information, where Windows keeps them, takes up {}.",
        size(bytes)
    )
}

/// The page "Find".
pub const SEARCH_FOR: &str = "Search names, e.g. backup or *.iso";
pub const SEARCH_NAMES: &str = "Search names of files and folders";
pub const SEARCHING: &str = "Searching…";
pub const FOUND_TABLE: &str = "What was found";
pub const IN_FOLDER: &str = "Folder";
pub const WHAT: &str = "What";
pub const SIZE: &str = "Size";
pub const CHANGED: &str = "Modified";
pub const WHERE: &str = "Where";
pub const ANY: &str = "any";
pub const WHOLE_VOLUME: &str = "whole Volume";
pub const HOW_TO_CHOOSE_FOLDER: &str = "To search one folder, open it in Files first.";
pub const RESET: &str = "Reset";
pub const ABOUT_FOUND: &str = "About this list";

/// A view of Find: its selector, and what is on its button.
pub fn view(view: View) -> (&'static str, &'static str) {
    match view {
        View::Largest => ("view-largest", "Largest files"),
        View::LargeAndOld => ("view-old", "Large, not modified for a year"),
        View::Recent => ("view-recent", "Recently modified"),
        View::EmptyFiles => ("view-empty-files", "Empty files"),
        View::EmptyFolders => ("view-empty-folders", "Empty folders"),
    }
}

pub fn what(what: What) -> &'static str {
    match what {
        What::FilesAndFolders => "Files and folders",
        What::Files => "Files",
        What::Folders => "Folders",
        What::EmptyFiles => "Empty files",
        What::EmptyFolders => "Empty folders",
    }
}

pub fn at_least(bytes: u64) -> String {
    match bytes {
        0 => ANY.into(),
        n if n % (1 << 30) == 0 => format!("from {} GiB", n >> 30),
        n => format!("from {} MiB", n >> 20),
    }
}

pub fn age(age: Age) -> String {
    match age {
        Age::Any => "any time".into(),
        Age::Within { days: 1 } => "within a day".into(),
        Age::Within { days } => format!("within {days} days"),
        Age::NotFor { days: 180 } => "not for half a year".into(),
        Age::NotFor { days: 365 } => "not for a year".into(),
        Age::NotFor { days } if days % 365 == 0 => format!("not for {} years", days / 365),
        Age::NotFor { days } => format!("not for {days} days"),
    }
}

/// How much was found, of which `listed` are in sight.
pub fn found(what: What, order: (SortKey, bool), listed: u64, found: &Found) -> String {
    let (one, many) = match what {
        What::FilesAndFolders => ("file or folder", "files and folders"),
        What::Files => ("file", "files"),
        What::Folders => ("folder", "folders"),
        What::EmptyFiles => ("empty file", "empty files"),
        What::EmptyFolders => ("empty folder", "empty folders"),
    };
    let all = match found.count {
        0 => return "Nothing found".into(),
        1 => format!("1 {one}"),
        n => format!("{} {many}", count(n)),
    };
    let says = if listed == found.count {
        all
    } else {
        let first = match order {
            (SortKey::Allocated | SortKey::Logical, true) => "Largest",
            (SortKey::Allocated | SortKey::Logical, false) => "Smallest",
            (SortKey::Modified, true) => "Newest",
            (SortKey::Modified, false) => "Oldest",
            (SortKey::Name | SortKey::Files, _) => "First",
        };
        format!("{first} {} of {all}", count(listed))
    };
    match what {
        What::EmptyFiles | What::EmptyFolders => says,
        _ => format!("{says} · {} in all", size(found.allocated)),
    }
}

/// What the list doesn't tell by itself.
pub fn about_found(what: What, changed: Age, denied: usize, left_out: u64) -> Vec<String> {
    let mut lines = vec![match denied {
        0 => "This is what the Scan found. What changed since then is not in it.".into(),
        1 => "This is what the Scan found. 1 folder could not be opened, so what is in it \
             is missing."
            .into(),
        n => format!(
            "This is what the Scan found. {} folders could not be opened, so what is in them \
             is missing.",
            count(n as u64)
        ),
    }];
    if changed != Age::Any {
        lines.push(
            "The date is when the content was last modified. Opening a file doesn't change it, \
             and copies can keep an old date. So this doesn't tell whether you still use it."
                .into(),
        );
        if matches!(what, What::Folders | What::FilesAndFolders) {
            lines.push("A folder has the newest date of what is in it.".into());
        }
    }
    if matches!(what, What::EmptyFiles | What::EmptyFolders) {
        lines.push("Deleting these frees almost no space. Some programs need them.".into());
    } else {
        lines.push(
            "The total counts nothing twice: not what is in a folder that is listed too, and \
             not the further names of a file (hard links)."
                .into(),
        );
    }
    if what == What::EmptyFolders {
        lines.push("A folder with only empty folders in it is listed once.".into());
    }
    match left_out {
        0 => {}
        1 => lines.push("1 more is a Protected Path, and is left out.".into()),
        n => lines.push(format!(
            "{} more are Protected Paths, and are left out.",
            count(n)
        )),
    }
    lines
}

/// Why nothing may have been found.
pub fn why_nothing(what: What, text: &str, filtered: bool) -> Vec<String> {
    let mut lines = vec![
        match (text.trim().is_empty(), filtered) {
            (true, _) if what == What::EmptyFiles => "There are no empty files that fit.",
            (true, _) if what == What::EmptyFolders => "There are no empty folders that fit.",
            (true, _) => "Nothing fits what is chosen above.",
            (false, true) => "Nothing with such a name fits what is chosen above.",
            (false, false) => "Nothing on this Volume has such a name.",
        }
        .to_string(),
    ];
    if text.contains('\\') {
        lines.push("Only names are searched. Choose a folder under Where.".into());
    }
    lines
}

pub fn comparing_failed(e: &std::io::Error) -> String {
    format!("The files could not be compared: {e}")
}

pub const SEARCH_BROKE_OFF: &str = "The search stopped unexpectedly. Please try again.";

pub const SEARCH_IN: &str = "Search in";
pub const FILES_FROM: &str = "Files from";
pub const FIND_COPIES: &str = "Search for copies";
pub const SEARCH_AGAIN: &str = "Search again";
pub const COPIES_TABLE: &str = "Files that are there more than once";
pub const CAN_GO: &str = "Can go";
pub const TICK_ALL_BUT: &str = "Tick all but the suggested";
pub const UNTICK_ALL: &str = "Untick all";
pub const FILTER_COPIES: &str = "Filter by name or folder";
pub const TICK_COPIES_IN: &str = "Tick the copies in this folder:";
pub const TICK: &str = "Tick";
pub const UNTICK: &str = "Untick";
pub const FILES_YOU_HAVE_TWICE: &str = "Find files you have twice";
pub const IN_EXTRA_COPIES: &str = "in extra copies, at least";
pub const SO_NOTHING_BREAKS: &str = "So nothing breaks and nothing vanishes elsewhere.";
pub const ABOUT_SEARCH: &str = "Reads the files that have the same size as another, and finds those with the same contents. Nothing is changed or downloaded.";
pub const COUNTING_FILES: &str = "Working out how much there is to read…";
pub const NOTHING_TO_READ: &str = "No two files here have the same size, so there are no copies.";
pub const LEAVES_OUT: &str = "Places that are left out";
pub const NO_COPIES_ON_NETWORK: &str = "Copies on a network drive are not searched for: every file would have to be read over the network, and there is no Recycle Bin.";
pub const SCAN_FOR_COPIES: &str =
    "Files have been removed since this Scan. Scan again to search for copies.";
pub const NO_BIN: &str =
    "This drive has no Recycle Bin, so copies can be looked at here but not removed.";
pub const BIN_IS_OFF: &str = "The Recycle Bin is turned off for this drive, so copies can be looked at here but not removed.";
pub const SHARED_SPACE: &str = "Copies on this drive may share their space, so less may be freed.";
pub const NO_COPIES: &str = "No copies were found.";
pub const NO_COPIES_FIT: &str = "No name or folder fits the filter.";
pub const OTHER_CHOICES: &str = "The list is from a search with other choices.";
pub const ONE_COPY_STAYS: &str = "One copy always stays";
pub const ABOUT_COPIES_FOUND: &str = "What this means";

/// "1 copy" or "31 copies".
pub fn copies(n: usize) -> String {
    match n {
        1 => "1 copy".into(),
        n => format!("{} copies", count(n as u64)),
    }
}

pub fn groups(n: usize) -> String {
    match n {
        1 => "1 group".into(),
        n => format!("{} groups", count(n as u64)),
    }
}

fn files(n: u64) -> String {
    match n {
        1 => "1 file".into(),
        n => format!("{} files", count(n)),
    }
}

pub fn files_from(bytes: u64) -> String {
    size(bytes)
}

pub fn to_read(n: usize, bytes: u64) -> String {
    let (n, bytes) = (files(n as u64), size(bytes));
    format!("{n} with the size of another, {bytes} to read at most.")
}

/// Where no copies are looked for, and why.
pub fn left_out_place(place: Place) -> (&'static str, &'static str) {
    match place {
        Place::Cloud => (
            "Cloud folders",
            "Documents, Pictures and Desktop are among them if OneDrive backs them up. Removing a file there removes it everywhere.",
        ),
        Place::Protected => ("Protected Paths", "Space Hunter never cleans them."),
        Place::AppData => (
            "Data of apps",
            "Apps expect their own files where they put them.",
        ),
        Place::OtherUser => (
            "Folders of other users",
            "A copy that one person keeps is no help to another.",
        ),
        Place::Cleaned => ("What Clean up lists", "It can be removed there as a whole."),
        Place::Project => (
            "Projects under version control",
            "They need all of their files.",
        ),
        Place::Program => ("Programs", "They stop working when a file is missing."),
        Place::Library => ("Games", "They stop working, or download the file again."),
        Place::Backup => ("Backups", "They are copies on purpose."),
    }
}

pub fn left_out_size(folders: u64, bytes: u64) -> String {
    match folders {
        1 => format!("1 folder, {}", size(bytes)),
        n => format!("{} folders, {}", count(n), size(bytes)),
    }
}

pub fn found_copies(n: usize, gain: u64) -> String {
    match n {
        0 => NO_COPIES.into(),
        n => format!("{} · at least {} in extra copies", groups(n), size(gain)),
    }
}

pub fn could_not_read(n: u64) -> String {
    format!("{} could not be read", files(n))
}

pub fn unread(why: Unread, n: u64) -> String {
    let why = match why {
        Unread::InUse => "in use by another program".into(),
        Unread::AccessDenied => "no access".into(),
        Unread::Cloud => "kept by a cloud service".into(),
        Unread::Encrypted => "encrypted".into(),
        Unread::System => "part of Windows".into(),
        Unread::Changed => "changed since the Scan".into(),
        Unread::Gone => "no longer there".into(),
        Unread::Cancelled => "not reached".into(),
        Unread::Other(code) => format!("error {code}"),
    };
    format!("{}: {why}", files(n))
}

pub fn search_progress(s: &SearchState) -> String {
    let phase = search_phase(s.phase);
    if s.phase == Phase::Starting {
        return phase.into();
    }
    let (done, of) = (count(s.files), files(s.files_total));
    format!("{phase}: {done} of {of}, {}", bytes_compared(s))
}

pub fn search_phase(phase: Phase) -> &'static str {
    match phase {
        Phase::Starting => "Starting…",
        Phase::Samples => "Comparing parts of files",
        Phase::Whole => "Comparing whole files",
    }
}

pub fn bytes_compared(s: &SearchState) -> String {
    let (read, most) = (size(s.bytes), size(s.bytes_total));
    format!("{read} of at most {most}")
}

pub fn and_seconds(says: &str, seconds: u64) -> String {
    format!("{says}, {seconds} s")
}

/// Below the number of those that are done.
pub fn of_files(n: u64) -> String {
    format!("of {}", files(n))
}

/// For a screen reader, in place of one small page per copy.
pub fn copies_that_go(n: usize, go: usize) -> String {
    let stay = match n.saturating_sub(go) {
        0 => "none stays".into(),
        1 => "1 stays".into(),
        n => format!("{} stay", count(n as u64)),
    };
    match go {
        0 => stay,
        n => format!("{stay}, {}", so_many_go(n)),
    }
}

fn so_many_go(n: usize) -> String {
    match n {
        0 => "none goes".into(),
        1 => "1 goes".into(),
        n => format!("{} go", count(n as u64)),
    }
}

/// While it isn't known what goes.
pub fn copies_not_ticked(n: usize) -> String {
    format!("{} {NOT_TICKED}", count(n as u64))
}

/// A copy that something else in the Cleanup Plan takes along.
pub fn goes_with(what: &str) -> String {
    format!("Goes with {what}, which is in the Cleanup Plan")
}

/// The same with a rule that takes only what is old enough.
pub fn goes_if_old_enough(what: &str) -> String {
    format!("Goes with {what}, which is in the Cleanup Plan, if it is old enough for that")
}

pub const GOES_BY_ITSELF: &str = "Goes: it is in the Cleanup Plan by itself";
pub const COPY_IS_HELD_BACK: &str =
    "Stays, although it is ticked: the other copies are in the plan as well";
/// Why it can't be ticked.
pub const GOES_ALREADY: &str = "It goes already, with something else in the Cleanup Plan";

pub fn ticked_copies(n: usize, bytes: u64, bin: Option<u64>) -> String {
    let ticked = match n {
        0 => "Nothing is ticked".into(),
        n => format!("Ticked: {}, {}", copies(n), size(bytes)),
    };
    match bin {
        Some(free) => format!("{ticked} · the Recycle Bin can take {}", size(free)),
        None => ticked,
    }
}

pub fn too_much_for_bin(bytes: u64, free: u64) -> String {
    let (bytes, free) = (size(bytes), size(free));
    format!(
        "{bytes} are ticked, but the Recycle Bin can only take {free}. Untick some copies, or empty the bin."
    )
}

/// The button that ticks `n` more.
pub fn tick_all_but(n: usize) -> String {
    match n {
        0 => TICK_ALL_BUT.into(),
        n => format!("{TICK_ALL_BUT} ({})", count(n as u64)),
    }
}

/// How many copies a group has, and how many of them are ticked.
/// How many go is said if it is known and not the same as how many are ticked.
pub fn copies_of_group(n: usize, ticked: usize, go: Option<usize>) -> String {
    let says = match ticked {
        0 => copies(n),
        t => format!("{} · {} ticked", copies(n), count(t as u64)),
    };
    match go.filter(|&go| go != ticked) {
        Some(go) => format!("{says} · {}", so_many_go(go)),
        None => says,
    }
}

pub fn tick_copies(n: usize, of: usize) -> String {
    format!("Tick {} in {}", copies(n), groups(of))
}

pub fn suggested(why: Why) -> String {
    let why = match why {
        Why::HasToStay => return "Suggested to keep".into(),
        Why::NotInDownloads => "the others are in folders like Downloads",
        Why::NameWithoutCopyMark => "its name isn't that of a copy",
        Why::OlderChange => "it was changed first",
        Why::ShorterPath => "its path is the shortest",
        Why::First => "it comes first in the list",
    };
    format!("Suggested to keep: {why}")
}

fn why_it_stays(why: Stays) -> &'static str {
    match why {
        Stays::HardLinked => "it has another path (hard link)",
        Stays::MoreStreams => "more is stored with it than its contents",
        Stays::PathTooLong => "its path is too long for the Recycle Bin",
        Stays::UnsafeName => "its name can't be recycled safely",
    }
}

pub fn stays(why: Stays) -> String {
    format!("Stays: {}", why_it_stays(why))
}

pub fn cannot_tick(why: CannotTick) -> String {
    match why {
        CannotTick::LastCopy => ONE_COPY_STAYS.into(),
        CannotTick::HasToStay(why) => stays(why),
        CannotTick::NoCopy => "It is no longer in the list".into(),
    }
}

/// The same while it isn't known what stays and what goes.
pub fn cannot_tick_now(why: CannotTick) -> String {
    let why = match why {
        CannotTick::LastCopy => "the other copies are ticked",
        CannotTick::HasToStay(why) => why_it_stays(why),
        CannotTick::NoCopy => return cannot_tick(why),
    };
    format!("Can't be ticked: {why}")
}

/// For a screen reader.
pub fn nth_copy(nth: usize, of: usize) -> String {
    format!("copy {nth} of {of}")
}

pub fn in_folder(folder: &str) -> String {
    format!("in {folder}")
}

pub fn about_copies_found(unread_files: Vec<String>, shared: bool) -> Vec<String> {
    let mut lines = vec![
        "Files are listed together if their contents are the same. Names and dates may differ."
            .to_string(),
        "Right before a copy goes to the Recycle Bin, it is compared with one that stays, byte by byte."
            .into(),
    ];
    if shared {
        lines.push(SHARED_SPACE.into());
    }
    if !unread_files.is_empty() {
        lines.push(format!("Not compared: {}.", unread_files.join("; ")));
    }
    lines
}

pub fn about_copies(n: usize) -> String {
    format!(
        "{}, chosen in {PLACE_DUPLICATES}. Of each file, one copy stays.",
        copies(n)
    )
}

/// Why ticked copies are not in the plan.
pub fn held_back(n: usize) -> String {
    match n {
        1 => "1 copy stays, because the other copies are in the plan as well.".into(),
        n => format!(
            "{} copies stay, because the other copies are in the plan as well.",
            count(n as u64)
        ),
    }
}

pub fn stays_instead(path: &str) -> String {
    format!("Stays: {path}")
}

pub fn more_copies(more: usize, left: usize) -> String {
    let (more, left) = (count(more as u64), count(left as u64));
    format!("Show {more} more of {left}")
}

/// Why empty folders are not listed.
pub fn no_protection(e: &std::io::Error) -> String {
    format!("Which folders are protected could not be found out, so none are listed: {e}")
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

pub fn theme(theme: ThemeSetting) -> &'static str {
    match theme {
        ThemeSetting::System => "As Windows is set",
        ThemeSetting::Light => "Light",
        ThemeSetting::Dark => "Dark",
    }
}

pub fn custom_rules(n: usize) -> String {
    match n {
        0 => "None".into(),
        n => n.to_string(),
    }
}

pub fn protected_paths(n: usize) -> String {
    match n {
        0 => "None".into(),
        n => n.to_string(),
    }
}

pub const LOAD_BROKE_OFF: &str = "Reading the settings stopped unexpectedly.";

pub fn load_failed(e: &std::io::Error) -> String {
    format!("The settings could not be read: {e}")
}

pub fn create_failed(e: &std::io::Error) -> String {
    format!("The settings file could not be made: {e}")
}

pub fn open_failed(e: &std::io::Error) -> String {
    format!("It could not be opened: {e}")
}

pub fn version(v: &str) -> String {
    format!("{APP_NAME} {v}")
}

/// The button next to a path.
pub fn copy_of(what: &str) -> String {
    format!("{COPY}: {what}")
}

pub fn config_problem(p: &ConfigProblem) -> String {
    match p.line {
        Some(line) => format!("{CONFIG_FILE}, line {line}: {}", p.message),
        None => format!("{CONFIG_FILE}: {}", p.message),
    }
}

/// Where something is wrong, next to what it is.
pub fn line(n: usize) -> String {
    format!("Line {n}")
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
        PlanWarning::NeedsConfirmation { .. } => "Asks you again first".into(),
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
            "This needs administrator rights. Until then it won't run.".into()
        }
        PlanWarning::RecycleOverflow { bytes, .. } => {
            let bytes = size(*bytes);
            format!("{bytes} don't fit in the Recycle Bin any more, so this won't run.")
        }
        PlanWarning::RecycleDisabled { .. } => {
            "The Recycle Bin is off on this drive, so this won't run.".into()
        }
        PlanWarning::NeedsConfirmation { .. } => "You are asked again before this is done.".into(),
        PlanWarning::NotCancellable { .. } => "Once started, this can't be cancelled.".into(),
        PlanWarning::NeedsRestart { .. } => "This takes effect when Windows restarts.".into(),
    }
}

/// What a setting is set to.
pub fn value(value: &TunableValue) -> String {
    match value {
        TunableValue::MaxBytes(Some(n)) => format!("at most {}", size(*n)),
        TunableValue::FileSize(0) => "as small as it gets".into(),
        TunableValue::FileSize(n) => size(*n),
        TunableValue::Hibernation(_)
        | TunableValue::Pagefile(_)
        | TunableValue::MaxBytes(None)
        | TunableValue::Enabled(_) => value.to_string(),
    }
}

pub fn recommended(value: &str) -> String {
    format!("{value} (recommended)")
}

pub fn is_now(v: &TunableValue) -> String {
    format!("Now: {}", value(v))
}

pub fn will_be_again(v: &TunableValue) -> String {
    format!("Will be again: {}", value(v))
}

pub fn change(from: &TunableValue, to: &TunableValue) -> String {
    format!("{} → {}", value(from), value(to))
}

/// Whether a setting can be put back.
pub fn reversible(r: Reversible) -> &'static str {
    match r {
        Reversible::Yes => "This can be put back later.",
        Reversible::SettingOnly => {
            "The setting can be put back later, but not what is deleted because of it."
        }
        Reversible::NothingToRevert => "This only gives back empty space, so there is no way back.",
    }
}

/// When a setting gives its space back.
pub fn when(restart: bool) -> &'static str {
    if restart {
        "After a restart"
    } else {
        "At once"
    }
}

/// Below "Deleted for good": the copies of files that go, and the files and
/// folders of all else.
pub fn not_in_the_bin(copies: usize, places: usize, bytes: &str) -> String {
    let copies = match copies {
        0 => None,
        1 => Some("1 copy".to_string()),
        n => Some(format!("{} copies", count(n as u64))),
    };
    let places = match places {
        0 => None,
        1 => Some("1 place".to_string()),
        n => Some(self::places(&count(n as u64))),
    };
    let all: Vec<String> = copies.into_iter().chain(places).collect();
    format!(
        "{}  ·  {bytes}. This skips the Recycle Bin.",
        all.join(", ")
    )
}

/// Below "Empties the bin".
pub fn bin_is_emptied(bytes: &str) -> String {
    format!("{bytes}. What is in the bin can't be brought back.")
}

/// How much is freed so far, below its number.
pub fn unit_of_about(unit: &str, bytes: &str) -> String {
    format!("{unit} of about {bytes}")
}

/// How much a choice frees, and when.
pub fn frees(c: &Choice) -> String {
    let bytes = c.gain.map_or_else(|| UNKNOWN.into(), size);
    format!("{ESTIMATE}: {bytes}. {}.", when(c.restart))
}

/// What a choice costs, if it costs anything.
pub fn what_is_lost(c: &Choice) -> Option<String> {
    (!c.loses.is_empty()).then(|| format!("What is lost: {}.", losses(&c.loses)))
}

fn losses(loses: &[Loss]) -> String {
    let loses: Vec<String> = loses.iter().map(Loss::to_string).collect();
    loses.join("; ")
}

pub fn blocked(why: &Blocked) -> String {
    format!("Can't be changed: {why}")
}

pub fn no_reverts(why: &str) -> String {
    format!("Earlier changes can't be put back: {why}")
}

pub fn was_before(v: &TunableValue, changed: bool) -> String {
    let v = value(v);
    if changed {
        format!("Before Space Hunter changed it: {v}. Something else has changed it since.")
    } else {
        format!("Before Space Hunter changed it: {v}.")
    }
}

pub fn revert_title(name: &str) -> String {
    format!("Put back: {name}")
}

pub fn revert_anyway(now: &TunableValue) -> String {
    format!(
        "Something else has set it to \"{}\" since. Undo that too.",
        value(now)
    )
}

pub fn reverted(now: &TunableValue) -> String {
    format!("It is back to: {}.", value(now))
}

pub fn revert_failed(e: &RevertError) -> String {
    match e {
        RevertError::ChangedSince(now) => format!(
            "Not put back: something else has set it to \"{}\" in the meantime.",
            value(now)
        ),
        RevertError::Loses(loses) => {
            format!(
                "Not put back yet, because of what would be lost: {}.",
                losses(loses)
            )
        }
        RevertError::Log(_)
        | RevertError::NothingToRevert
        | RevertError::Blocked(_)
        | RevertError::Failed(_) => format!("Not put back: {e}"),
    }
}

pub fn review_title(volume: &str) -> String {
    format!("Last look before cleaning {volume}")
}

/// An estimate.
pub fn about_size(bytes: &str) -> String {
    format!("about {bytes}")
}

pub fn places(n: &str) -> String {
    format!("{n} places")
}

/// What the user agrees to.
pub fn confirm(loses: &[Loss], is_setting: bool) -> String {
    match (loses.is_empty(), is_setting) {
        (true, true) => return "Change this Windows setting.".into(),
        (true, false) => return "Delete this for good. It can't be brought back.".into(),
        (false, _) => {}
    }
    format!("Go ahead. What is lost: {}.", losses(loses))
}

pub fn left_out_of_plan(name: &str, why: &PlanError) -> String {
    format!("Won't be cleaned: {name} ({})", refused(why))
}

/// With the name of one of the `n`, to look for in the list.
pub fn must_be_solved(name: &str, n: usize) -> String {
    match n {
        1 => format!("{name} can't run. Solve it or take it out."),
        n => format!(
            "{name} and {} more can't run. Solve them or take them out.",
            n - 1
        ),
    }
}

pub fn must_be_confirmed(name: &str, n: usize) -> String {
    match n {
        1 => format!("{name} still has to be confirmed."),
        n => format!("{name} and {} more still have to be confirmed.", n - 1),
    }
}

/// A heading, and how many are under it.
pub fn with_number(what: &str, n: usize) -> String {
    format!("{what} ({n})")
}

pub fn step(at: usize, of: usize) -> String {
    format!("Step {at} of {of}")
}

pub fn cleaning_item(name: &str) -> String {
    format!("Now: {name}")
}

pub fn run_progress(files: &str, bytes: &str, seconds: u64) -> String {
    let files = match files {
        "1" => "1 file".into(),
        n => format!("{n} files"),
    };
    format!("{files}, {bytes} freed, {seconds} s")
}

pub fn comparing(bytes: &str) -> String {
    format!("Comparing with the copy that stays: {bytes}")
}

pub fn run_failed(e: &CleanupError) -> String {
    format!("Nothing was cleaned: {e}")
}

pub fn log_failed(e: &std::io::Error) -> String {
    format!("Could not open the log: {e}")
}

pub fn log_broke(why: &str) -> String {
    format!("The log could not be written to the end ({why}). No item was started after that.")
}

pub fn unverified(bytes: &str) -> String {
    format!("{bytes} did not show up in the Recycle Bin and may have been deleted for good.")
}

pub fn item_status(status: &ItemStatus) -> String {
    match status {
        ItemStatus::Done => "Done".into(),
        ItemStatus::Partial => "Done in part".into(),
        ItemStatus::NotRun(w) => format!("Not run: {}", warning_note(w)),
        ItemStatus::NotStarted => "Not started".into(),
        ItemStatus::Failed(why) => format!("Failed: {why}"),
        ItemStatus::Cancelled => "Cancelled part-way".into(),
    }
}

pub fn freed(bytes: &str) -> String {
    format!("{bytes} freed")
}

pub fn sent_to_bin(bytes: &str) -> String {
    format!("{bytes} in the Recycle Bin")
}

pub fn skipped(n: &str) -> String {
    format!("{n} skipped")
}

pub fn more_skipped(n: &str) -> String {
    format!("and {n} more skipped")
}

pub fn skip_reason(reason: &SkipReason) -> String {
    match reason {
        SkipReason::Locked => "In use by a program".into(),
        SkipReason::AccessDenied => "Access denied".into(),
        SkipReason::Protected => "Protected".into(),
        SkipReason::Cloud => "Only in the cloud".into(),
        SkipReason::Changed => "Changed since the Scan".into(),
        SkipReason::TooLong => "Its path is too long for the Recycle Bin".into(),
        SkipReason::WouldNotFitInBin => "Too big for the Recycle Bin".into(),
        SkipReason::UnsafeName => "Its name can't be recycled safely".into(),
        SkipReason::LastCopy => "No other copy with the same contents was found".into(),
        SkipReason::Other(code) => format!("Windows error {code}"),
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

pub fn taken_out(name: &str) -> String {
    format!("Taken out: {name}")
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

/// Files with what is on screen.
pub const EXPORT: &str = "Export";
pub const VOLUME: &str = "Volume";
pub const SCANNED: &str = "Scanned";
pub const ROWS: &str = "Rows";
pub const SEARCHED_FOR: &str = "Searched for";
pub const EXPORT_BROKE_OFF: &str = "Saving stopped unexpectedly. No file was saved.";
pub const EXPORT_STOPPED: &str = "Stopped. Nothing is left of the file.";
pub const EXPORT_IN_USE: &str =
    "Another program has this file open, so it can't be replaced. Close it there first.";
pub const EXPORT_SYNCED: &str =
    "This folder is synced by a cloud service. The names in the file will leave this PC.";
pub const EXPORT_MORE: &str = "Export…";
pub const EXPORT_TIP: &str = "Save these rows as a file (Ctrl+S)";
/// Of the two kinds of file.
pub const EXPORT_AS: &str = "Kind of file";
pub const AS_CSV: &str = "Spreadsheet (CSV)";
pub const AS_HTML: &str = "Page to read or print (HTML)";
pub const ABOUT_CSV: &str = "For Excel and other programs";
pub const ABOUT_HTML: &str = "Works offline and loads nothing";
/// Of the first rows, before they are saved.
pub const PREVIEW: &str = "Preview: how the file begins";
pub const ONLY_FOLDERS: &str = "Folders";
pub const FOLDERS_AND_FILES: &str = "Folders and files";
pub const LEVELS: &str = "Levels";
pub const BETWEEN_COLUMNS: &str = "Between columns";
pub const SAVE_AS: &str = "Save as…";
pub const SAVE_ANYWAY: &str = "Save here anyway";
pub const OTHER_FOLDER: &str = "Choose another folder";
pub const REPLACE: &str = "Replace";
pub const STOP: &str = "Stop";
pub const SAVED: &str = "Saved";
pub const EXPORT_AGAIN: &str = "Save another file";
pub const DIALOG_BROKE_OFF: &str = "Windows closed the dialog unexpectedly. No file was saved.";
/// Each folder has a row, and so has what is in it (R122).
pub const ADD_UP_LEVEL: &str = "The size of a folder includes everything in it. To add up sizes, \
     keep the rows of one Level.";
pub const ADD_UP_FILES: &str = "The size of a folder includes everything in it. To add up sizes, \
     keep the rows of Kind \"File\".";
pub const ADD_UP_FOUND: &str = "The total on the page Find counts nothing twice. The column of \
     sizes does, when a folder and something in it were both found.";
pub const ADD_UP_CHANGES: &str = "The change of a folder includes everything in it, so the rows \
     don't add up to the whole change.";
/// What a file gives away (R126).
pub const FILE_LISTS_NAMES: &str = "This file lists names of folders and files.";
pub const FILE_LISTS_NAMES_OF_ALL: &str = "This file lists names of folders and files, also those \
     of other people who use this PC.";
pub const DIALOG_OF_OTHER_ACCOUNT: &str = "Space Hunter runs under another account, so the dialog \
     starts in the folders of that account. Mapped drives may be missing there.";
pub const MAPPED_DRIVES_MISSING: &str =
    "Space Hunter runs as administrator, so mapped drives may be missing in the dialog.";
pub const TOO_MANY_FOLDERS_FOR_EXCEL: &str = "Excel shows only the first 1,048,575 of them. \
     Choose fewer levels, or folders only.";
pub const TOO_MANY_FOR_EXCEL: &str = "Excel shows only the first 1,048,575 of them.";
pub const NOT_IN_THE_SCAN: &str =
    "This file was made after the Scan, so the sizes don't include it.";
pub const EXPORT_REPLACE: &str = "There is a file with this name already. Replace it?";
pub const HTML_CUT_OFF: &str =
    "There are more rows, which are not in this page. A CSV file has all of them.";
pub const FOLDER_SIZES: &str = "The size of a folder includes everything in it.";

/// The headings of an exported file, and the words in it. Scripts rely on
/// them: later versions add columns at the end only.
pub fn export_words(format: Format) -> Words {
    let bytes = |name: &str| match format {
        Format::Csv => format!("{name} (bytes)"),
        // Sizes have their units there.
        Format::Html => name.to_string(),
    };
    Words {
        path: "Path".into(),
        kind: "Kind".into(),
        level: "Level".into(),
        allocated: bytes("Allocated Size"),
        logical: bytes("Logical Size"),
        files: FILES.into(),
        modified: "Modified (local time)".into(),
        notes: "Notes".into(),
        state: "State".into(),
        change: bytes("Change"),
        now: bytes("Now"),
        before: bytes("Before"),
        not_compared: bytes("Not compared"),
        extension: "Extension".into(),
        folder: "Folder".into(),
        file: "File".into(),
        further_link: "Further hard link, counted elsewhere".into(),
        no_access: MARK_NO_ACCESS.0.into(),
        link: MARK_LINK.0.into(),
        cloud: "Cloud".into(),
        compressed: "Compressed".into(),
        changed: "Changed".into(),
        new: NOTE_NEW.into(),
        new_or_was_small: NOTE_NEW_OR_SMALL.into(),
        gone: NOTE_GONE.into(),
        link_moved: "Hard link, counted at another path now".into(),
        is_not_compared: NOTE_NOT_COMPARED.0.into(),
        smaller_changes: SMALLER_CHANGES.into(),
        no_extension: "(none)".into(),
        smaller_entry: "1 smaller entry".into(),
        smaller_entries: "{n} smaller entries".into(),
        kinds: FileKind::ALL.map(|k| kind(k).into()),
    }
}

pub fn export_title(subject: &Subject, folder: &str) -> String {
    match subject {
        Subject::Folders { .. } => folder.into(),
        Subject::Found(_) => format!("Found in {folder}"),
        Subject::Growth { .. } => format!("What grew on {folder}"),
        Subject::Kinds { .. } => format!("Kinds of files in {folder}"),
    }
}

pub fn which_rows(which: Which, levels: Option<u16>) -> String {
    let what = match which {
        Which::Folders => "Folders",
        Which::FoldersAndFiles => "Folders and files",
    };
    match levels {
        None => format!("{what}, all levels"),
        Some(1) => format!("{what}, 1 level"),
        Some(n) => format!("{what}, {n} levels"),
    }
}

/// What was looked for, in one line.
pub fn wanted(w: &Wanted) -> String {
    let mut parts = vec![what(w.what).to_string()];
    if !w.text.trim().is_empty() {
        parts.push(format!("name: {}", w.text.trim()));
    }
    if let Some(k) = w.kind {
        parts.push(kind(k).into());
    }
    if w.at_least > 0 {
        parts.push(at_least(w.at_least));
    }
    if w.changed != Age::Any {
        parts.push(format!("modified {}", age(w.changed)));
    }
    parts.join(", ")
}

/// Such as `2026-12-23 14:05 (UTC+01:00)`.
pub fn time_with_zone(date: &str, offset: i32) -> String {
    let (hours, minutes) = (offset.abs() / 60, offset.abs() % 60);
    let sign = if offset < 0 { '-' } else { '+' };
    format!("{date} (UTC{sign}{hours:02}:{minutes:02})")
}

pub fn levels(levels: Option<u16>) -> String {
    levels.map_or_else(|| "All".into(), |n| n.to_string())
}

/// `usual` is the one that Windows is set to, and that Excel expects.
pub fn separator(separator: Separator, usual: bool) -> String {
    let name = match separator {
        Separator::Comma => "Comma",
        Separator::Semicolon => "Semicolon",
        Separator::Tab => "Tab",
    };
    match usual {
        true => format!("{name}, as Windows is set"),
        false => name.into(),
    }
}

fn rows(n: u64) -> String {
    match n {
        1 => "1 row".into(),
        n => format!("{} rows", count(n)),
    }
}

/// How many of all rows get into the file, and about how large that is.
pub fn rows_to_export(n: u64, all: u64, bytes: u64) -> String {
    let what = match n == all {
        true => rows(n),
        false => format!("{} of {}", count(n), rows(all)),
    };
    format!("{what}, about {}", size(bytes))
}

pub fn rows_written(done: u64, all: Option<u64>) -> String {
    match all {
        Some(all) => format!("{} of {} saved", count(done.min(all)), rows(all)),
        None => format!("{} saved", rows(done)),
    }
}

pub fn rows_and_size(n: u64, bytes: &str) -> String {
    format!("{}, {bytes}", rows(n))
}

pub fn dialog_failed(e: &dyn std::fmt::Display) -> String {
    format!("Windows could not open the dialog for saving: {e}")
}

/// Why no file was saved. Not for what the app asks about.
pub fn not_exported(e: &PlaceError) -> String {
    match e {
        PlaceError::Exists => EXPORT_REPLACE.into(),
        PlaceError::InUse => EXPORT_IN_USE.into(),
        PlaceError::IsALink { real } => format!(
            "This folder is a link, or is below one. As administrator, Space Hunter saves only \
             to a real folder, which is {}",
            display_name(&real.as_os_str().encode_wide().collect::<Vec<_>>())
        ),
        PlaceError::LittleSpace { needs } => format!(
            "There is too little free space for this file. It takes about {}, and twice that \
             should be free.",
            size(*needs)
        ),
        PlaceError::Io(e) => export_failed(e),
    }
}

pub fn export_failed(e: &std::io::Error) -> String {
    format!("The file could not be saved: {e}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_unit_of_what_is_used_is_never_left_out() {
        let lines = |used, total| {
            let (above, number, below) = used_in_lines(used, total);
            [above, number, below]
        };
        const TENTH: u64 = (1 << 30) / 10;
        assert_eq!(
            lines(482 << 30, 931 << 30),
            ["Used", "482.0", "of 931.0 GiB"]
        );
        assert_eq!(
            lines(40 << 20, 58 << 30),
            ["MiB used", "40.0", "of 58.0 GiB"]
        );
        // From 1000 on without tenths, never rounded up.
        assert_eq!(
            lines(10_000 * TENTH + 9, 2 << 40),
            ["GiB used", "999.9", "of 2.0 TiB"]
        );
        assert_eq!(
            lines(1000 << 30, (1 << 40) - 1),
            ["Used", "1000", "of 1023 GiB"]
        );
        assert_eq!(lines(0, 58 << 30), ["B used", "0", "of 58.0 GiB"]);
    }

    #[test]
    fn marks_are_taken_out_of_the_notes() {
        for (line, shown) in [
            (
                "- *Find* looks, and *What grew* too.",
                "- Find looks, and What grew too.",
            ),
            (
                "**It deletes files**, `C:` too.",
                "It deletes files, C: too.",
            ),
            ("Search for *.iso or *.zip", "Search for *.iso or *.zip"),
            ("2 * 3 * 4", "2 * 3 * 4"),
            ("### New", "New"),
            ("*", "*"),
        ] {
            assert_eq!(notes(&format!("{line}\n\n")), [shown]);
        }
    }
}
