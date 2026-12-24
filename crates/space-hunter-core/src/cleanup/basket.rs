//! What the user has chosen, and the Cleanup Plan that comes of it.

use std::collections::{BTreeSet, HashMap};

use super::find::{Finding, FoundTarget, Source};
use super::plan::{Adding, CleanupPlan, PlanAction, PlanError, PlanItem};
use super::protect::ProtectionIndex;
use super::{Disposal, RiskLevel};
use crate::tree::{NodeId, Tree};
use crate::tunable::{Loss, TunableId, TunableState};

/// One thing the user can choose.
#[derive(Clone, Debug, Eq, PartialEq, Hash)]
pub enum ChoiceId {
    /// A Category or Custom Rule.
    Finding(Source),
    /// An entry picked in the tree.
    Picked(NodeId),
    Tunable(TunableId),
}

/// Which targets of a Finding are chosen.
#[derive(Clone, Debug)]
enum Chosen {
    AllBut(BTreeSet<usize>),
    Only(BTreeSet<usize>),
}

/// The user's choices in one Scan. The plan is built from them afresh after
/// every change, so taking one back also brings back what it had absorbed.
#[derive(Clone, Debug, Default)]
pub struct Basket {
    findings: Vec<(Source, Chosen)>,
    /// In the order they were picked.
    picked: Vec<NodeId>,
    tunables: Vec<(TunableId, usize)>,
    /// Where it is not the choice's own.
    disposals: HashMap<ChoiceId, Disposal>,
}

/// What the choices refer to: one Scan and what was found in it.
#[derive(Copy, Clone)]
pub struct Sources<'a> {
    pub tree: &'a Tree,
    pub findings: &'a [Finding],
    pub tunables: &'a [TunableState],
    pub protection: &'a ProtectionIndex,
    pub volume_root: &'a [u16],
}

/// A plan, and how it relates to the choices.
#[derive(Clone, Debug)]
pub struct Built {
    pub plan: CleanupPlan,
    /// The choice behind each plan item.
    pub items: Vec<ChoiceId>,
    /// Choices without a plan item, and why.
    pub refused: Vec<(ChoiceId, PlanError)>,
}

impl Basket {
    pub fn is_empty(&self) -> bool {
        self.findings.is_empty() && self.picked.is_empty() && self.tunables.is_empty()
    }

    /// How many choices there are.
    pub fn len(&self) -> usize {
        self.findings.len() + self.picked.len() + self.tunables.len()
    }

    /// How many of a Finding's `of` targets are ticked.
    pub fn ticked_targets(&self, source: &Source, of: usize) -> usize {
        match self.findings.iter().find(|f| f.0 == *source) {
            Some((_, Chosen::AllBut(but))) => of.saturating_sub(but.len()),
            Some((_, Chosen::Only(only))) => only.len(),
            None => 0,
        }
    }

    /// Ticks or unticks a Category or Custom Rule with all its targets.
    pub fn set_finding(&mut self, source: &Source, on: bool) {
        if on {
            self.choose(source, Chosen::AllBut(BTreeSet::new()));
        } else {
            self.remove(&ChoiceId::Finding(source.clone()));
        }
    }

    /// Ticks or unticks one target of a Finding, by its index there.
    pub fn set_target(&mut self, source: &Source, target: usize, on: bool) {
        let chosen = self.findings.iter_mut().find(|f| f.0 == *source);
        match (chosen.map(|f| &mut f.1), on) {
            (Some(Chosen::AllBut(but)), true) => {
                but.remove(&target);
            }
            (Some(Chosen::AllBut(but)), false) => {
                but.insert(target);
            }
            (Some(Chosen::Only(only)), true) => {
                only.insert(target);
            }
            (Some(Chosen::Only(only)), false) => {
                only.remove(&target);
                if only.is_empty() {
                    self.remove(&ChoiceId::Finding(source.clone()));
                }
            }
            (None, true) => self.choose(source, Chosen::Only(BTreeSet::from([target]))),
            (None, false) => {}
        }
    }

    /// Whether a target of a Finding is ticked.
    pub fn has_target(&self, source: &Source, target: usize) -> bool {
        match self.findings.iter().find(|f| f.0 == *source) {
            Some((_, Chosen::AllBut(but))) => !but.contains(&target),
            Some((_, Chosen::Only(only))) => only.contains(&target),
            None => false,
        }
    }

