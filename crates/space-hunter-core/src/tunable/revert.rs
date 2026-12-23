//! Revert records: what a Tunable was before Space Hunter first changed it
//! (R32), kept in a TOML file next to the log.
//!
//! The file may have been edited by hand or by another program while the app
//! runs elevated, so every value read from it is checked against the limits
//! of what a proposal could contain.

use serde::{Deserialize, Serialize};

use super::propose::MIN_SHADOW;
use super::{HibernationMode, PagefileSetting, TunableChange, TunableId, TunableValue};

/// One Tunable that Space Hunter changed.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RevertRecord {
    pub id: TunableId,
    /// `C:\`. The pagefile setting is one for the whole machine, so for it
    /// this is only the Volume it was last changed for.
    pub volume: String,
    /// Before Space Hunter's first change.
    pub original: TunableValue,
    /// Before the latest change.
    pub previous: TunableValue,
    /// What the latest change set.
    pub applied: TunableValue,
    /// When the latest change was made.
    pub at: String,
}

/// How a record relates to what is set now.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum RevertStatus {
    /// Nothing to revert.
    None,
    /// This value can be put back.
    Available(TunableValue),
    /// The only change was recorded but never took place.
    NeverApplied,
    /// Something else changed it since; this was the original value.
    ChangedSince(TunableValue),
}

/// The records of every changed Tunable, at most one for each.
#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RevertStore {
    #[serde(default, rename = "record")]
    records: Vec<RevertRecord>,
}

impl RevertStore {
    /// Fails on anything Space Hunter would not have written.
    pub fn parse(text: &str) -> Result<Self, String> {
        let store: RevertStore = toml::from_str(text).map_err(|e| e.to_string())?;
        for (i, r) in store.records.iter().enumerate() {
            check(r).map_err(|e| format!("record {}: {e}", i + 1))?;
            if store.records[..i]
                .iter()
                .any(|o| is_for(o, &r.id, &r.volume))
            {
                return Err(format!("record {}: a second one for {:?}", i + 1, r.id));
            }
        }
        Ok(store)
    }

    pub fn to_toml(&self) -> String {
        let body = toml::to_string(self).expect("records are plain TOML values");
        format!("# What Space Hunter changed and how it was before. Needed to revert.\n\n{body}")
    }

    pub fn records(&self) -> &[RevertRecord] {
        &self.records
    }

    fn find(&self, id: &TunableId, volume: &str) -> Option<&RevertRecord> {
        self.records.iter().find(|r| is_for(r, id, volume))
    }

    /// Records a change that is about to be made. Fails, changing nothing,
    /// when it could not be reverted from the record. With `keep_original`,
    /// for a revert, a recorded original stays whatever is set now.
    pub fn begin(
        &mut self,
        volume: &str,
        change: &TunableChange,
        keep_original: bool,
        at: String,
    ) -> Result<(), String> {
        let original = match self.find(&change.id, volume) {
            // Still what the last change made of it, or it never took place.
            Some(r)
                if keep_original
                    || change.from.same_as(&r.applied)
                    || change.from.same_as(&r.previous) =>
            {
                r.original.clone()
            }
            _ => change.from.clone(),
        };
        let record = RevertRecord {
            id: change.id.clone(),
            volume: volume.to_string(),
            original,
            previous: change.from.clone(),
            applied: change.to.clone(),
            at,
        };
        check(&record)?;
        self.forget(&change.id, volume);
        self.records.push(record);
        Ok(())
    }

    /// What reverting would do, given the `current` value.
    pub fn status(&self, id: &TunableId, volume: &str, current: &TunableValue) -> RevertStatus {
        match self.find(id, volume) {
            None => RevertStatus::None,
            Some(r) if current.same_as(&r.original) => {
                if r.previous.same_as(&r.original) {
                    RevertStatus::NeverApplied
                } else {
                    RevertStatus::None
                }
            }
            // At `previous`, the latest change never took place, but earlier
            // ones did.
            Some(r) if current.same_as(&r.applied) || current.same_as(&r.previous) => {
                RevertStatus::Available(r.original.clone())
            }
            Some(r) => RevertStatus::ChangedSince(r.original.clone()),
        }
    }

