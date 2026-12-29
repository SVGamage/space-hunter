//! Reviewing a Cleanup Plan and running it. There is one at a time, and
//! while it runs nothing else can be changed.

use std::path::Path;
use std::sync::Arc;
use std::time::Instant;

use gpui::{App, Context};
use space_hunter_core::cleanup::{
    ChoiceId, CleanupError, CleanupPlan, CleanupProgress, CleanupReport, ItemStatus, RunContext,
    run_plan,
};
use space_hunter_core::config::{LOG_FILE, config_dir, revert_path};
use space_hunter_core::scan::CancelToken;
use space_hunter_core::volume::VolumeInfo;

use super::cleanup::Cleanup;
use super::jobs::Slot;
use super::settings::{Revert, RevertStep};
use super::{Planned, Scanned, Session, SessionEvent, Setup, VolumeState};
use crate::strings;

/// What stands in place of everything else.
#[derive(Clone)]
pub enum Stage {
    Review(Review),
    Running(Running),
    Done(Outcome),
    Revert(Revert),
}

#[derive(Clone)]
pub struct Review {
    pub scanned: Arc<Scanned>,
    /// What is shown, and what "Run" runs. `None` until all is looked up.
    pub planned: Option<Arc<Planned>>,
    /// Things changed by themselves, and the user has not said yes to that.
    pub changed: bool,
}

#[derive(Clone)]
pub struct Running {
    pub planned: Arc<Planned>,
    pub progress: Arc<CleanupProgress>,
    pub started: Instant,
    pub closing: Closing,
    cancel: CancelToken,
}

impl Running {
    pub fn is_stopping(&self) -> bool {
        self.cancel.is_cancelled()
    }
}

#[derive(Copy, Clone, Debug, Eq, PartialEq)]
pub enum Closing {
    No,
    /// The user wants to close the window, and is asked about the cleanup.
    Asked,
    /// The window closes when the run has ended.
    Agreed,
}

#[derive(Clone)]
pub struct Outcome {
    pub root: String,
    pub planned: Arc<Planned>,
    /// Or why there is none, for the user.
    pub result: Result<Arc<CleanupReport>, String>,
}

/// Calls `f` with what a run needs. What is protected is read again, in case
/// the config was changed since the Scan.
pub(super) fn with_context<T>(
    volume: &VolumeInfo,
    f: impl FnOnce(&RunContext) -> T,
) -> std::io::Result<T> {
    let setup = Setup::read(volume)?;
    Ok(f(&RunContext {
        volume,
        env: &setup.env,
        protection: &setup.protection,
        log_path: config_dir()?.join(LOG_FILE),
        revert_path: revert_path()?,
    }))
}

/// Runs a plan for real.
pub fn clean(
    plan: &CleanupPlan,
    volume: &VolumeInfo,
    progress: &CleanupProgress,
    cancel: &CancelToken,
) -> Result<CleanupReport, CleanupError> {
    with_context(volume, |context| run_plan(plan, context, progress, cancel))?
}

/// Whether the run got to do anything.
fn did_something(report: &CleanupReport) -> bool {
    let idle = |s: &ItemStatus| matches!(s, ItemStatus::NotRun(_) | ItemStatus::NotStarted);
    report.items.iter().any(|i| !idle(&i.status))
}

impl Session {
    /// Shows a file in its folder, in File Explorer.
    pub fn show_file(
        &mut self,
        path: &Path,
        done: impl FnOnce(std::io::Result<()>, &mut App) + 'static,
        cx: &mut Context<Self>,
    ) {
        use std::os::windows::ffi::OsStrExt;
        self.show_in_explorer(path.as_os_str().encode_wide().collect(), done, cx);
    }

    pub fn stage(&self) -> Option<&Stage> {
        self.stage.as_ref()
    }

    /// Whether a cleanup runs or a setting is being put back.
    pub fn is_cleaning(&self) -> bool {
        match &self.stage {
            Some(Stage::Running(_)) => true,
            Some(Stage::Revert(r)) => matches!(r.step, RevertStep::Running { .. }),
            Some(Stage::Review(_) | Stage::Done(_)) | None => false,
        }
    }

