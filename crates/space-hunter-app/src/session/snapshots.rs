//! Snapshots: saved after each Scan, and compared with it.

use std::sync::{Arc, Weak};

use gpui::{App, Context};
use space_hunter_core::config::snapshot_dir;
use space_hunter_core::snapshot::{
    Comparison, Deleted, Months, SaveError, Saved, Snapshot, SnapshotError, SnapshotInfo, Store,
    compare, pace,
};
use space_hunter_core::volume::{VolumeInfo, VolumeKind};

use super::jobs::Slot;
use super::{Scanned, Session, same_volume};
use crate::strings;

/// FILETIME ticks. After less than a day hardly anything has grown, and "a
/// day" should not be missed by minutes (R61).
const LONG_ENOUGH: i64 = 20 * 60 * 60 * 10_000_000;

/// Where the Snapshots are.
pub trait Snapshots {
    /// Newest first.
    fn list(&self) -> std::io::Result<Vec<Saved>>;
    fn load(&self, saved: &Saved) -> Result<Snapshot, SnapshotError>;
    fn save(&self, snapshot: &Snapshot) -> Result<(), SaveError>;
    fn delete_all(&self) -> std::io::Result<Deleted>;
}

/// In the user's profile.
pub struct OnDisk;

impl Snapshots for OnDisk {
    fn list(&self) -> std::io::Result<Vec<Saved>> {
        Store::new(snapshot_dir()?).list()
    }

    fn load(&self, saved: &Saved) -> Result<Snapshot, SnapshotError> {
        let dir = snapshot_dir().map_err(SnapshotError::Io)?;
        Store::new(dir).load(saved)
    }

    fn save(&self, snapshot: &Snapshot) -> Result<(), SaveError> {
        Store::new(snapshot_dir()?).save(snapshot)
    }

    fn delete_all(&self) -> std::io::Result<Deleted> {
        Store::new(snapshot_dir()?).delete_all()
    }
}

/// What grew on a scanned Volume. It belongs to one Scan.
#[derive(Clone, Default)]
pub struct Growth {
    pub saving: Saving,
    /// The Snapshots from before the Scan, newest first.
    pub earlier: Vec<Saved>,
    /// The one of `earlier` that it is compared with.
    pub with: Option<usize>,
    pub compared: Compared,
}

impl Growth {
    pub fn before(&self) -> Option<&SnapshotInfo> {
        self.with.map(|i| &self.earlier[i].info)
    }
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub enum Saving {
    #[default]
    Running,
    Done,
    /// Nothing was saved, as it should be.
    Off(WhyNot),
    /// Why, for the user.
    Failed(String),
}

#[derive(Copy, Clone, Debug, Eq, PartialEq)]
pub enum WhyNot {
    /// It is not a fixed or removable drive of this PC (R54).
    OtherKind,
    /// It could not be recognised again (R59).
    NoSerial,
    /// The settings file says so, or can't tell.
    Settings,
    /// It was, and then the user deleted all of them.
    Deleted,
}

/// All that are kept, of any Volume.
#[derive(Copy, Clone, Debug, Default, Eq, PartialEq)]
pub struct Kept {
    pub count: usize,
    pub bytes: u64,
}

#[derive(Clone, Default)]
pub enum Compared {
    #[default]
    NotYet,
    Running,
    /// There is no earlier Snapshot.
    First,
    Done(Arc<Comparison>),
    /// Why, for the user.
    Failed(String),
}

/// Whether Snapshots are made of such a Volume.
fn qualifies(volume: &VolumeInfo) -> Result<(), WhyNot> {
    match volume.kind {
        VolumeKind::Fixed | VolumeKind::Removable if volume.serial.is_none() => {
            Err(WhyNot::NoSerial)
        }
        VolumeKind::Fixed | VolumeKind::Removable => Ok(()),
        VolumeKind::Network | VolumeKind::Other => Err(WhyNot::OtherKind),
    }
}

/// Which to compare with at first: the newest that is old enough, else the
/// oldest.
fn best(earlier: &[Saved], taken: i64) -> Option<usize> {
    earlier
        .iter()
        .position(|s| taken - s.info.taken >= LONG_ENOUGH)
        .or(earlier.len().checked_sub(1))
}

enum Outcome {
    First,
    Failed(String),
    Compared(Comparison),
}

impl Session {
    pub fn growth(&self, root: &str) -> Option<&Growth> {
        self.growths.get(root)
    }

