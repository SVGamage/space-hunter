//! What could be cleaned on a scanned Volume, and what the user chose of it.

use std::collections::HashMap;
use std::sync::Arc;

use gpui::Context;
use space_hunter_core::cleanup::{
    Answers, Basket, Built, ChoiceId, Disposal, Environment, Fate, Finding, Freeable, PlanContext,
    PlanError, PlanItem, PlanSummary, PlanWarning, Protect, ProtectedPaths, ProtectionIndex, Rules,
    Source, Sources, builtin_categories, find, freeable, recycle_capacity,
};
use space_hunter_core::config::{Config, config_dir, load_config, revert_path, snapshot_dir};
use space_hunter_core::system::running_processes;
use space_hunter_core::tree::NodeId;
use space_hunter_core::tunable::TunableId;
use space_hunter_core::volume::{VolumeInfo, is_elevated};

use super::duplicates::Copies;
use super::jobs::{Big, Slot};
use super::settings::{Checked, Settings};
use super::{Scanned, Session, VolumeState};
use crate::strings;

/// Where things are on a Volume, the user's config, and what is protected.
pub struct Setup {
    pub env: Environment,
    pub config: Config,
    pub protection: ProtectionIndex,
}

impl Setup {
    pub fn new(env: Environment, config: Config) -> Self {
        let mut protected = ProtectedPaths::builtin(&env);
        for path in &config.protect {
            protected.add_resolved(path, Protect::Hard);
        }
        Setup {
            protection: ProtectionIndex::new(&protected),
            env,
            config,
        }
    }

    pub fn read(volume: &VolumeInfo) -> std::io::Result<Self> {
        let mut env = Environment::detect(&volume.root);
        let dir = config_dir()?;
        env.add_app_files(&dir, &revert_path()?, snapshot_dir().ok().as_deref());
        let config = load_config(&dir, &env);
        Ok(Setup::new(env, config))
    }
}

/// How things are at the moment.
pub fn read_context(volume: &VolumeInfo) -> PlanContext {
    PlanContext {
        elevated: is_elevated(),
        running: running_processes(),
        recycle: recycle_capacity(volume),
    }
}

pub struct Found {
    pub setup: Setup,
    pub findings: Vec<Finding>,
    pub freeable: Freeable,
}

#[derive(Clone, Default)]
pub enum Looking {
    #[default]
    NotYet,
    Running,
    Done(Arc<Big<Found>>),
    /// Why, for the user.
    Failed(String),
}

/// The Cleanup Plan of the choices at one moment.
pub struct Planned {
    pub built: Built,
    /// What the choices of settings refer to.
    settings: Option<Arc<Settings>>,
    pub summary: PlanSummary,
    /// The plan item of each choice.
    items: HashMap<ChoiceId, usize>,
    /// The places in `summary.warnings` of each item's.
    warnings: Vec<Vec<usize>>,
    /// Of the copies that were found.
    fates: HashMap<NodeId, Fate>,
}

impl Planned {
    /// What a setting is called.
    pub fn setting_name(&self, id: &TunableId) -> String {
        let state = self.settings.as_ref().and_then(|s| s.state(id));
        state.map_or_else(|| id.to_string(), |s| s.name.clone())
    }

    fn new(built: Built, settings: Option<Arc<Settings>>, context: &PlanContext) -> Self {
        let summary = built.plan.summary(context);
        let mut warnings = vec![Vec::new(); built.items.len()];
        for (i, w) in summary.warnings.iter().enumerate() {
            warnings[item_of(w)].push(i);
        }
        let items = built.items.iter().cloned().zip(0..).collect();
        Planned {
            built,
            settings,
            summary,
            items,
            warnings,
            fates: HashMap::new(),
        }
    }

    /// What it does with a copy; `None` if that isn't ticked and stays.
    pub fn fate(&self, copy: NodeId) -> Option<Fate> {
        self.fates.get(&copy).copied()
    }

    pub fn item(&self, id: &ChoiceId) -> Option<(usize, &PlanItem)> {
        let i = *self.items.get(id)?;
        Some((i, &self.built.plan.items()[i]))
    }

    pub fn refused(&self, id: &ChoiceId) -> Option<&PlanError> {
        self.built.refused.iter().find(|r| r.0 == *id).map(|r| &r.1)
    }

    pub fn warnings(&self, item: usize) -> impl Iterator<Item = &PlanWarning> {
        let warnings = self.warnings.get(item).into_iter().flatten();
        warnings.map(|&i| &self.summary.warnings[i])
    }