    /// Whether anything of this choice is ticked.
    pub fn has(&self, id: &ChoiceId) -> bool {
        match id {
            ChoiceId::Finding(s) => self.findings.iter().any(|f| f.0 == *s),
            ChoiceId::Picked(n) => self.picked.contains(n),
            ChoiceId::Tunable(t) => self.tunables.iter().any(|c| c.0 == *t),
        }
    }

    /// Ticks every Safe Category that found something. Custom Rules are left
    /// alone: what is in them is the user's guess (R39).
    pub fn select_all_safe(&mut self, findings: &[Finding]) {
        for f in findings {
            let something = f.estimate.is_none_or(|s| s.allocated > 0);
            if matches!(f.source, Source::Category(_)) && f.risk == RiskLevel::Safe && something {
                self.set_finding(&f.source, true);
            }
        }
    }

    /// What was picked in the tree, in that order.
    pub fn picked(&self) -> &[NodeId] {
        &self.picked
    }

    pub fn pick(&mut self, node: NodeId) {
        if !self.picked.contains(&node) {
            self.picked.push(node);
        }
    }

    /// Which of its values a Tunable is to get.
    pub fn tunable_choice(&self, id: &TunableId) -> Option<usize> {
        self.tunables.iter().find(|t| t.0 == *id).map(|t| t.1)
    }

    /// Chooses one of a Tunable's choices, or none.
    pub fn set_tunable(&mut self, id: &TunableId, choice: Option<usize>) {
        self.remove(&ChoiceId::Tunable(id.clone()));
        if let Some(c) = choice {
            self.tunables.push((id.clone(), c));
        }
    }

    /// Recycle or delete permanently, until the choice is taken back.
    pub fn set_disposal(&mut self, id: &ChoiceId, d: Disposal) {
        self.disposals.insert(id.clone(), d);
    }

    /// Takes a choice back, and with it its disposal.
    pub fn remove(&mut self, id: &ChoiceId) {
        self.disposals.remove(id);
        match id {
            ChoiceId::Finding(s) => self.findings.retain(|f| f.0 != *s),
            ChoiceId::Picked(n) => self.picked.retain(|p| p != n),
            ChoiceId::Tunable(t) => self.tunables.retain(|c| c.0 != *t),
        }
    }

    /// Keeps what is ticked when the Findings of the same Tree were looked
    /// for again, with other rules. The same entries stay ticked. What the
    /// user has not seen does not become ticked: other entries, more of the
    /// same one, or another Risk Level, which decides what happens to it.
    pub fn follow(&mut self, before: &[Finding], now: &[Finding]) {
        let chosen = std::mem::take(&mut self.findings);
        for (source, chosen) in chosen {
            let find = |list: &'_ [Finding]| list.iter().position(|f| f.source == source);
            let (Some(old), Some(new)) = (find(before), find(now)) else {
                self.disposals.remove(&ChoiceId::Finding(source));
                continue;
            };
            if before[old].risk != now[new].risk {
                self.disposals.remove(&ChoiceId::Finding(source));
                continue;
            }
            let (old, new) = (&before[old].targets, &now[new].targets);
            let ticked = |t: &usize| match &chosen {
                Chosen::AllBut(but) => !but.contains(t),
                Chosen::Only(only) => only.contains(t),
            };
            let kept: HashMap<&[u16], &FoundTarget> = (0..old.len())
                .filter(ticked)
                .map(|t| (old[t].path.as_slice(), &old[t]))
                .collect();
            let same = |now: &FoundTarget| {
                kept.get(now.path.as_slice()).is_some_and(|old| {
                    old.scope == now.scope && now.sizes.allocated <= old.sizes.allocated
                })
            };
            let still: BTreeSet<usize> = (0..new.len()).filter(|&t| same(&new[t])).collect();
            // Without targets it is a command, which has all or nothing.
            let is_command = old.is_empty() && new.is_empty();
            if !is_command && still.is_empty() {
                self.disposals.remove(&ChoiceId::Finding(source));
            } else if still.len() == new.len() {
                let all = Chosen::AllBut(BTreeSet::new());
                self.findings.push((source, all));
            } else {
                self.findings.push((source, Chosen::Only(still)));
            }
        }
    }

