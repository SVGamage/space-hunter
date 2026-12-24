//! Changing Tunables. Every change goes the same way: read, compare with
//! what the user saw, write the revert record, change, read back. What fails
//! halfway is put back.

mod bin;
mod hibernation;
mod pagefile;
mod shadow;
mod vhd;

use std::fmt;
use std::io;
use std::path::Path;

use super::command::run_system;
use super::facts::read_facts;
use super::propose::{
    Blocked, Facts, Loss, TunableState, default_bin_limit, propose, revert_loses,
};
use super::reserved::{self, DismError};
use super::revert::{RevertStore, check_value, load_reverts, save_reverts};
use super::{HibernationMode, PagefileSetting, TunableChange, TunableId, TunableValue};
use crate::cleanup::ProtectionIndex;
use crate::cleanup::format_timestamp;
use crate::scan::CancelToken;
use crate::system::PrivilegeGuard;
use crate::volume::VolumeInfo;

pub(crate) struct ApplyContext<'a> {
    pub(crate) volume: &'a VolumeInfo,
    pub(crate) protection: &'a ProtectionIndex,
    /// The caller holds its [`RevertLock`](super::revert::RevertLock), unless
    /// the change has no record.
    pub(crate) revert_path: &'a Path,
    /// What the user was told they lose. Anything else stops the change.
    pub(crate) accepted: &'a [Loss],
    pub(crate) cancel: &'a CancelToken,
    /// A FILETIME.
    pub(crate) now: i64,
}

/// Where a change's new value comes from, and so what it is checked against.
#[derive(Copy, Clone, Debug, Eq, PartialEq)]
pub(crate) enum Goal {
    /// One of the choices offered, which only ever shrink things.
    Offered,
    /// A revert record: any value the Tunable can have.
    Recorded,
}

#[derive(Debug)]
pub(crate) enum ApplyError {
    /// It is not what the user saw any more; nothing was done.
    ChangedSince(TunableValue),
    /// It became blocked since; nothing was done.
    Blocked(Blocked),
    /// The new value would not be offered any more; nothing was done.
    NotOffered,
    /// It would cost more than what the user accepted; nothing was done.
    Loses(Vec<Loss>),
    /// The revert record could not be written; nothing was done.
    Record(io::Error),
    Failed {
        message: String,
        /// Whether what had been changed was put back; `None` when nothing
        /// had been changed.
        rolled_back: Option<bool>,
    },
    /// Windows did not answer in time and may still do it. The record stays.
    Unknown(String),
    Cancelled,
}

impl fmt::Display for ApplyError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::ChangedSince(now) => {
                write!(f, "nothing was changed: it is set to {now} now")
            }
            Self::Blocked(b) => write!(f, "nothing was changed: {b}"),
            Self::NotOffered => f.write_str("nothing was changed: this value no longer fits"),
            Self::Loses(l) => {
                f.write_str("nothing was changed, because of what would be lost now: ")?;
                for (i, l) in l.iter().enumerate() {
                    write!(f, "{}{l}", if i > 0 { ", " } else { "" })?;
                }
                Ok(())
            }
            Self::Record(e) => write!(
                f,
                "nothing was changed, because what is needed to revert could not be saved: {e}"
            ),
            Self::Failed {
                message,
                rolled_back,
            } => {
                f.write_str(message)?;
                f.write_str(match rolled_back {
                    None => "; nothing was changed",
                    Some(true) => "; the previous setting was put back",
                    Some(false) => "; the previous setting could not be put back",
                })
            }
            Self::Unknown(m) => write!(f, "{m}; Windows may still make the change"),
            Self::Cancelled => f.write_str("cancelled"),
        }
    }
}

#[derive(Debug)]
pub(crate) struct Applied {
    pub(crate) now: TunableValue,
    /// It takes effect after a restart.
    pub(crate) restart: bool,
    pub(crate) bytes_before: Option<u64>,
    pub(crate) bytes_after: Option<u64>,
}

/// Why [`TunableSystem::set`] did not do it.
#[derive(Debug)]
pub(crate) enum SetError {
    Blocked(Blocked),
    Cancelled,
    /// As in [`ApplyError::Failed`].
    Failed {
        message: String,
        rolled_back: Option<bool>,
    },
    /// As in [`ApplyError::Unknown`].
    Unknown(String),
}

impl SetError {
    /// A failure before anything was changed.
    fn unchanged(message: impl fmt::Display) -> Self {
        SetError::Failed {
            message: message.to_string(),
            rolled_back: None,
        }
    }
}