    /// How soon the Volume is full at the pace since the Snapshot that it is
    /// compared with. The space is that of now: some was freed, perhaps.
    pub fn pace(&self, scanned: &Scanned) -> Option<Months> {
        let growth = self.growth(&scanned.volume.root)?;
        if !matches!(growth.compared, Compared::Done(_)) {
            return None;
        }
        // Another drive may have this letter by now.
        let now = self.volume(&scanned.volume.root);
        let now = now.filter(|now| same_volume(&scanned.volume, now))?;
        pace(
            growth.before()?,
            now.used_bytes(),
            now.total_bytes,
            self.now(),
        )
    }

    fn growth_mut(&mut self, scanned: &Arc<Scanned>) -> Option<&mut Growth> {
        let current = self.is_current(scanned);
        current.then(|| {
            let root = scanned.volume.root.clone();
            self.growths.entry(root).or_default()
        })
    }

    /// Another Scan takes the place of this one, or the Volume is gone. A
    /// Snapshot that is being saved is saved still.
    pub(super) fn drop_growth(&mut self, root: &str) {
        self.jobs.cancel(&Slot::Compare(root.into()));
        self.growths.remove(root);
    }

    /// Saves a Snapshot of a Scan that has just ended (R54).
    pub(super) fn save_snapshot(&mut self, scanned: &Arc<Scanned>, cx: &mut Context<Self>) {
        let why_not = qualifies(&scanned.volume).err();
        let Some(growth) = self.growth_mut(scanned) else {
            return;
        };
        growth.saving = why_not.map_or(Saving::Running, Saving::Off);
        if why_not.is_some() {
            return;
        }
        let root = scanned.volume.root.clone();
        let (config, snapshots) = (self.system.config.clone(), self.system.snapshots.clone());
        // "Scan again" frees the Tree first, and does not wait for this.
        let scan = Arc::downgrade(scanned);
        let done_for = scan.clone();
        self.start(
            Slot::SaveSnapshot(root),
            cx,
            move |_| {
                // As the file is now: the user may have changed it since it
                // was loaded. No Volume matters for this setting.
                if !config(&[]).is_ok_and(|file| file.config.save_snapshots) {
                    return Saving::Off(WhyNot::Settings);
                }
                let snapshot = scan.upgrade().and_then(|scanned| {
                    let info = SnapshotInfo::of(&scanned.volume, &scanned.result, scanned.taken)?;
                    Some(Snapshot::of(&scanned.result.tree, info))
                });
                // The Tree is not needed any more, but writing takes a while.
                match snapshot.map(|s| snapshots.save(&s)) {
                    Some(Err(e)) => Saving::Failed(strings::snapshot_not_saved(&e)),
                    Some(Ok(())) | None => Saving::Done,
                }
            },
            move |session, saving, cx| {
                let Some(scanned) = done_for.upgrade() else {
                    return;
                };
                let Some(growth) = session.growth_mut(&scanned) else {
                    return;
                };
                growth.saving = saving
                    .unwrap_or_else(|| Saving::Failed(strings::SNAPSHOT_BROKE_OFF.to_string()));
                // Somebody wanted to see it meanwhile.
                if matches!(growth.compared, Compared::Running) {
                    session.start_compare(&scanned, None, cx);
                }
                if session.kept.is_some() {
                    session.count_snapshots(cx);
                }
            },
        );
    }