    /// How many items still have to be confirmed.
    pub fn unconfirmed(&self) -> usize {
        let items = self.built.plan.items().iter();
        items
            .filter(|i| i.needs_confirmation && !i.confirmed)
            .count()
    }

    /// How many items would not run as things are, and their estimates,
    /// which the totals include.
    pub fn blocked(&self) -> (usize, u64) {
        let items = self.built.plan.items().iter().enumerate();
        let blocked = items.filter(|(i, _)| self.warnings(*i).any(stops));
        blocked.fold((0, 0), |(n, bytes), (_, item)| {
            (n + 1, bytes + item.estimate.unwrap_or(0))
        })
    }
}

/// Whether the plan `now` would do something that the one `shown` does not
/// say. What the user still has to confirm says it by itself.
fn has_news(shown: &Planned, now: &Planned) -> bool {
    now.built.items.iter().any(|id| {
        let (Some((_, was)), Some((_, is))) = (shown.item(id), now.item(id)) else {
            return true;
        };
        let asks = is.needs_confirmation && !is.confirmed;
        let agreed = was.disposal == is.disposal && was.loses == is.loses;
        was.action != is.action || was.estimate != is.estimate || !(asks || agreed)
    })
}

fn item_of(w: &PlanWarning) -> usize {
    match w {
        PlanWarning::AppRunning { item, .. }
        | PlanWarning::NeedsElevation { item }
        | PlanWarning::RecycleOverflow { item, .. }
        | PlanWarning::RecycleDisabled { item }
        | PlanWarning::NeedsConfirmation { item }
        | PlanWarning::NotCancellable { item }
        | PlanWarning::NeedsRestart { item } => *item,
    }
}

/// Whether the item does not run until something about it is changed. A
/// confirmation is asked for in the review.
pub fn stops(w: &PlanWarning) -> bool {
    match w {
        PlanWarning::AppRunning { .. }
        | PlanWarning::NeedsElevation { .. }
        | PlanWarning::RecycleOverflow { .. }
        | PlanWarning::RecycleDisabled { .. } => true,
        PlanWarning::NeedsConfirmation { .. }
        | PlanWarning::NotCancellable { .. }
        | PlanWarning::NeedsRestart { .. } => false,
    }
}

/// It goes with its Scan, whose entries it names.
#[derive(Default)]
pub struct Cleanup {
    pub basket: Basket,
    pub(super) answers: Answers,
    pub looking: Looking,
    /// What was found with the rules before, while the user's choices still
    /// refer to it.
    pub(super) before: Option<Arc<Big<Found>>>,
    pub settings: Checked,
    pub(super) context: Option<PlanContext>,
    pub copies: Copies,
    /// Of the choices as they were a moment ago.
    pub planned: Option<Arc<Planned>>,
    /// Whether `planned` is of the choices as they are now.
    is_planned: bool,
    /// How many plans were asked for. One is after every change of what is
    /// ticked, so what was counted before holds while this stays the same.
    plans: usize,
    /// A cleanup ran since the Scan (R41). Nothing can be chosen any more.
    pub out_of_date: bool,
}

impl Cleanup {
    pub(super) fn after_a_run() -> Self {
        Cleanup {
            out_of_date: true,
            ..Cleanup::default()
        }
    }
}

impl Session {
    /// With its Scan, nothing of it means anything any more.
    pub(super) fn drop_cleanup(&mut self, root: &str) {
        self.jobs.cancel(&Slot::Duplicates(root.into()));
        self.cleanups.remove(root);
    }

    pub fn cleanup(&self, root: &str) -> Option<&Cleanup> {
        self.cleanups.get(root)
    }

    /// The Cleanup Plan, unless the choices have changed since it was made.
    pub fn plan_of_now(&self, root: &str) -> Option<&Planned> {
        let cleanup = self.cleanup(root).filter(|c| c.is_planned)?;
        cleanup.planned.as_deref()
    }

    /// Another number once something else may be ticked.
    pub fn choices_now(&self, root: &str) -> Option<usize> {
        Some(self.cleanup(root)?.plans)
    }

    /// Whether this is still the latest Scan of its Volume.
    pub(super) fn is_current(&self, scanned: &Arc<Scanned>) -> bool {
        let state = self.states.get(&scanned.volume.root);
        matches!(state, Some(VolumeState::Ready(s)) if Arc::ptr_eq(s, scanned))
    }

