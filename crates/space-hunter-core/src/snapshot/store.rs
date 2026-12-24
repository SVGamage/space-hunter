//! The folder with the Snapshots. Windows only.
//!
//! The user controls it, and the app may run as administrator. So a file is
//! only touched if its name is one that this module gives, no link is ever
//! followed, and while files are written or deleted the folder is held in
//! place: it can neither be moved nor become a link.

use std::fs::{self, File, OpenOptions};
use std::io::{self, Read};
use std::os::windows::ffi::OsStrExt;
use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::time::Duration;

use windows_sys::Win32::Storage::FileSystem::{
    FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_OPEN_REPARSE_POINT,
};

use super::format::MAX_FILE;
use super::{Snapshot, SnapshotError, SnapshotInfo, read_info, to_drop};
use crate::cleanup::format_timestamp;
use crate::cleanup::path::eq_ignore_case;
use crate::fs::{Handle, final_path, hold_dir, pin_dir};
use crate::system::{free_bytes, now_filetime};

const EXTENSION: &str = ".snapshot";
/// Nothing is saved when less than this would be free (R54).
const MIN_FREE: u64 = 1 << 30;
/// Half-written files older than this were left by a crash.
const LEFTOVER: Duration = Duration::from_secs(24 * 60 * 60);

/// A Snapshot in the folder.
#[derive(Clone, Eq, PartialEq, Debug)]
pub struct Saved {
    pub file: PathBuf,
    /// Size of the file.
    pub bytes: u64,
    pub info: SnapshotInfo,
}

#[derive(Debug)]
pub enum SaveError {
    /// Less than 1 GiB is free where the Snapshots are.
    LittleSpace,
    Io(io::Error),
}

impl std::fmt::Display for SaveError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::LittleSpace => f.write_str("less than 1 GiB is free"),
            Self::Io(e) => write!(f, "I/O error: {e}"),
        }
    }
}

impl std::error::Error for SaveError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::LittleSpace => None,
            Self::Io(e) => Some(e),
        }
    }
}

impl From<io::Error> for SaveError {
    fn from(e: io::Error) -> Self {
        Self::Io(e)
    }
}

/// What [`Store::delete_all`] did.
#[derive(Copy, Clone, Default, Eq, PartialEq, Debug)]
pub struct Deleted {
    pub files: usize,
    pub bytes: u64,
    /// Files that are still there.
    pub failed: usize,
}

pub struct Store {
    dir: PathBuf,
}

/// Keeps the folder where it is.
struct Held {
    _pin: Handle,
    _dir: Handle,
}

impl Store {
    /// The Snapshots in `dir`, usually from `config::snapshot_dir`. The
    /// folder is made with the first Snapshot.
    pub fn new(dir: impl Into<PathBuf>) -> Self {
        Store { dir: dir.into() }
    }

    /// All readable Snapshots, newest first. Damaged ones and those of a
    /// newer version are left out.
    pub fn list(&self) -> io::Result<Vec<Saved>> {
        let mut list = Vec::new();
        for file in self.files(is_own)? {
            let Ok((mut from, bytes)) = open(&file) else {
                continue;
            };
            if let Ok(info) = read_info(&mut from) {
                list.push(Saved { file, bytes, info });
            }
        }
        list.sort_by_key(|s| std::cmp::Reverse(s.info.taken));
        Ok(list)
    }

    pub fn load(&self, saved: &Saved) -> Result<Snapshot, SnapshotError> {
        let (file, len) = open(&saved.file).map_err(SnapshotError::Io)?;
        let most = MAX_FILE as u64;
        if len > most {
            return Err(SnapshotError::TooBig);
        }
        let mut bytes = Vec::new();
        file.take(most + 1)
            .read_to_end(&mut bytes)
            .map_err(SnapshotError::Io)?;
        Snapshot::read(&bytes)
    }