    fn choose(&mut self, source: &Source, chosen: Chosen) {
        match self.findings.iter_mut().find(|f| f.0 == *source) {
            Some(f) => f.1 = chosen,
            None => self.findings.push((source.clone(), chosen)),
        }
    }

    /// The plan for these choices: Findings and Tunables in the order of
    /// `from`, with what was picked in between. Nothing in it is confirmed;
    /// see [`Answers`].
    pub fn build(&self, from: &Sources) -> Built {
        let mut plan = CleanupPlan::new(from.volume_root);
        // An item's tag is the place of its choice in `ids`.
        let mut ids: Vec<ChoiceId> = Vec::new();
        let mut errors: Vec<Option<PlanError>> = Vec::new();
        let mut add = |id: ChoiceId, add: &mut dyn FnMut(Adding) -> Result<usize, PlanError>| {
            let how = Adding {
                disposal: self.disposals.get(&id).copied(),
                tag: ids.len(),
            };
            ids.push(id);
            errors.push(add(how).err());
        };

        let found = |s: &Source| from.findings.iter().position(|f| f.source == *s);
        let mut findings: Vec<_> = self.findings.iter().map(|f| (found(&f.0), f)).collect();
        findings.sort_by_key(|f| f.0.unwrap_or(usize::MAX));
        for (at, (source, chosen)) in findings {
            add(ChoiceId::Finding(source.clone()), &mut |how| {
                let f = &from.findings[at.ok_or(PlanError::NoSuchItem)?];
                let some: Vec<usize> = match chosen {
                    Chosen::AllBut(but) if but.is_empty() => {
                        return plan.add_finding_as(f, None, how);
                    }
                    Chosen::AllBut(but) => {
                        let all = 0..f.targets.len();
                        all.filter(|t| !but.contains(t)).collect()
                    }
                    Chosen::Only(only) => only.iter().copied().collect(),
                };
                plan.add_finding_as(f, Some(&some), how)
            });
        }
        for &node in &self.picked {
            add(ChoiceId::Picked(node), &mut |how| {
                plan.add_hand_picked_as(from.tree, node, from.protection, how)
            });
        }
        let offered = |id: &TunableId| from.tunables.iter().position(|t| t.id == *id);
        let mut tunables: Vec<_> = self.tunables.iter().map(|t| (offered(&t.0), t)).collect();
        tunables.sort_by_key(|t| t.0.unwrap_or(usize::MAX));
        for (at, (id, choice)) in tunables {
            add(ChoiceId::Tunable(id.clone()), &mut |how| {
                let state = &from.tunables[at.ok_or(PlanError::NotOffered)?];
                plan.add_tunable_as(state, *choice, how.tag)
            });
        }

        let tags: Vec<usize> = plan.items().iter().map(PlanItem::tag).collect();
        let items = tags.iter().map(|&t| ids[t].clone()).collect();
        let refused = ids
            .into_iter()
            .zip(errors)
            .enumerate()
            .filter(|(tag, _)| !tags.contains(tag))
            // One without an error went into a later, larger one.
            .map(|(_, (id, e))| (id, e.unwrap_or(PlanError::AlreadyIncluded)))
            .collect();
        Built {
            plan,
            items,
            refused,
        }
    }
}

/// Everything about an item that the user agreed to.
#[derive(Clone, Debug, Eq, PartialEq)]
struct Agreed {
    disposal: Disposal,
    action: PlanAction,
    estimate: Option<u64>,
    restart: bool,
    loses: Vec<Loss>,
    apps: Vec<String>,
}

impl From<&PlanItem> for Agreed {
    fn from(i: &PlanItem) -> Self {
        Agreed {
            disposal: i.disposal,
            action: i.action.clone(),
            estimate: i.estimate,
            restart: i.restart,
            loses: i.loses.clone(),
            apps: i.warn_if_running.clone(),
        }
    }
}

/// The user's answers in the review dialog. Each one holds for the item as
/// it was then: once anything about it differs, it no longer counts (R40).
#[derive(Clone, Debug, Default)]
pub struct Answers {
    confirmed: HashMap<ChoiceId, Agreed>,
    close_anyway: HashMap<ChoiceId, Agreed>,
}

impl Answers {
    /// The user agreed to what this item loses for good.
    pub fn confirm(&mut self, built: &Built, item: usize) {
        remember(&mut self.confirmed, built, item);
    }