    pub(super) fn cleanup_mut(&mut self, scanned: &Arc<Scanned>) -> Option<&mut Cleanup> {
        let current = self.is_current(scanned);
        current.then(|| {
            let root = scanned.volume.root.clone();
            self.cleanups.entry(root).or_default()
        })
    }

    /// Looks for what can be cleaned, unless that is known, and at how
    /// things are now.
    pub fn open_cleanup(&mut self, scanned: &Arc<Scanned>, cx: &mut Context<Self>) {
        let Some(cleanup) = self.cleanup_mut(scanned) else {
            return;
        };
        if cleanup.out_of_date {
            return;
        }
        if matches!(cleanup.looking, Looking::NotYet | Looking::Failed(_)) {
            self.find(scanned, cx);
        }
        let settings = self.cleanup(&scanned.volume.root).map(|c| &c.settings);
        if matches!(settings, Some(Checked::NotYet | Checked::Failed)) {
            self.read_settings(scanned, cx);
        }
        self.refresh_context(scanned, cx);
        cx.notify();
    }

    /// Looks for what the Overview says. That only reads, and leaves out the
    /// settings of Windows, which can take half a minute.
    pub fn open_overview(&mut self, scanned: &Arc<Scanned>, cx: &mut Context<Self>) {
        let Some(cleanup) = self.cleanup_mut(scanned) else {
            return;
        };
        if cleanup.out_of_date {
            return;
        }
        if matches!(cleanup.looking, Looking::NotYet | Looking::Failed(_)) {
            self.find(scanned, cx);
        }
        self.open_growth(scanned, cx);
        cx.notify();
    }

    /// Looks for what can be cleaned, with the rules as they are now.
    pub(super) fn find(&mut self, scanned: &Arc<Scanned>, cx: &mut Context<Self>) {
        let Some(cleanup) = self.cleanup_mut(scanned) else {
            return;
        };
        cleanup.looking = Looking::Running;
        cleanup.is_planned = false;
        let (setup, from, to) = (self.system.setup.clone(), scanned.clone(), scanned.clone());
        self.start(
            Slot::Find(scanned.volume.root.clone()),
            cx,
            move |_| {
                let setup = setup(&from.volume)?;
                let rules = Rules {
                    categories: builtin_categories(),
                    custom: &setup.config.rules,
                };
                let findings = find(&from.result.tree, &rules, &setup.protection, &setup.env);
                Ok(Arc::new(Big::new(Found {
                    freeable: freeable(&findings),
                    setup,
                    findings,
                })))
            },
            move |session, result: Option<std::io::Result<_>>, cx| {
                if let Some(cleanup) = session.cleanup_mut(&to) {
                    cleanup.looking = match result {
                        Some(Ok(found)) => Looking::Done(found),
                        Some(Err(e)) => Looking::Failed(strings::find_failed(&e)),
                        None => Looking::Failed(strings::FIND_BROKE_OFF.into()),
                    };
                    if let Looking::Done(found) = &cleanup.looking
                        && let Some(before) = cleanup.before.take()
                    {
                        cleanup.basket.follow(&before.findings, &found.findings);
                    }
                    session.check_rules_of_copies(&to);
                    session.look_ahead(&to, cx);
                    session.plan(&to, cx);
                }
            },
        );
    }

    /// Looks again which apps run and what the Recycle Bin can take.
    pub fn refresh_context(&mut self, scanned: &Arc<Scanned>, cx: &mut Context<Self>) {
        if !self.is_current(scanned) {
            return;
        }
        let (read, from, to) = (
            self.system.context.clone(),
            scanned.clone(),
            scanned.clone(),
        );
        self.start(
            Slot::Context(scanned.volume.root.clone()),
            cx,
            move |_| read(&from.volume),
            move |session, context, cx| {
                if let (Some(review), Some(context)) = (session.review_mut(&to), &context)
                    && let Some(shown) = &review.planned
                {
                    review.changed |= shown.built.plan.summary(context) != shown.summary;
                }
                if let (Some(cleanup), Some(context)) = (session.cleanup_mut(&to), context) {
                    cleanup.context = Some(context);
                    session.plan(&to, cx);
                }
            },
        );
    }

    /// Changes what is chosen. That does nothing if `scanned` is not the
    /// latest Scan any more, or during a run.
    pub fn choose(
        &mut self,
        scanned: &Arc<Scanned>,
        change: impl FnOnce(&mut Basket),
        cx: &mut Context<Self>,
    ) {
        if self.is_cleaning() {
            return;
        }
        if let Some(cleanup) = self.cleanup_mut(scanned)
            && !cleanup.out_of_date
        {
            change(&mut cleanup.basket);
            self.plan(scanned, cx);
            cx.notify();
        }
    }