    /// Saves it, and then deletes those of the same Volume that are no
    /// longer needed ([`to_drop`]).
    pub fn save(&self, snapshot: &Snapshot) -> Result<(), SaveError> {
        fs::create_dir_all(&self.dir)?;
        let free = free_bytes(&self.dir.to_string_lossy())?;
        self.save_at(snapshot, free, now_filetime())
    }

    fn save_at(&self, snapshot: &Snapshot, free: u64, now: i64) -> Result<(), SaveError> {
        if free < MIN_FREE {
            return Err(SaveError::LittleSpace);
        }
        let _held = self.hold()?;
        self.remove_leftovers();
        let name = file_name(&snapshot.info);
        let to = self.dir.join(&name);
        let tmp = self.dir.join(format!("{name}.{}.tmp", std::process::id()));
        // From an earlier process with this id.
        let _ = fs::remove_file(&tmp);
        let written = File::create_new(&tmp)
            .and_then(|mut f| {
                snapshot.write(&mut f)?;
                f.sync_all()
            })
            .and_then(|()| fs::rename(&tmp, &to));
        if let Err(e) = written {
            let _ = fs::remove_file(&tmp);
            return Err(e.into());
        }
        // The new one is safe. What can't be deleted now goes next time.
        let mut same = self.list()?;
        same.retain(|s| s.info.volume == snapshot.info.volume);
        let taken: Vec<i64> = same.iter().map(|s| s.info.taken).collect();
        for i in to_drop(&taken, now) {
            let _ = fs::remove_file(&same[i].file);
        }
        Ok(())
    }

    /// Deletes every Snapshot, readable or not, and nothing else.
    pub fn delete_all(&self) -> io::Result<Deleted> {
        let mut done = Deleted::default();
        match fs::symlink_metadata(&self.dir) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(done),
            _ => {}
        }
        let _held = self.hold()?;
        for file in self.files(|name| is_own(name) || is_half_written(name))? {
            let bytes = fs::symlink_metadata(&file).map_or(0, |m| m.len());
            match fs::remove_file(&file) {
                Ok(()) => {
                    done.files += 1;
                    done.bytes += bytes;
                }
                Err(e) if e.kind() == io::ErrorKind::NotFound => {}
                Err(_) => done.failed += 1,
            }
        }
        Ok(done)
    }

    /// The regular files directly in the folder whose name `fits`.
    fn files(&self, fits: impl Fn(&str) -> bool) -> io::Result<Vec<PathBuf>> {
        match fs::symlink_metadata(&self.dir) {
            Ok(m) if m.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 => {
                return Err(is_a_link());
            }
            Ok(_) => {}
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(e) => return Err(e),
        }
        let mut files = Vec::new();
        for entry in fs::read_dir(&self.dir)? {
            let entry = entry?;
            let own = entry.file_name().to_str().is_some_and(&fits);
            if own && entry.file_type().is_ok_and(|t| t.is_file()) {
                files.push(entry.path());
            }
        }
        Ok(files)
    }

    fn hold(&self) -> io::Result<Held> {
        let wide: Vec<u16> = self.dir.as_os_str().encode_wide().collect();
        // Opens a link itself, so a link has its own path here, ...
        let dir = hold_dir(&wide)?;
        // ... while a file made through it has that of the target.
        let (pin, name) = pin_dir(&wide)?;
        let mut expected = final_path(&dir)?;
        let last = name.iter().rposition(|&u| u == u16::from(b'\\'));
        expected.extend_from_slice(&name[last.unwrap_or(0)..]);
        if !eq_ignore_case(&final_path(&pin)?, &expected) {
            return Err(is_a_link());
        }
        Ok(Held {
            _pin: pin,
            _dir: dir,
        })
    }

    fn remove_leftovers(&self) {
        for file in self.files(is_half_written).unwrap_or_default() {
            let age = fs::symlink_metadata(&file)
                .and_then(|m| m.modified())
                .map(|t| t.elapsed().unwrap_or_default());
            if age.is_ok_and(|a| a > LEFTOVER) {
                let _ = fs::remove_file(&file);
            }
        }
    }
}