    pub fn forget(&mut self, id: &TunableId, volume: &str) {
        self.records.retain(|r| !is_for(r, id, volume));
    }
}

fn is_for(r: &RevertRecord, id: &TunableId, volume: &str) -> bool {
    r.id == *id && (*id == TunableId::Pagefile || r.volume.eq_ignore_ascii_case(volume))
}

fn check(r: &RevertRecord) -> Result<(), String> {
    let v = r.volume.as_bytes();
    if !(v.len() == 3 && v[0].is_ascii_alphabetic() && &v[1..] == br":\") {
        return Err(format!("{:?} is not a Volume", r.volume));
    }
    for value in [&r.original, &r.previous, &r.applied] {
        check_value(&r.id, value)?;
    }
    Ok(())
}

/// Whether `value` is one this Tunable can have.
pub(crate) fn check_value(id: &TunableId, value: &TunableValue) -> Result<(), String> {
    let ok = match (id, value) {
        (TunableId::Hibernation, TunableValue::Hibernation(m)) => match m {
            HibernationMode::Off | HibernationMode::Reduced => true,
            HibernationMode::Full { percent } => *percent == 0 || (40..=100).contains(percent),
        },
        (TunableId::Pagefile, TunableValue::Pagefile(PagefileSetting::Automatic)) => true,
        (TunableId::Pagefile, TunableValue::Pagefile(PagefileSetting::Files(files))) => {
            // Never none (R26).
            !files.is_empty()
                && files.iter().enumerate().all(|(i, f)| {
                    let (drive, rest) = f.path.split_at_checked(1).unwrap_or_default();
                    drive.starts_with(|c: char| c.is_ascii_alphabetic())
                        && rest.eq_ignore_ascii_case(r":\pagefile.sys")
                        && (f.is_system_managed()
                            || (f.initial_mb > 0 && f.initial_mb <= f.maximum_mb))
                        && !files[..i].iter().any(|o| o.is_at(&f.path))
                })
        }
        (TunableId::SystemRestore, TunableValue::MaxBytes(max)) => {
            max.is_none_or(|m| (MIN_SHADOW..i64::MAX as u64).contains(&m))
        }
        (TunableId::RecycleBinLimit, TunableValue::MaxBytes(max)) => {
            max.is_none_or(|m| m >> 20 <= u64::from(u32::MAX))
        }
        (TunableId::ReservedStorage, TunableValue::Enabled(_)) => true,
        // Compacting cannot be reverted, so a disk never has a record.
        _ => false,
    };
    if ok {
        Ok(())
    } else {
        Err(format!("{value:?} is not a valid value for {id:?}"))
    }
}

#[cfg(windows)]
pub use file::load_reverts;
#[cfg(windows)]
pub(crate) use file::{RevertLock, save_reverts};

#[cfg(windows)]
mod file {
    use std::fs::{self, File};
    use std::io::{self, Write};
    use std::os::windows::fs::OpenOptionsExt;
    use std::path::{Path, PathBuf};
    use std::time::{Duration, Instant};

    use windows_sys::Win32::Foundation::{ERROR_ACCESS_DENIED, ERROR_SHARING_VIOLATION};
    use windows_sys::Win32::Storage::FileSystem::FILE_FLAG_DELETE_ON_CLOSE;

    use super::RevertStore;

    /// How long to wait for another Space Hunter.
    const LOCK_WAIT: Duration = Duration::from_secs(5);

    fn beside(path: &Path, suffix: &str) -> PathBuf {
        let mut p = PathBuf::from(path);
        p.as_mut_os_string().push(suffix);
        p
    }