    /// Ticks or unticks one target of a Finding.
    pub fn set_target(
        &mut self,
        scanned: &Arc<Scanned>,
        (source, of): (&Source, usize),
        target: usize,
        on: bool,
        cx: &mut Context<Self>,
    ) {
        let change = |basket: &mut Basket| {
            basket.set_target(source, target, on);
            if basket.ticked_targets(source, of) == 0 {
                basket.set_finding(source, false);
            }
        };
        self.choose(scanned, change, cx);
    }

    /// The user cleans this although an app that uses it runs.
    pub fn clean_anyway(&mut self, scanned: &Arc<Scanned>, id: &ChoiceId, cx: &mut Context<Self>) {
        if let Some(cleanup) = self.cleanup_mut(scanned)
            && let Some(planned) = cleanup.planned.clone()
            && let Some((item, _)) = planned.item(id)
        {
            let running = planned.warnings(item).filter_map(|w| match w {
                PlanWarning::AppRunning { exe, .. } => Some(exe.clone()),
                _ => None,
            });
            let running: Vec<_> = running.collect();
            cleanup.answers.close_anyway(&planned.built, item, &running);
            self.plan(scanned, cx);
        }
    }

    pub fn set_disposal(
        &mut self,
        scanned: &Arc<Scanned>,
        id: &ChoiceId,
        disposal: Disposal,
        cx: &mut Context<Self>,
    ) {
        self.choose(scanned, |basket| basket.set_disposal(id, disposal), cx);
    }

    /// Makes the Cleanup Plan of the choices, once all it depends on is
    /// known.
    pub(super) fn plan(&mut self, scanned: &Arc<Scanned>, cx: &mut Context<Self>) {
        let Some(cleanup) = self.cleanup_mut(scanned) else {
            return;
        };
        cleanup.is_planned = false;
        cleanup.plans += 1;
        let (Looking::Done(found), Some(context)) = (&cleanup.looking, &cleanup.context) else {
            return;
        };
        let (found, context) = (found.clone(), context.clone());
        let settings = match &cleanup.settings {
            Checked::Done(settings) => Some(settings.clone()),
            Checked::NotYet | Checked::Running | Checked::Failed => None,
        };
        let (basket, answers) = (cleanup.basket.clone(), cleanup.answers.clone());
        let copies = cleanup.copies.groups.clone();
        let (from, to) = (scanned.clone(), scanned.clone());
        self.start(
            Slot::Plan(scanned.volume.root.clone()),
            cx,
            move |_| {
                let mut built = basket.build(&Sources {
                    tree: &from.result.tree,
                    findings: &found.findings,
                    tunables: settings.as_ref().map_or(&[], |s| &s.states),
                    protection: &found.setup.protection,
                    volume_root: &found.setup.env.volume_root,
                    duplicates: copies.as_ref().map(|c| &c.found),
                });
                answers.apply(&mut built);
                let fates = copies.map(|c| built.fates(&from.result.tree, &c.found));
                Planned {
                    fates: fates.unwrap_or_default(),
                    ..Planned::new(built, settings, &context)
                }
            },
            move |session, planned, _| {
                if let (Some(cleanup), Some(planned)) = (session.cleanup_mut(&to), planned) {
                    let planned = Arc::new(planned);
                    cleanup.planned = Some(planned.clone());
                    cleanup.is_planned = true;
                    if let Some(review) = session.review_mut(&to) {
                        // A search or the settings can be done only now, and
                        // what they add has not been looked at.
                        let shown = review.planned.as_deref();
                        review.changed |= shown.is_some_and(|s| has_news(s, &planned));
                        review.planned = Some(planned);
                    }
                }
            },
        );
    }

    /// Puts an entry into the Volume's Cleanup Plan, or takes it out.
    pub fn set_picked(
        &mut self,
        scanned: &Arc<Scanned>,
        node: NodeId,
        on: bool,
        cx: &mut Context<Self>,
    ) {
        let change = |basket: &mut Basket| {
            if on {
                basket.pick(node);
            } else {
                basket.remove(&ChoiceId::Picked(node));
            }
        };
        self.choose(scanned, change, cx);
    }