/// What a change asks of Windows. [`Windows`] is the real one; tests use a
/// fake, so that none of them changes the machine.
pub(crate) trait TunableSystem {
    fn facts(&self, volume: &VolumeInfo) -> Facts;
    fn set(&self, change: &TunableChange, ctx: &ApplyContext<'_>) -> Result<(), SetError>;
    fn save(&self, path: &Path, store: &RevertStore) -> io::Result<()> {
        save_reverts(path, store)
    }
}

/// Makes one change, or says why not.
pub(crate) fn apply(
    change: &TunableChange,
    goal: Goal,
    ctx: &ApplyContext<'_>,
    sys: &dyn TunableSystem,
) -> Result<Applied, ApplyError> {
    let (state, facts) = look(&change.id, ctx, sys).ok_or(ApplyError::NotOffered)?;
    match &state.blocked {
        // Going back to what is in use is exactly what these need.
        Some(Blocked::RestartPending | Blocked::TemporaryPagefile) if goal == Goal::Recorded => {}
        Some(b) => return Err(ApplyError::Blocked(b.clone())),
        None => {}
    }
    if state.elevated && !facts.elevated {
        return Err(ApplyError::Blocked(Blocked::NeedsElevation));
    }
    let Some(current) = state.current.clone() else {
        return Err(ApplyError::Blocked(Blocked::Unsupported));
    };
    // A disk's size is not a setting: it may have grown since.
    let is_disk = matches!(change.id, TunableId::VirtualDisk(_));
    if !is_disk && !current.same_as(&change.from) {
        return Err(ApplyError::ChangedSince(current));
    }
    let loses = match goal {
        Goal::Offered => state
            .choices
            .iter()
            .find(|c| covers(&change.to, &c.value))
            .map(|c| c.loses.clone()),
        Goal::Recorded => (check_value(&change.id, &change.to).is_ok()
            && !below_bin_contents(change, &state, facts.volume.total_bytes))
        .then(|| revert_loses(&facts, &change.id, &change.to)),
    };
    // It may have become worse since the user agreed to it.
    let mut loses = loses.ok_or(ApplyError::NotOffered)?;
    loses.retain(|l| !ctx.accepted.iter().any(|a| a.same_kind(l)));
    if !loses.is_empty() {
        return Err(ApplyError::Loses(loses));
    }
    if let TunableId::VirtualDisk(path) = &change.id {
        let path: Vec<u16> = path.encode_utf16().collect();
        if !ctx.protection.may_delete_subtree(&path) {
            return Err(ApplyError::Blocked(Blocked::Protected));
        }
    }
    if ctx.cancel.is_cancelled() {
        return Err(ApplyError::Cancelled);
    }
    let volume = ctx.volume.root.as_str();
    // Until a revert has worked, its record is all that knows the original.
    let keep = goal == Goal::Recorded;
    let before = if is_disk {
        None
    } else {
        let old = load_reverts(ctx.revert_path).map_err(ApplyError::Record)?;
        let mut new = old.clone();
        new.begin(volume, change, keep, format_timestamp(ctx.now))
            .map_err(|e| ApplyError::Record(io::Error::other(e)))?;
        sys.save(ctx.revert_path, &new)
            .map_err(ApplyError::Record)?;
        Some(old)
    };
    // Best effort: a record of a change that did not happen does no harm.
    let forget = || {
        if let Some(old) = &before {
            let _ = sys.save(ctx.revert_path, old);
        }
    };
    if let Err(e) = sys.set(change, ctx) {
        return Err(match e {
            SetError::Blocked(b) => {
                forget();
                ApplyError::Blocked(b)
            }
            SetError::Cancelled => {
                forget();
                ApplyError::Cancelled
            }
            SetError::Failed {
                message,
                rolled_back,
            } => {
                if rolled_back != Some(false) {
                    forget();
                }
                ApplyError::Failed {
                    message,
                    rolled_back,
                }
            }
            SetError::Unknown(m) => ApplyError::Unknown(m),
        });
    }
    let after = look(&change.id, ctx, sys).map(|(s, _)| s);
    let bytes_after = after.as_ref().and_then(|s| s.current_bytes);
    let Some(now) = after.and_then(|s| s.current) else {
        return Err(ApplyError::Failed {
            message: "it could not be read back".into(),
            rolled_back: Some(false),
        });
    };
    if !is_disk && !reached(&change.to, &now) {
        let message = format!("Windows did not take it: it is set to {now}");
        if now.same_as(&change.from) {
            forget();
            return Err(ApplyError::Failed {
                message,
                rolled_back: None,
            });
        }
        let back = TunableChange {
            id: change.id.clone(),
            from: now,
            to: change.from.clone(),
        };
        let restored = sys.set(&back, ctx).is_ok()
            && look(&change.id, ctx, sys)
                .and_then(|(s, _)| s.current)
                .is_some_and(|v| reached(&change.from, &v));
        if restored {
            forget();
        }
        return Err(ApplyError::Failed {
            message,
            rolled_back: Some(restored),
        });
    }
    if !is_disk && !now.same_as(&change.to) {
        // Windows rounded it: record what it made of it, or a revert would
        // take it for somebody else's change.
        if let Ok(mut store) = load_reverts(ctx.revert_path) {
            let mut rounded = change.clone();
            rounded.to = now.clone();
            if store
                .begin(volume, &rounded, keep, format_timestamp(ctx.now))
                .is_ok()
            {
                let _ = sys.save(ctx.revert_path, &store);
            }
        }
    }
    Ok(Applied {
        now,
        restart: change.id == TunableId::Pagefile,
        bytes_before: state.current_bytes,
        bytes_after,
    })
}

/// The Tunable as it is now, and the facts behind it.
pub(crate) fn look(
    id: &TunableId,
    ctx: &ApplyContext<'_>,
    sys: &dyn TunableSystem,
) -> Option<(TunableState, Facts)> {
    let facts = sys.facts(ctx.volume);
    let state = propose(&facts).into_iter().find(|s| s.id == *id)?;
    Some((state, facts))
}

/// Whether the chosen value is still as good as what would be offered now.
/// Pagefile needs move all the time, so there a larger one is fine as well.
fn covers(chosen: &TunableValue, offered: &TunableValue) -> bool {
    match (chosen, offered) {
        (
            TunableValue::Pagefile(PagefileSetting::Files(a)),
            TunableValue::Pagefile(PagefileSetting::Files(b)),
        ) => {
            a.len() == b.len()
                && b.iter().all(|need| {
                    a.iter().any(|e| {
                        e.is_at(&need.path)
                            && e.is_system_managed() == need.is_system_managed()
                            && e.initial_mb >= need.initial_mb
                            && e.maximum_mb >= need.maximum_mb
                    })
                })
        }
        _ => chosen.same_as(offered),
    }
}

/// A bin limit below what the bin holds makes the next delete remove the
/// oldest items for good (R30).
fn below_bin_contents(change: &TunableChange, state: &TunableState, total_bytes: u64) -> bool {
    match (&change.id, &change.to) {
        (TunableId::RecycleBinLimit, TunableValue::MaxBytes(max)) => {
            // Windows' default is a limit too.
            let max = max.unwrap_or_else(|| default_bin_limit(total_bytes));
            state.current_bytes.is_none_or(|used| used > max)
        }
        _ => false,
    }
}

/// Whether `now` is what setting `to` leads to.
fn reached(to: &TunableValue, now: &TunableValue) -> bool {
    match (to, now) {
        // The default size may be reported as its percentage.
        (
            TunableValue::Hibernation(HibernationMode::Full { percent: 0 }),
            TunableValue::Hibernation(HibernationMode::Full { .. }),
        ) => true,
        (TunableValue::MaxBytes(Some(a)), TunableValue::MaxBytes(Some(b))) => {
            a.abs_diff(*b) < 1 << 20
        }
        _ => now.same_as(to),
    }
}

/// The running Windows.
pub(crate) struct Windows;

impl TunableSystem for Windows {
    fn facts(&self, volume: &VolumeInfo) -> Facts {
        read_facts(volume)
    }