    /// Held from before the records are read until the change they are for
    /// is over, so that no other thread or Space Hunter changes them.
    #[derive(Debug)]
    pub(crate) struct RevertLock(#[allow(dead_code)] File);

    impl RevertLock {
        pub(crate) fn take(path: &Path) -> io::Result<Self> {
            Self::take_within(path, LOCK_WAIT)
        }

        pub(super) fn take_within(path: &Path, wait: Duration) -> io::Result<Self> {
            let lock = beside(path, ".lock");
            let end = Instant::now() + wait;
            loop {
                // Shared with nobody; Windows deletes it with its handle.
                let e = match fs::OpenOptions::new()
                    .write(true)
                    .create(true)
                    .truncate(false)
                    .share_mode(0)
                    .custom_flags(FILE_FLAG_DELETE_ON_CLOSE)
                    .open(&lock)
                {
                    Ok(f) => return Ok(RevertLock(f)),
                    Err(e) => e,
                };
                match e.raw_os_error().map(|c| c as u32) {
                    // Denied while it is being deleted.
                    Some(ERROR_SHARING_VIOLATION | ERROR_ACCESS_DENIED) if Instant::now() < end => {
                        std::thread::sleep(Duration::from_millis(50));
                    }
                    Some(ERROR_SHARING_VIOLATION) => {
                        return Err(io::Error::new(
                            io::ErrorKind::ResourceBusy,
                            "another Space Hunter is changing a setting",
                        ));
                    }
                    _ => return Err(io::Error::new(e.kind(), format!("{}: {e}", lock.display()))),
                }
            }
        }
    }

    /// Reads the records; a missing file has none. One that cannot be
    /// understood is an error naming it, so that nobody overwrites it.
    pub fn load_reverts(path: &Path) -> io::Result<RevertStore> {
        let text = match fs::read_to_string(path) {
            Ok(t) => t,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(RevertStore::default()),
            Err(e) => return Err(io::Error::new(e.kind(), format!("{}: {e}", path.display()))),
        };
        RevertStore::parse(&text).map_err(|e| {
            io::Error::new(
                io::ErrorKind::InvalidData,
                format!("{} cannot be used: {e}", path.display()),
            )
        })
    }

    /// Replaces the file as a whole: after a crash it holds the old records
    /// or the new ones.
    pub(crate) fn save_reverts(path: &Path, store: &RevertStore) -> io::Result<()> {
        // Never over a file that cannot be read.
        load_reverts(path)?;
        let tmp = beside(path, &format!(".{}.tmp", std::process::id()));
        let _ = fs::remove_file(&tmp);
        let written = File::create_new(&tmp)
            .and_then(|mut f| {
                f.write_all(store.to_toml().as_bytes())?;
                f.sync_all()
            })
            .and_then(|()| fs::rename(&tmp, path));
        if written.is_err() {
            let _ = fs::remove_file(&tmp);
        }
        written
    }
}

#[cfg(all(test, windows))]
mod lock_tests {
    use std::time::Duration;

    use super::RevertLock;
    use crate::cleanup::delete::tests::Fixture;

    #[test]
    fn revert_lock_is_exclusive_and_leaves_nothing() {
        let f = Fixture::new("rlock");
        let p = f.path("revert.toml");
        let held = RevertLock::take(&p).unwrap();
        let e = RevertLock::take_within(&p, Duration::ZERO).unwrap_err();
        assert!(e.to_string().contains("another Space Hunter"), "{e}");
        // Released while another one waits.
        std::thread::scope(|s| {
            let next = s.spawn(|| RevertLock::take(&p).map(drop));
            std::thread::sleep(Duration::from_millis(100));
            drop(held);
            next.join().unwrap().unwrap();
        });
        assert!(!f.path("revert.toml.lock").exists());
        assert!(RevertLock::take_within(&f.path(r"none\x"), Duration::ZERO).is_err());
    }
}

#[cfg(test)]
mod tests {
    use super::super::PagefileEntry;
    use super::*;

    const GIB: u64 = 1 << 30;

    fn max(gib: u64) -> TunableValue {
        TunableValue::MaxBytes(Some(gib * GIB))
    }

    fn change(from: TunableValue, to: TunableValue) -> TunableChange {
        TunableChange {
            id: TunableId::SystemRestore,
            from,
            to,
        }
    }

    fn begin(s: &mut RevertStore, volume: &str, from: TunableValue, to: TunableValue) {
        s.begin(
            volume,
            &change(from, to),
            false,
            "2026-01-01T00:00:00Z".into(),
        )
        .unwrap();
    }