    /// Compares a Scan with an earlier Snapshot, unless that is done.
    pub fn open_growth(&mut self, scanned: &Arc<Scanned>, cx: &mut Context<Self>) {
        let Some(growth) = self.growth_mut(scanned) else {
            return;
        };
        if !matches!(growth.compared, Compared::NotYet) {
            return;
        }
        growth.compared = Compared::Running;
        // Saving deletes old ones. If that is not over, it starts this.
        if growth.saving != Saving::Running {
            self.start_compare(scanned, None, cx);
        }
        cx.notify();
    }

    /// Compares with another one of `earlier`.
    pub fn compare_with(&mut self, scanned: &Arc<Scanned>, with: usize, cx: &mut Context<Self>) {
        let Some(growth) = self.growth_mut(scanned) else {
            return;
        };
        let shown = growth.with == Some(with) && !matches!(growth.compared, Compared::Failed(_));
        if with < growth.earlier.len() && !shown {
            growth.compared = Compared::Running;
            growth.with = Some(with);
            self.start_compare(scanned, Some(with), cx);
            cx.notify();
        }
    }

    fn start_compare(
        &mut self,
        scanned: &Arc<Scanned>,
        with: Option<usize>,
        cx: &mut Context<Self>,
    ) {
        let known = with
            .and_then(|_| self.growth(&scanned.volume.root))
            .map(|g| g.earlier.clone());
        let snapshots = self.system.snapshots.clone();
        let scan: Weak<Scanned> = Arc::downgrade(scanned);
        let done_for = scan.clone();
        self.start(
            Slot::Compare(scanned.volume.root.clone()),
            cx,
            move |cancel| {
                let scanned = scan.upgrade()?;
                let earlier = match known {
                    Some(list) => Ok(list),
                    None => earlier(&*snapshots, &scanned),
                };
                let (earlier, with) = match earlier {
                    Ok(list) => {
                        let with = with.or_else(|| best(&list, scanned.taken));
                        (list, with)
                    }
                    Err(e) => {
                        let why = strings::not_compared(&SnapshotError::Io(e));
                        return Some((Vec::new(), None, Outcome::Failed(why)));
                    }
                };
                let outcome = match with.map(|i| snapshots.load(&earlier[i])) {
                    None => Outcome::First,
                    Some(Err(e)) => Outcome::Failed(strings::not_compared(&e)),
                    Some(Ok(before)) => {
                        Outcome::Compared(compare(&before, &scanned.result.tree, cancel)?)
                    }
                };
                Some((earlier, with, outcome))
            },
            move |session, result, _| {
                let growth = done_for.upgrade().and_then(|s| session.growth_mut(&s));
                let Some(growth) = growth else {
                    return;
                };
                let Some((earlier, with, outcome)) = result.flatten() else {
                    growth.compared = Compared::Failed(strings::COMPARING_BROKE_OFF.into());
                    return;
                };
                (growth.earlier, growth.with) = (earlier, with);
                growth.compared = match outcome {
                    Outcome::First => Compared::First,
                    Outcome::Failed(why) => Compared::Failed(why),
                    Outcome::Compared(c) => Compared::Done(Arc::new(c)),
                };
            },
        );
    }
}

impl Session {
    /// The Snapshots there are, once `count_snapshots` is done; or why that
    /// is not known, for the user.
    pub fn kept_snapshots(&self) -> Option<&Result<Kept, String>> {
        self.kept.as_ref()
    }

    pub fn count_snapshots(&mut self, cx: &mut Context<Self>) {
        let snapshots = self.system.snapshots.clone();
        self.start(
            Slot::Snapshots,
            cx,
            move |_| snapshots.list(),
            |session, list, _| {
                session.kept = Some(match list {
                    Some(Ok(list)) => Ok(Kept {
                        count: list.len(),
                        bytes: list.iter().map(|s| s.bytes).sum(),
                    }),
                    Some(Err(e)) => Err(strings::snapshots_unknown(&e)),
                    None => Err(strings::SNAPSHOTS_BROKE_OFF.into()),
                });
            },
        );
    }