fn is_a_link() -> io::Error {
    io::Error::other("the folder of the Snapshots is a link")
}

/// Opens a regular file, never what a link leads to, and gives its size.
fn open(file: &Path) -> io::Result<(File, u64)> {
    let from = OpenOptions::new()
        .read(true)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(file)?;
    let meta = from.metadata()?;
    if !meta.is_file() {
        return Err(io::Error::other("not a regular file"));
    }
    Ok((from, meta.len()))
}

/// `1A2B3C4D-20261223-140559-042.snapshot`: serial number and time in UTC.
fn file_name(info: &SnapshotInfo) -> String {
    // `2026-12-23T14:05:59Z`
    let time: String = format_timestamp(info.taken)
        .chars()
        .filter(char::is_ascii_digit)
        .collect();
    let (day, clock) = time.split_at(time.len() - 6);
    let millis = info.taken.rem_euclid(10_000_000) / 10_000;
    let serial = info.volume.serial;
    format!("{serial:08X}-{day}-{clock}-{millis:03}{EXTENSION}")
}

/// Whether this module gives such names. What a file is, its header says.
fn is_own(name: &str) -> bool {
    let Some(stem) = name.strip_suffix(EXTENSION) else {
        return false;
    };
    let parts: Vec<&str> = stem.split('-').collect();
    let digits = |s: &str, n| s.len() == n && s.bytes().all(|b| b.is_ascii_digit());
    matches!(parts[..], [serial, day, clock, millis]
        if serial.len() == 8
            && serial.bytes().all(|b| matches!(b, b'0'..=b'9' | b'A'..=b'F'))
            && digits(day, 8)
            && digits(clock, 6)
            && digits(millis, 3))
}

fn is_half_written(name: &str) -> bool {
    name.strip_suffix(".tmp")
        .and_then(|n| n.rsplit_once('.'))
        .is_some_and(|(own, id)| {
            is_own(own) && !id.is_empty() && id.bytes().all(|b| b.is_ascii_digit())
        })
}

#[cfg(test)]
mod tests {
    use super::super::testing::*;
    use super::super::thin::DAY;
    use super::*;
    use crate::cleanup::delete::tests::Fixture;
    use crate::snapshot::VolumeId;
    use crate::view::testing::tree;

    const PLENTY: u64 = MIN_FREE;
    /// 2026-12-23T23:45:10.042Z
    const NOW: i64 = (1_798_069_510 + 11_644_473_600) * 10_000_000 + 420_000;

    fn taken(days_ago: i64) -> Snapshot {
        let mut s = snapshot(&tree(&[("a\\big", 5 * MIB)]));
        s.info.taken = NOW - days_ago * DAY;
        s
    }

    fn ages(store: &Store) -> Vec<i64> {
        let list = store.list().unwrap();
        list.iter().map(|s| (NOW - s.info.taken) / DAY).collect()
    }