    fn status(s: &RevertStore, current: TunableValue) -> RevertStatus {
        s.status(&TunableId::SystemRestore, r"C:\", &current)
    }

    #[test]
    fn first_change_records_original() {
        let mut s = RevertStore::default();
        assert_eq!(status(&s, max(9)), RevertStatus::None);
        begin(&mut s, r"C:\", max(9), max(5));
        assert_eq!(status(&s, max(5)), RevertStatus::Available(max(9)));
    }

    #[test]
    fn second_change_keeps_first_original() {
        let mut s = RevertStore::default();
        begin(&mut s, r"C:\", max(9), max(5));
        begin(&mut s, r"C:\", max(5), max(3));
        assert_eq!(s.records().len(), 1);
        assert_eq!(status(&s, max(3)), RevertStatus::Available(max(9)));
        // The second one never took place: the first can still be reverted.
        assert_eq!(status(&s, max(5)), RevertStatus::Available(max(9)));
        begin(&mut s, r"C:\", max(5), max(2));
        assert_eq!(status(&s, max(2)), RevertStatus::Available(max(9)));
    }

    #[test]
    fn outside_change_starts_a_new_record() {
        let mut s = RevertStore::default();
        begin(&mut s, r"C:\", max(9), max(5));
        begin(&mut s, r"C:\", max(7), max(3));
        assert_eq!(status(&s, max(3)), RevertStatus::Available(max(7)));
    }

    #[test]
    fn crash_before_change_is_never_applied() {
        let mut s = RevertStore::default();
        begin(&mut s, r"C:\", max(9), max(5));
        assert_eq!(status(&s, max(9)), RevertStatus::NeverApplied);
    }

    #[test]
    fn changed_since_is_reported() {
        let mut s = RevertStore::default();
        begin(&mut s, r"C:\", max(9), max(5));
        assert_eq!(status(&s, max(4)), RevertStatus::ChangedSince(max(9)));
        begin(&mut s, r"C:\", max(5), max(3));
        // Put back by hand.
        assert_eq!(status(&s, max(9)), RevertStatus::None);
    }

    #[test]
    fn same_tunable_on_two_volumes_is_separate() {
        let mut s = RevertStore::default();
        begin(&mut s, r"C:\", max(9), max(5));
        begin(&mut s, r"D:\", max(5), max(3));
        assert_eq!(status(&s, max(5)), RevertStatus::Available(max(9)));
        s.forget(&TunableId::SystemRestore, r"d:\");
        assert_eq!(s.records().len(), 1);
    }

    #[test]
    fn pagefile_has_one_record_for_the_machine() {
        let files = |c: u32, d: u32| {
            TunableValue::Pagefile(PagefileSetting::Files(vec![
                file(r"C:\pagefile.sys", c, 9000),
                file(r"D:\pagefile.sys", d, 9000),
            ]))
        };
        let mut s = RevertStore::default();
        for (volume, from, to) in [
            (r"C:\", files(8000, 8000), files(2000, 8000)),
            (r"D:\", files(2000, 8000), files(2000, 2000)),
        ] {
            let id = TunableId::Pagefile;
            s.begin(
                volume,
                &TunableChange { id, from, to },
                false,
                String::new(),
            )
            .unwrap();
        }
        assert_eq!(
            s.status(&TunableId::Pagefile, r"C:\", &files(2000, 2000)),
            RevertStatus::Available(files(8000, 8000))
        );
    }

    fn file(path: &str, initial_mb: u32, maximum_mb: u32) -> PagefileEntry {
        PagefileEntry {
            path: path.into(),
            initial_mb,
            maximum_mb,
        }
    }

    #[test]
    fn store_round_trips() {
        let mut s = RevertStore::default();
        begin(&mut s, r"C:\", TunableValue::MaxBytes(None), max(5));
        for (id, from, to) in [
            (
                TunableId::Hibernation,
                TunableValue::Hibernation(HibernationMode::Full { percent: 0 }),
                TunableValue::Hibernation(HibernationMode::Off),
            ),
            (
                TunableId::Pagefile,
                TunableValue::Pagefile(PagefileSetting::Automatic),
                TunableValue::Pagefile(PagefileSetting::Files(vec![
                    file(r"C:\pagefile.sys", 2048, 9000),
                    PagefileEntry::system_managed(r"D:\pagefile.sys"),
                ])),
            ),
            (
                TunableId::ReservedStorage,
                TunableValue::Enabled(true),
                TunableValue::Enabled(false),
            ),
        ] {
            s.begin(r"C:\", &TunableChange { id, from, to }, false, "now".into())
                .unwrap();
        }
        let text = s.to_toml();
        assert_eq!(RevertStore::parse(&text).unwrap(), s, "{text}");
    }

    #[test]
    fn hostile_values_are_rejected() {
        let pagefile = |files| TunableValue::Pagefile(PagefileSetting::Files(files));
        let bad = [
            pagefile(vec![]),
            pagefile(vec![file("C:\\pagefile.sys\" & calc", 1, 2)]),
            pagefile(vec![file(r"C:\..\pagefile.sys", 1, 2)]),
            pagefile(vec![file(r"\\srv\s\pagefile.sys", 1, 2)]),
            pagefile(vec![file("é", 1, 2)]),
            pagefile(vec![file(r"C:\pagefile.sys", 3000, 2000)]),
            pagefile(vec![file(r"C:\pagefile.sys", 0, 2000)]),
            pagefile(vec![
                file(r"C:\pagefile.sys", 1, 2),
                file(r"c:\pagefile.sys", 1, 2),
            ]),
        ];
        for v in bad {
            assert!(check_value(&TunableId::Pagefile, &v).is_err(), "{v:?}");
        }
        let full = |percent| TunableValue::Hibernation(HibernationMode::Full { percent });
        assert!(check_value(&TunableId::Hibernation, &full(250)).is_err());
        assert!(check_value(&TunableId::Hibernation, &full(20)).is_err());
        assert!(check_value(&TunableId::Hibernation, &full(100)).is_ok());
        let low = TunableValue::MaxBytes(Some(5));
        assert!(check_value(&TunableId::SystemRestore, &low).is_err());
        let disk = TunableId::VirtualDisk(r"C:\a.vhdx".into());
        assert!(check_value(&disk, &TunableValue::FileSize(1)).is_err());
        // The same through the file, and an odd Volume.
        let mut s = RevertStore::default();
        begin(&mut s, r"C:\", max(9), max(5));
        let text = s.to_toml();
        for (from, to) in [
            (r"C:\", r"C:\Windows"),
            ("system_restore", "hibernation"),
            ("original", "surprise"),
        ] {
            assert!(RevertStore::parse(&text.replace(from, to)).is_err(), "{to}");
        }
        let twice = format!(
            "{text}\n{}",
            text.lines().skip(2).collect::<Vec<_>>().join("\n")
        );
        assert!(RevertStore::parse(&twice).is_err());
    }

    #[test]
    fn a_change_that_cannot_be_reverted_is_refused() {
        let mut s = RevertStore::default();
        let c = change(TunableValue::MaxBytes(Some(5)), max(5));
        assert!(s.begin(r"C:\", &c, false, String::new()).is_err());
        assert!(s.records().is_empty());
    }

    #[cfg(windows)]
    #[test]
    fn corrupt_file_is_not_overwritten() {
        let dir = std::env::temp_dir().join(format!("sh-revert-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("r.toml");
        assert_eq!(load_reverts(&path).unwrap(), RevertStore::default());
        let mut s = RevertStore::default();
        begin(&mut s, r"C:\", max(9), max(5));
        save_reverts(&path, &s).unwrap();
        save_reverts(&path, &s).unwrap();
        assert_eq!(load_reverts(&path).unwrap(), s);
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 1);
        std::fs::write(&path, "nonsense").unwrap();
        let e = load_reverts(&path).unwrap_err().to_string();
        assert!(e.contains("r.toml"), "{e}");
        assert!(save_reverts(&path, &s).is_err());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "nonsense");
        std::fs::remove_file(&path).unwrap();
        std::fs::remove_dir(&dir).unwrap();
    }
}