    /// Whether one is being saved, read, counted or deleted.
    pub fn uses_snapshots(&self) -> bool {
        self.jobs.any(|slot| {
            matches!(
                slot,
                Slot::SaveSnapshot(_) | Slot::Compare(_) | Slot::Snapshots
            )
        })
    }

    /// Deletes all of them, for good. The user has agreed. `done` gets what
    /// could not be deleted, for the user.
    pub fn delete_snapshots(
        &mut self,
        done: impl FnOnce(Option<String>, &mut App) + 'static,
        cx: &mut Context<Self>,
    ) {
        if self.uses_snapshots() {
            return;
        }
        let snapshots = self.system.snapshots.clone();
        self.start(
            Slot::Snapshots,
            cx,
            move |_| snapshots.delete_all(),
            move |session, result, cx| {
                let problem = match result {
                    Some(Ok(d)) if d.failed == 0 => None,
                    Some(Ok(d)) => Some(strings::snapshots_left(d.failed)),
                    Some(Err(e)) => Some(strings::snapshots_not_deleted(&e)),
                    None => Some(strings::SNAPSHOTS_BROKE_OFF.into()),
                };
                // What was compared with one of them is gone with it.
                let roots: Vec<String> = session.growths.keys().cloned().collect();
                for root in roots {
                    session.jobs.cancel(&Slot::Compare(root.clone()));
                    let Some(growth) = session.growths.get_mut(&root) else {
                        continue;
                    };
                    let saving = match std::mem::take(&mut growth.saving) {
                        Saving::Done => Saving::Off(WhyNot::Deleted),
                        other => other,
                    };
                    // Those that are left are found by the next look.
                    let compared = match growth.compared {
                        Compared::NotYet => Compared::NotYet,
                        _ => Compared::First,
                    };
                    *growth = Growth {
                        saving,
                        compared,
                        ..Growth::default()
                    };
                }
                session.count_snapshots(cx);
                cx.defer(move |cx| done(problem, cx));
            },
        );
        cx.notify();
    }
}

/// The Snapshots of this Volume from before this Scan, so never its own.
fn earlier(snapshots: &dyn Snapshots, scanned: &Scanned) -> std::io::Result<Vec<Saved>> {
    let info = SnapshotInfo::of(&scanned.volume, &scanned.result, scanned.taken);
    let Some(info) = info else {
        return Ok(Vec::new());
    };
    let mut list = snapshots.list()?;
    list.retain(|s| s.info.volume == info.volume && s.info.taken < scanned.taken);
    Ok(list)
}

#[cfg(test)]
mod tests {
    use gpui::{Entity, TestAppContext};
    use space_hunter_core::volume::VolumeEntry;

    use super::super::VolumeState;
    use super::super::testing::{Fake, is_ready, numbered, tree_of};
    use super::*;

    const C: &str = "C:\\";
    const HOUR: i64 = 60 * 60 * 10_000_000;

    fn fake() -> Fake {
        let fake = Fake::default();
        fake.add(VolumeEntry::Ready(numbered(C)));
        fake
    }

    fn scan(fake: &Fake, session: &Entity<Session>, cx: &mut TestAppContext) -> Arc<Scanned> {
        session.update(cx, |s, cx| s.scan(C, cx));
        fake.run_jobs(cx);
        current(session, cx)
    }

    fn current(session: &Entity<Session>, cx: &mut TestAppContext) -> Arc<Scanned> {
        session.read_with(cx, |s, _| match s.state(C) {
            VolumeState::Ready(scanned) => scanned,
            _ => panic!("no Scan"),
        })
    }