    pub(super) fn review_mut(&mut self, scanned: &Arc<Scanned>) -> Option<&mut Review> {
        match &mut self.stage {
            Some(Stage::Review(r)) if Arc::ptr_eq(&r.scanned, scanned) => Some(r),
            _ => None,
        }
    }

    /// Shows the Cleanup Plan of a Volume for a last look. Everything has to
    /// be confirmed anew.
    pub fn review(&mut self, scanned: &Arc<Scanned>, cx: &mut Context<Self>) {
        if self.stage.is_some() || self.is_restarting() {
            return;
        }
        let Some(cleanup) = self.cleanup_mut(scanned) else {
            return;
        };
        if cleanup.basket.is_empty() {
            return;
        }
        cleanup.answers.forget_confirmations();
        self.stage = Some(Stage::Review(Review {
            scanned: scanned.clone(),
            planned: None,
            changed: false,
        }));
        self.refresh_context(scanned, cx);
        cx.notify();
    }

    /// Leaves the review or the report.
    pub fn leave_stage(&mut self, cx: &mut Context<Self>) {
        if !self.is_cleaning() {
            self.stage = None;
            cx.notify();
        }
    }

    /// The review ends when its Scan is not the latest any more.
    pub(super) fn drop_old_review(&mut self) {
        let scanned = match &self.stage {
            Some(Stage::Review(r)) => &r.scanned,
            Some(Stage::Revert(r)) if !self.is_cleaning() => &r.scanned,
            _ => return,
        };
        if !self.is_current(scanned) {
            self.stage = None;
        }
    }

    /// The user saw what changed.
    pub fn accept_change(&mut self, cx: &mut Context<Self>) {
        if let Some(Stage::Review(r)) = &mut self.stage {
            r.changed = false;
            cx.notify();
        }
    }

    /// Confirms what an item deletes for good, or takes that back.
    pub fn confirm(&mut self, id: &ChoiceId, on: bool, cx: &mut Context<Self>) {
        let Some(Stage::Review(review)) = &self.stage else {
            return;
        };
        let scanned = review.scanned.clone();
        let Some(planned) = review.planned.clone() else {
            return;
        };
        if let (Some((item, _)), Some(cleanup)) = (planned.item(id), self.cleanup_mut(&scanned)) {
            if on {
                cleanup.answers.confirm(&planned.built, item);
            } else {
                cleanup.answers.withdraw(id);
            }
            self.plan(&scanned, cx);
            cx.notify();
        }
    }

    /// Whether the user agreed to what an item in the review loses. The plan
    /// says it only when it was made again.
    pub fn is_confirmed(&self, id: &ChoiceId) -> bool {
        let Some(Stage::Review(review)) = &self.stage else {
            return false;
        };
        let cleanup = self.cleanup(&review.scanned.volume.root);
        cleanup.zip(review.planned.as_ref()).is_some_and(|(c, p)| {
            p.item(id)
                .is_some_and(|(i, _)| c.answers.is_confirmed(&p.built, i))
        })
    }

    /// Whether what the review shows is about to change.
    pub fn is_checking(&self, root: &str) -> bool {
        self.jobs.is_running(&Slot::Plan(root.into()))
            || self.jobs.is_running(&Slot::Context(root.into()))
    }

    pub fn can_run(&self) -> bool {
        let Some(Stage::Review(review)) = &self.stage else {
            return false;
        };
        let ready = |p: &Arc<Planned>| {
            !p.built.items.is_empty() && p.blocked().0 == 0 && p.unconfirmed() == 0
        };
        review.planned.as_ref().is_some_and(ready)
            && !review.changed
            && !self.is_checking(&review.scanned.volume.root)
            // That would end the app in the middle of it.
            && !self.is_restarting()
    }