    /// The user takes that back.
    pub fn withdraw(&mut self, id: &ChoiceId) {
        self.confirmed.remove(id);
    }

    /// Every item has to be confirmed again.
    pub fn forget_confirmations(&mut self) {
        self.confirmed.clear();
    }

    /// The user saw that an app is running and went ahead.
    pub fn close_anyway(&mut self, built: &Built, item: usize) {
        remember(&mut self.close_anyway, built, item);
    }

    /// Marks the items whose answers still hold.
    pub fn apply(&self, built: &mut Built) {
        for (i, id) in built.items.iter().enumerate() {
            let now = &built.plan.items()[i];
            let holds = |answers: &HashMap<ChoiceId, Agreed>| {
                answers.get(id).is_some_and(|a| *a == Agreed::from(now))
            };
            let (confirmed, close_anyway) = (holds(&self.confirmed), holds(&self.close_anyway));
            if confirmed {
                built.plan.confirm_permanent(i);
            }
            if close_anyway {
                built.plan.acknowledge_running(i);
            }
        }
    }
}

fn remember(answers: &mut HashMap<ChoiceId, Agreed>, built: &Built, item: usize) {
    if let (Some(id), Some(i)) = (built.items.get(item), built.plan.items().get(item)) {
        answers.insert(id.clone(), i.into());
    }
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    #[test]
    fn the_same_entries_stay_ticked_with_other_rules() {
        let w = World::new();
        let source = |id: &str| Source::Category(id.into());
        let (npm, inst) = (source(NPM), source(INSTALLERS));
        let mut b = Basket::default();
        b.set_finding(&npm, true);
        b.set_target(&inst, 1, true);
        b.set_disposal(&ChoiceId::Finding(npm.clone()), Disposal::Recycle);
        b.pick(node(&w.tree, r"C:\e"));

        // One finds more than before, the other has them in another order.
        let now = [
            finding(
                INSTALLERS,
                &[(r"C:\d\inst", 40), (r"C:\d", 9), (r"C:\inst2", 8)],
            ),
            finding(NPM, &[(r"C:\d", 90), (r"C:\d\npm", 30), (r"C:\npm2", 7)]),
        ];
        let mut more = b.clone();
        more.follow(&w.findings, &now);
        let ticked = |b: &Basket, s: &Source, n| (0..n).map(|t| b.has_target(s, t)).collect();
        let (got_npm, got_inst): (Vec<bool>, Vec<bool>) =
            (ticked(&more, &npm, 3), ticked(&more, &inst, 3));
        assert_eq!(got_npm, [false, true, true]);
        assert_eq!(got_inst, [false, false, true]);
        assert_eq!(more.picked().len(), 1);

        // One entry less, and a rule that is gone.
        let mut less = b.clone();
        less.follow(&w.findings, &[finding(NPM, &[(r"C:\npm2", 7)])]);
        assert!(less.has_target(&npm, 0) && !less.has(&ChoiceId::Finding(inst)));
        less.follow(&[finding(NPM, &[(r"C:\npm2", 7)])], &[]);
        assert_eq!(less.len(), 1, "only what was picked");
        assert!(less.disposals.is_empty());

        // More of the same entry, and another Risk Level.
        let mut bigger = b.clone();
        bigger.follow(&w.findings, &[finding(NPM, &[(r"C:\npm2", 8)])]);
        assert_eq!(bigger.len(), 1);
        let mut other = w.findings.clone();
        other[0].risk = RiskLevel::Expert;
        let mut risky = b.clone();
        risky.follow(&w.findings, &other);
        assert!(!risky.has(&ChoiceId::Finding(npm.clone())));

        // A command has no targets.
        let mut c = Basket::default();
        c.set_finding(&npm, true);
        let command = [finding(NPM, &[])];
        c.follow(&command, &command);
        assert!(c.has(&ChoiceId::Finding(npm.clone())));
        // Nothing of this was seen when it was ticked.
        c.follow(&command, &w.findings);
        assert!(c.is_empty());
    }

    use super::*;
    use crate::cleanup::plan::tests::{finding, node, protection, tree, u};
    use crate::tree::Sizes;
    use crate::tunable::propose::tests::{facts, get};
    use crate::view::testing::Rng;

    const NPM: &str = "dev.npm_cache";
    const INSTALLERS: &str = "windows.old_installers";

    /// What the choices of a test refer to.
    struct World {
        tree: Tree,
        findings: Vec<Finding>,
        tunables: Vec<TunableState>,
        protection: ProtectionIndex,
        root: Vec<u16>,
    }

    impl World {
        fn new() -> Self {
            World {
                tree: tree(&[
                    (r"C:\d\inst\a", 40),
                    (r"C:\d\npm\b", 30),
                    (r"C:\d\c", 20),
                    (r"C:\e", 10),
                    (r"C:\Windows\k.dll", 5),
                ]),
                findings: vec![
                    finding(NPM, &[(r"C:\d\npm", 30), (r"C:\npm2", 7)]),
                    finding(INSTALLERS, &[(r"C:\d\inst", 40), (r"C:\inst2", 8)]),
                ],
                tunables: vec![
                    get(&facts(), TunableId::Hibernation),
                    get(&facts(), TunableId::Pagefile),
                ],
                protection: protection(),
                root: u("C:"),
            }
        }

        fn build(&self, b: &Basket) -> Built {
            b.build(&Sources {
                tree: &self.tree,
                findings: &self.findings,
                tunables: &self.tunables,
                protection: &self.protection,
                volume_root: &self.root,
            })
        }

        fn pick(&self, path: &str) -> ChoiceId {
            ChoiceId::Picked(node(&self.tree, path))
        }
    }

    fn source(id: &str) -> Source {
        Source::Category(id.into())
    }

    fn found(id: &str) -> ChoiceId {
        ChoiceId::Finding(source(id))
    }

    /// Items as text, so that two plans can be compared.
    fn text(p: &CleanupPlan) -> Vec<String> {
        let describe = |i: &PlanItem| {
            let (a, n) = (Agreed::from(i), i.needs_confirmation);
            format!("{:?} {} {a:?} {n} {}", i.source, i.name, i.confirmed)
        };
        p.items().iter().map(describe).collect()
    }

    #[test]
    fn untick_restores_absorbed_items() {
        let w = World::new();
        let mut b = Basket::default();
        b.set_target(&source(INSTALLERS), 0, true);
        let before = w.build(&b);
        assert_eq!(before.items, [found(INSTALLERS)]);

        let d = w.pick(r"C:\d");
        b.pick(node(&w.tree, r"C:\d"));
        let with = w.build(&b);
        assert_eq!(with.items, std::slice::from_ref(&d));
        assert_eq!(
            with.refused,
            [(found(INSTALLERS), PlanError::AlreadyIncluded)]
        );

        b.remove(&d);
        let after = w.build(&b);
        assert_eq!(text(&after.plan), text(&before.plan));
        assert!(after.refused.is_empty());
    }

    #[test]
    fn confirmation_is_dropped_when_the_item_changes() {
        let mut w = World::new();
        let mut b = Basket::default();
        let id = found(INSTALLERS);
        b.set_finding(&source(INSTALLERS), true);
        b.set_disposal(&id, Disposal::Delete);
        b.set_tunable(&TunableId::Hibernation, Some(0));
        let mut answers = Answers::default();
        let built = w.build(&b);
        assert!(built.plan.items().iter().all(|i| i.needs_confirmation));
        answers.confirm(&built, 0);
        answers.confirm(&built, 1);
        answers.confirm(&built, 9);
        let confirmed = |w: &World, b: &Basket, answers: &Answers| {
            let mut built = w.build(b);
            answers.apply(&mut built);
            let items = built.plan.items().iter();
            items.map(|i| i.confirmed).collect::<Vec<_>>()
        };
        assert_eq!(confirmed(&w, &b, &answers), [true, true]);

        // Other targets.
        let mut other = b.clone();
        other.set_target(&source(INSTALLERS), 1, false);
        assert_eq!(confirmed(&w, &other, &answers), [false, true]);
        // Another disposal.
        let mut other = b.clone();
        other.set_disposal(&id, Disposal::Recycle);
        assert_eq!(confirmed(&w, &other, &answers), [false, true]);
        // Another choice of the same Tunable.
        let mut other = b.clone();
        other.set_tunable(&TunableId::Hibernation, Some(1));
        assert!(confirmed(&w, &other, &answers)[0]);
        assert_ne!(confirmed(&w, &other, &answers).get(1), Some(&true));
        // More is lost than before.
        w.tunables[0].choices[0].loses.push(Loss::FastStartup);
        assert_eq!(confirmed(&w, &b, &answers), [true, false]);
        // The same paths, but more in them.
        w.findings[1].targets[0].sizes.allocated += 1;
        assert_eq!(confirmed(&w, &b, &answers), [false, false]);

        let mut w = World::new();
        w.findings[1].targets[0].sizes = Sizes {
            allocated: 40,
            logical: 41,
        };
        assert_eq!(confirmed(&w, &b, &answers), [false, true]);
        answers.withdraw(&ChoiceId::Tunable(TunableId::Hibernation));
        assert_eq!(confirmed(&w, &b, &answers), [false, false]);
    }

    #[test]
    fn confirmation_follows_its_item_when_the_order_changes() {
        let w = World::new();
        let mut b = Basket::default();
        b.set_tunable(&TunableId::Pagefile, Some(0));
        let mut answers = Answers::default();
        answers.confirm(&w.build(&b), 0);
        // Two items now come before it, and one of them needs an answer too.
        b.set_finding(&source(NPM), true);
        b.set_tunable(&TunableId::Hibernation, Some(0));
        let mut built = w.build(&b);
        answers.apply(&mut built);
        let confirmed: Vec<_> = built.plan.items().iter().map(|i| i.confirmed).collect();
        assert_eq!(confirmed, [false, false, true]);
        assert_eq!(built.items[2], ChoiceId::Tunable(TunableId::Pagefile));
    }

    #[test]
    fn close_anyway_is_not_a_confirmation() {
        let w = World::new();
        let mut b = Basket::default();
        b.set_tunable(&TunableId::Pagefile, Some(0));
        let mut built = w.build(&b);
        let mut answers = Answers::default();
        answers.close_anyway(&built, 0);
        answers.apply(&mut built);
        let i = &built.plan.items()[0];
        assert!(i.acknowledged_running && !i.confirmed);
    }

    #[test]
    fn select_all_safe_leaves_custom_rules() {
        let mut w = World::new();
        let mut rule = finding(NPM, &[(r"C:\mine", 3)]);
        rule.source = Source::CustomRule("mine".into());
        w.findings.push(rule);
        w.findings.push(finding("dev.pip_cache", &[]));
        let mut b = Basket::default();
        b.select_all_safe(&w.findings);
        let built = w.build(&b);
        assert_eq!(built.items, [found(NPM)]);
        // Nothing to say about the one that found nothing.
        assert!(built.refused.is_empty());
    }

    #[test]
    fn targets_can_be_ticked_one_by_one() {
        let w = World::new();
        let s = source(NPM);
        let mut b = Basket::default();
        b.set_target(&s, 1, true);
        assert!(b.has_target(&s, 1) && !b.has_target(&s, 0));
        assert_eq!(w.build(&b).plan.items()[0].estimate, Some(7));
        b.set_target(&s, 1, false);
        assert!(b.is_empty() && !b.has(&found(NPM)));
        b.set_finding(&s, true);
        b.set_target(&s, 1, false);
        assert_eq!(w.build(&b).plan.items()[0].estimate, Some(30));
        b.set_target(&s, 1, true);
        assert_eq!(w.build(&b).plan.items()[0].estimate, Some(37));
    }

    #[test]
    fn refused_choices_say_why() {
        let w = World::new();
        let mut b = Basket::default();
        b.set_finding(&source(NPM), true);
        b.set_finding(&source("gone"), true);
        b.set_tunable(&TunableId::Hibernation, Some(99));
        b.set_tunable(&TunableId::SystemRestore, Some(0));
        for path in [r"C:\Windows", r"C:\d", r"C:\d\npm\b"] {
            b.pick(node(&w.tree, path));
        }
        b.pick(w.tree.root());
        let built = w.build(&b);
        assert_eq!(built.items, [found(NPM)]);
        assert_eq!(
            built.refused,
            [
                (found("gone"), PlanError::NoSuchItem),
                (w.pick(r"C:\Windows"), PlanError::Protected),
                // It would recycle what the cache deletes.
                (w.pick(r"C:\d"), PlanError::DisposalConflict),
                (w.pick(r"C:\d\npm\b"), PlanError::AlreadyIncluded),
                (ChoiceId::Picked(w.tree.root()), PlanError::IsRoot),
                (
                    ChoiceId::Tunable(TunableId::Hibernation),
                    PlanError::NotOffered
                ),
                (
                    ChoiceId::Tunable(TunableId::SystemRestore),
                    PlanError::NotOffered
                ),
            ]
        );
    }

    #[test]
    fn disposal_counts_before_anything_is_absorbed() {
        let w = World::new();
        let mut b = Basket::default();
        b.set_finding(&source(INSTALLERS), true);
        b.pick(node(&w.tree, r"C:\d"));
        // The installers are recycled, so this must not take them along.
        b.set_disposal(&w.pick(r"C:\d"), Disposal::Delete);
        let built = w.build(&b);
        assert_eq!(built.items, [found(INSTALLERS)]);
        assert_eq!(built.refused[0].1, PlanError::DisposalConflict);
        // Taken back and picked again, it is as if never set.
        b.remove(&w.pick(r"C:\d"));
        b.pick(node(&w.tree, r"C:\d"));
        let built = w.build(&b);
        assert_eq!(
            built.plan.items().last().unwrap().disposal,
            Disposal::Recycle
        );
    }

    /// Random choices: the plan is what direct calls make, and every choice
    /// is either behind one item or refused.
    #[test]
    fn basket_build_equals_direct_plan() {
        let w = World::new();
        let paths = [r"C:\d", r"C:\d\c", r"C:\d\inst", r"C:\d\inst\a", r"C:\e"];
        let mut rng = Rng(77);
        for _ in 0..500 {
            let mut b = Basket::default();
            let mut direct = CleanupPlan::new(&w.root);
            let mut chosen = 0;
            for f in &w.findings {
                let targets: Vec<usize> = (0..2).filter(|_| rng.below(2) == 0).collect();
                for &t in &targets {
                    b.set_target(&f.source, t, true);
                }
                if !targets.is_empty() {
                    chosen += 1;
                    let _ = direct.add_finding(f, Some(&targets));
                }
            }
            for _ in 0..rng.below(4) {
                let n = node(&w.tree, paths[rng.below(5) as usize]);
                if !b.has(&ChoiceId::Picked(n)) {
                    chosen += 1;
                    b.pick(n);
                    let _ = direct.add_hand_picked(&w.tree, n, &w.protection);
                }
            }
            if rng.below(2) == 0 {
                chosen += 1;
                b.set_tunable(&TunableId::Hibernation, Some(0));
                direct.add_tunable(&w.tunables[0], 0).unwrap();
            }
            let built = w.build(&b);
            assert_eq!(text(&built.plan), text(&direct));
            // `built_items_match_choices`
            assert_eq!(built.items.len(), built.plan.items().len());
            assert_eq!(built.items.len() + built.refused.len(), chosen);
            for (id, item) in built.items.iter().zip(built.plan.items()) {
                match id {
                    ChoiceId::Finding(s) => assert_eq!(*s, item.source),
                    ChoiceId::Tunable(t) => assert_eq!(Source::Tunable(t.clone()), item.source),
                    ChoiceId::Picked(n) => match &item.action {
                        PlanAction::Paths(t) => assert_eq!(t[0].path, w.tree.path_utf16(*n)),
                        _ => panic!("not a path"),
                    },
                }
            }
        }
    }

    #[test]
    fn many_targets_are_quick() {
        let many = |id: &str, folder: &str| {
            let path = |i| format!(r"C:\work\group{}\project{i}\{folder}", i % 50);
            let paths: Vec<String> = (0..5000).map(path).collect();
            let targets: Vec<(&str, u64)> = paths.iter().map(|p| (p.as_str(), 1)).collect();
            finding(id, &targets)
        };
        let mut w = World::new();
        w.findings = vec![
            many("dev.node_modules", "node_modules"),
            many("dev.cargo_target", "target"),
        ];
        let mut basket = Basket::default();
        basket.select_all_safe(&w.findings);
        let started = Instant::now();
        let built = w.build(&basket);
        // Every one against every other takes over ten seconds here.
        assert!(started.elapsed() < Duration::from_secs(3));
        assert_eq!(built.plan.items()[1].estimate, Some(5000));
    }
}