    fn growth(session: &Entity<Session>, cx: &mut TestAppContext) -> Growth {
        session.read_with(cx, |s, _| s.growth(C).cloned().expect("a Scan"))
    }

    fn open(fake: &Fake, session: &Entity<Session>, cx: &mut TestAppContext) -> Growth {
        let scanned = current(session, cx);
        session.update(cx, |s, cx| s.open_growth(&scanned, cx));
        fake.run_jobs(cx);
        growth(session, cx)
    }

    fn change(growth: &Growth) -> i64 {
        match &growth.compared {
            Compared::Done(c) => c.get(c.root()).change,
            Compared::First => panic!("first"),
            Compared::Failed(why) => panic!("{why}"),
            _ => panic!("not compared"),
        }
    }

    #[gpui::test]
    fn a_scan_is_saved_once(cx: &mut TestAppContext) {
        let fake = fake();
        let session = fake.session(cx);
        let scanned = scan(&fake, &session, cx);
        assert_eq!(growth(&session, cx).saving, Saving::Done);
        let saved = fake.snapshots();
        assert_eq!(saved.len(), 1);
        assert_eq!(saved[0].info.taken, scanned.taken);
        assert_eq!(saved[0].info.root, C);
        // Looking at it saves nothing more.
        open(&fake, &session, cx);
        session.update(cx, |s, cx| s.list_volumes(cx));
        fake.run_jobs(cx);
        assert_eq!(fake.snapshots().len(), 1);
        fake.wait(1);
        scan(&fake, &session, cx);
        assert_eq!(fake.snapshots().len(), 2);
    }

    #[gpui::test]
    fn cancelled_and_failed_scans_are_not(cx: &mut TestAppContext) {
        let fake = fake();
        let session = fake.session(cx);
        session.update(cx, |s, cx| {
            s.scan(C, cx);
            s.cancel_scan(C, cx);
        });
        fake.run_jobs(cx);
        fake.fail(C);
        session.update(cx, |s, cx| s.scan(C, cx));
        fake.run_jobs(cx);
        session.read_with(cx, |s, _| {
            assert!(matches!(s.state(C), VolumeState::Failed(_)));
            assert!(s.growth(C).is_none());
        });
        assert!(fake.snapshots().is_empty());
    }

    #[gpui::test]
    fn network_volumes_are_not(cx: &mut TestAppContext) {
        for (kind, serial, saving) in [
            (VolumeKind::Network, Some(1), Saving::Off(WhyNot::OtherKind)),
            (VolumeKind::Other, Some(1), Saving::Off(WhyNot::OtherKind)),
            (VolumeKind::Fixed, None, Saving::Off(WhyNot::NoSerial)),
            (VolumeKind::Removable, Some(1), Saving::Done),
        ] {
            let fake = Fake::default();
            fake.add(VolumeEntry::Ready(VolumeInfo {
                kind,
                serial,
                ..numbered(C)
            }));
            let session = fake.session(cx);
            scan(&fake, &session, cx);
            assert_eq!(growth(&session, cx).saving, saving, "{kind:?}");
            assert_eq!(fake.snapshots().is_empty(), saving != Saving::Done);
            // The tab says why, and does not fail.
            let g = open(&fake, &session, cx);
            assert!(matches!(g.compared, Compared::First));
        }
    }

    #[gpui::test]
    fn save_false_saves_nothing(cx: &mut TestAppContext) {
        let fake = fake();
        let session = fake.session(cx);
        for text in ["[snapshots]\nsave = false", "[snapshots]\nsafe = 1", "["] {
            // Changed while the app runs, and not loaded again.
            fake.set_config(text);
            scan(&fake, &session, cx);
            let saving = growth(&session, cx).saving;
            assert_eq!(saving, Saving::Off(WhyNot::Settings), "{text}");
        }
        fake.fail("setup");
        scan(&fake, &session, cx);
        let saving = growth(&session, cx).saving;
        assert_eq!(saving, Saving::Off(WhyNot::Settings), "not readable");
        assert!(fake.snapshots().is_empty());
        assert_eq!(fake.config(), "[");
    }