    /// Runs exactly the plan that the review shows.
    pub fn run_reviewed(&mut self, cx: &mut Context<Self>) {
        if !self.can_run() {
            return;
        }
        let Some(Stage::Review(Review {
            scanned,
            planned: Some(planned),
            ..
        })) = self.stage.take()
        else {
            return;
        };
        // It reads what is about to go, and nobody waits for it now.
        self.stop_all_comparing(cx);
        let progress = Arc::new(CleanupProgress::default());
        // Not the job's own: that one drops the report.
        let cancel = CancelToken::default();
        self.restart_question = None;
        self.stage = Some(Stage::Running(Running {
            planned: planned.clone(),
            progress: progress.clone(),
            started: Instant::now(),
            closing: Closing::No,
            cancel: cancel.clone(),
        }));
        let clean = self.system.clean.clone();
        let (volume, plan) = (scanned.volume.clone(), planned.clone());
        self.start(
            Slot::Clean,
            cx,
            move |_| clean(&plan.built.plan, &volume, &progress, &cancel),
            move |session, result, cx| session.cleaned(&scanned, planned, result, cx),
        );
        self.tick(cx);
        cx.notify();
    }

    fn cleaned(
        &mut self,
        scanned: &Arc<Scanned>,
        planned: Arc<Planned>,
        result: Option<Result<CleanupReport, CleanupError>>,
        cx: &mut Context<Self>,
    ) {
        let Some(Stage::Running(running)) = self.stage.take() else {
            return;
        };
        if running.closing == Closing::Agreed && self.may_leave() {
            cx.emit(SessionEvent::Close);
        }
        let changed = match &result {
            Some(Ok(report)) => did_something(report),
            // It fails only before the first item.
            Some(Err(_)) => false,
            // Nobody knows how far it got.
            None => true,
        };
        if changed {
            if let Some(cleanup) = self.cleanup_mut(scanned) {
                *cleanup = Cleanup::after_a_run();
            }
            // There is another amount of free space now. A list that is being
            // made may be from before.
            self.list_later = self.is_listing();
            self.list_volumes(cx);
        }
        let result = match result {
            Some(Ok(report)) => Ok(Arc::new(report)),
            Some(Err(e)) => Err(strings::run_failed(&e)),
            None => Err(strings::RUN_BROKE_OFF.into()),
        };
        self.stage = Some(Stage::Done(Outcome {
            root: scanned.volume.root.clone(),
            planned,
            result,
        }));
    }

    /// Stops the run after the current step.
    pub fn stop_run(&mut self, cx: &mut Context<Self>) {
        if let Some(Stage::Running(r)) = &self.stage {
            r.cancel.cancel();
            cx.notify();
        }
    }

    /// Whether the window may close now. During a run the user is asked. An
    /// exported file that isn't complete is deleted first, without a question.
    pub fn may_close(&mut self, cx: &mut Context<Self>) -> bool {
        self.may_stop_cleaning(cx) && self.may_leave()
    }

    fn may_stop_cleaning(&mut self, cx: &mut Context<Self>) -> bool {
        let r = match &mut self.stage {
            Some(Stage::Running(r)) => r,
            Some(Stage::Revert(r)) => {
                // It takes a moment and can't be cancelled.
                if let RevertStep::Running { closing } = &mut r.step {
                    *closing = true;
                    cx.notify();
                    return false;
                }
                return true;
            }
            Some(Stage::Review(_) | Stage::Done(_)) | None => return true,
        };
        if r.closing == Closing::No {
            r.closing = Closing::Asked;
            cx.notify();
        }
        false
    }

    /// The answer to that question.
    pub fn answer_close(&mut self, yes: bool, cx: &mut Context<Self>) {
        if let Some(Stage::Running(r)) = &mut self.stage {
            r.closing = if yes { Closing::Agreed } else { Closing::No };
            if yes {
                r.cancel.cancel();
            }
            cx.notify();
        }
    }

    /// Whether a cleanup ran since the Scan of this Volume.
    pub fn is_out_of_date(&self, root: &str) -> bool {
        matches!(self.states.get(root), Some(VolumeState::Ready(_)))
            && self.cleanup(root).is_some_and(|c| c.out_of_date)
    }

    pub fn open_text(
        &mut self,
        path: &Path,
        done: impl FnOnce(std::io::Result<()>, &mut App) + 'static,
        cx: &mut Context<Self>,
    ) {
        let (open, path) = (self.system.open_text.clone(), path.to_path_buf());
        self.work(Slot::Explorer, move |_| open(&path), done, cx);
    }
}