    fn set(&self, change: &TunableChange, ctx: &ApplyContext<'_>) -> Result<(), SetError> {
        match (&change.id, &change.from, &change.to) {
            (
                TunableId::Hibernation,
                TunableValue::Hibernation(from),
                TunableValue::Hibernation(to),
            ) => hibernation::set(*from, *to, &|args| run_system("powercfg.exe", args)),
            (TunableId::Pagefile, TunableValue::Pagefile(from), TunableValue::Pagefile(to)) => {
                let _privilege = PrivilegeGuard::create_pagefile().map_err(SetError::unchanged)?;
                pagefile::set(from, to, &pagefile::Wmi)
            }
            (TunableId::SystemRestore, _, TunableValue::MaxBytes(max)) => {
                let args = shadow::vssadmin_args(&ctx.volume.root, *max)
                    .ok_or_else(|| SetError::unchanged("not a drive"))?;
                match run_system("vssadmin.exe", &args) {
                    Ok(0) => Ok(()),
                    Ok(code) => Err(SetError::unchanged(format!(
                        "vssadmin.exe exited with code {code}"
                    ))),
                    Err(e) => Err(SetError::unchanged(e)),
                }
            }
            (TunableId::ReservedStorage, _, TunableValue::Enabled(on)) => {
                reserved::set_enabled(*on).map_err(|e| match e {
                    DismError::Unsupported => SetError::Blocked(Blocked::Unsupported),
                    DismError::NeedsElevation => SetError::Blocked(Blocked::NeedsElevation),
                    DismError::InUse => SetError::Blocked(Blocked::InUse),
                    DismError::Other(e) => SetError::unchanged(e),
                })
            }
            (TunableId::RecycleBinLimit, _, TunableValue::MaxBytes(max)) => {
                bin::set(ctx.volume, *max)
            }
            (TunableId::VirtualDisk(path), ..) => {
                let path: Vec<u16> = path.encode_utf16().collect();
                vhd::compact(&path, ctx.protection, ctx.cancel)
            }
            (id, _, to) => Err(SetError::unchanged(format!("{to} is not a value for {id}"))),
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use std::cell::{Cell, RefCell};

    use super::super::propose::tests::facts;
    use super::super::propose::{Fact, TunableState};
    use super::super::revert::RevertStatus;
    use super::*;
    use crate::cleanup::ProtectedPaths;
    use crate::cleanup::delete::tests::Fixture;

    const GIB: u64 = 1 << 30;

    type OnSet = Box<dyn Fn(&TunableChange) -> Option<SetError>>;

    /// A machine that exists only in `facts` and records what it is asked.
    pub(crate) struct Fake {
        pub(crate) facts: RefCell<Facts>,
        pub(crate) calls: RefCell<Vec<&'static str>>,
        pub(crate) save_fails: Cell<bool>,
        /// Whether `set` does anything.
        pub(crate) deaf: Cell<bool>,
        /// Fails a change.
        pub(crate) on_set: Option<OnSet>,
    }

    impl Fake {
        pub(crate) fn new(facts: Facts) -> Self {
            Fake {
                facts: RefCell::new(facts),
                calls: RefCell::default(),
                save_fails: Cell::new(false),
                deaf: Cell::new(false),
                on_set: None,
            }
        }

        pub(crate) fn state(&self, id: &TunableId) -> TunableState {
            propose(&self.facts.borrow())
                .into_iter()
                .find(|s| s.id == *id)
                .unwrap()
        }

        pub(crate) fn current(&self, id: &TunableId) -> TunableValue {
            self.state(id).current.unwrap()
        }

        /// The change to a Tunable's choice number `n`.
        pub(crate) fn choice(&self, id: TunableId, n: usize) -> TunableChange {
            let s = self.state(&id);
            TunableChange {
                id,
                from: s.current.unwrap(),
                to: s.choices[n].value.clone(),
            }
        }
    }

    impl TunableSystem for Fake {
        fn facts(&self, _: &VolumeInfo) -> Facts {
            self.calls.borrow_mut().push("facts");
            self.facts.borrow().clone()
        }

        fn set(&self, change: &TunableChange, _: &ApplyContext<'_>) -> Result<(), SetError> {
            self.calls.borrow_mut().push("set");
            if let Some(e) = self.on_set.as_ref().and_then(|f| f(change)) {
                return Err(e);
            }
            if self.deaf.get() {
                return Ok(());
            }
            let mut f = self.facts.borrow_mut();
            let f = &mut *f;
            match (&change.id, &change.to) {
                (TunableId::Hibernation, TunableValue::Hibernation(m)) => {
                    let Fact::Known(h) = &mut f.hibernation else {
                        panic!()
                    };
                    h.enabled = *m != HibernationMode::Off;
                    h.can_hibernate = matches!(m, HibernationMode::Full { .. });
                    h.file_bytes = match m {
                        HibernationMode::Off => 0,
                        HibernationMode::Reduced => 3 * GIB,
                        HibernationMode::Full { .. } => 6 * GIB,
                    };
                }
                (TunableId::Pagefile, TunableValue::Pagefile(p)) => {
                    let Fact::Known(facts) = &mut f.pagefile else {
                        panic!()
                    };
                    facts.setting = p.clone();
                }
                (TunableId::SystemRestore, TunableValue::MaxBytes(m)) => {
                    let Fact::Known(Some(s)) = &mut f.shadow else {
                        panic!()
                    };
                    s.max = *m;
                    s.allocated = s.allocated.min(m.unwrap_or(u64::MAX));
                }
                (TunableId::RecycleBinLimit, TunableValue::MaxBytes(m)) => {
                    let Fact::Known(b) = &mut f.bin else { panic!() };
                    b.max = *m;
                }
                (TunableId::ReservedStorage, TunableValue::Enabled(on)) => {
                    let Fact::Known(r) = &mut f.reserved else {
                        panic!()
                    };
                    r.enabled = *on;
                }
                (TunableId::VirtualDisk(_), _) => f.disks[0].allocated /= 3,
                other => panic!("{other:?}"),
            }
            Ok(())
        }

        fn save(&self, path: &Path, store: &RevertStore) -> io::Result<()> {
            self.calls.borrow_mut().push("save");
            if self.save_fails.get() {
                return Err(io::Error::other("no space"));
            }
            save_reverts(path, store)
        }
    }

    struct Setup {
        dir: Fixture,
        volume: VolumeInfo,
        protection: ProtectionIndex,
        accepted: Vec<Loss>,
        cancel: CancelToken,
    }

    /// Every loss, as a user who agreed to all of them.
    pub(crate) const ALL: [Loss; 5] = [
        Loss::Hibernate,
        Loss::FastStartup,
        Loss::OldestRestorePoints { copies: 1 },
        Loss::UpdateSpaceGuarantee,
        Loss::CrashDumpMayNotFit,
    ];

    impl Setup {
        fn new(tag: &str) -> Self {
            Setup {
                dir: Fixture::new(tag),
                volume: VolumeInfo {
                    root: r"C:\".into(),
                    label: String::new(),
                    file_system: "NTFS".into(),
                    total_bytes: 500 * GIB,
                    free_bytes: 0,
                    bytes_per_cluster: 4096,
                    kind: crate::volume::VolumeKind::Fixed,
                    serial: None,
                },
                protection: ProtectionIndex::new(&ProtectedPaths::default()),
                accepted: ALL.to_vec(),
                cancel: CancelToken::default(),
            }
        }

        fn apply(&self, c: &TunableChange, goal: Goal, f: &Fake) -> Result<Applied, ApplyError> {
            f.calls.borrow_mut().clear();
            let ctx = ApplyContext {
                volume: &self.volume,
                protection: &self.protection,
                revert_path: &self.path(),
                accepted: &self.accepted,
                cancel: &self.cancel,
                now: 0,
            };
            apply(c, goal, &ctx, f)
        }

        fn path(&self) -> std::path::PathBuf {
            self.dir.path("revert.toml")
        }

        fn status(&self, id: &TunableId, f: &Fake) -> RevertStatus {
            load_reverts(&self.path())
                .unwrap()
                .status(id, r"C:\", &f.current(id))
        }
    }

    #[test]
    fn apply_records_before_changing() {
        let s = Setup::new("ap-order");
        let f = Fake::new(facts());
        for (id, n) in [
            (TunableId::Hibernation, 0),
            (TunableId::Pagefile, 0),
            (TunableId::SystemRestore, 1),
            (TunableId::ReservedStorage, 0),
            (TunableId::RecycleBinLimit, 1),
        ] {
            let was = f.current(&id);
            let c = f.choice(id.clone(), n);
            let a = s.apply(&c, Goal::Offered, &f).unwrap();
            assert_eq!(*f.calls.borrow(), ["facts", "save", "set", "facts"]);
            assert!(a.now.same_as(&c.to));
            assert_eq!(a.restart, id == TunableId::Pagefile);
            assert_eq!(s.status(&id, &f), RevertStatus::Available(was));
        }
    }

    #[test]
    fn disks_have_no_record() {
        let s = Setup::new("ap-disk");
        let f = Fake::new(facts());
        let id = TunableId::VirtualDisk(r"C:\w\ext4.vhdx".into());
        let c = f.choice(id, 0);
        // It grew since the user looked.
        f.facts.borrow_mut().disks[0].allocated = 12 * GIB;
        let a = s.apply(&c, Goal::Offered, &f).unwrap();
        assert_eq!(*f.calls.borrow(), ["facts", "set", "facts"]);
        assert_eq!(
            (a.bytes_before, a.bytes_after),
            (Some(12 * GIB), Some(4 * GIB))
        );
        assert!(!s.path().exists());
    }

    #[test]
    fn protected_disk_is_left_alone() {
        let mut s = Setup::new("ap-prot");
        let mut p = ProtectedPaths::default();
        let dir: Vec<u16> = r"C:\w".encode_utf16().collect();
        p.add(&dir, crate::cleanup::Protect::Subtree);
        s.protection = ProtectionIndex::new(&p);
        let f = Fake::new(facts());
        let c = f.choice(TunableId::VirtualDisk(r"C:\w\ext4.vhdx".into()), 0);
        let r = s.apply(&c, Goal::Offered, &f);
        assert!(matches!(r, Err(ApplyError::Blocked(Blocked::Protected))));
        assert_eq!(*f.calls.borrow(), ["facts"]);
    }

    #[test]
    fn apply_refuses_a_changed_value() {
        let s = Setup::new("ap-changed");
        let f = Fake::new(facts());
        let mut c = f.choice(TunableId::SystemRestore, 1);
        c.from = TunableValue::MaxBytes(Some(90 * GIB));
        let r = s.apply(&c, Goal::Offered, &f);
        assert!(matches!(r, Err(ApplyError::ChangedSince(_))), "{r:?}");
        assert_eq!(*f.calls.borrow(), ["facts"]);
    }

    #[test]
    fn apply_refuses_when_no_longer_offered() {
        let s = Setup::new("ap-offer");
        let f = Fake::new(facts());
        let mut c = f.choice(TunableId::SystemRestore, 1);
        c.to = TunableValue::MaxBytes(Some(77 * GIB));
        let r = s.apply(&c, Goal::Offered, &f);
        assert!(matches!(r, Err(ApplyError::NotOffered)), "{r:?}");
        // A pagefile that has become too small is refused, a larger one not.
        let c = f.choice(TunableId::Pagefile, 0);
        f.facts.borrow_mut().commit_peak_bytes = 24 * GIB;
        let r = s.apply(&c, Goal::Offered, &f);
        assert!(matches!(r, Err(ApplyError::NotOffered)), "{r:?}");
        assert_eq!(*f.calls.borrow(), ["facts"]);
        let c = f.choice(TunableId::Pagefile, 0);
        f.facts.borrow_mut().commit_peak_bytes = 10 * GIB;
        s.apply(&c, Goal::Offered, &f).unwrap();
    }

    #[test]
    fn apply_needs_elevation() {
        let s = Setup::new("ap-elev");
        let f = Fake::new(facts());
        f.facts.borrow_mut().elevated = false;
        let r = s.apply(&f.choice(TunableId::Hibernation, 0), Goal::Offered, &f);
        assert!(matches!(
            r,
            Err(ApplyError::Blocked(Blocked::NeedsElevation))
        ));
        s.apply(&f.choice(TunableId::RecycleBinLimit, 0), Goal::Offered, &f)
            .unwrap();
    }

    #[test]
    fn recorded_value_may_be_larger_than_any_offer() {
        let s = Setup::new("ap-goal");
        let f = Fake::new(facts());
        let c = f.choice(TunableId::Hibernation, 1);
        s.apply(&c, Goal::Offered, &f).unwrap();
        let back = TunableChange {
            id: c.id,
            from: c.to,
            to: c.from,
        };
        let r = s.apply(&back, Goal::Offered, &f);
        assert!(matches!(r, Err(ApplyError::NotOffered)));
        s.apply(&back, Goal::Recorded, &f).unwrap();
        assert!(f.current(&back.id).same_as(&back.to));
        let mut odd = f.choice(TunableId::Hibernation, 1);
        odd.to = TunableValue::Hibernation(HibernationMode::Full { percent: 250 });
        let r = s.apply(&odd, Goal::Recorded, &f);
        assert!(matches!(r, Err(ApplyError::NotOffered)));
    }

    #[test]
    fn pagefile_reverts_before_the_restart() {
        let s = Setup::new("ap-pagerev");
        let f = Fake::new(facts());
        let id = TunableId::Pagefile;
        s.apply(&f.choice(id.clone(), 0), Goal::Offered, &f)
            .unwrap();
        // As if Windows still used a file outside the new range.
        match &mut f.facts.borrow_mut().pagefile {
            Fact::Known(p) => p.in_use[0].1 = 20 * GIB,
            _ => unreachable!(),
        }
        assert_eq!(f.state(&id).blocked, Some(Blocked::RestartPending));
        let back = TunableChange {
            from: f.current(&id),
            to: TunableValue::Pagefile(PagefileSetting::Automatic),
            id,
        };
        s.apply(&back, Goal::Recorded, &f).unwrap();
    }

    #[test]
    fn apply_without_record_changes_nothing() {
        let s = Setup::new("ap-norec");
        let f = Fake::new(facts());
        let c = f.choice(TunableId::Hibernation, 0);
        f.save_fails.set(true);
        let r = s.apply(&c, Goal::Offered, &f);
        assert!(matches!(r, Err(ApplyError::Record(_))));
        assert_eq!(*f.calls.borrow(), ["facts", "save"]);
        // Nor with a file that cannot be read.
        f.save_fails.set(false);
        std::fs::write(s.path(), "nonsense").unwrap();
        let r = s.apply(&c, Goal::Offered, &f);
        assert!(matches!(r, Err(ApplyError::Record(_))));
        assert_eq!(*f.calls.borrow(), ["facts"]);
    }

    #[test]
    fn apply_read_back_mismatch_is_failed() {
        let s = Setup::new("ap-deaf");
        let f = Fake::new(facts());
        f.deaf.set(true);
        let c = f.choice(TunableId::Hibernation, 0);
        let r = s.apply(&c, Goal::Offered, &f);
        assert!(
            matches!(
                r,
                Err(ApplyError::Failed {
                    rolled_back: None,
                    ..
                })
            ),
            "{r:?}"
        );
        assert_eq!(s.status(&c.id, &f), RevertStatus::None);
    }

    #[test]
    fn failed_change_keeps_the_record_only_when_not_rolled_back() {
        for (rolled_back, kept) in [(None, 0), (Some(true), 0), (Some(false), 1)] {
            let s = Setup::new("ap-fail");
            let mut f = Fake::new(facts());
            f.on_set = Some(Box::new(move |_| {
                Some(SetError::Failed {
                    message: "x".into(),
                    rolled_back,
                })
            }));
            let c = f.choice(TunableId::Hibernation, 0);
            s.apply(&c, Goal::Offered, &f).unwrap_err();
            let store = load_reverts(&s.path()).unwrap();
            assert_eq!(store.records().len(), kept, "{rolled_back:?}");
        }
    }

    #[test]
    fn cancelled_apply_does_nothing() {
        let s = Setup::new("ap-cancel");
        let f = Fake::new(facts());
        s.cancel.cancel();
        let r = s.apply(&f.choice(TunableId::Hibernation, 0), Goal::Offered, &f);
        assert!(matches!(r, Err(ApplyError::Cancelled)));
        assert_eq!(*f.calls.borrow(), ["facts"]);
    }

    #[test]
    fn bin_limit_rechecks_contents() {
        let s = Setup::new("ap-bin");
        let f = Fake::new(facts());
        let c = f.choice(TunableId::RecycleBinLimit, 0);
        let hold = |bytes| match &mut f.facts.borrow_mut().bin {
            Fact::Known(b) => b.used = bytes,
            _ => unreachable!(),
        };
        hold(20 * GIB);
        for goal in [Goal::Offered, Goal::Recorded] {
            let r = s.apply(&c, goal, &f);
            assert!(matches!(r, Err(ApplyError::NotOffered)));
            assert_eq!(*f.calls.borrow(), ["facts"]);
        }
        // Windows' default is 5%, 25 GiB here: a limit like any other.
        match &mut f.facts.borrow_mut().bin {
            Fact::Known(b) => b.max = Some(100 * GIB),
            _ => unreachable!(),
        }
        let back = TunableChange {
            from: f.current(&c.id),
            to: TunableValue::MaxBytes(None),
            id: c.id,
        };
        hold(25 * GIB + 1);
        let r = s.apply(&back, Goal::Recorded, &f);
        assert!(matches!(r, Err(ApplyError::NotOffered)));
        hold(25 * GIB);
        s.apply(&back, Goal::Recorded, &f).unwrap();
    }

    #[test]
    fn a_loss_that_is_new_stops_the_change() {
        let mut s = Setup::new("ap-loss");
        let f = Fake::new(facts());
        let used = |bytes| match &mut f.facts.borrow_mut().shadow {
            Fact::Known(Some(s)) => s.allocated = bytes,
            _ => unreachable!(),
        };
        used(20 * GIB);
        let id = TunableId::SystemRestore;
        let c = f.choice(id.clone(), 1);
        // Nothing was lost when the user agreed to 25 GiB.
        s.accepted = f.state(&id).choices[1].loses.clone();
        assert!(s.accepted.is_empty());
        used(30 * GIB);
        let r = s.apply(&c, Goal::Offered, &f);
        assert!(
            matches!(&r, Err(ApplyError::Loses(l)) if l.len() == 1),
            "{r:?}"
        );
        assert_eq!(*f.calls.borrow(), ["facts"]);
        // Another number of restore points is the same loss.
        s.accepted = vec![Loss::OldestRestorePoints { copies: 1 }];
        s.apply(&c, Goal::Offered, &f).unwrap();
    }

    #[test]
    fn unknown_outcome_keeps_the_record() {
        let s = Setup::new("ap-unknown");
        let mut f = Fake::new(facts());
        f.on_set = Some(Box::new(|_| Some(SetError::Unknown("late".into()))));
        let id = TunableId::Pagefile;
        let was = f.current(&id);
        let c = f.choice(id.clone(), 0);
        let r = s.apply(&c, Goal::Offered, &f);
        assert!(matches!(r, Err(ApplyError::Unknown(_))), "{r:?}");
        // Windows does it after all: it can be reverted.
        match &mut f.facts.borrow_mut().pagefile {
            Fact::Known(p) => {
                let TunableValue::Pagefile(to) = c.to else {
                    unreachable!()
                };
                p.setting = to;
            }
            _ => unreachable!(),
        }
        assert_eq!(s.status(&id, &f), RevertStatus::Available(was));
    }

    #[test]
    fn failed_revert_keeps_the_first_original() {
        let s = Setup::new("ap-orig");
        let mut f = Fake::new(facts());
        let id = TunableId::SystemRestore;
        let was = f.current(&id);
        s.apply(&f.choice(id.clone(), 1), Goal::Offered, &f)
            .unwrap();
        // Something else changes it, and the forced revert fails halfway.
        match &mut f.facts.borrow_mut().shadow {
            Fact::Known(Some(s)) => s.max = Some(33 * GIB),
            _ => unreachable!(),
        }
        f.on_set = Some(Box::new(|_| {
            Some(SetError::Failed {
                message: "x".into(),
                rolled_back: Some(false),
            })
        }));
        let back = TunableChange {
            id: id.clone(),
            from: f.current(&id),
            to: was.clone(),
        };
        s.apply(&back, Goal::Recorded, &f).unwrap_err();
        let store = load_reverts(&s.path()).unwrap();
        assert_eq!(store.records()[0].original, was);
    }
}

/// Tests that change the machine they run on and put it back. Only CI sets
/// `SPACE_HUNTER_TUNABLE_TESTS`; anywhere else they do nothing.
#[cfg(test)]
pub(crate) mod machine_tests {
    use super::*;
    use crate::cleanup::delete::tests::Fixture;
    use crate::cleanup::{Environment, ProtectedPaths, RevertOptions, RunContext, revert_tunable};
    use crate::tunable::propose::MIN_SHADOW;
    use crate::tunable::revert::RevertStatus;
    use crate::tunable::{Fact, PagefileEntry};
    use crate::volume::list_volumes;

    const GIB: u64 = 1 << 30;

    pub(crate) fn allowed() -> bool {
        let yes = std::env::var_os("SPACE_HUNTER_TUNABLE_TESTS").is_some_and(|v| v == "1");
        eprintln!("machine test: {}", if yes { "running" } else { "skipped" });
        yes
    }

    /// The Volume that starts with `drive`.
    fn volume(drive: &str) -> VolumeInfo {
        list_volumes()
            .into_iter()
            .find(|v| v.root.to_lowercase().starts_with(&drive.to_lowercase()))
            .unwrap()
    }

    fn system_volume() -> VolumeInfo {
        volume(&std::env::var("SystemDrive").unwrap())
    }

    /// Sets `id` to `to`, checks it, reverts it through the public function
    /// and checks that everything is as before. Reverts on a panic too.
    fn round_trip(volume: &VolumeInfo, id: &TunableId, to: TunableValue) -> Applied {
        let f = Fixture::new("machine");
        let protection = ProtectionIndex::new(&ProtectedPaths::default());
        let env = Environment::default();
        let run = RunContext {
            volume,
            env: &env,
            protection: &protection,
            log_path: f.path("log.txt"),
            revert_path: f.path("revert.toml"),
        };
        struct Restore<'a>(&'a RunContext<'a>, &'a TunableId);
        impl Drop for Restore<'_> {
            fn drop(&mut self) {
                if std::thread::panicking() {
                    let how = RevertOptions {
                        even_if_changed: true,
                        accepted: tests::ALL.to_vec(),
                    };
                    eprintln!("{:?}", revert_tunable(self.1, self.0, &how));
                }
            }
        }
        let _restore = Restore(&run, id);
        let ctx = ApplyContext {
            volume,
            protection: &protection,
            revert_path: &run.revert_path,
            accepted: &tests::ALL,
            cancel: &CancelToken::default(),
            now: crate::system::now_filetime(),
        };
        let current = || {
            let (s, _) = look(id, &ctx, &Windows).unwrap();
            s.current
                .unwrap_or_else(|| panic!("unreadable: {:?}", s.blocked))
        };
        let from = current();
        eprintln!("{id}: {from} -> {to}");
        let change = TunableChange {
            id: id.clone(),
            from: from.clone(),
            to: to.clone(),
        };
        let done = apply(&change, Goal::Recorded, &ctx, &Windows).unwrap();
        assert!(reached(&to, &current()), "{}", current());
        assert_eq!(
            load_reverts(&run.revert_path)
                .unwrap()
                .status(id, &volume.root, &current()),
            RevertStatus::Available(from.clone())
        );
        revert_tunable(id, &run, &RevertOptions::default()).unwrap();
        assert!(current().same_as(&from), "{} is not {from}", current());
        done
    }

    #[test]
    fn pagefile_setting_round_trips() {
        if !allowed() {
            return;
        }
        let Fact::Known(p) = read_facts(&system_volume()).pagefile else {
            panic!("the pagefile setting is unreadable");
        };
        eprintln!("{p:?}");
        if p.temporary {
            // Some CI machines start like this. The setting is not offered
            // then, and what is in use is not what is configured.
            eprintln!("machine test: skipped, the pagefile is a temporary one");
            return;
        }
        let path = p.in_use.first().expect("a pagefile in use").0.clone();
        let custom = PagefileSetting::Files(vec![PagefileEntry {
            path: path.clone(),
            initial_mb: 1024,
            maximum_mb: 9000,
        }]);
        let done = round_trip(
            &volume(&path[..2]),
            &TunableId::Pagefile,
            TunableValue::Pagefile(custom),
        );
        assert!(done.restart);
    }

    #[test]
    fn shadow_limit_round_trips() {
        if !allowed() {
            return;
        }
        let v = system_volume();
        let drive = &v.root[..2];
        let vssadmin = |args: &str| {
            let args: Vec<String> = args.split(' ').map(String::from).collect();
            run_system("vssadmin.exe", &args).unwrap()
        };
        // A server command; it fails when there is storage already.
        let added = vssadmin(&format!(
            "add shadowstorage /for={drive} /on={drive} /maxsize=3GB"
        )) == 0;
        eprintln!("added: {added}; {:?}", read_facts(&v).shadow);
        for to in [Some(GIB), Some(MIN_SHADOW), None] {
            round_trip(&v, &TunableId::SystemRestore, TunableValue::MaxBytes(to));
        }
        if added {
            vssadmin(&format!(
                "delete shadowstorage /for={drive} /on={drive} /quiet"
            ));
        }
    }

    #[test]
    fn reserved_storage_reads_or_is_unsupported() {
        if !allowed() {
            return;
        }
        // Never switched here: only read.
        let r = read_facts(&system_volume()).reserved;
        eprintln!("{r:?}");
        assert!(matches!(r, Fact::Known(_) | Fact::Unsupported), "{r:?}");
    }

    #[test]
    fn bin_limit_round_trips_for_real() {
        if !allowed() {
            return;
        }
        round_trip(
            &system_volume(),
            &TunableId::RecycleBinLimit,
            TunableValue::MaxBytes(Some(GIB)),
        );
    }
}