    #[gpui::test]
    fn a_failed_save_leaves_the_scan_ready(cx: &mut TestAppContext) {
        let fake = fake();
        fake.fail("save");
        let session = fake.session(cx);
        scan(&fake, &session, cx);
        session.read_with(cx, |s, _| assert!(is_ready(s, C)));
        let g = growth(&session, cx);
        assert!(matches!(g.saving, Saving::Failed(why) if why.contains("1 GiB")));
    }

    #[gpui::test]
    fn scan_again_does_not_wait_for_a_snapshot(cx: &mut TestAppContext) {
        let fake = fake();
        let session = fake.session(cx);
        session.update(cx, |s, cx| s.scan(C, cx));
        fake.run_one(cx);
        let old = Arc::downgrade(&current(&session, cx));
        let scanned = current(&session, cx);
        // The tab is open, too.
        session.update(cx, |s, cx| s.open_growth(&scanned, cx));
        drop(scanned);
        assert_eq!(fake.waiting_jobs(), 1);
        session.update(cx, |s, cx| s.scan(C, cx));
        assert!(old.upgrade().is_none(), "the Tree is gone already");
        assert_eq!(fake.waiting_jobs(), 2);
        fake.run_jobs(cx);
        assert_eq!(fake.snapshots().len(), 1);
        assert_eq!(growth(&session, cx).saving, Saving::Done);

        // The same while comparing.
        let old = Arc::downgrade(&current(&session, cx));
        let scanned = current(&session, cx);
        session.update(cx, |s, cx| s.open_growth(&scanned, cx));
        drop(scanned);
        session.update(cx, |s, cx| s.scan(C, cx));
        assert!(old.upgrade().is_none());
        fake.run_jobs(cx);
        let g = growth(&session, cx);
        assert!(matches!(g.compared, Compared::NotYet), "the new Scan's own");
    }

    #[gpui::test]
    fn compares_with_the_right_one(cx: &mut TestAppContext) {
        for (hours, expected) in [
            (&[][..], None),
            (&[1], Some(0)),
            // Only recent ones: the oldest.
            (&[1, 5, 19], Some(2)),
            (&[1, 20, 50], Some(1)),
            (&[30, 50], Some(0)),
        ] {
            let fake = fake();
            for &h in hours {
                fake.add_snapshot(C, -h * HOUR, |root| tree_of(root, 0));
            }
            let session = fake.session(cx);
            scan(&fake, &session, cx);
            let g = open(&fake, &session, cx);
            assert_eq!(g.earlier.len(), hours.len());
            assert_eq!(g.with, expected, "{hours:?}");
            assert_eq!(
                matches!(g.compared, Compared::First),
                expected.is_none(),
                "{hours:?}"
            );
        }
    }

    #[gpui::test]
    fn never_with_itself(cx: &mut TestAppContext) {
        let fake = fake();
        // One of another Volume, and one from when the clock was wrong.
        fake.add(VolumeEntry::Ready(numbered("D:\\")));
        fake.add_snapshot("D:\\", -99 * HOUR, |root| tree_of(root, 0));
        fake.add_snapshot(C, 99 * HOUR, |root| tree_of(root, 0));
        let session = fake.session(cx);
        scan(&fake, &session, cx);
        assert_eq!(fake.snapshots().len(), 3);
        let g = open(&fake, &session, cx);
        assert!(matches!(g.compared, Compared::First));
        assert!(g.earlier.is_empty() && g.before().is_none());
    }

