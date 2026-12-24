//! Running a Cleanup Plan: the report types (pure) and, on Windows,
//! `run_plan`, which re-checks the plan's warnings against the live system,
//! runs the items in a fixed order and writes the log (R23).

use std::fmt;
use std::io;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, AtomicUsize};
use std::time::Duration;

use super::plan::PlanWarning;

/// Why one entry was left in place.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum SkipReason {
    /// Another process holds it open without sharing delete, or locks it.
    Locked,
    AccessDenied,
    /// The OS-reported final path is a Protected Path.
    Protected,
    /// A cloud placeholder: deleting or opening it would involve the provider.
    Cloud,
    /// It no longer matches the plan: the path now leads elsewhere (a link
    /// was put in the way), it is another kind of entry, or a required
    /// sibling is gone.
    Changed,
    /// Too long for the shell recycle call. For a folder that would have
    /// been recycled whole, the path below it that is too long.
    TooLong,
    /// Recycling it would overflow the Recycle Bin, which would delete it
    /// for good instead; it was not sent.
    WouldNotFitInBin,
    /// A path component ends in `.` or a space, or is a reserved device
    /// name: the shell would re-parse it, so it was not sent.
    UnsafeName,
    /// Any other Win32 error code.
    Other(u32),
}

/// One entry a run left in place, with its path and the reason.
#[derive(Clone, Debug)]
pub struct Skipped {
    pub path: Vec<u16>,
    pub reason: SkipReason,
}

/// At most this many skipped entries are kept per target (R23); all of them
/// are counted.
pub const MAX_SKIPPED: usize = 1000;

/// What disposing of one plan target did.
#[derive(Default, Debug)]
pub struct TargetOutcome {
    /// Allocated bytes actually freed: only files whose last link was removed.
    pub freed: u64,
    pub files: u64,
    pub dirs: u64,
    /// The first [`MAX_SKIPPED`] skipped entries.
    pub skipped: Vec<Skipped>,
    /// Every skipped entry, kept or not.
    pub skipped_count: u64,
}

impl TargetOutcome {
    /// Records one skipped entry, keeping at most [`MAX_SKIPPED`].
    pub(crate) fn skip(&mut self, path: Vec<u16>, reason: SkipReason) {
        self.skipped_count += 1;
        if self.skipped.len() < MAX_SKIPPED {
            self.skipped.push(Skipped { path, reason });
        }
    }
}

/// Live counters a UI polls while a plan runs.
#[derive(Default, Debug)]
pub struct CleanupProgress {
    /// Files (and links) removed so far.
    pub files: AtomicU64,
    /// Allocated bytes freed so far.
    pub bytes: AtomicU64,
    /// Index of the plan item running now.
    pub item: AtomicUsize,
}

/// Why a run stopped.
#[derive(Debug)]
pub enum CleanupError {
    Cancelled,
    /// The log could not be opened; nothing ran. (A log that fails once a
    /// run has started is reported in [`CleanupReport::log_error`].)
    Log(io::Error),
    Io(io::Error),
}

impl fmt::Display for CleanupError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Cancelled => f.write_str("cleanup was cancelled"),
            Self::Log(e) => write!(f, "cleanup log: {e}"),
            Self::Io(e) => write!(f, "cleanup: {e}"),
        }
    }
}

impl std::error::Error for CleanupError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Cancelled => None,
            Self::Log(e) | Self::Io(e) => Some(e),
        }
    }
}

impl From<io::Error> for CleanupError {
    fn from(e: io::Error) -> Self {
        Self::Io(e)
    }
}

/// What became of one plan item.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ItemStatus {
    /// Ran to the end with nothing skipped.
    Done,
    /// Ran to the end, but some entries were skipped.
    Partial,
    /// Not run because this warning still applied when the run started.
    NotRun(PlanWarning),
    /// Not started: the run was cancelled, or its log stopped being
    /// writable, before this item's turn.
    NotStarted,
    /// Stopped by an error; the run went on with the next item.
    Failed(String),
    /// Running when the run was cancelled; what it did so far is reported.
    Cancelled,
}

/// What running one plan item did.
#[derive(Clone, Debug)]
pub struct ItemReport {
    /// The item's index in the plan.
    pub item: usize,
    pub status: ItemStatus,
    /// Allocated bytes freed on the Volume: by permanent delete, emptying
    /// the Recycle Bin, or DISM (the Volume's free-space change).
    pub freed_now: u64,
    /// Bytes this item recycled that the Recycle Bin grew by.
    pub sent_to_bin: u64,
    /// Bytes this item recycled that did not show up in the Recycle Bin, or
    /// while the bin could not be queried, so they may have been deleted for
    /// good (best effort). Not counted in `sent_to_bin`.
    pub unverified_recycle: u64,
    /// Files and links removed or recycled.
    pub files: u64,
    /// The first [`MAX_SKIPPED`] skipped entries across the item's targets.
    pub skipped: Vec<Skipped>,
    /// Every skipped entry, kept or not.
    pub skipped_count: u64,
    /// Its change takes effect, and frees its space, after a restart.
    pub restart_needed: bool,
}

impl ItemReport {
    #[cfg_attr(not(windows), allow(dead_code))]
    fn new(item: usize) -> Self {
        ItemReport {
            item,
            status: ItemStatus::NotStarted,
            freed_now: 0,
            sent_to_bin: 0,
            unverified_recycle: 0,
            files: 0,
            skipped: Vec::new(),
            skipped_count: 0,
            restart_needed: false,
        }
    }
}

/// What running a plan did.
#[derive(Clone, Debug)]
pub struct CleanupReport {
    /// One per plan item, in plan order (`items[i].item == i`).
    pub items: Vec<ItemReport>,
    pub freed_now: u64,
    pub sent_to_bin: u64,
    /// The Volume's free bytes after the run minus before; 0 when either
    /// could not be read.
    pub free_space_delta: i64,
    /// The Volume's free bytes before and after the run, if both could be
    /// read.
    pub free_space: Option<(u64, u64)>,
    pub cancelled: bool,
    /// Something the run changed takes effect after a restart.
    pub restart_needed: bool,
    pub elapsed: Duration,
    pub log_path: PathBuf,
    /// Why the log stopped being writable during the run, if it did. No
    /// item started after that ([`ItemStatus::NotStarted`]), and the log
    /// may lack lines for what ran.
    pub log_error: Option<String>,
}

#[cfg(windows)]
pub use windows::{RevertError, RevertOptions, RevertReport, RunContext, revert_tunable, run_plan};
#[cfg(all(windows, test))]
use windows::{RunHooks, revert_with, run_with, skip_lines};

#[cfg(windows)]
mod windows {
    use std::io;
    use std::path::{Path, PathBuf};
    use std::sync::atomic::Ordering;
    use std::time::Instant;

    use super::{
        CleanupError, CleanupProgress, CleanupReport, ItemReport, ItemStatus, MAX_SKIPPED,
        SkipReason, Skipped, TargetOutcome,
    };
    use crate::cleanup::delete::delete_target;
    use crate::cleanup::env::Environment;
    use crate::cleanup::log::{CleanupLog, escape_path, format_timestamp};
    use crate::cleanup::plan::{
        CleanupPlan, PlanAction, PlanContext, PlanItem, PlanTarget, PlanWarning, RecycleCapacity,
    };
    use crate::cleanup::protect::ProtectionIndex;
    use crate::cleanup::shell::{
        BinBudget, RecycleBinInfo, RecycleTally, component_store_cleanup, empty_recycle_bin,
        query_recycle_bin, recycle_capacity, recycle_target,
    };
    use crate::cleanup::{Disposal, RiskLevel};
    use crate::scan::CancelToken;
    use crate::system::{
        ExposePlaceholders, PrivilegeGuard, free_bytes, is_elevated, now_filetime,
        running_processes,
    };
    use crate::tunable::apply::{
        ApplyContext, ApplyError, Goal, TunableSystem, Windows, apply, look,
    };
    use crate::tunable::revert::{RevertLock, RevertStatus, load_reverts};
    use crate::tunable::{Blocked, Loss, TunableChange, TunableId, TunableValue};
    use crate::volume::VolumeInfo;