    pub fn is_picked(&self, root: &str, node: NodeId) -> bool {
        let cleanup = self.cleanup(root);
        cleanup.is_some_and(|c| c.basket.has(&ChoiceId::Picked(node)))
    }

    /// As after a cleanup.
    #[cfg(test)]
    pub fn make_out_of_date(&mut self, root: &str, cx: &mut Context<Self>) {
        self.cleanups.insert(root.into(), Cleanup::after_a_run());
        cx.notify();
    }

    /// How many things are chosen.
    pub fn chosen_count(&self, root: &str) -> usize {
        self.cleanup(root).map_or(0, |c| c.basket.len())
    }

    /// The root that waits for a yes to the restart, if the user was asked.
    pub fn restart_question(&self) -> Option<&Option<String>> {
        self.restart_question.as_ref()
    }

    /// Whether a restart would lose what is chosen (R35).
    pub(super) fn has_choices(&self) -> bool {
        self.cleanups.values().any(|c| !c.basket.is_empty())
    }
}

#[cfg(test)]
mod tests {
    use gpui::{Entity, TestAppContext};

    use super::super::testing::{Fake, cleanable};
    use super::*;

    const C: &str = "C:\\";

    fn scanned(cx: &mut TestAppContext) -> (Fake, Entity<Session>, Arc<Scanned>) {
        let fake = Fake::with(&[C]);
        fake.set_tree(cleanable);
        // Reading them would panic.
        fake.set_settings(|| panic!("the Overview needs no settings"));
        let session = fake.session(cx);
        session.update(cx, |s, cx| s.scan(C, cx));
        fake.run_jobs(cx);
        let scanned = session.read_with(cx, |s, _| match s.state(C) {
            VolumeState::Ready(scanned) => scanned,
            _ => panic!("no Scan"),
        });
        (fake, session, scanned)
    }

    fn found(session: &Entity<Session>, cx: &TestAppContext) -> Arc<Big<Found>> {
        session.read_with(cx, |s, _| match &s.cleanup(C).unwrap().looking {
            Looking::Done(found) => found.clone(),
            _ => panic!("nothing found"),
        })
    }

    #[gpui::test]
    fn overview_only_reads(cx: &mut TestAppContext) {
        let (fake, session, scanned) = scanned(cx);
        session.update(cx, |s, cx| s.open_overview(&scanned, cx));
        fake.run_jobs(cx);
        assert!(found(&session, cx).freeable.safe > 0);
        session.read_with(cx, |s, _| {
            let cleanup = s.cleanup(C).unwrap();
            assert!(matches!(cleanup.settings, Checked::NotYet));
            assert!(cleanup.basket.is_empty() && cleanup.planned.is_none());
        });
        assert!(fake.runs().is_empty() && fake.reverts().is_empty());
    }

    #[gpui::test]
    fn clean_up_uses_what_the_overview_found(cx: &mut TestAppContext) {
        let (fake, session, scanned) = scanned(cx);
        session.update(cx, |s, cx| s.open_overview(&scanned, cx));
        fake.run_jobs(cx);
        let first = found(&session, cx);
        fake.set_settings(|| Settings::new(super::super::testing::facts(), Ok(Default::default())));
        session.update(cx, |s, cx| s.open_cleanup(&scanned, cx));
        fake.run_jobs(cx);
        assert!(Arc::ptr_eq(&first, &found(&session, cx)));
        session.read_with(cx, |s, _| {
            assert!(s.cleanup(C).unwrap().planned.is_some());
        });
        // Back on the Overview, nothing is looked for again.
        session.update(cx, |s, cx| s.open_overview(&scanned, cx));
        cx.run_until_parked();
        assert_eq!(fake.waiting_jobs(), 0);
    }

    #[gpui::test]
    fn an_old_scan_starts_nothing(cx: &mut TestAppContext) {
        let (fake, session, old) = scanned(cx);
        session.update(cx, |s, cx| s.scan(C, cx));
        fake.run_jobs(cx);
        session.update(cx, |s, cx| s.open_overview(&old, cx));
        cx.run_until_parked();
        assert_eq!(fake.waiting_jobs(), 0);
        let new = session.read_with(cx, |s, _| match s.state(C) {
            VolumeState::Ready(scanned) => scanned,
            _ => panic!("no Scan"),
        });
        session.update(cx, |s, cx| {
            s.make_out_of_date(C, cx);
            s.open_overview(&new, cx);
        });
        cx.run_until_parked();
        assert_eq!(fake.waiting_jobs(), 0);
    }
}
