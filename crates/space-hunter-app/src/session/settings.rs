//! Windows settings that hold space (Tunables), and putting them back.

use std::sync::Arc;

use gpui::Context;
use space_hunter_core::cleanup::{
    Basket, ChoiceId, RevertError, RevertOptions, RevertReport, revert_tunable,
};
use space_hunter_core::config::revert_path;
use space_hunter_core::scan::ScanMethod;
use space_hunter_core::tunable::revert::{RevertStatus, RevertStore, load_reverts};
use space_hunter_core::tunable::{
    Facts, Loss, TunableId, TunableState, TunableValue, propose, read_facts, revert_loses,
};
use space_hunter_core::volume::VolumeInfo;

use super::jobs::Slot;
use super::run::{Stage, with_context};
use super::{Scanned, Session, SessionEvent};
use crate::strings;

/// The settings of one Volume, as they were read.
pub struct Settings {
    pub facts: Facts,
    pub states: Vec<TunableState>,
    /// What can be put back, or why that is not known.
    pub reverts: Result<RevertStore, String>,
}

impl Settings {
    pub fn new(facts: Facts, reverts: std::io::Result<RevertStore>) -> Self {
        Settings {
            states: propose(&facts),
            facts,
            reverts: reverts.map_err(|e| e.to_string()),
        }
    }

    /// Can take half a minute.
    pub fn read(volume: &VolumeInfo) -> Self {
        let reverts = revert_path().and_then(|p| load_reverts(&p));
        Settings::new(read_facts(volume), reverts)
    }

    pub fn state(&self, id: &TunableId) -> Option<&TunableState> {
        self.states.iter().find(|s| s.id == *id)
    }

    /// The value that a setting had before Space Hunter changed it, and
    /// whether something else has changed it since.
    pub fn original(&self, state: &TunableState) -> Option<(TunableValue, bool)> {
        let current = state.current.as_ref()?;
        let store = self.reverts.as_ref().ok()?;
        match store.status(&state.id, &self.facts.volume.root, current) {
            RevertStatus::Available(v) => Some((v, false)),
            RevertStatus::ChangedSince(v) => Some((v, true)),
            RevertStatus::None | RevertStatus::NeverApplied => None,
        }
    }
}

/// A choice is only a place in the list of values, and the list may be
/// another one now. Each stays the same value, or is dropped.
fn keep_values(basket: &mut Basket, before: &Settings, now: &Settings) {
    for state in &before.states {
        let Some(choice) = basket.tunable_choice(&state.id) else {
            continue;
        };
        let value = state.choices.get(choice).map(|c| &c.value);
        let choices = now.state(&state.id).map_or(&[][..], |s| &s.choices);
        let same = choices
            .iter()
            .position(|c| value.is_some_and(|v| v.same_as(&c.value)));
        basket.set_tunable(&state.id, same);
    }
}

#[derive(Clone, Default)]
pub enum Checked {
    #[default]
    NotYet,
    Running,
    Done(Arc<Settings>),
    /// It broke off.
    Failed,
}

/// Putting one setting back.
#[derive(Clone)]
pub struct Revert {
    pub scanned: Arc<Scanned>,
    pub id: TunableId,
    pub name: String,
    pub now: TunableValue,
    pub to: TunableValue,
    /// Something else has set `now`.
    pub changed: bool,
    pub change_agreed: bool,
    pub loses: Vec<Loss>,
    pub loss_agreed: bool,
    pub step: RevertStep,
}

#[derive(Clone)]
pub enum RevertStep {
    /// Waits for the user; with why it failed, after the first time.
    Asking(Option<String>),
    /// With whether the window closes afterwards.
    Running {
        closing: bool,
    },
    Done {
        restart: bool,
    },
}

impl Revert {
    pub fn is_agreed(&self) -> bool {
        (!self.changed || self.change_agreed) && (self.loses.is_empty() || self.loss_agreed)
    }
}

/// Puts a setting back for real.
pub fn revert(
    id: &TunableId,
    volume: &VolumeInfo,
    how: &RevertOptions,
) -> Result<RevertReport, RevertError> {
    with_context(volume, |context| revert_tunable(id, context, how))
        .unwrap_or_else(|e| Err(RevertError::Failed(e.to_string())))
}

impl Session {
    /// Reads the settings if they can say what restore points take, which
    /// Windows tells administrators only, and an MFT Scan has found out.
    pub fn open_unaccounted(&mut self, scanned: &Arc<Scanned>, cx: &mut Context<Self>) {
        let walk = scanned.result.method == ScanMethod::Walk;
        if !(walk && scanned.volume.is_ntfs() && self.elevated()) {
            return;
        }
        let cleanup = self.cleanup(&scanned.volume.root);
        if cleanup.is_some_and(|c| {
            !c.out_of_date && matches!(c.settings, Checked::NotYet | Checked::Failed)
        }) {
            self.read_settings(scanned, cx);
        }
    }