    #[gpui::test]
    fn choosing_another_replaces_the_comparison(cx: &mut TestAppContext) {
        let fake = fake();
        fake.add_snapshot(C, -24 * HOUR, |root| tree_of(root, 0));
        fake.add_snapshot(C, -48 * HOUR, |root| tree_of(root, 1));
        fake.set_tree(|root| tree_of(root, 3));
        let session = fake.session(cx);
        let scanned = scan(&fake, &session, cx);
        assert_eq!(change(&open(&fake, &session, cx)), 3 << 30);
        session.update(cx, |s, cx| s.compare_with(&scanned, 1, cx));
        assert!(matches!(growth(&session, cx).compared, Compared::Running));
        fake.run_jobs(cx);
        let g = growth(&session, cx);
        assert_eq!((change(&g), g.with), (2 << 30, Some(1)));
        // The same again, and one that isn't there.
        session.update(cx, |s, cx| {
            s.compare_with(&scanned, 1, cx);
            s.compare_with(&scanned, 2, cx);
        });
        assert_eq!(fake.waiting_jobs(), 0);
        // One that can't be read says so, and the others still work.
        // The newest is that of this Scan.
        fake.lose_snapshot(1);
        session.update(cx, |s, cx| s.compare_with(&scanned, 0, cx));
        fake.run_jobs(cx);
        let g = growth(&session, cx);
        assert!(matches!(g.compared, Compared::Failed(_)));
        assert_eq!(g.earlier.len(), 2);
        session.update(cx, |s, cx| s.compare_with(&scanned, 1, cx));
        fake.run_jobs(cx);
        assert_eq!(change(&growth(&session, cx)), 2 << 30);
    }

    #[gpui::test]
    fn late_comparisons_are_dropped(cx: &mut TestAppContext) {
        let fake = fake();
        fake.add_snapshot(C, -24 * HOUR, |root| tree_of(root, 0));
        fake.add_snapshot(C, -48 * HOUR, |root| tree_of(root, 1));
        fake.set_tree(|root| tree_of(root, 3));
        let session = fake.session(cx);
        let scanned = scan(&fake, &session, cx);
        open(&fake, &session, cx);
        session.update(cx, |s, cx| s.compare_with(&scanned, 1, cx));
        let slow = fake.take_job();
        session.update(cx, |s, cx| s.compare_with(&scanned, 0, cx));
        fake.run_jobs(cx);
        slow();
        cx.run_until_parked();
        let g = growth(&session, cx);
        assert_eq!((change(&g), g.with), (3 << 30, Some(0)));

        // The drive is gone, and with it what grew on it.
        fake.remove(C);
        session.update(cx, |s, cx| s.list_volumes(cx));
        fake.run_jobs(cx);
        session.update(cx, |s, cx| {
            assert!(s.growth(C).is_none());
            s.open_growth(&scanned, cx);
            assert!(s.growth(C).is_none());
        });
    }

    #[gpui::test]
    fn the_tab_waits_until_it_is_saved(cx: &mut TestAppContext) {
        let fake = fake();
        fake.add_snapshot(C, -24 * HOUR, |root| tree_of(root, 0));
        let session = fake.session(cx);
        session.update(cx, |s, cx| s.scan(C, cx));
        fake.run_one(cx);
        let scanned = current(&session, cx);
        session.update(cx, |s, cx| s.open_growth(&scanned, cx));
        // Only the saving: it may delete the one to compare with.
        assert_eq!(fake.waiting_jobs(), 1);
        assert!(matches!(growth(&session, cx).compared, Compared::Running));
        fake.run_jobs(cx);
        assert_eq!(change(&growth(&session, cx)), 0);
        // Also if the saving breaks off.
        session.update(cx, |s, cx| s.scan(C, cx));
        fake.run_one(cx);
        let scanned = current(&session, cx);
        session.update(cx, |s, cx| s.open_growth(&scanned, cx));
        fake.drop_jobs();
        fake.run_jobs(cx);
        let g = growth(&session, cx);
        assert!(matches!(g.saving, Saving::Failed(_)));
        assert!(matches!(g.compared, Compared::Done(_)));
    }
}