    fn names(dir: &Path) -> Vec<String> {
        let mut names: Vec<String> = fs::read_dir(dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .collect();
        names.sort();
        names
    }

    #[test]
    fn save_then_list_then_load() {
        let f = Fixture::new("snap-save");
        let dir = f.path("not yet\\there");
        let store = Store::new(&dir);
        assert_eq!(store.list().unwrap(), []);
        assert!(!dir.exists(), "looking makes no folder");
        // The folder is made, and there is room on a PC that builds this.
        let s = taken(0);
        store.save(&s).unwrap();
        let [saved] = &store.list().unwrap()[..] else {
            panic!("one expected");
        };
        assert_eq!(saved.info, s.info);
        assert_eq!(saved.bytes, fs::metadata(&saved.file).unwrap().len());
        assert_eq!(store.load(saved).unwrap(), s);
        // Nothing else stays behind.
        assert_eq!(names(&dir), ["1234ABCD-20261223-234510-042.snapshot"]);
    }

    #[test]
    fn volumes_are_kept_apart() {
        let f = Fixture::new("snap-apart");
        let store = Store::new(f.path("s"));
        fs::create_dir(f.path("s")).unwrap();
        let mut fat = taken(3);
        fat.info.volume.file_system = "exFAT".into();
        let mut other = taken(3);
        other.info.volume.serial = 7;
        other.info.taken += 1;
        for s in [&fat, &other] {
            store.save_at(s, PLENTY, NOW).unwrap();
        }
        // One Volume's own are thinned: of 5, 4 and 2 days only the oldest
        // and the newest stay.
        for days in [5, 4, 2] {
            store.save_at(&taken(days), PLENTY, NOW).unwrap();
        }
        let list = store.list().unwrap();
        let of = |v: &VolumeId| list.iter().filter(|s| s.info.volume == *v).count();
        assert_eq!(of(&fat.info.volume), 1);
        assert_eq!(of(&other.info.volume), 1);
        assert_eq!(of(&taken(0).info.volume), 2);
        assert!(list.is_sorted_by_key(|s| std::cmp::Reverse(s.info.taken)));
    }

    #[test]
    fn little_space_saves_nothing() {
        let f = Fixture::new("snap-space");
        let dir = f.mkdir("s");
        let store = Store::new(&dir);
        let e = store.save_at(&taken(0), MIN_FREE - 1, NOW);
        assert!(matches!(e, Err(SaveError::LittleSpace)));
        assert!(names(&dir).is_empty());
    }

    #[test]
    fn a_damaged_file_is_not_listed() {
        let f = Fixture::new("snap-bad");
        let dir = f.mkdir("s");
        let store = Store::new(&dir);
        for days in [0, 3, 20] {
            store.save_at(&taken(days), PLENTY, NOW).unwrap();
        }
        let list = store.list().unwrap();
        fs::write(&list[0].file, b"no").unwrap();
        assert_eq!(ages(&store), [3, 20]);
        // Damage further back shows when it is loaded.
        let mut bytes = fs::read(&list[1].file).unwrap();
        let last = bytes.len() - 1;
        bytes[last] ^= 1;
        fs::write(&list[1].file, bytes).unwrap();
        assert_eq!(ages(&store), [3, 20]);
        let e = store.load(&list[1]);
        assert!(matches!(e, Err(SnapshotError::Damaged)), "{e:?}");
        assert!(store.load(&list[2]).is_ok());
        fs::remove_file(&list[2].file).unwrap();
        assert!(matches!(store.load(&list[2]), Err(SnapshotError::Io(_))));
    }

    #[test]
    fn only_own_files_are_deleted() {
        let mut f = Fixture::new("snap-own");
        let dir = f.mkdir("s");
        let store = Store::new(&dir);
        for days in [6, 5] {
            store.save_at(&taken(days), PLENTY, NOW).unwrap();
        }
        let own = store.list().unwrap()[1].file.clone();
        let whole = fs::read(&own).unwrap();

        // The right content under other names, and other things under right
        // ones.
        let strangers = [
            "copy of 1234ABCD-20201223-234510-042.snapshot",
            "1234ABCD-20201223-234510-042.snapshot.bak",
            "1234abcd-20201223-234510-042.snapshot",
            "1234ABCD-20201223-234510.snapshot",
            "notes.txt",
            "x.tmp",
            "1234ABCD-20201223-234510-042.snapshot.x.tmp",
        ];
        for name in strangers {
            fs::write(dir.join(name), &whole).unwrap();
        }
        let folder = "1234ABCD-20201223-234510-043.snapshot";
        fs::create_dir(dir.join(folder)).unwrap();
        let link = "1234ABCD-20201223-234510-044.snapshot";
        let target = f.mkdir("elsewhere");
        fs::write(target.join("f"), b"x").unwrap();
        assert!(f.mklink("/J", &format!("s\\{link}"), &target));
        // A newer version, and one that is damaged: nobody can tell whose.
        let newer = "1234ABCD-20201223-234510-045.snapshot";
        let mut bytes = whole.clone();
        bytes[8] = 9;
        fs::write(dir.join(newer), &bytes).unwrap();
        let damaged = "1234ABCD-20201223-234510-046.snapshot";
        fs::write(dir.join(damaged), &whole[..9]).unwrap();

        // Thinning takes the one from 5 days ago only.
        store.save_at(&taken(0), PLENTY, NOW).unwrap();
        assert_eq!(ages(&store), [0, 6]);
        let left = names(&dir);
        for name in strangers.iter().chain(&[folder, link, newer, damaged]) {
            assert!(left.iter().any(|l| l == name), "{name}");
        }

        let done = store.delete_all().unwrap();
        assert_eq!((done.files, done.failed), (4, 0));
        assert!(done.bytes > 2 * whole.len() as u64);
        let mut expected: Vec<&str> = strangers.to_vec();
        expected.extend([folder, link]);
        expected.sort_unstable();
        assert_eq!(names(&dir), expected);
        assert!(target.join("f").exists());
        assert_eq!(store.delete_all().unwrap(), Deleted::default());
    }

    #[test]
    fn a_folder_that_is_a_link_is_refused() {
        let mut f = Fixture::new("snap-link");
        let real = f.mkdir("real");
        Store::new(&real).save_at(&taken(3), PLENTY, NOW).unwrap();
        let before = names(&real);
        assert!(f.mklink("/J", "s", &real));
        let store = Store::new(f.path("s"));
        assert!(store.list().is_err());
        assert!(store.save_at(&taken(0), PLENTY, NOW).is_err());
        assert!(store.save(&taken(0)).is_err());
        assert!(store.delete_all().is_err());
        assert_eq!(names(&real), before);
        // A link further up is the user's own choice, such as a profile that
        // was moved to another drive.
        assert!(f.mklink("/J", "up", &f.path("")));
        let store = Store::new(f.path("up\\real"));
        store.save_at(&taken(0), PLENTY, NOW).unwrap();
        assert_eq!(ages(&store), [0, 3]);
    }

    #[test]
    fn a_failed_save_leaves_the_old_ones() {
        let f = Fixture::new("snap-fail");
        let dir = f.mkdir("s");
        let store = Store::new(&dir);
        store.save_at(&taken(3), PLENTY, NOW).unwrap();
        // Something else has the name already.
        let s = taken(0);
        let blocked = dir.join(file_name(&s.info));
        fs::create_dir(&blocked).unwrap();
        assert!(store.save_at(&s, PLENTY, NOW).is_err());
        assert_eq!(ages(&store), [3]);
        assert_eq!(names(&dir).len(), 2, "no half-written file");
    }

    #[test]
    fn leftovers_of_a_crash_go_after_a_day() {
        let f = Fixture::new("snap-tmp");
        let dir = f.mkdir("s");
        let store = Store::new(&dir);
        let old = dir.join("1234ABCD-20201223-234510-042.snapshot.77.tmp");
        let new = dir.join("1234ABCD-20201223-234510-043.snapshot.78.tmp");
        for p in [&old, &new] {
            fs::write(p, b"half").unwrap();
        }
        let file = File::options().write(true).open(&old).unwrap();
        let day_before = std::time::SystemTime::now() - 2 * LEFTOVER;
        file.set_modified(day_before).unwrap();
        drop(file);
        store.save_at(&taken(0), PLENTY, NOW).unwrap();
        assert!(!old.exists() && new.exists());
        assert_eq!(store.delete_all().unwrap().files, 2);
        assert!(!new.exists());
    }
}