    /// Reads the settings of a Volume, however often that was done.
    pub fn read_settings(&mut self, scanned: &Arc<Scanned>, cx: &mut Context<Self>) {
        let Some(cleanup) = self.cleanup_mut(scanned) else {
            return;
        };
        let before = std::mem::replace(&mut cleanup.settings, Checked::Running);
        let (read, from, to) = (
            self.system.settings.clone(),
            scanned.clone(),
            scanned.clone(),
        );
        self.start(
            Slot::Settings(scanned.volume.root.clone()),
            cx,
            move |_| read(&from.volume),
            move |session, settings, cx| {
                if let Some(cleanup) = session.cleanup_mut(&to) {
                    if let (Checked::Done(before), Some(now)) = (&before, &settings) {
                        keep_values(&mut cleanup.basket, before, now);
                    }
                    cleanup.settings =
                        settings.map_or(Checked::Failed, |s| Checked::Done(Arc::new(s)));
                    session.plan(&to, cx);
                }
            },
        );
        cx.notify();
    }

    /// Shows what putting a setting back means.
    pub fn ask_revert(&mut self, scanned: &Arc<Scanned>, id: &TunableId, cx: &mut Context<Self>) {
        if self.stage.is_some() || !self.is_current(scanned) {
            return;
        }
        let checked = self.cleanup(&scanned.volume.root).map(|c| &c.settings);
        let Some(Checked::Done(settings)) = checked else {
            return;
        };
        let Some(state) = settings.state(id) else {
            return;
        };
        if let (Some((to, changed)), Some(now)) = (settings.original(state), &state.current) {
            self.stage = Some(Stage::Revert(Revert {
                scanned: scanned.clone(),
                id: id.clone(),
                name: state.name.clone(),
                now: now.clone(),
                changed,
                change_agreed: false,
                loses: revert_loses(&settings.facts, id, &to),
                loss_agreed: false,
                to,
                step: RevertStep::Asking(None),
            }));
            cx.notify();
        }
    }

    fn revert_mut(&mut self) -> Option<&mut Revert> {
        match &mut self.stage {
            Some(Stage::Revert(r)) => Some(r),
            _ => None,
        }
    }

    /// The user agrees that a change by something else is undone too.
    pub fn agree_to_change(&mut self, on: bool, cx: &mut Context<Self>) {
        if let Some(r) = self.revert_mut() {
            r.change_agreed = on;
            cx.notify();
        }
    }

    /// The user agrees to what is deleted for good.
    pub fn agree_to_loss(&mut self, on: bool, cx: &mut Context<Self>) {
        if let Some(r) = self.revert_mut() {
            r.loss_agreed = on;
            cx.notify();
        }
    }

    pub fn can_revert(&self) -> bool {
        let Some(Stage::Revert(r)) = &self.stage else {
            return false;
        };
        matches!(r.step, RevertStep::Asking(_)) && r.is_agreed() && !self.is_restarting()
    }

    pub fn run_revert(&mut self, cx: &mut Context<Self>) {
        if !self.can_revert() {
            return;
        }
        let Some(r) = self.revert_mut() else { return };
        r.step = RevertStep::Running { closing: false };
        let how = RevertOptions {
            even_if_changed: r.changed,
            accepted: r.loses.clone(),
        };
        let (id, volume) = (r.id.clone(), r.scanned.volume.clone());
        self.restart_question = None;
        let revert = self.system.revert.clone();
        self.start(
            Slot::Clean,
            cx,
            move |_| revert(&id, &volume, &how),
            |session, result, cx| session.reverted(result, cx),
        );
        cx.notify();
    }

    fn reverted(
        &mut self,
        result: Option<Result<RevertReport, RevertError>>,
        cx: &mut Context<Self>,
    ) {
        let Some(r) = self.revert_mut() else { return };
        let closing = matches!(r.step, RevertStep::Running { closing: true });
        if closing && self.may_leave() {
            cx.emit(SessionEvent::Close);
        }
        let Some(r) = self.revert_mut() else { return };
        r.step = match result {
            Some(Ok(report)) => {
                r.now = report.now;
                RevertStep::Done {
                    restart: report.restart_needed,
                }
            }
            Some(Err(e)) => {
                let why = strings::revert_failed(&e);
                match e {
                    // Each is a question of its own, and asked again.
                    RevertError::ChangedSince(now) => {
                        (r.now, r.changed, r.change_agreed) = (now, true, false);
                    }
                    RevertError::Loses(loses) => (r.loses, r.loss_agreed) = (loses, false),
                    RevertError::Log(_)
                    | RevertError::NothingToRevert
                    | RevertError::Blocked(_)
                    | RevertError::Failed(_) => {}
                }
                RevertStep::Asking(Some(why))
            }
            None => RevertStep::Asking(Some(strings::REVERT_BROKE_OFF.into())),
        };
        // Whatever happened, what was read before may be wrong now.
        let (scanned, id) = (r.scanned.clone(), ChoiceId::Tunable(r.id.clone()));
        if let Some(cleanup) = self.cleanup_mut(&scanned) {
            cleanup.basket.remove(&id);
        }
        self.read_settings(&scanned, cx);
    }
}