    /// What [`run_plan`] runs against.
    pub struct RunContext<'a> {
        /// The plan's Volume.
        pub volume: &'a VolumeInfo,
        pub env: &'a Environment,
        /// Re-checked against every final path at run time.
        pub protection: &'a ProtectionIndex,
        /// Appended to; its folder must exist.
        pub log_path: PathBuf,
        /// Where what Tunables were before is kept
        /// ([`revert_path`](crate::config::revert_path)); its folder must
        /// exist.
        pub revert_path: PathBuf,
    }

    type DeleteFn = fn(
        &PlanTarget,
        &ProtectionIndex,
        i64,
        &CancelToken,
        &CleanupProgress,
        &mut TargetOutcome,
    ) -> Result<(), CleanupError>;
    type RecycleFn = fn(
        &PlanTarget,
        &ProtectionIndex,
        i64,
        &CancelToken,
        &mut BinBudget<'_>,
        &mut TargetOutcome,
    ) -> Result<(), CleanupError>;

    /// Everything a run asks of the system. [`run_plan`] uses the real
    /// functions; tests swap in fakes so no test reaches the shell, the
    /// Recycle Bin or DISM.
    pub(super) struct RunHooks<'a> {
        pub(super) elevated: fn() -> bool,
        pub(super) running: fn() -> Vec<String>,
        pub(super) free_bytes: fn(&str) -> io::Result<u64>,
        pub(super) capacity: fn(&VolumeInfo) -> RecycleCapacity,
        pub(super) query_bin: fn(&str) -> io::Result<RecycleBinInfo>,
        pub(super) empty_bin: fn(&str) -> io::Result<()>,
        pub(super) recycle: RecycleFn,
        pub(super) delete: DeleteFn,
        pub(super) dism: fn() -> Result<(), CleanupError>,
        pub(super) now: fn() -> i64,
        pub(super) expose: fn() -> io::Result<ExposePlaceholders>,
        pub(super) open_log: fn(&Path) -> io::Result<CleanupLog>,
        pub(super) tunables: &'a dyn TunableSystem,
    }

    const REAL: RunHooks<'static> = RunHooks {
        elevated: is_elevated,
        running: running_processes,
        free_bytes,
        capacity: recycle_capacity,
        query_bin: query_recycle_bin,
        empty_bin: empty_recycle_bin,
        recycle: recycle_target,
        delete: delete_target,
        dism: component_store_cleanup,
        now: now_filetime,
        expose: ExposePlaceholders::new,
        open_log: CleanupLog::open,
        tunables: &Windows,
    };

    /// Runs `plan`, the only place anything is deleted, recycled or emptied.
    ///
    /// 1. The log is opened first; without it nothing runs
    ///    ([`CleanupError::Log`]).
    /// 2. The plan's warnings are recomputed from the live system. An item
    ///    with a blocking warning (a running app not acknowledged, missing
    ///    elevation, a Recycle Bin that would overflow or is disabled, an
    ///    unconfirmed permanent delete) is [`ItemStatus::NotRun`]. Whether
    ///    the Recycle Bin would overflow is decided once the plan has emptied
    ///    it, when it does; everything else before the first item runs.
    /// 3. Items run in this order: emptying the Recycle Bin (so what this
    ///    plan recycles stays recoverable), permanent deletes in plan order,
    ///    recycling in plan order, Tunables (after what is recycled still
    ///    fitted under the old Recycle Bin limit, and before DISM can keep
    ///    Reserved Storage busy), virtual disks, then DISM.
    ///
    /// Skipped entries never stop a run; an error stops only its item.
    /// Cancelling stops the running item ([`ItemStatus::Cancelled`]) and
    /// starts no other ([`ItemStatus::NotStarted`]).
    ///
    /// Everything happens on the calling thread, which for the length of the
    /// run sees cloud files as such ([`ExposePlaceholders`]).
    ///
    /// The log is synced to disk after `RUN start`, after every `ITEM`
    /// line and after each target, and a target's `TARGET begin` line is on
    /// disk before anything is done to it. If the log stops being writable,
    /// the target it could not announce is not touched, no further item
    /// starts, and the report is still returned, with
    /// [`CleanupReport::log_error`] set.
    pub fn run_plan(
        plan: &CleanupPlan,
        ctx: &RunContext,
        progress: &CleanupProgress,
        cancel: &CancelToken,
    ) -> Result<CleanupReport, CleanupError> {
        run_with(plan, ctx, progress, cancel, &REAL)
    }

    /// When an item runs.
    #[derive(Copy, Clone, Eq, PartialEq, Ord, PartialOrd)]
    enum Phase {
        EmptyBin,
        Delete,
        Recycle,
        Tunable,
        /// Virtual disks, which take longest.
        Compact,
        Dism,
    }

    fn phase(it: &PlanItem) -> Option<Phase> {
        match (&it.action, it.disposal) {
            (PlanAction::EmptyRecycleBin, _) => Some(Phase::EmptyBin),
            (PlanAction::Paths(_), Disposal::Delete) => Some(Phase::Delete),
            (PlanAction::Paths(_), Disposal::Recycle) => Some(Phase::Recycle),
            (PlanAction::Tunable(c), _) => Some(match c.id {
                TunableId::VirtualDisk(_) => Phase::Compact,
                TunableId::Hibernation
                | TunableId::Pagefile
                | TunableId::SystemRestore
                | TunableId::ReservedStorage
                | TunableId::RecycleBinLimit => Phase::Tunable,
            }),
            (PlanAction::ComponentStoreCleanup, _) => Some(Phase::Dism),
            (PlanAction::Paths(_), Disposal::Command) => None,
        }
    }

    /// The item a warning stops, if it stops one.
    fn blocked_item(w: &PlanWarning, items: &[PlanItem]) -> Option<usize> {
        match *w {
            PlanWarning::AppRunning { item, .. }
            | PlanWarning::NeedsElevation { item }
            | PlanWarning::NeedsConfirmation { item } => Some(item),
            PlanWarning::RecycleOverflow { item, .. } | PlanWarning::RecycleDisabled { item } => {
                (items.get(item)?.disposal == Disposal::Recycle).then_some(item)
            }
            PlanWarning::NotCancellable { .. } | PlanWarning::NeedsRestart { .. } => None,
        }
    }

    pub(super) fn run_with(
        plan: &CleanupPlan,
        ctx: &RunContext,
        progress: &CleanupProgress,
        cancel: &CancelToken,
        hooks: &RunHooks,
    ) -> Result<CleanupReport, CleanupError> {
        let started = Instant::now();
        let mut log = (hooks.open_log)(&ctx.log_path).map_err(CleanupError::Log)?;
        let root = ctx.volume.root.as_str();
        let items = plan.items();
        let elevated = (hooks.elevated)();
        log.line(format_args!(
            "RUN start {} volume={} items={} elevated={}",
            format_timestamp((hooks.now)()),
            escape_str(root),
            items.len(),
            elevated
        ));
        log.commit();
        // Windows hides from most programs that a downloaded cloud file is
        // one. Only for this thread, which does all the run's work.
        let _exposed = match (hooks.expose)() {
            Ok(g) => Some(g),
            Err(e) => {
                log.line(format_args!(
                    "NOTE cloud files that are fully downloaded cannot be told apart: {}",
                    escape_str(&e.to_string())
                ));
                log.commit();
                None
            }
        };
        let free_before = (hooks.free_bytes)(root).ok();
        let mut gate: Vec<Option<PlanWarning>> = vec![None; items.len()];
        let close = |gate: &mut Vec<Option<PlanWarning>>, with: PlanContext| {
            for w in plan.summary(&with).warnings {
                if let Some(i) = blocked_item(&w, items) {
                    gate[i].get_or_insert(w);
                }
            }
        };
        // Every gate but the Recycle Bin's, which waits for `recycle_gated`.
        close(
            &mut gate,
            PlanContext {
                elevated,
                running: (hooks.running)(),
                recycle: RecycleCapacity::Free(u64::MAX),
            },
        );
        let mut recycle_gated = false;

        let mut order: Vec<(Option<Phase>, usize)> = items
            .iter()
            .enumerate()
            .map(|(i, it)| (phase(it), i))
            .collect();
        // Stable: plan order within a phase; an item without one goes last.
        order.sort_by_key(|&(p, _)| (p.is_none(), p));

        let mut reports: Vec<ItemReport> = (0..items.len()).map(ItemReport::new).collect();
        let mut cancelled = cancel.is_cancelled();
        // What the Recycle Bin can still take, read when the first recycle
        // item starts (after any emptying) and lowered as items send.
        let mut bin_room: Option<u64> = None;
        for (phase, i) in order {
            if !recycle_gated && phase != Some(Phase::EmptyBin) {
                // Any emptying is done. Only the bin's warnings are new here.
                recycle_gated = true;
                close(
                    &mut gate,
                    PlanContext {
                        elevated: true,
                        running: Vec::new(),
                        recycle: (hooks.capacity)(ctx.volume),
                    },
                );
            }
            let it = &items[i];
            let rep = &mut reports[i];
            progress.item.store(i, Ordering::Relaxed);
            log.line(format_args!(
                "ITEM {i} {:?} risk={} disposal={} estimate={}",
                it.name,
                risk_label(it.risk),
                disposal_label(it.disposal),
                it.estimate
                    .map_or_else(|| "unknown".to_string(), |b| b.to_string())
            ));
            log.commit();
            rep.status = if let Some(w) = &gate[i] {
                ItemStatus::NotRun(w.clone())
            } else if cancelled || cancel.is_cancelled() || log.failed() {
                cancelled |= cancel.is_cancelled();
                ItemStatus::NotStarted
            } else {
                match phase {
                    Some(Phase::EmptyBin) => empty_bin(root, hooks, rep),
                    Some(Phase::Tunable | Phase::Compact) => {
                        let PlanAction::Tunable(change) = &it.action else {
                            unreachable!("only Tunables have these phases")
                        };
                        let status = tunable(change, &it.loses, ctx, cancel, hooks, &mut log, rep);
                        cancelled |= status == ItemStatus::Cancelled;
                        status
                    }
                    Some(Phase::Dism) => dism(root, hooks, rep),
                    Some(Phase::Delete | Phase::Recycle) => {
                        let PlanAction::Paths(targets) = &it.action else {
                            unreachable!("only Paths items have these phases")
                        };
                        let status = paths(
                            it,
                            targets,
                            ctx,
                            progress,
                            cancel,
                            hooks,
                            &mut bin_room,
                            &mut log,
                            rep,
                        );
                        cancelled |= status == ItemStatus::Cancelled;
                        status
                    }
                    None => ItemStatus::Failed("a paths item with no disposal".into()),
                }
            };
            log.line(format_args!(
                "ITEM end {i} {} freed_now={} to_bin={} files={} skipped={}{}{}",
                status_label(&rep.status),
                rep.freed_now,
                rep.sent_to_bin,
                rep.files,
                rep.skipped_count,
                match rep.unverified_recycle {
                    0 => String::new(),
                    n => format!(" unverified_recycle={n}"),
                },
                match &rep.status {
                    ItemStatus::Failed(m) => format!(" error={}", escape_str(m)),
                    _ => String::new(),
                }
            ));
            log.commit();
        }

        let free_after = (hooks.free_bytes)(root).ok();
        let free_space = free_before.zip(free_after);
        let free_space_delta = match (free_before, free_after) {
            (Some(before), Some(after)) => i64::try_from(after)
                .unwrap_or(i64::MAX)
                .saturating_sub(i64::try_from(before).unwrap_or(i64::MAX)),
            _ => 0,
        };
        let mut report = CleanupReport {
            freed_now: reports.iter().map(|r| r.freed_now).sum(),
            sent_to_bin: reports.iter().map(|r| r.sent_to_bin).sum(),
            restart_needed: reports.iter().any(|r| r.restart_needed),
            items: reports,
            free_space_delta,
            free_space,
            cancelled,
            elapsed: started.elapsed(),
            log_path: ctx.log_path.clone(),
            log_error: None,
        };
        log.line(format_args!(
            "RUN end {} freed_now={} to_bin={} free_space_delta={} cancelled={} elapsed_ms={}",
            format_timestamp((hooks.now)()),
            report.freed_now,
            report.sent_to_bin,
            report.free_space_delta,
            report.cancelled,
            report.elapsed.as_millis()
        ));
        log.commit();
        // Deletions may have happened: the report is never dropped.
        report.log_error = log.error().map(|e| e.to_string());
        Ok(report)
    }

    /// Empties the Recycle Bin; freed is what it held before minus after.
    fn empty_bin(root: &str, hooks: &RunHooks, rep: &mut ItemReport) -> ItemStatus {
        let before = (hooks.query_bin)(root).map(|i| i.bytes);
        let r = (hooks.empty_bin)(root);
        let after = (hooks.query_bin)(root).map(|i| i.bytes);
        if let (Ok(b), Ok(a)) = (before, after) {
            rep.freed_now = b.saturating_sub(a);
        }
        match r {
            Ok(()) => ItemStatus::Done,
            Err(e) => ItemStatus::Failed(e.to_string()),
        }
    }

    /// Runs DISM; freed is the Volume's free-space change across the call.
    fn dism(root: &str, hooks: &RunHooks, rep: &mut ItemReport) -> ItemStatus {
        let before = (hooks.free_bytes)(root);
        let r = (hooks.dism)();
        let after = (hooks.free_bytes)(root);
        if let (Ok(b), Ok(a)) = (before, after) {
            rep.freed_now = a.saturating_sub(b);
        }
        match r {
            Ok(()) => ItemStatus::Done,
            Err(e) => ItemStatus::Failed(e.to_string()),
        }
    }

    fn log_failure(log: &CleanupLog) -> io::Error {
        log.error().map_or_else(
            || io::Error::other("cleanup log failed"),
            |e| io::Error::new(e.kind(), e.to_string()),
        )
    }

    /// Changes a Tunable. What it freed is measured, not taken from the
    /// estimate.
    fn tunable(
        change: &TunableChange,
        accepted: &[Loss],
        ctx: &RunContext,
        cancel: &CancelToken,
        hooks: &RunHooks,
        log: &mut CleanupLog,
        rep: &mut ItemReport,
    ) -> ItemStatus {
        let id = escape_str(&change.id.to_string());
        // On disk before anything is changed, or nothing is.
        log.line(format_args!(
            "TUNABLE begin {id} from={} to={}",
            escape_str(&change.from.to_string()),
            escape_str(&change.to.to_string())
        ));
        if !log.commit() {
            return ItemStatus::Failed(CleanupError::Log(log_failure(log)).to_string());
        }
        let root = ctx.volume.root.as_str();
        let free_before = (hooks.free_bytes)(root);
        let at = apply_context(ctx, accepted, cancel, hooks);
        // A disk has no record, and compacting it can take long.
        let _lock = if matches!(change.id, TunableId::VirtualDisk(_)) {
            None
        } else {
            match RevertLock::take(&ctx.revert_path) {
                Ok(l) => Some(l),
                Err(e) => return ItemStatus::Failed(ApplyError::Record(e).to_string()),
            }
        };
        match apply(change, Goal::Offered, &at, hooks.tunables) {
            Ok(done) => {
                rep.restart_needed = done.restart;
                rep.freed_now = match &change.id {
                    TunableId::Pagefile | TunableId::RecycleBinLimit => 0,
                    // Its size is not something Windows tells.
                    TunableId::ReservedStorage => match (free_before, (hooks.free_bytes)(root)) {
                        (Ok(b), Ok(a)) => a.saturating_sub(b),
                        _ => 0,
                    },
                    TunableId::Hibernation
                    | TunableId::SystemRestore
                    | TunableId::VirtualDisk(_) => match (done.bytes_before, done.bytes_after) {
                        (Some(b), Some(a)) => b.saturating_sub(a),
                        _ => 0,
                    },
                };
                log.line(format_args!(
                    "TUNABLE end {id} now={} freed={} restart={}",
                    escape_str(&done.now.to_string()),
                    rep.freed_now,
                    done.restart
                ));
                log.commit();
                ItemStatus::Done
            }
            Err(ApplyError::Cancelled) => ItemStatus::Cancelled,
            Err(e) => {
                note_rollback(&e, log);
                ItemStatus::Failed(e.to_string())
            }
        }
    }

    fn apply_context<'a>(
        ctx: &'a RunContext<'_>,
        accepted: &'a [Loss],
        cancel: &'a CancelToken,
        hooks: &RunHooks<'_>,
    ) -> ApplyContext<'a> {
        ApplyContext {
            volume: ctx.volume,
            protection: ctx.protection,
            revert_path: &ctx.revert_path,
            accepted,
            cancel,
            now: (hooks.now)(),
        }
    }

    fn note_rollback(e: &ApplyError, log: &mut CleanupLog) {
        let note = match e {
            ApplyError::Failed {
                rolled_back: Some(true),
                ..
            } => "rolled back",
            ApplyError::Failed {
                rolled_back: Some(false),
                ..
            } => "could not roll back",
            ApplyError::Unknown(_) => "may still be changed",
            _ => return,
        };
        log.line(format_args!("NOTE {note}"));
        log.commit();
    }

    /// What the user agreed to when reverting a Tunable.
    #[derive(Clone, Debug, Default)]
    pub struct RevertOptions {
        /// Revert it even if something else has changed it since.
        pub even_if_changed: bool,
        /// What may be lost; see
        /// [`revert_loses`](crate::tunable::revert_loses).
        pub accepted: Vec<Loss>,
    }

    /// What reverting a Tunable did.
    #[derive(Clone, Debug)]
    pub struct RevertReport {
        /// What it is set to now.
        pub now: TunableValue,
        /// It takes effect after a restart.
        pub restart_needed: bool,
    }

    /// Why a Tunable was not reverted.
    #[derive(Debug)]
    pub enum RevertError {
        /// The log could not be written; nothing was done.
        Log(io::Error),
        /// Space Hunter has not changed it, or it is back already.
        NothingToRevert,
        /// Something else changed it since, to this; nothing was done.
        ChangedSince(TunableValue),
        Blocked(Blocked),
        /// It would lose this, which was not accepted; nothing was done.
        Loses(Vec<Loss>),
        Failed(String),
    }

    impl std::fmt::Display for RevertError {
        fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            match self {
                Self::Log(e) => write!(f, "cleanup log: {e}"),
                Self::NothingToRevert => f.write_str("there is nothing to revert"),
                Self::ChangedSince(now) => {
                    write!(f, "something else has set it to {now} since")
                }
                Self::Blocked(b) => write!(f, "nothing was changed: {b}"),
                Self::Loses(l) => ApplyError::Loses(l.clone()).fmt(f),
                Self::Failed(m) => f.write_str(m),
            }
        }
    }

    impl std::error::Error for RevertError {}

    /// Puts a Tunable back to what it was before Space Hunter first changed
    /// it (R32). If something else has changed it since, or restore points
    /// would be deleted, only when `how` allows it. The record is removed once the original value has
    /// been read back.
    pub fn revert_tunable(
        id: &TunableId,
        ctx: &RunContext,
        how: &RevertOptions,
    ) -> Result<RevertReport, RevertError> {
        revert_with(id, ctx, how, &REAL)
    }

    pub(super) fn revert_with(
        id: &TunableId,
        ctx: &RunContext,
        how: &RevertOptions,
        hooks: &RunHooks,
    ) -> Result<RevertReport, RevertError> {
        let mut log = (hooks.open_log)(&ctx.log_path).map_err(RevertError::Log)?;
        let cancel = CancelToken::default();
        let at = apply_context(ctx, &how.accepted, &cancel, hooks);
        let root = ctx.volume.root.as_str();
        let _lock =
            RevertLock::take(&ctx.revert_path).map_err(|e| RevertError::Failed(e.to_string()))?;
        let store =
            load_reverts(&ctx.revert_path).map_err(|e| RevertError::Failed(e.to_string()))?;
        let (state, _) = look(id, &at, hooks.tunables).ok_or(RevertError::NothingToRevert)?;
        let Some(current) = state.current else {
            return Err(match state.blocked {
                Some(b) => RevertError::Blocked(b),
                None => RevertError::Failed("it could not be read".into()),
            });
        };
        let original = match store.status(id, root, &current) {
            RevertStatus::Available(v) => v,
            RevertStatus::ChangedSince(v) if how.even_if_changed => v,
            RevertStatus::ChangedSince(_) => return Err(RevertError::ChangedSince(current)),
            RevertStatus::None | RevertStatus::NeverApplied => {
                return Err(RevertError::NothingToRevert);
            }
        };
        let change = TunableChange {
            id: id.clone(),
            from: current,
            to: original,
        };
        let name = escape_str(&id.to_string());
        log.line(format_args!(
            "REVERT begin {} {name} from={} to={}",
            format_timestamp((hooks.now)()),
            escape_str(&change.from.to_string()),
            escape_str(&change.to.to_string())
        ));
        if !log.commit() {
            return Err(RevertError::Log(log_failure(&log)));
        }
        match apply(&change, Goal::Recorded, &at, hooks.tunables) {
            Ok(done) => {
                // It is back: a record left behind only says so again.
                if let Ok(mut store) = load_reverts(&ctx.revert_path) {
                    store.forget(id, root);
                    let _ = hooks.tunables.save(&ctx.revert_path, &store);
                }
                log.line(format_args!(
                    "REVERT end {name} now={} restart={}",
                    escape_str(&done.now.to_string()),
                    done.restart
                ));
                log.commit();
                Ok(RevertReport {
                    now: done.now,
                    restart_needed: done.restart,
                })
            }
            Err(e) => {
                note_rollback(&e, &mut log);
                log.line(format_args!(
                    "REVERT end {name} failed error={}",
                    escape_str(&e.to_string())
                ));
                log.commit();
                Err(match e {
                    ApplyError::ChangedSince(now) => RevertError::ChangedSince(now),
                    ApplyError::Blocked(b) => RevertError::Blocked(b),
                    ApplyError::Loses(l) => RevertError::Loses(l),
                    e => RevertError::Failed(e.to_string()),
                })
            }
        }
    }

    /// Deletes or recycles an item's targets in order, logging each one.
    /// `bin_room` is the Recycle Bin's room left across the run, read from
    /// `hooks.capacity` the first time it is needed.
    #[allow(clippy::too_many_arguments)]
    fn paths(
        it: &PlanItem,
        targets: &[PlanTarget],
        ctx: &RunContext,
        progress: &CleanupProgress,
        cancel: &CancelToken,
        hooks: &RunHooks,
        bin_room: &mut Option<u64>,
        log: &mut CleanupLog,
        rep: &mut ItemReport,
    ) -> ItemStatus {
        let root = ctx.volume.root.as_str();
        let recycling = it.disposal == Disposal::Recycle;
        // Only while this item runs (R18). Without the privileges the item
        // still runs and what it cannot reach is skipped.
        let _privileges = if it.system_owned && !recycling {
            match PrivilegeGuard::backup_restore() {
                Ok(g) => Some(g),
                Err(e) => {
                    log.line(format_args!(
                        "NOTE backup and restore privileges unavailable: {}",
                        escape_str(&e.to_string())
                    ));
                    log.commit();
                    None
                }
            }
        } else {
            None
        };
        let mut bin = recycling.then(|| BinBudget {
            room: *bin_room.get_or_insert_with(|| match (hooks.capacity)(ctx.volume) {
                RecycleCapacity::Free(n) => n,
                RecycleCapacity::Disabled => 0,
            }),
            root,
            query: hooks.query_bin,
            tally: RecycleTally::default(),
        });
        let now = (hooks.now)();
        let mut result = Ok(());
        for t in targets {
            // On disk before the target is touched, or it is not touched.
            log.line(format_args!("TARGET begin {}", escape_path(&t.path)));
            if !log.commit() {
                result = Err(CleanupError::Log(log_failure(log)));
                break;
            }
            let mut out = TargetOutcome::default();
            let r = if let Some(bin) = &mut bin {
                let r = (hooks.recycle)(t, ctx.protection, now, cancel, bin, &mut out);
                progress.files.fetch_add(out.files, Ordering::Relaxed);
                r
            } else {
                (hooks.delete)(t, ctx.protection, now, cancel, progress, &mut out)
            };
            rep.freed_now += out.freed;
            rep.files += out.files;
            rep.skipped_count += out.skipped_count;
            log.line(format_args!(
                "TARGET {} freed={} files={} dirs={} skipped={}",
                escape_path(&t.path),
                out.freed,
                out.files,
                out.dirs,
                out.skipped_count
            ));
            skip_lines(&out.skipped, &mut rep.skipped, MAX_SKIPPED, |l| {
                log.line(format_args!("{l}"));
            });
            log.commit();
            if let Err(e) = r {
                result = Err(e);
                break;
            }
        }
        let more = rep.skipped_count - rep.skipped.len() as u64;
        if more > 0 {
            log.line(format_args!("SKIP and {more} more"));
            log.commit();
        }
        if let Some(bin) = bin {
            *bin_room = Some(bin.room);
            rep.sent_to_bin = bin.tally.arrived();
            rep.unverified_recycle = bin.tally.unverified();
            if rep.unverified_recycle > 0 {
                log.line(format_args!(
                    "NOTE possible permanent delete in item {} bytes={}: they did not show up in the Recycle Bin",
                    rep.item, rep.unverified_recycle
                ));
                log.commit();
            }
        }
        match result {
            Ok(()) if rep.skipped_count > 0 => ItemStatus::Partial,
            Ok(()) => ItemStatus::Done,
            Err(CleanupError::Cancelled) => ItemStatus::Cancelled,
            Err(e) => ItemStatus::Failed(e.to_string()),
        }
    }

    /// Moves `skipped` into `kept` while it holds fewer than `cap`, emitting
    /// one `SKIP <reason> <path>` line for each entry kept (R23).
    pub(super) fn skip_lines(
        skipped: &[Skipped],
        kept: &mut Vec<Skipped>,
        cap: usize,
        mut emit: impl FnMut(String),
    ) {
        for s in skipped.iter().take(cap.saturating_sub(kept.len())) {
            emit(format!(
                "SKIP {} {}",
                reason_label(&s.reason),
                escape_path(&s.path)
            ));
            kept.push(s.clone());
        }
    }

    fn escape_str(s: &str) -> String {
        escape_path(&s.encode_utf16().collect::<Vec<_>>())
    }

    fn reason_label(r: &SkipReason) -> String {
        match r {
            SkipReason::Locked => "locked".into(),
            SkipReason::AccessDenied => "access_denied".into(),
            SkipReason::Protected => "protected".into(),
            SkipReason::Cloud => "cloud".into(),
            SkipReason::Changed => "changed".into(),
            SkipReason::TooLong => "too_long".into(),
            SkipReason::WouldNotFitInBin => "would_not_fit_in_bin".into(),
            SkipReason::UnsafeName => "unsafe_name".into(),
            SkipReason::Other(code) => format!("other:{code}"),
        }
    }

    fn risk_label(r: RiskLevel) -> &'static str {
        match r {
            RiskLevel::Safe => "safe",
            RiskLevel::Review => "review",
            RiskLevel::Expert => "expert",
        }
    }

    fn disposal_label(d: Disposal) -> &'static str {
        match d {
            Disposal::Delete => "delete",
            Disposal::Recycle => "recycle",
            Disposal::Command => "command",
        }
    }

    fn status_label(s: &ItemStatus) -> String {
        match s {
            ItemStatus::Done => "done".into(),
            ItemStatus::Partial => "partial".into(),
            ItemStatus::NotRun(w) => format!("not_run {}", warning_label(w)),
            ItemStatus::NotStarted => "not_started".into(),
            ItemStatus::Failed(_) => "failed".into(),
            ItemStatus::Cancelled => "cancelled".into(),
        }
    }

    fn warning_label(w: &PlanWarning) -> String {
        match w {
            PlanWarning::AppRunning { exe, .. } => format!("app_running:{}", escape_str(exe)),
            PlanWarning::NeedsElevation { .. } => "needs_elevation".into(),
            PlanWarning::RecycleOverflow { bytes, .. } => format!("recycle_overflow:{bytes}"),
            PlanWarning::RecycleDisabled { .. } => "recycle_disabled".into(),
            PlanWarning::NeedsConfirmation { .. } => "needs_confirmation".into(),
            PlanWarning::NotCancellable { .. } => "not_cancellable".into(),
            PlanWarning::NeedsRestart { .. } => "needs_restart".into(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn skip_keeps_at_most_max_but_counts_all() {
        let mut out = TargetOutcome::default();
        for _ in 0..MAX_SKIPPED + 5 {
            out.skip(vec![u16::from(b'x')], SkipReason::Locked);
        }
        assert_eq!(out.skipped.len(), MAX_SKIPPED);
        assert_eq!(out.skipped_count, (MAX_SKIPPED + 5) as u64);
    }
}

#[cfg(all(test, windows))]
mod run_tests {
    use super::*;
    use crate::cleanup::delete::delete_target;
    use crate::cleanup::delete::tests::{Fixture, protection};
    use crate::cleanup::env::Environment;
    use crate::cleanup::find::{Finding, FoundTarget, Source};
    use crate::cleanup::log::{CleanupLog, escape_path};
    use crate::cleanup::plan::{CleanupPlan, Filter, PlanTarget, PlanWarning, RecycleCapacity};
    use crate::cleanup::protect::ProtectionIndex;
    use crate::cleanup::shell::tests::{CaptureShell, NoShell};
    use crate::cleanup::shell::{BinBudget, Load, RecycleBinInfo, recycle_target};
    use crate::cleanup::{Disposal, RiskLevel, Scope};
    use crate::scan::CancelToken;
    use crate::system::tests::placeholder_mode;
    use crate::system::{ExposePlaceholders, now_filetime, running_processes};
    use crate::tree::{Sizes, TreeBuilder};
    use crate::tunable::apply::tests::Fake;
    use crate::tunable::apply::{ApplyContext, SetError, TunableSystem};
    use crate::tunable::propose::tests::facts;
    use crate::tunable::revert::load_reverts;
    use crate::tunable::{Fact, Facts, TunableChange, TunableId, TunableValue};
    use crate::volume::VolumeInfo;
    use std::cell::{Cell, RefCell};
    use std::os::windows::ffi::OsStrExt;
    use std::os::windows::fs::OpenOptionsExt;
    use std::path::{Path, PathBuf};

    thread_local! {
        /// What the fake hooks were asked to do, in order.
        static CALLS: RefCell<Vec<&'static str>> = const { RefCell::new(Vec::new()) };
        /// What the fake Recycle Bin holds.
        static BIN: Cell<u64> = const { Cell::new(0) };
        /// How often `free_bytes` was asked.
        static FREE_CALLS: Cell<u64> = const { Cell::new(0) };
    }

    fn call(what: &'static str) {
        CALLS.with(|c| c.borrow_mut().push(what));
    }

    fn calls() -> Vec<&'static str> {
        CALLS.with(|c| c.borrow().clone())
    }

    fn fake_recycle(
        _t: &PlanTarget,
        _p: &ProtectionIndex,
        _now: i64,
        cancel: &CancelToken,
        bin: &mut BinBudget<'_>,
        out: &mut TargetOutcome,
    ) -> Result<(), CleanupError> {
        if cancel.is_cancelled() {
            return Err(CleanupError::Cancelled);
        }
        call("recycle");
        BIN.with(|b| b.set(b.get() + 100));
        bin.tally.add(Load::exact(100), Some(100));
        out.files += 1;
        Ok(())
    }

    fn recording_delete(
        t: &PlanTarget,
        p: &ProtectionIndex,
        now: i64,
        cancel: &CancelToken,
        progress: &CleanupProgress,
        out: &mut TargetOutcome,
    ) -> Result<(), CleanupError> {
        call("delete");
        delete_target(t, p, now, cancel, progress, out)
    }

    /// Deletes the target for real, then cancels the run.
    fn delete_then_cancel(
        t: &PlanTarget,
        p: &ProtectionIndex,
        now: i64,
        cancel: &CancelToken,
        progress: &CleanupProgress,
        out: &mut TargetOutcome,
    ) -> Result<(), CleanupError> {
        let r = delete_target(t, p, now, cancel, progress, out);
        cancel.cancel();
        r
    }

    /// Hooks that never reach the shell, the real Recycle Bin or DISM.
    fn fake_hooks() -> RunHooks<'static> {
        CALLS.with(|c| c.borrow_mut().clear());
        BIN.with(|b| b.set(0));
        FREE_CALLS.with(|c| c.set(0));
        RunHooks {
            elevated: || true,
            running: Vec::new,
            free_bytes: |_| {
                let n = FREE_CALLS.with(|c| {
                    c.set(c.get() + 1);
                    c.get()
                });
                Ok(1_000_000 + 100 * n)
            },
            capacity: |_| RecycleCapacity::Free(u64::MAX / 2),
            query_bin: |_| {
                Ok(RecycleBinInfo {
                    bytes: BIN.with(Cell::get),
                    items: 0,
                })
            },
            empty_bin: |_| {
                call("empty");
                BIN.with(|b| b.set(0));
                Ok(())
            },
            recycle: fake_recycle,
            delete: delete_target,
            dism: || {
                call("dism");
                Ok(())
            },
            now: now_filetime,
            expose: ExposePlaceholders::new,
            open_log: CleanupLog::open,
            tunables: &Untouched,
        }
    }

    /// For runs without a Tunable: asking it anything is a bug.
    struct Untouched;

    impl TunableSystem for Untouched {
        fn facts(&self, _: &VolumeInfo) -> Facts {
            unreachable!("no Tunable in this plan")
        }
        fn set(&self, _: &TunableChange, _: &ApplyContext<'_>) -> Result<(), SetError> {
            unreachable!("no Tunable in this plan")
        }
    }

    fn u16s(p: &Path) -> Vec<u16> {
        p.as_os_str().encode_wide().collect()
    }

    fn drive(f: &Fixture) -> String {
        f.path("")
            .to_string_lossy()
            .chars()
            .take(2)
            .collect::<String>()
    }

    fn volume(f: &Fixture) -> VolumeInfo {
        VolumeInfo {
            root: format!("{}\\", drive(f)),
            label: String::new(),
            file_system: "NTFS".into(),
            total_bytes: 1 << 40,
            free_bytes: 1 << 30,
            bytes_per_cluster: 4096,
            kind: crate::volume::VolumeKind::Fixed,
            serial: None,
        }
    }

    /// A Custom Rule finding over `targets`, each with `bytes` allocated.
    fn paths(name: &str, risk: RiskLevel, targets: &[&Path], bytes: u64) -> Finding {
        let node = TreeBuilder::new(1, &[u16::from(b'C'), u16::from(b':')])
            .build()
            .root();
        let sizes = Sizes {
            allocated: bytes,
            logical: bytes,
        };
        Finding {
            source: Source::CustomRule(name.into()),
            name: name.into(),
            risk,
            targets: targets
                .iter()
                .map(|p| FoundTarget {
                    node,
                    path: u16s(p),
                    scope: Scope::Whole,
                    sizes,
                })
                .collect(),
            estimate: Some(Sizes {
                allocated: bytes * targets.len() as u64,
                logical: bytes * targets.len() as u64,
            }),
            blocked: 0,
            filter: Filter::default(),
        }
    }

    fn command(id: &str) -> Finding {
        let c = crate::cleanup::builtin_categories()
            .iter()
            .find(|c| c.id == id)
            .unwrap();
        Finding {
            source: Source::Category(id.into()),
            name: c.name.clone(),
            risk: c.risk,
            targets: Vec::new(),
            estimate: None,
            blocked: 0,
            filter: Filter::default(),
        }
    }

    fn plan(f: &Fixture) -> CleanupPlan {
        CleanupPlan::new(&u16s(Path::new(&drive(f))))
    }

    fn run(
        f: &Fixture,
        plan: &CleanupPlan,
        hooks: &RunHooks,
        cancel: &CancelToken,
    ) -> Result<CleanupReport, CleanupError> {
        let _guard = NoShell::new();
        let vol = volume(f);
        let env = Environment::default();
        let idx = protection(&[]);
        let ctx = RunContext {
            volume: &vol,
            env: &env,
            protection: &idx,
            log_path: f.path("space-hunter.log"),
            revert_path: f.path("revert.toml"),
        };
        run_with(plan, &ctx, &CleanupProgress::default(), cancel, hooks)
    }

    fn log(f: &Fixture) -> String {
        std::fs::read_to_string(f.path("space-hunter.log")).unwrap()
    }

    #[test]
    fn run_deletes_safe_and_writes_log() {
        let f = Fixture::new("run-safe");
        f.file(r"t1\a.txt", 5000);
        f.file(r"t2\b.txt", 5000);
        let mut p = plan(&f);
        p.add_finding(
            &paths("tmp", RiskLevel::Safe, &[&f.path("t1"), &f.path("t2")], 10),
            None,
        )
        .unwrap();
        assert_eq!(p.items()[0].disposal, Disposal::Delete);
        let r = run(&f, &p, &fake_hooks(), &CancelToken::default()).unwrap();
        assert!(!f.path("t1").exists());
        assert!(!f.path("t2").exists());
        assert_eq!(r.items.len(), 1);
        assert_eq!(r.items[0].item, 0);
        assert_eq!(r.items[0].status, ItemStatus::Done);
        assert_eq!(r.items[0].files, 2);
        assert!(r.freed_now > 0);
        assert_eq!(r.freed_now, r.items[0].freed_now);
        assert_eq!(r.sent_to_bin, 0);
        assert!(!r.cancelled);
        assert_eq!(r.log_path, f.path("space-hunter.log"));
        assert_eq!(r.log_error, None);
        let text = log(&f);
        assert_eq!(
            text.lines().filter(|l| l.starts_with("RUN start ")).count(),
            1
        );
        // Each target: `TARGET begin` before acting, the result after.
        for t in ["t1", "t2"] {
            let p = escape_path(&u16s(&f.path(t)));
            let begin = text.find(&format!("TARGET begin {p}\n")).expect(&text);
            let result = text.find(&format!("TARGET {p} freed=")).expect(&text);
            assert!(begin < result, "{text}");
        }
        assert_eq!(text.lines().filter(|l| l.starts_with("TARGET ")).count(), 4);
        assert!(text.lines().any(|l| l.starts_with("ITEM 0 ")), "{text}");
        assert!(
            text.lines().any(|l| l.starts_with("ITEM end 0 done ")),
            "{text}"
        );
        let end = text.lines().last().unwrap();
        assert!(end.starts_with("RUN end "), "{text}");
        assert!(end.contains(&format!("freed_now={}", r.freed_now)), "{end}");
        assert!(end.contains("cancelled=false"), "{end}");
    }

    #[test]
    fn run_refuses_unconfirmed_permanent() {
        let f = Fixture::new("run-confirm");
        let a = f.file(r"t\a.txt", 10);
        let mut p = plan(&f);
        p.add_finding(&paths("mine", RiskLevel::Review, &[&f.path("t")], 10), None)
            .unwrap();
        p.set_disposal(0, Disposal::Delete).unwrap();
        let r = run(&f, &p, &fake_hooks(), &CancelToken::default()).unwrap();
        assert_eq!(
            r.items[0].status,
            ItemStatus::NotRun(PlanWarning::NeedsConfirmation { item: 0 })
        );
        assert!(a.exists());
        assert!(log(&f).contains("ITEM end 0 not_run needs_confirmation"));

        p.confirm_permanent(0);
        let r = run(&f, &p, &fake_hooks(), &CancelToken::default()).unwrap();
        assert_eq!(r.items[0].status, ItemStatus::Done);
        assert!(!a.exists());
    }

    #[test]
    fn run_refuses_recycle_overflow() {
        let f = Fixture::new("run-overflow");
        let a = f.file(r"t\a.txt", 10);
        let mut p = plan(&f);
        p.add_finding(&paths("mine", RiskLevel::Review, &[&f.path("t")], 10), None)
            .unwrap();
        assert_eq!(p.items()[0].disposal, Disposal::Recycle);

        let mut hooks = fake_hooks();
        hooks.capacity = |_| RecycleCapacity::Free(0);
        let r = run(&f, &p, &hooks, &CancelToken::default()).unwrap();
        assert_eq!(
            r.items[0].status,
            ItemStatus::NotRun(PlanWarning::RecycleOverflow { item: 0, bytes: 10 })
        );
        assert!(a.exists());
        assert!(calls().is_empty(), "{:?}", calls());

        let mut hooks = fake_hooks();
        hooks.capacity = |_| RecycleCapacity::Disabled;
        let r = run(&f, &p, &hooks, &CancelToken::default()).unwrap();
        assert_eq!(
            r.items[0].status,
            ItemStatus::NotRun(PlanWarning::RecycleDisabled { item: 0 })
        );
        assert!(a.exists());
        assert!(calls().is_empty(), "{:?}", calls());
    }

    #[test]
    fn run_measures_real_bytes_against_the_bin() {
        let f = Fixture::new("run-realsize");
        let a = f.file(r"t\a.bin", 64 * 1024);
        let mut p = plan(&f);
        // A stale estimate that passes the plan's overflow gate.
        p.add_finding(&paths("mine", RiskLevel::Review, &[&f.path("t")], 10), None)
            .unwrap();
        assert_eq!(p.items()[0].disposal, Disposal::Recycle);
        let mut hooks = fake_hooks();
        hooks.capacity = |_| RecycleCapacity::Free(100);
        hooks.recycle = recycle_target;
        // `run` forbids the shell: reaching it would panic.
        let r = run(&f, &p, &hooks, &CancelToken::default()).unwrap();
        assert_eq!(r.items[0].status, ItemStatus::Partial);
        assert_eq!(
            r.items[0].skipped[0].reason,
            SkipReason::WouldNotFitInBin,
            "{:?}",
            r.items[0].skipped
        );
        assert_eq!(r.items[0].files, 0);
        assert_eq!(r.items[0].unverified_recycle, 0);
        assert!(a.exists());
        assert!(
            log(&f)
                .lines()
                .any(|l| l.starts_with("SKIP would_not_fit_in_bin ")),
            "{}",
            log(&f)
        );
    }

    #[test]
    fn run_notes_a_recycle_the_bin_did_not_take() {
        // Pretends to recycle 2 MiB while the bin does not grow.
        fn vanishing_recycle(
            _t: &PlanTarget,
            _p: &ProtectionIndex,
            _now: i64,
            _cancel: &CancelToken,
            bin: &mut BinBudget<'_>,
            out: &mut TargetOutcome,
        ) -> Result<(), CleanupError> {
            assert_eq!(bin.room, 5 << 20);
            bin.room -= 2 << 20;
            out.files += 1;
            bin.tally.add(Load::exact(2 << 20), Some(0));
            Ok(())
        }
        let f = Fixture::new("run-unverified");
        f.file(r"t\a.txt", 10);
        let mut p = plan(&f);
        p.add_finding(&paths("mine", RiskLevel::Review, &[&f.path("t")], 10), None)
            .unwrap();
        let mut hooks = fake_hooks();
        hooks.capacity = |_| RecycleCapacity::Free(5 << 20);
        hooks.recycle = vanishing_recycle;
        let r = run(&f, &p, &hooks, &CancelToken::default()).unwrap();
        assert_eq!(r.items[0].unverified_recycle, 2 << 20);
        assert_eq!(r.items[0].sent_to_bin, 0);
        let text = log(&f);
        assert!(
            text.lines()
                .any(|l| l.starts_with("NOTE possible permanent delete ")),
            "{text}"
        );
        assert!(
            text.contains(&format!("unverified_recycle={}", 2 << 20)),
            "{text}"
        );
    }

    #[test]
    fn run_empties_bin_before_recycling() {
        let f = Fixture::new("run-order");
        f.file(r"r\a.txt", 10);
        let mut p = plan(&f);
        p.add_finding(&paths("mine", RiskLevel::Review, &[&f.path("r")], 10), None)
            .unwrap();
        p.add_finding(&command("windows.recycle_bin"), None)
            .unwrap();
        let hooks = fake_hooks();
        BIN.with(|b| b.set(500));
        let r = run(&f, &p, &hooks, &CancelToken::default()).unwrap();
        assert_eq!(calls(), ["empty", "recycle"]);
        assert_eq!(r.items[0].item, 0);
        assert_eq!(r.items[0].status, ItemStatus::Done);
        assert_eq!(r.items[0].sent_to_bin, 100);
        assert_eq!(r.items[0].freed_now, 0);
        assert_eq!(r.items[1].item, 1);
        assert_eq!(r.items[1].status, ItemStatus::Done);
        assert_eq!(r.items[1].freed_now, 500);
        assert_eq!(r.freed_now, 500);
        assert_eq!(r.sent_to_bin, 100);
    }

    #[test]
    fn run_order_is_empty_delete_recycle_dism() {
        let f = Fixture::new("run-order2");
        f.file(r"r\a.txt", 10);
        f.file(r"d\a.txt", 10);
        let mut p = plan(&f);
        p.add_finding(&command("windows.component_store"), None)
            .unwrap();
        p.add_finding(&paths("rec", RiskLevel::Review, &[&f.path("r")], 10), None)
            .unwrap();
        p.add_finding(&paths("del", RiskLevel::Safe, &[&f.path("d")], 10), None)
            .unwrap();
        p.add_finding(&command("windows.recycle_bin"), None)
            .unwrap();
        let mut hooks = fake_hooks();
        hooks.delete = recording_delete;
        let r = run(&f, &p, &hooks, &CancelToken::default()).unwrap();
        assert_eq!(calls(), ["empty", "delete", "recycle", "dism"]);
        assert!(!f.path("d").exists());
        // free_bytes: run start (1), before DISM (2), after DISM (3), run end (4).
        assert_eq!(r.items[0].status, ItemStatus::Done);
        assert_eq!(r.items[0].freed_now, 100);
        assert_eq!(r.free_space_delta, 300);
        assert!(
            r.free_space
                .is_some_and(|(before, after)| after - before == 300)
        );
        let order: Vec<usize> = r.items.iter().map(|i| i.item).collect();
        assert_eq!(order, [0, 1, 2, 3]);
    }

    #[test]
    fn run_refuses_elevated_item_when_not_elevated() {
        let f = Fixture::new("run-elev");
        let mut p = plan(&f);
        p.add_finding(&command("windows.component_store"), None)
            .unwrap();
        let mut hooks = fake_hooks();
        hooks.elevated = || false;
        let r = run(&f, &p, &hooks, &CancelToken::default()).unwrap();
        assert_eq!(
            r.items[0].status,
            ItemStatus::NotRun(PlanWarning::NeedsElevation { item: 0 })
        );
        assert!(calls().is_empty());
    }

    #[test]
    fn run_skips_app_running_unless_acknowledged() {
        let f = Fixture::new("run-app");
        let a = f.file(r"t\a.txt", 10);
        let me = std::env::current_exe().unwrap();
        let me = me.file_name().unwrap().to_string_lossy().to_lowercase();
        let mut p = plan(&f);
        p.add_finding(&paths("mine", RiskLevel::Safe, &[&f.path("t")], 10), None)
            .unwrap();
        p.items_mut()[0].warn_if_running = vec![me.clone()];
        let mut hooks = fake_hooks();
        hooks.running = running_processes;
        let r = run(&f, &p, &hooks, &CancelToken::default()).unwrap();
        assert_eq!(
            r.items[0].status,
            ItemStatus::NotRun(PlanWarning::AppRunning { item: 0, exe: me })
        );
        assert!(a.exists());

        p.acknowledge_running(0);
        let r = run(&f, &p, &hooks, &CancelToken::default()).unwrap();
        assert_eq!(r.items[0].status, ItemStatus::Done);
        assert!(!a.exists());
    }

    #[test]
    fn run_without_log_does_nothing() {
        let f = Fixture::new("run-nolog");
        let a = f.file(r"t\a.txt", 10);
        let mut p = plan(&f);
        p.add_finding(&paths("mine", RiskLevel::Safe, &[&f.path("t")], 10), None)
            .unwrap();
        let _guard = NoShell::new();
        let vol = volume(&f);
        let env = Environment::default();
        let idx = protection(&[]);
        let ctx = RunContext {
            volume: &vol,
            env: &env,
            protection: &idx,
            log_path: f.path(r"missing\sub\space-hunter.log"),
            revert_path: f.path("revert.toml"),
        };
        let hooks = fake_hooks();
        let r = run_with(
            &p,
            &ctx,
            &CleanupProgress::default(),
            &CancelToken::default(),
            &hooks,
        );
        assert!(matches!(r, Err(CleanupError::Log(_))), "{r:?}");
        assert!(a.exists());
        assert_eq!(FREE_CALLS.with(Cell::get), 0);
    }

    #[test]
    fn run_cancel_marks_items() {
        let f = Fixture::new("run-cancel");
        f.file(r"t1\a.txt", 10);
        let b = f.file(r"t2\b.txt", 10);
        let c = f.file(r"t3\c.txt", 10);
        let mut p = plan(&f);
        p.add_finding(
            &paths(
                "first",
                RiskLevel::Safe,
                &[&f.path("t1"), &f.path("t2")],
                10,
            ),
            None,
        )
        .unwrap();
        p.add_finding(
            &paths("second", RiskLevel::Safe, &[&f.path("t3")], 10),
            None,
        )
        .unwrap();
        let mut hooks = fake_hooks();
        hooks.delete = delete_then_cancel;
        let r = run(&f, &p, &hooks, &CancelToken::default()).unwrap();
        assert!(r.cancelled);
        assert_eq!(r.items[0].status, ItemStatus::Cancelled);
        assert_eq!(r.items[0].files, 1);
        assert_eq!(r.items[1].status, ItemStatus::NotStarted);
        assert!(!f.path("t1").exists());
        assert!(b.exists());
        assert!(c.exists());
        let text = log(&f);
        let end = text.lines().last().unwrap();
        assert!(end.starts_with("RUN end "), "{text}");
        assert!(end.contains("cancelled=true"), "{end}");
    }

    #[test]
    fn run_reports_partial_and_logs_skips() {
        let f = Fixture::new("run-partial");
        let a = f.file(r"t\a.txt", 10);
        f.file(r"t\b.txt", 10);
        // Held open without delete sharing: skipped as locked.
        let held = std::fs::OpenOptions::new()
            .read(true)
            .share_mode(0)
            .open(&a)
            .unwrap();
        let mut p = plan(&f);
        p.add_finding(&paths("mine", RiskLevel::Safe, &[&f.path("t")], 10), None)
            .unwrap();
        let r = run(&f, &p, &fake_hooks(), &CancelToken::default()).unwrap();
        drop(held);
        assert_eq!(r.items[0].status, ItemStatus::Partial);
        assert!(r.items[0].skipped_count >= 1);
        assert_eq!(r.items[0].skipped[0].reason, SkipReason::Locked);
        assert!(a.exists());
        let text = log(&f);
        assert!(
            text.lines().any(|l| l.starts_with("SKIP locked ")),
            "{text}"
        );
    }

    thread_local! {
        /// The log as read from disk by a hook during the run.
        static SNAPSHOT: RefCell<Option<String>> = const { RefCell::new(None) };
    }

    /// Before deleting the second target (`…\t2`), reads the log from disk
    /// (`space-hunter.log` next to the target).
    fn snapshot_then_delete(
        t: &PlanTarget,
        p: &ProtectionIndex,
        now: i64,
        cancel: &CancelToken,
        progress: &CleanupProgress,
        out: &mut TargetOutcome,
    ) -> Result<(), CleanupError> {
        let path = PathBuf::from(String::from_utf16(&t.path).unwrap());
        if path.file_name().is_some_and(|n| n == "t2") {
            let text = std::fs::read_to_string(path.with_file_name("space-hunter.log")).unwrap();
            SNAPSHOT.with(|s| *s.borrow_mut() = Some(text));
        }
        delete_target(t, p, now, cancel, progress, out)
    }

    #[test]
    fn run_log_is_on_disk_before_each_target() {
        let f = Fixture::new("run-durable");
        f.file(r"t1\a.txt", 10);
        f.file(r"t2\b.txt", 10);
        let mut p = plan(&f);
        p.add_finding(
            &paths("tmp", RiskLevel::Safe, &[&f.path("t1"), &f.path("t2")], 10),
            None,
        )
        .unwrap();
        let mut hooks = fake_hooks();
        hooks.delete = snapshot_then_delete;
        SNAPSHOT.with(|s| *s.borrow_mut() = None);
        let r = run(&f, &p, &hooks, &CancelToken::default()).unwrap();
        assert_eq!(r.items[0].status, ItemStatus::Done);
        let mid = SNAPSHOT.with(|s| s.borrow_mut().take()).expect("hook ran");
        let t1 = escape_path(&u16s(&f.path("t1")));
        let t2 = escape_path(&u16s(&f.path("t2")));
        let lines: Vec<&str> = mid.lines().collect();
        assert!(lines[0].starts_with("RUN start "), "{mid}");
        assert!(lines[1].starts_with("ITEM 0 "), "{mid}");
        assert_eq!(lines[2], format!("TARGET begin {t1}"), "{mid}");
        assert!(
            lines[3].starts_with(&format!("TARGET {t1} freed=")),
            "{mid}"
        );
        // The second target's begin line is on disk before it is acted on.
        assert_eq!(lines.last().copied(), Some(&*format!("TARGET begin {t2}")));
        assert!(mid.ends_with('\n'), "{mid}");
    }

    #[test]
    fn run_refuses_a_target_reached_through_a_link() {
        let mut f = Fixture::new("run-link");
        let a = f.file(r"real\sub\a.txt", 10);
        assert!(f.mklink("/J", "j", &f.path("real")));
        let mut p = plan(&f);
        // A Scan never lists this path: a junction was put there since.
        let through = f.path(r"j\sub");
        p.add_finding(&paths("tmp", RiskLevel::Safe, &[&through], 10), None)
            .unwrap();
        let r = run(&f, &p, &fake_hooks(), &CancelToken::default()).unwrap();
        assert_eq!(r.items[0].status, ItemStatus::Partial);
        assert_eq!(r.items[0].skipped[0].reason, SkipReason::Changed);
        assert!(a.exists());
        let text = log(&f);
        let line = format!("SKIP changed {}", escape_path(&u16s(&through)));
        assert!(text.lines().any(|l| l == line), "{text}");
    }

    #[test]
    fn run_gates_recycling_on_the_bin_it_has_emptied() {
        let f = Fixture::new("run-gate");
        f.file(r"r\a.txt", 10);
        let mut p = plan(&f);
        p.add_finding(&paths("mine", RiskLevel::Review, &[&f.path("r")], 10), None)
            .unwrap();
        let mut hooks = fake_hooks();
        hooks.capacity = |_| RecycleCapacity::Free(500 - BIN.with(Cell::get));
        let overflow = ItemStatus::NotRun(PlanWarning::RecycleOverflow { item: 0, bytes: 10 });

        // A full bin that the plan does not empty.
        BIN.with(|b| b.set(500));
        let r = run(&f, &p, &hooks, &CancelToken::default()).unwrap();
        assert_eq!(r.items[0].status, overflow);
        assert!(calls().is_empty(), "{:?}", calls());

        // Emptied first, it has room.
        p.add_finding(&command("windows.recycle_bin"), None)
            .unwrap();
        let r = run(&f, &p, &hooks, &CancelToken::default()).unwrap();
        assert_eq!(calls(), ["empty", "recycle"]);
        assert_eq!(r.items[0].status, ItemStatus::Done);

        // Emptying it failed: still full.
        BIN.with(|b| b.set(500));
        hooks.empty_bin = |_| Err(io::Error::other("no"));
        let r = run(&f, &p, &hooks, &CancelToken::default()).unwrap();
        assert_eq!(r.items[0].status, overflow);
        assert!(matches!(r.items[1].status, ItemStatus::Failed(_)));
    }

    thread_local! {
        /// The thread's placeholder mode as each hook saw it.
        static MODES: RefCell<Vec<i8>> = const { RefCell::new(Vec::new()) };
    }

    fn note_mode() {
        MODES.with(|m| m.borrow_mut().push(placeholder_mode()));
    }

    fn mode_delete(
        t: &PlanTarget,
        p: &ProtectionIndex,
        now: i64,
        cancel: &CancelToken,
        progress: &CleanupProgress,
        out: &mut TargetOutcome,
    ) -> Result<(), CleanupError> {
        note_mode();
        delete_target(t, p, now, cancel, progress, out)
    }

    fn mode_recycle(
        t: &PlanTarget,
        p: &ProtectionIndex,
        now: i64,
        cancel: &CancelToken,
        bin: &mut BinBudget<'_>,
        out: &mut TargetOutcome,
    ) -> Result<(), CleanupError> {
        note_mode();
        recycle_target(t, p, now, cancel, bin, out)
    }

    /// A plan that deletes `d` and recycles `r`.
    fn delete_and_recycle(f: &Fixture) -> CleanupPlan {
        let mut p = plan(f);
        p.add_finding(&paths("del", RiskLevel::Safe, &[&f.path("d")], 10), None)
            .unwrap();
        p.add_finding(&paths("rec", RiskLevel::Review, &[&f.path("r")], 10), None)
            .unwrap();
        p
    }

    #[test]
    fn run_exposes_cloud_files_to_its_work_only() {
        let f = Fixture::new("run-expose");
        f.file(r"d\a.txt", 10);
        f.file(r"r\a.txt", 10);
        let p = delete_and_recycle(&f);
        let mut hooks = fake_hooks();
        hooks.delete = mode_delete;
        hooks.recycle = mode_recycle;
        let _shell = CaptureShell::new();
        MODES.with(|m| m.borrow_mut().clear());
        let before = placeholder_mode();
        run(&f, &p, &hooks, &CancelToken::default()).unwrap();
        assert_eq!(MODES.with(|m| m.borrow().clone()), [2, 2]);
        assert_eq!(placeholder_mode(), before);
        assert!(!log(&f).contains("NOTE cloud files"));

        // Where it cannot be set, the log says so and the run goes on.
        f.file(r"d\a.txt", 10);
        hooks.expose = || Err(io::Error::other("no such mode"));
        let r = run(&f, &p, &hooks, &CancelToken::default()).unwrap();
        assert_eq!(r.items[0].status, ItemStatus::Done);
        assert!(log(&f).contains("NOTE cloud files"), "{}", log(&f));
    }

    /// A temp folder registered as a cloud sync root, so files in it can be
    /// made real, fully downloaded cloud files. Unregistered on drop.
    struct SyncRoot(Vec<u16>);

    impl SyncRoot {
        /// `None` where Windows has no cloud files filter.
        fn new(dir: &Path) -> Option<Self> {
            use windows_sys::Win32::Storage::CloudFilters::{
                CF_HYDRATION_POLICY_ALWAYS_FULL, CF_POPULATION_POLICY_ALWAYS_FULL,
                CF_REGISTER_FLAG_DISABLE_ON_DEMAND_POPULATION_ON_ROOT, CF_SYNC_POLICIES,
                CF_SYNC_REGISTRATION, CfRegisterSyncRoot,
            };
            let mut root = u16s(dir);
            root.push(0);
            let name: Vec<u16> = "SpaceHunterTest\0".encode_utf16().collect();
            let registration = CF_SYNC_REGISTRATION {
                StructSize: size_of::<CF_SYNC_REGISTRATION>() as u32,
                ProviderName: name.as_ptr(),
                ProviderVersion: name.as_ptr(),
                ProviderId: windows_sys::core::GUID::from_u128(
                    0x5aace0de_0b1e_4c57_9d0a_2f6b7c1d3e4f,
                ),
                ..Default::default()
            };
            let mut policies = CF_SYNC_POLICIES {
                StructSize: size_of::<CF_SYNC_POLICIES>() as u32,
                ..Default::default()
            };
            policies.Hydration.Primary = CF_HYDRATION_POLICY_ALWAYS_FULL;
            policies.Population.Primary = CF_POPULATION_POLICY_ALWAYS_FULL;
            // SAFETY: the strings are NUL terminated and, like the structs,
            // outlive the call.
            let hr = unsafe {
                CfRegisterSyncRoot(
                    root.as_ptr(),
                    &registration,
                    &policies,
                    CF_REGISTER_FLAG_DISABLE_ON_DEMAND_POPULATION_ON_ROOT,
                )
            };
            (hr >= 0).then_some(SyncRoot(root))
        }

        /// Makes `path` a placeholder that is in sync and fully downloaded.
        fn convert(&self, path: &Path) {
            use std::os::windows::io::AsRawHandle;
            use windows_sys::Win32::Storage::CloudFilters::{
                CF_CONVERT_FLAG_MARK_IN_SYNC, CfConvertToPlaceholder,
            };
            let file = std::fs::OpenOptions::new()
                .read(true)
                .write(true)
                .custom_flags(0x0200_0000) // FILE_FLAG_BACKUP_SEMANTICS
                .open(path)
                .unwrap();
            let id = *b"test";
            // SAFETY: the handle is open with write access; `id` is readable
            // for its length; no USN and no overlapped call.
            let hr = unsafe {
                CfConvertToPlaceholder(
                    file.as_raw_handle().cast(),
                    id.as_ptr().cast(),
                    id.len() as u32,
                    CF_CONVERT_FLAG_MARK_IN_SYNC,
                    std::ptr::null_mut(),
                    std::ptr::null_mut(),
                )
            };
            assert!(hr >= 0, "CfConvertToPlaceholder: 0x{hr:08X}");
        }
    }

    impl Drop for SyncRoot {
        fn drop(&mut self) {
            use windows_sys::Win32::Storage::CloudFilters::CfUnregisterSyncRoot;
            // SAFETY: the path is NUL terminated.
            unsafe { CfUnregisterSyncRoot(self.0.as_ptr()) };
        }
    }

    #[test]
    fn run_leaves_downloaded_cloud_files_alone() {
        // Registers a sync root with Windows, so it is gated like the other
        // tests that touch system state.
        if std::env::var_os("SPACE_HUNTER_SYSTEM_TESTS").is_none() {
            eprintln!("skipped: set SPACE_HUNTER_SYSTEM_TESTS to register a sync root");
            return;
        }
        let f = Fixture::new("run-cloud");
        let Some(sync) = SyncRoot::new(&f.path("")) else {
            eprintln!("skipped: no cloud files filter on this system");
            return;
        };
        let (mut cloud, mut hidden) = (Vec::new(), Vec::new());
        for t in ["d", "r"] {
            f.file(&format!(r"{t}\plain.txt"), 10);
            let file = f.file(&format!(r"{t}\s\cloud.txt"), 10);
            let dir = f.mkdir(&format!(r"{t}\clouddir"));
            sync.convert(&file);
            sync.convert(&dir);
            cloud.extend([file, dir]);
            // A target that is a cloud folder itself. Windows hides that
            // from a thread that has not asked to see it, and then hides it
            // in the folder's listing too.
            let file = f.file(&format!(r"{t}-cloud\x.txt"), 10);
            sync.convert(&file);
            sync.convert(&f.path(&format!("{t}-cloud")));
            hidden.push(file);
            cloud.push(f.path(&format!("{t}-cloud")));
        }
        let mut p = plan(&f);
        for (t, risk) in [("d", RiskLevel::Safe), ("r", RiskLevel::Review)] {
            let targets = [f.path(t), f.path(&format!("{t}-cloud"))];
            p.add_finding(&paths(t, risk, &[&targets[0], &targets[1]], 10), None)
                .unwrap();
        }
        let mut hooks = fake_hooks();
        hooks.recycle = recycle_target;
        let shell = CaptureShell::new();
        let r = run(&f, &p, &hooks, &CancelToken::default()).unwrap();
        for c in &cloud {
            assert!(c.exists(), "{c:?}");
            let skipped = r.items.iter().flat_map(|i| &i.skipped);
            let n = skipped
                .filter(|s| s.reason == SkipReason::Cloud && s.path == u16s(c))
                .count();
            assert_eq!(n, 1, "{c:?} in {:?}", r.items);
        }
        assert!(hidden.iter().all(|h| h.exists()));
        assert!(!f.path(r"d\plain.txt").exists());
        assert_eq!(shell.sent(), vec![u16s(&f.path(r"r\plain.txt"))]);
    }

    #[test]
    fn run_keeps_the_report_when_the_log_fails_midway() {
        let f = Fixture::new("run-logfail");
        f.file(r"t1\a.txt", 10);
        let b = f.file(r"t2\b.txt", 10);
        let c = f.file(r"t3\c.txt", 10);
        let mut p = plan(&f);
        for (name, t) in [("one", "t1"), ("two", "t2"), ("three", "t3")] {
            p.add_finding(&paths(name, RiskLevel::Safe, &[&f.path(t)], 10), None)
                .unwrap();
        }
        let mut hooks = fake_hooks();
        // The disk refuses the log from the second item's first line on.
        hooks.open_log = |path| Ok(CleanupLog::open(path)?.fail_writes_containing("ITEM 1 "));
        let r = run(&f, &p, &hooks, &CancelToken::default()).unwrap();
        assert!(r.log_error.is_some(), "{r:?}");
        assert_eq!(r.items[0].status, ItemStatus::Done);
        assert_eq!(r.items[0].files, 1);
        assert_eq!(r.items[1].status, ItemStatus::NotStarted);
        assert_eq!(r.items[2].status, ItemStatus::NotStarted);
        assert!(r.freed_now > 0);
        assert!(!f.path("t1").exists());
        assert!(b.exists());
        assert!(c.exists());
        // What was committed before the failure is on disk.
        let text = log(&f);
        assert!(
            text.lines().any(|l| l.starts_with("ITEM end 0 done ")),
            "{text}"
        );
        assert!(!text.contains("ITEM 1 "), "{text}");
    }

    #[test]
    fn run_stops_an_item_whose_target_cannot_be_logged() {
        let f = Fixture::new("run-logfail2");
        let a = f.file(r"t1\a.txt", 10);
        let mut p = plan(&f);
        p.add_finding(&paths("one", RiskLevel::Safe, &[&f.path("t1")], 10), None)
            .unwrap();
        let mut hooks = fake_hooks();
        hooks.open_log = |path| Ok(CleanupLog::open(path)?.fail_writes_containing("TARGET begin "));
        let r = run(&f, &p, &hooks, &CancelToken::default()).unwrap();
        assert!(r.log_error.is_some());
        assert!(
            matches!(&r.items[0].status, ItemStatus::Failed(m) if m.contains("log")),
            "{:?}",
            r.items[0].status
        );
        assert!(a.exists(), "nothing is acted on without its begin line");
    }

    #[test]
    fn skip_lines_are_capped_per_item() {
        let mut out = Vec::new();
        let skipped: Vec<Skipped> = (0..3)
            .map(|i| Skipped {
                path: format!(r"C:\x{i}").encode_utf16().collect(),
                reason: SkipReason::Other(5),
            })
            .collect();
        let mut kept = Vec::new();
        skip_lines(&skipped, &mut kept, 2, |l| out.push(l));
        assert_eq!(out, [r"SKIP other:5 C:\x0", r"SKIP other:5 C:\x1"]);
        assert_eq!(kept.len(), 2);
        // A later target of the same item adds nothing once the cap is hit.
        skip_lines(&skipped, &mut kept, 2, |l| out.push(l));
        assert_eq!(out.len(), 2);
    }

    const GIB: u64 = 1 << 30;

    /// Adds choice `n` of a Tunable, confirmed.
    fn tune(p: &mut CleanupPlan, fake: &Fake, id: TunableId, n: usize) -> usize {
        let i = p.add_tunable(&fake.state(&id), n).unwrap();
        p.confirm_permanent(i);
        i
    }

    fn with<'a>(fake: &'a Fake) -> RunHooks<'a> {
        RunHooks {
            tunables: fake,
            ..fake_hooks()
        }
    }

    fn disk() -> TunableId {
        TunableId::VirtualDisk(r"C:\w\ext4.vhdx".into())
    }

    /// Runs `revert_with` for hibernation or whatever `id` says.
    fn revert(
        f: &Fixture,
        fake: &Fake,
        id: &TunableId,
        even_if_changed: bool,
    ) -> Result<RevertReport, RevertError> {
        let vol = volume(f);
        let env = Environment::default();
        let idx = protection(&[]);
        let ctx = RunContext {
            volume: &vol,
            env: &env,
            protection: &idx,
            log_path: f.path("space-hunter.log"),
            revert_path: f.path("revert.toml"),
        };
        let how = RevertOptions {
            even_if_changed,
            accepted: Vec::new(),
        };
        revert_with(id, &ctx, &how, &with(fake))
    }

    #[test]
    fn tunables_run_after_recycling_before_dism() {
        let f = Fixture::new("run-tune-order");
        f.file(r"t\a.txt", 10);
        let mut fake = Fake::new(facts());
        fake.on_set = Some(Box::new(|c| {
            call(match c.id {
                TunableId::VirtualDisk(_) => "disk",
                _ => "tunable",
            });
            None
        }));
        let mut p = plan(&f);
        p.add_finding(&command("windows.component_store"), None)
            .unwrap();
        tune(&mut p, &fake, disk(), 0);
        tune(&mut p, &fake, TunableId::Hibernation, 0);
        p.add_finding(&paths("r", RiskLevel::Review, &[&f.path("t")], 10), None)
            .unwrap();
        run(&f, &p, &with(&fake), &CancelToken::default()).unwrap();
        let calls = CALLS.with(|c| c.borrow().clone());
        assert_eq!(calls, ["recycle", "tunable", "disk", "dism"]);
    }

    #[test]
    fn unconfirmed_tunable_does_not_run() {
        let f = Fixture::new("run-tune-unconf");
        let fake = Fake::new(facts());
        let mut p = plan(&f);
        p.add_tunable(&fake.state(&TunableId::Hibernation), 0)
            .unwrap();
        let r = run(&f, &p, &with(&fake), &CancelToken::default()).unwrap();
        assert_eq!(
            r.items[0].status,
            ItemStatus::NotRun(PlanWarning::NeedsConfirmation { item: 0 })
        );
        assert!(fake.calls.borrow().is_empty());
    }

    #[test]
    fn freed_is_measured_not_estimated() {
        let f = Fixture::new("run-tune-freed");
        let fake = Fake::new(facts());
        let mut p = plan(&f);
        // Estimated from 40% and 20% of RAM; the fake goes from 6.4 to 3 GiB.
        let h = tune(&mut p, &fake, TunableId::Hibernation, 0);
        let s = tune(&mut p, &fake, TunableId::SystemRestore, 1);
        let d = tune(&mut p, &fake, disk(), 0);
        let before = fake.state(&TunableId::Hibernation).current_bytes.unwrap();
        let r = run(&f, &p, &with(&fake), &CancelToken::default()).unwrap();
        assert_eq!(r.items[h].freed_now, before - 3 * GIB);
        assert_eq!(r.items[s].freed_now, 15 * GIB);
        assert_eq!(r.items[d].freed_now, 6 * GIB);
        assert!(!r.restart_needed);
        let text = log(&f);
        assert!(text.contains("TUNABLE begin hibernation from=full to=reduced\n"));
        assert!(text.contains("TUNABLE end hibernation now=reduced freed="));
    }

    #[test]
    fn restart_tunable_frees_nothing_now() {
        let f = Fixture::new("run-tune-restart");
        let fake = Fake::new(facts());
        let mut p = plan(&f);
        tune(&mut p, &fake, TunableId::Pagefile, 0);
        let r = run(&f, &p, &with(&fake), &CancelToken::default()).unwrap();
        assert_eq!(r.items[0].status, ItemStatus::Done);
        assert_eq!(r.freed_now, 0);
        assert!(r.restart_needed && r.items[0].restart_needed);
    }

    #[test]
    fn failed_tunable_does_not_stop_the_run() {
        let f = Fixture::new("run-tune-fail");
        let mut fake = Fake::new(facts());
        fake.on_set = Some(Box::new(|c| {
            (c.id == TunableId::Hibernation).then(|| SetError::Failed {
                message: "powercfg gave code 1".into(),
                rolled_back: Some(true),
            })
        }));
        let mut p = plan(&f);
        tune(&mut p, &fake, TunableId::Hibernation, 0);
        tune(&mut p, &fake, TunableId::RecycleBinLimit, 0);
        let r = run(&f, &p, &with(&fake), &CancelToken::default()).unwrap();
        assert!(
            matches!(&r.items[0].status, ItemStatus::Failed(m) if m.contains("code 1")),
            "{r:?}"
        );
        assert_eq!(r.items[1].status, ItemStatus::Done);
        assert!(log(&f).contains("NOTE rolled back\n"));
    }

    #[test]
    fn tunable_without_log_does_nothing() {
        let f = Fixture::new("run-tune-nolog");
        let fake = Fake::new(facts());
        let mut p = plan(&f);
        tune(&mut p, &fake, TunableId::Hibernation, 0);
        let mut hooks = with(&fake);
        hooks.open_log = |p| CleanupLog::open(p).map(|l| l.fail_writes_containing("TUNABLE begin"));
        let r = run(&f, &p, &hooks, &CancelToken::default()).unwrap();
        assert!(matches!(r.items[0].status, ItemStatus::Failed(_)));
        assert!(r.log_error.is_some());
        assert!(fake.calls.borrow().is_empty());
    }

    #[test]
    fn cancel_before_tunable_leaves_it_alone() {
        let f = Fixture::new("run-tune-cancel");
        let fake = Fake::new(facts());
        let mut p = plan(&f);
        tune(&mut p, &fake, TunableId::Hibernation, 0);
        let cancel = CancelToken::default();
        cancel.cancel();
        let r = run(&f, &p, &with(&fake), &cancel).unwrap();
        assert_eq!(r.items[0].status, ItemStatus::NotStarted);
        assert!(fake.calls.borrow().is_empty());
    }

    #[test]
    fn revert_restores_original_and_forgets() {
        let f = Fixture::new("revert-ok");
        let fake = Fake::new(facts());
        let id = TunableId::Hibernation;
        assert!(matches!(
            revert(&f, &fake, &id, false),
            Err(RevertError::NothingToRevert)
        ));
        let was = fake.current(&id);
        // Two changes in a row: back to before the first.
        for _ in 0..2 {
            let mut p = plan(&f);
            tune(&mut p, &fake, id.clone(), 0);
            run(&f, &p, &with(&fake), &CancelToken::default()).unwrap();
        }
        let r = revert(&f, &fake, &id, false).unwrap();
        assert_eq!((&r.now, r.restart_needed), (&was, false));
        assert_eq!(fake.current(&id), was);
        assert!(
            load_reverts(&f.path("revert.toml"))
                .unwrap()
                .records()
                .is_empty()
        );
        assert!(log(&f).contains("REVERT end hibernation now=full restart=false\n"));
        assert!(matches!(
            revert(&f, &fake, &id, false),
            Err(RevertError::NothingToRevert)
        ));
    }

    #[test]
    fn revert_refuses_changed_value_unless_forced() {
        let f = Fixture::new("revert-changed");
        let fake = Fake::new(facts());
        let id = TunableId::SystemRestore;
        let was = fake.current(&id);
        let mut p = plan(&f);
        tune(&mut p, &fake, id.clone(), 1);
        run(&f, &p, &with(&fake), &CancelToken::default()).unwrap();
        match &mut fake.facts.borrow_mut().shadow {
            Fact::Known(Some(s)) => s.max = Some(33 * GIB),
            _ => unreachable!(),
        }
        assert!(matches!(
            revert(&f, &fake, &id, false),
            Err(RevertError::ChangedSince(TunableValue::MaxBytes(Some(n)))) if n == 33 * GIB
        ));
        revert(&f, &fake, &id, true).unwrap();
        assert_eq!(fake.current(&id), was);

        // Restore points beyond the original limit are not deleted unasked.
        let mut p = plan(&f);
        tune(&mut p, &fake, id.clone(), 1);
        run(&f, &p, &with(&fake), &CancelToken::default()).unwrap();
        match &mut fake.facts.borrow_mut().shadow {
            Fact::Known(Some(s)) => (s.max, s.allocated) = (Some(200 * GIB), 150 * GIB),
            _ => unreachable!(),
        }
        let r = revert(&f, &fake, &id, true);
        assert!(
            matches!(&r, Err(RevertError::Loses(l)) if l.len() == 1),
            "{r:?}"
        );
        assert_eq!(fake.current(&id), TunableValue::MaxBytes(Some(200 * GIB)));
    }

    #[test]
    fn revert_failure_keeps_the_record() {
        let f = Fixture::new("revert-fail");
        let mut fake = Fake::new(facts());
        let id = TunableId::Hibernation;
        let mut p = plan(&f);
        tune(&mut p, &fake, id.clone(), 0);
        run(&f, &p, &with(&fake), &CancelToken::default()).unwrap();
        for rolled_back in [None, Some(true), Some(false)] {
            fake.on_set = Some(Box::new(move |_| {
                Some(SetError::Failed {
                    message: "no".into(),
                    rolled_back,
                })
            }));
            assert!(matches!(
                revert(&f, &fake, &id, false),
                Err(RevertError::Failed(_))
            ));
        }
        fake.on_set = None;
        revert(&f, &fake, &id, false).unwrap();
    }
}
