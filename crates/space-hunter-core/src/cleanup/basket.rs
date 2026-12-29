//! What the user has chosen, and the Cleanup Plan that comes of it.

use std::collections::{BTreeSet, HashMap};

use super::find::{Finding, FoundTarget, Source};
use super::plan::{
    Adding, CleanupPlan, CopyOf, Filter, PlanAction, PlanError, PlanItem, PlanTarget, Takes,
};
use super::protect::ProtectionIndex;
use super::{Disposal, Scope};
use crate::duplicates::{Duplicates, GroupId, Stays, suggested};
use crate::tree::{NodeId, Tree};
use crate::tunable::{Loss, TunableId, TunableState};

/// One thing the user can choose.
#[derive(Clone, Debug, Eq, PartialEq, Hash)]
pub enum ChoiceId {
    /// A Category or Custom Rule.
    Finding(Source),
    /// An entry picked in the tree.
    Picked(NodeId),
    /// The ticked copies, all of them together.
    Duplicates,
    Tunable(TunableId),
}

/// Why a copy can't be ticked.
#[derive(Copy, Clone, Debug, Eq, PartialEq)]
pub enum CannotTick {
    /// All others are ticked, and one always stays (R135).
    LastCopy,
    HasToStay(Stays),
    /// It is in no group.
    NoCopy,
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
    /// Those that are to go. Never all of a group.
    copies: BTreeSet<NodeId>,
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
    pub duplicates: Option<&'a Duplicates>,
}

/// A plan, and how it relates to the choices.
#[derive(Clone, Debug)]
pub struct Built {
    pub plan: CleanupPlan,
    /// The choice behind each plan item.
    pub items: Vec<ChoiceId>,
    /// Choices without a plan item, and why.
    pub refused: Vec<(ChoiceId, PlanError)>,
    /// Ticked copies that are not in the plan, because it removes all others
    /// of their group.
    pub held_back: Vec<NodeId>,
}

/// What a plan does with a copy. One without a fate stays, and isn't ticked.
#[derive(Copy, Clone, Debug, Eq, PartialEq)]
pub enum Fate {
    /// It is ticked, and goes.
    Goes,
    /// It goes with something else in the plan, ticked or not: with this
    /// target of this item.
    GoesWith { item: usize, target: usize },
    /// It is ticked, but stays, as in [`Built::held_back`].
    HeldBack,
}

impl Built {
    /// What the plan does with the copies in `d`.
    pub fn fates(&self, tree: &Tree, d: &Duplicates) -> HashMap<NodeId, Fate> {
        let held = self.held_back.iter().map(|&n| (n, Fate::HeldBack));
        let mut fates: HashMap<NodeId, Fate> = held.collect();
        let takes = Takes::new(&self.plan);
        for c in d.groups().flat_map(|g| d.copies(g)) {
            let Some((item, target)) = takes.find(&tree.path_utf16(c.node)) else {
                continue;
            };
            let fate = match self.plan.items()[item].source {
                Source::Duplicates => Fate::Goes,
                _ => Fate::GoesWith { item, target },
            };
            fates.insert(c.node, fate);
        }
        fates
    }
}

impl Basket {
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// How many choices there are. The copies are one.
    pub fn len(&self) -> usize {
        let copies = usize::from(!self.copies.is_empty());
        self.findings.len() + self.picked.len() + copies + self.tunables.len()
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
            ChoiceId::Duplicates => !self.copies.is_empty(),
            ChoiceId::Tunable(t) => self.tunables.iter().any(|c| c.0 == *t),
        }
    }

    /// Ticks those of `findings` that may be ticked together, and no others.
    pub fn select_all_safe<'a>(&mut self, findings: impl IntoIterator<Item = &'a Finding>) {
        for f in findings {
            if f.goes_with_all_safe() {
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

    /// The copies that are ticked.
    pub fn copies(&self) -> impl ExactSizeIterator<Item = NodeId> + '_ {
        self.copies.iter().copied()
    }

    pub fn has_copy(&self, node: NodeId) -> bool {
        self.copies.contains(&node)
    }

    /// Whether this copy may be ticked now.
    pub fn may_tick_copy(&self, d: &Duplicates, node: NodeId) -> Result<(), CannotTick> {
        let copies = d.copies(d.group_of(node).ok_or(CannotTick::NoCopy)?);
        let this = copies.iter().find(|c| c.node == node);
        if let Some(stays) = this.and_then(|c| c.stays) {
            return Err(CannotTick::HasToStay(stays));
        }
        let mut others = copies.iter().filter(|c| c.node != node);
        if others.all(|c| self.has_copy(c.node)) {
            return Err(CannotTick::LastCopy);
        }
        Ok(())
    }

    /// Ticks or unticks one copy.
    pub fn tick_copy(&mut self, d: &Duplicates, node: NodeId, on: bool) -> Result<(), CannotTick> {
        if on {
            self.may_tick_copy(d, node)?;
            self.copies.insert(node);
        } else {
            self.copies.remove(&node);
            self.forget_copies_disposal();
        }
        Ok(())
    }

    /// Ticks every copy in these groups that can go, but the one the app
    /// suggests to keep. A group where that one is ticked is left as it is:
    /// the user wants to keep another. Returns how many are newly ticked.
    pub fn tick_all_but_suggested(
        &mut self,
        d: &Duplicates,
        tree: &Tree,
        groups: &[GroupId],
    ) -> usize {
        let mut ticked = 0;
        for &g in groups {
            let (keep, _) = suggested(d, tree, g);
            if self.has_copy(keep) {
                continue;
            }
            for c in d.copies(g) {
                if c.node != keep && c.stays.is_none() {
                    ticked += usize::from(self.copies.insert(c.node));
                }
            }
        }
        ticked
    }

    /// Ticks every copy of these groups below `folder` that can go. Of one that would
    /// lose its last one, the suggested copy is left if it is there. Returns
    /// how many are newly ticked.
    pub fn tick_in_folder(
        &mut self,
        d: &Duplicates,
        tree: &Tree,
        groups: &[GroupId],
        folder: NodeId,
    ) -> usize {
        let inside = |n: NodeId| {
            std::iter::successors(tree.parent(n), |&p| tree.parent(p)).any(|p| p == folder)
        };
        let mut ticked = 0;
        for &g in groups {
            let copies = d.copies(g);
            let mut new: Vec<NodeId> = copies
                .iter()
                .filter(|c| c.stays.is_none() && !self.has_copy(c.node) && inside(c.node))
                .map(|c| c.node)
                .collect();
            let left = copies.iter().filter(|c| !self.has_copy(c.node)).count();
            if new.is_empty() {
                continue;
            }
            if left == new.len() {
                let keep = suggested(d, tree, g).0;
                let at = new.iter().position(|&n| n == keep).unwrap_or(0);
                new.remove(at);
            }
            ticked += new.len();
            self.copies.extend(new);
        }
        ticked
    }

    /// After another search in the same Scan, or without its result: what is
    /// still a copy stays ticked. Of a group with nothing else left, nothing
    /// does.
    pub fn follow_duplicates(&mut self, now: Option<&Duplicates>) {
        let ticked = std::mem::take(&mut self.copies);
        if let Some(d) = now {
            for g in d.groups() {
                let copies = d.copies(g);
                let still = |n: &NodeId| ticked.contains(n);
                if copies.iter().any(|c| c.stays.is_some() || !still(&c.node)) {
                    let can_go = copies.iter().filter(|c| c.stays.is_none());
                    self.copies.extend(can_go.map(|c| c.node).filter(still));
                }
            }
        }
        self.forget_copies_disposal();
    }

    fn forget_copies_disposal(&mut self) {
        if self.copies.is_empty() {
            self.disposals.remove(&ChoiceId::Duplicates);
        }
    }

    /// Which of its values a Tunable is to get.
    pub fn tunable_choice(&self, id: &TunableId) -> Option<usize> {
        self.tunables.iter().find(|t| t.0 == *id).map(|t| t.1)
    }

    /// How many Tunables are to get another value.
    pub fn tunable_count(&self) -> usize {
        self.tunables.len()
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
            ChoiceId::Duplicates => self.copies.clear(),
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

    /// The ticked copies as targets, each with those that stay, and the ones
    /// that have none (R135). `plan` has everything else already: what it
    /// covers goes that way, and doesn't count as staying.
    fn copies_for(
        &self,
        plan: &CleanupPlan,
        tree: &Tree,
        d: &Duplicates,
    ) -> (Vec<PlanTarget>, Vec<NodeId>) {
        let (mut targets, mut held_back) = (Vec::new(), Vec::new());
        let groups: BTreeSet<GroupId> = self.copies().filter_map(|n| d.group_of(n)).collect();
        for g in groups {
            let left = d.copies(g).iter().map(|c| (c, tree.path_utf16(c.node)));
            let (go, stay): (Vec<_>, Vec<_>) = left
                .filter(|(_, path)| !plan.covers(path))
                .partition(|(c, _)| c.stays.is_none() && self.has_copy(c.node));
            if stay.is_empty() {
                held_back.extend(go.iter().map(|(c, _)| c.node));
                continue;
            }
            let staying: std::sync::Arc<[Vec<u16>]> =
                stay.into_iter().map(|(_, path)| path).collect();
            targets.extend(go.into_iter().map(|(c, path)| PlanTarget {
                path,
                scope: Scope::Whole,
                filter: Filter::default(),
                estimate: tree.sizes(c.node),
                copy_of: Some(CopyOf {
                    staying: staying.clone(),
                }),
            }));
        }
        (targets, held_back)
    }

    /// The plan for these choices: Findings and Tunables in the order of
    /// `from`, with what was picked in between, and the copies at the end. Nothing in it is confirmed;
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
        let mut held_back = Vec::new();
        if !self.copies.is_empty() {
            let id = ChoiceId::Duplicates;
            let how = Adding {
                disposal: self.disposals.get(&id).copied(),
                tag: ids.len(),
            };
            let error = match from.duplicates {
                Some(d) => {
                    let (targets, held) = self.copies_for(&plan, from.tree, d);
                    held_back = held;
                    let none = targets.is_empty() && !held_back.is_empty();
                    // Said by `held_back` already.
                    (!none).then(|| plan.add_copies_as(targets, how).err())
                }
                None => Some(Some(PlanError::NoSuchItem)),
            };
            if let Some(error) = error {
                ids.push(id);
                errors.push(error);
            }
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
            held_back,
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
    /// With the programs that ran then.
    close_anyway: HashMap<ChoiceId, (Agreed, Vec<String>)>,
}

impl Answers {
    /// The user agreed to what this item loses for good.
    pub fn confirm(&mut self, built: &Built, item: usize) {
        if let Some((id, agreed)) = agreed(built, item) {
            self.confirmed.insert(id, agreed);
        }
    }

    /// Whether the user agreed to what this item loses, as it is now.
    pub fn is_confirmed(&self, built: &Built, item: usize) -> bool {
        agreed(built, item).is_some_and(|(id, now)| self.confirmed.get(&id) == Some(&now))
    }

    /// The user takes that back.
    pub fn withdraw(&mut self, id: &ChoiceId) {
        self.confirmed.remove(id);
    }

    /// Every item has to be confirmed again.
    pub fn forget_confirmations(&mut self) {
        self.confirmed.clear();
    }

    /// The user saw that these apps are running and went ahead. What was
    /// agreed to of others, and still holds, stays.
    pub fn close_anyway(&mut self, built: &Built, item: usize, running: &[String]) {
        if let Some((id, agreed)) = agreed(built, item) {
            let mut apps = built.plan.items()[item].acknowledged_apps.clone();
            apps.extend_from_slice(running);
            self.close_anyway.insert(id, (agreed, apps));
        }
    }

    /// Marks the items whose answers still hold.
    pub fn apply(&self, built: &mut Built) {
        for (i, id) in built.items.iter().enumerate() {
            let now = Agreed::from(&built.plan.items()[i]);
            if self.confirmed.get(id) == Some(&now) {
                built.plan.confirm_permanent(i);
            }
            if let Some((_, apps)) = self.close_anyway.get(id).filter(|(a, _)| *a == now) {
                built.plan.acknowledge_running(i, apps);
            }
        }
    }
}

/// An item as it is now, to agree to.
fn agreed(built: &Built, item: usize) -> Option<(ChoiceId, Agreed)> {
    let id = built.items.get(item)?.clone();
    Some((id, built.plan.items().get(item)?.into()))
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
    use crate::cleanup::RiskLevel;
    use crate::cleanup::plan::tests::{finding, node, protection, tree, u};
    use crate::duplicates::search::testing::found as found_copies;
    use crate::tree::NodeKind;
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
        duplicates: Option<Duplicates>,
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
                duplicates: None,
            }
        }

        fn build(&self, b: &Basket) -> Built {
            b.build(&Sources {
                tree: &self.tree,
                findings: &self.findings,
                tunables: &self.tunables,
                protection: &self.protection,
                volume_root: &self.root,
                duplicates: self.duplicates.as_ref(),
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
        answers.close_anyway(&built, 0, &[]);
        answers.apply(&mut built);
        let i = &built.plan.items()[0];
        assert!(i.acknowledged_running && !i.confirmed);
    }

    #[test]
    fn close_anyway_is_about_the_programs_that_ran() {
        let w = World::new();
        let mut b = Basket::default();
        b.set_finding(&source(NPM), true);
        let mut answers = Answers::default();
        let apply = |answers: &Answers| {
            let mut built = w.build(&b);
            answers.apply(&mut built);
            built
        };
        answers.close_anyway(&apply(&answers), 0, &["a.exe".into()]);
        let built = apply(&answers);
        assert_eq!(built.plan.items()[0].acknowledged_apps, ["a.exe"]);
        // Another one is asked about by itself, and the first one is not
        // asked about again.
        answers.close_anyway(&built, 0, &["b.exe".into()]);
        let built = apply(&answers);
        assert_eq!(built.plan.items()[0].acknowledged_apps, ["a.exe", "b.exe"]);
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
                    ChoiceId::Duplicates => assert_eq!(Source::Duplicates, item.source),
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

    /// One group of three in two folders, and one that has to stay partly.
    fn with_copies() -> World {
        let mut w = World::new();
        w.tree = tree(&[
            (r"C:\pics\a", 100),
            (r"C:\pics\old\a", 100),
            (r"C:\Downloads\a", 100),
            (r"C:\pics\b", 50),
            (r"C:\Downloads\b", 50),
        ]);
        let at = |p: &str| node(&w.tree, p);
        let a = [r"C:\pics\a", r"C:\pics\old\a", r"C:\Downloads\a"];
        w.duplicates = Some(found_copies(
            &w.tree,
            &[
                a.map(|p| (at(p), false)).to_vec(),
                vec![(at(r"C:\pics\b"), true), (at(r"C:\Downloads\b"), false)],
            ],
        ));
        w
    }

    impl World {
        fn copies(&self) -> &Duplicates {
            self.duplicates.as_ref().unwrap()
        }

        fn at(&self, path: &str) -> NodeId {
            node(&self.tree, path)
        }

        fn tick(&self, b: &mut Basket, path: &str) -> Result<(), CannotTick> {
            b.tick_copy(self.copies(), self.at(path), true)
        }

        fn ticked(&self, b: &Basket) -> Vec<String> {
            let path = |n| String::from_utf16_lossy(&self.tree.path_utf16(n));
            let mut ticked: Vec<_> = b.copies().map(path).collect();
            ticked.sort();
            ticked
        }
    }

    /// Path and staying copies of what the plan has of the Duplicates.
    fn planned_copies(built: &Built) -> Vec<(String, Vec<String>)> {
        let text = |p: &Vec<u16>| String::from_utf16_lossy(p);
        let items = built.plan.items().iter();
        let mut all = Vec::new();
        for i in items.filter(|i| i.source == Source::Duplicates) {
            let PlanAction::Paths(targets) = &i.action else {
                panic!("{i:?}");
            };
            for t in targets {
                let staying = &t.copy_of.as_ref().expect("a copy").staying;
                all.push((text(&t.path), staying.iter().map(text).collect()));
            }
        }
        all
    }

    #[test]
    fn copies_are_one_recycled_item() {
        let w = with_copies();
        let mut b = Basket::default();
        w.tick(&mut b, r"C:\Downloads\a").unwrap();
        w.tick(&mut b, r"C:\Downloads\b").unwrap();
        b.set_tunable(&TunableId::Hibernation, Some(0));
        assert!(b.len() == 2 && b.has(&ChoiceId::Duplicates));
        let built = w.build(&b);
        assert_eq!(built.items.last(), Some(&ChoiceId::Duplicates));
        let item = built.plan.items().last().unwrap();
        assert_eq!(item.source, Source::Duplicates);
        assert_eq!(item.risk, RiskLevel::Review);
        assert_eq!(item.disposal, Disposal::Recycle);
        assert_eq!(item.estimate, Some(150));
        assert!(!item.needs_confirmation);
        let mut copies = planned_copies(&built);
        copies.iter_mut().for_each(|c| c.1.sort());
        copies.sort();
        let text = |p: &str| p.to_string();
        assert_eq!(
            copies,
            [
                (
                    text(r"C:\Downloads\a"),
                    vec![text(r"C:\pics\a"), text(r"C:\pics\old\a")]
                ),
                (text(r"C:\Downloads\b"), vec![text(r"C:\pics\b")]),
            ]
        );
        assert!(built.refused.is_empty() && built.held_back.is_empty());

        b.remove(&ChoiceId::Duplicates);
        assert!(b.len() == 1 && w.ticked(&b).is_empty());
        // Without the search, nothing is known of them.
        w.tick(&mut b, r"C:\Downloads\a").unwrap();
        let gone = World {
            duplicates: None,
            ..with_copies()
        };
        let built = gone.build(&b);
        assert_eq!(
            built.refused,
            [(ChoiceId::Duplicates, PlanError::NoSuchItem)]
        );
        assert!(planned_copies(&built).is_empty());
    }

    #[test]
    fn cannot_be_deleted_for_good() {
        let w = with_copies();
        let mut b = Basket::default();
        w.tick(&mut b, r"C:\Downloads\a").unwrap();
        let mut built = w.build(&b);
        assert_eq!(
            built.plan.set_disposal(0, Disposal::Delete),
            Err(PlanError::DisposalFixed)
        );
        assert_eq!(built.plan.items()[0].disposal, Disposal::Recycle);
        b.set_disposal(&ChoiceId::Duplicates, Disposal::Delete);
        let built = w.build(&b);
        assert!(built.plan.items().is_empty());
        assert_eq!(
            built.refused,
            [(ChoiceId::Duplicates, PlanError::DisposalFixed)]
        );
    }

    #[test]
    fn last_copy_cannot_be_ticked() {
        let w = with_copies();
        let mut b = Basket::default();
        w.tick(&mut b, r"C:\Downloads\a").unwrap();
        w.tick(&mut b, r"C:\pics\a").unwrap();
        assert_eq!(w.tick(&mut b, r"C:\pics\old\a"), Err(CannotTick::LastCopy));
        assert_eq!(b.copies().len(), 2);
        // Another one is let go first.
        b.tick_copy(w.copies(), w.at(r"C:\pics\a"), false).unwrap();
        w.tick(&mut b, r"C:\pics\old\a").unwrap();
        assert_eq!(
            b.tick_copy(w.copies(), w.at(r"C:\pics"), true),
            Err(CannotTick::NoCopy)
        );
    }

    #[test]
    fn copy_that_has_to_stay_cannot_be_ticked() {
        let w = with_copies();
        let mut b = Basket::default();
        assert_eq!(
            w.tick(&mut b, r"C:\pics\b"),
            Err(CannotTick::HasToStay(Stays::HardLinked))
        );
        assert!(b.is_empty());
        w.tick(&mut b, r"C:\Downloads\b").unwrap();
    }

    #[test]
    fn picked_folder_with_the_kept_copy_holds_back_the_group() {
        let w = with_copies();
        let mut b = Basket::default();
        w.tick(&mut b, r"C:\Downloads\a").unwrap();
        w.tick(&mut b, r"C:\Downloads\b").unwrap();
        b.pick(w.at(r"C:\pics"));
        let built = w.build(&b);
        assert!(planned_copies(&built).is_empty());
        assert_eq!(built.held_back.len(), 2);
        assert!(built.refused.is_empty());
        assert_eq!(built.items, [w.pick(r"C:\pics")]);
        // Only one of the two that would stay is in it.
        b.remove(&w.pick(r"C:\pics"));
        b.pick(w.at(r"C:\pics\old"));
        let built = w.build(&b);
        let a = &planned_copies(&built)[0];
        assert_eq!(a.1, [r"C:\pics\a"]);
        // The very file.
        b.pick(w.at(r"C:\pics\a"));
        let built = w.build(&b);
        assert_eq!(built.held_back, [w.at(r"C:\Downloads\a")]);
        assert_eq!(planned_copies(&built).len(), 1);
    }

    #[test]
    fn category_and_custom_rule_with_the_kept_copy_do_too() {
        let mut whole = finding(NPM, &[(r"C:\PICS", 250)]);
        whole.targets[0].scope = Scope::Whole;
        let mut contents = whole.clone();
        contents.targets[0].scope = Scope::Contents;
        let mut aged = contents.clone();
        aged.source = Source::CustomRule("mine".into());
        aged.filter.min_age_days = Some(30);
        for f in [whole, contents, aged] {
            let mut w = with_copies();
            let source = f.source.clone();
            w.findings = vec![f];
            let mut b = Basket::default();
            w.tick(&mut b, r"C:\Downloads\a").unwrap();
            assert_eq!(planned_copies(&w.build(&b)).len(), 1);
            b.set_finding(&source, true);
            let built = w.build(&b);
            assert!(planned_copies(&built).is_empty(), "{source:?}");
            assert_eq!(built.held_back, [w.at(r"C:\Downloads\a")]);
        }
    }

    #[test]
    fn held_back_copies_return() {
        let w = with_copies();
        let mut b = Basket::default();
        w.tick(&mut b, r"C:\Downloads\b").unwrap();
        let before = w.build(&b);
        b.pick(w.at(r"C:\pics"));
        assert_eq!(w.build(&b).held_back, [w.at(r"C:\Downloads\b")]);
        assert_eq!(w.ticked(&b), [r"C:\Downloads\b"]);
        b.remove(&w.pick(r"C:\pics"));
        let after = w.build(&b);
        assert_eq!(text(&after.plan), text(&before.plan));
        assert!(after.held_back.is_empty());
    }

    #[test]
    fn covered_copies_count_once() {
        let w = with_copies();
        let mut b = Basket::default();
        w.tick(&mut b, r"C:\Downloads\a").unwrap();
        w.tick(&mut b, r"C:\pics\old\a").unwrap();
        b.pick(w.at(r"C:\Downloads"));
        let built = w.build(&b);
        let bytes: u64 = built.plan.items().iter().filter_map(|i| i.estimate).sum();
        assert_eq!(bytes, 250);
        assert_eq!(planned_copies(&built).len(), 1);
        // All of them.
        b.tick_copy(w.copies(), w.at(r"C:\pics\old\a"), false)
            .unwrap();
        let built = w.build(&b);
        assert_eq!(
            built.refused,
            [(ChoiceId::Duplicates, PlanError::AlreadyIncluded)]
        );
        assert!(built.held_back.is_empty());
    }

    #[test]
    fn an_answer_holds_only_for_the_same_copies_that_stay() {
        let w = with_copies();
        let mut b = Basket::default();
        w.tick(&mut b, r"C:\Downloads\a").unwrap();
        let mut answers = Answers::default();
        answers.close_anyway(&w.build(&b), 0, &[]);
        let holds = |b: &Basket| {
            let mut built = w.build(b);
            answers.apply(&mut built);
            built.plan.items()[0].acknowledged_running
        };
        assert!(holds(&b));
        b.pick(w.at(r"C:\pics\old"));
        let mut built = w.build(&b);
        answers.apply(&mut built);
        assert!(!built.plan.items()[1].acknowledged_running);
    }

    #[test]
    fn bulk_ticks_leave_one() {
        let w = with_copies();
        let (d, t) = (w.copies(), &w.tree);
        let groups: Vec<_> = d.groups().collect();
        let mut b = Basket::default();
        assert_eq!(b.tick_all_but_suggested(d, t, &groups), 3);
        let all_but = [r"C:\Downloads\a", r"C:\Downloads\b", r"C:\pics\old\a"];
        assert_eq!(w.ticked(&b), all_but);
        assert_eq!(b.tick_all_but_suggested(d, t, &groups), 0);
        // The suggested one was ticked by hand, to keep another.
        let mut b = Basket::default();
        w.tick(&mut b, r"C:\pics\a").unwrap();
        assert_eq!(b.tick_all_but_suggested(d, t, &groups), 1);
        assert_eq!(w.ticked(&b), [r"C:\Downloads\b", r"C:\pics\a"]);

        // A folder with one of each group, then the one with the others.
        let mut b = Basket::default();
        assert_eq!(b.tick_in_folder(d, t, &groups, w.at(r"C:\Downloads")), 2);
        assert_eq!(b.tick_in_folder(d, t, &groups, w.at(r"C:\pics")), 1);
        assert_eq!(w.ticked(&b), all_but);
        assert_eq!(b.tick_in_folder(d, t, &groups, t.root()), 0);
        let mut b = Basket::default();
        assert_eq!(b.tick_in_folder(d, t, &groups, t.root()), 3);
        assert_eq!(w.ticked(&b), all_but);
        // Of the groups given only.
        let mut b = Basket::default();
        assert_eq!(b.tick_in_folder(d, t, &groups[1..], t.root()), 1);
        assert_eq!(w.ticked(&b), [r"C:\Downloads\b"]);
        // The suggested one is ticked already, so another one is left.
        let mut b = Basket::default();
        w.tick(&mut b, r"C:\pics\a").unwrap();
        assert_eq!(b.tick_in_folder(d, t, &groups, t.root()), 2);
        assert_eq!(b.copies().len(), 3);
    }

    #[test]
    fn another_search_keeps_valid_ticks() {
        let w = with_copies();
        let mut b = Basket::default();
        w.tick(&mut b, r"C:\Downloads\a").unwrap();
        w.tick(&mut b, r"C:\pics\old\a").unwrap();
        w.tick(&mut b, r"C:\Downloads\b").unwrap();
        let search = |groups: &[&[(&str, bool)]]| {
            let at = |g: &&[(&str, bool)]| g.iter().map(|(p, s)| (w.at(p), *s)).collect();
            found_copies(&w.tree, &groups.iter().map(at).collect::<Vec<_>>())
        };
        // The one that was to stay is gone; the other group is as it was.
        let mut now = b.clone();
        now.follow_duplicates(Some(&search(&[
            &[(r"C:\Downloads\a", false), (r"C:\pics\old\a", false)],
            &[(r"C:\Downloads\b", false), (r"C:\pics\b", true)],
        ])));
        assert_eq!(w.ticked(&now), [r"C:\Downloads\b"]);
        // One has to stay now.
        let mut now = b.clone();
        now.follow_duplicates(Some(&search(&[&[
            (r"C:\Downloads\a", false),
            (r"C:\pics\old\a", true),
        ]])));
        assert_eq!(w.ticked(&now), [r"C:\Downloads\a"]);
        b.follow_duplicates(None);
        assert!(b.is_empty());
    }

    /// Whatever is ticked, picked and found, in any order: of every group
    /// that loses a copy, one is in nothing that the plan removes.
    #[test]
    fn one_copy_always_stays() {
        let mut rng = Rng(77);
        let (mut planned, mut held) = (0, 0);
        for _ in 0..1500 {
            let mut w = World::new();
            w.tree = crate::view::testing::random_tree(&mut rng, 40);
            let t = &w.tree;
            let nodes: Vec<NodeId> = t.ids(1..t.len()).collect();
            let files = nodes.iter().filter(|&&n| t.kind(n) == NodeKind::File);
            let mut groups = vec![Vec::new(); 6];
            for &n in files {
                groups[rng.below(6) as usize].push((n, rng.below(8) == 0));
            }
            groups.retain(|g| g.len() > 1 && g.iter().any(|c| !c.1));
            let any = |rng: &mut Rng| nodes[rng.below(nodes.len() as u64) as usize];
            w.findings = [NPM, INSTALLERS]
                .map(|id| {
                    let mut f = finding(id, &[("C:\\x", 1), ("C:\\y", 1)]);
                    for target in &mut f.targets {
                        target.node = any(&mut rng);
                        target.path = t.path_utf16(target.node);
                        target.scope = [Scope::Whole, Scope::Contents][rng.below(2) as usize];
                    }
                    f
                })
                .to_vec();
            w.duplicates = Some(found_copies(t, &groups));
            let d = w.copies();
            let ids: Vec<GroupId> = d.groups().collect();
            let mut b = Basket::default();
            for _ in 0..rng.below(30) {
                match rng.below(12) {
                    0 => b.pick(any(&mut rng)),
                    1 => b.set_target(&source(NPM), rng.below(2) as usize, true),
                    2 => b.set_finding(&source(INSTALLERS), rng.below(2) == 0),
                    3 => drop(b.tick_in_folder(d, t, &ids, any(&mut rng))),
                    4 if !ids.is_empty() => {
                        let some = rng.below(ids.len() as u64) as usize;
                        b.tick_all_but_suggested(d, t, &ids[some..]);
                    }
                    5 => b.follow_duplicates(Some(d)),
                    n => drop(b.tick_copy(d, any(&mut rng), n > 6)),
                }
            }
            for &g in &ids {
                let left = d.copies(g).iter().filter(|c| !b.has_copy(c.node));
                assert!(left.count() > 0, "all of a group are ticked");
            }

            let built = w.build(&b);
            let items = built.plan.items().iter();
            let targets: Vec<&PlanTarget> = items
                .flat_map(|i| match &i.action {
                    PlanAction::Paths(targets) => &targets[..],
                    _ => &[],
                })
                .collect();
            let goes = |n: NodeId| {
                let path = t.path_utf16(n);
                targets
                    .iter()
                    .any(|p| crate::cleanup::path::is_within(&path, &p.path))
            };
            for item in built.plan.items() {
                let PlanAction::Paths(targets) = &item.action else {
                    continue;
                };
                assert_eq!(
                    targets.iter().all(|t| t.copy_of.is_some()),
                    item.source == Source::Duplicates
                );
            }
            for (path, staying) in planned_copies(&built) {
                planned += 1;
                let node = nodes
                    .iter()
                    .find(|&&n| t.path_utf16(n) == u(&path))
                    .unwrap();
                let group = d.copies(d.group_of(*node).unwrap());
                let safe: Vec<String> = group
                    .iter()
                    .filter(|c| !goes(c.node))
                    .map(|c| String::from_utf16_lossy(&t.path_utf16(c.node)))
                    .collect();
                assert!(!safe.is_empty(), "{path} was the last");
                let sorted = |mut v: Vec<String>| {
                    v.sort();
                    v
                };
                assert_eq!(sorted(staying), sorted(safe));
            }
            let fates = built.fates(t, d);
            for c in d.groups().flat_map(|g| d.copies(g)) {
                let fate = fates.get(&c.node);
                let path = t.path_utf16(c.node);
                match fate {
                    Some(Fate::Goes) => assert!(b.has_copy(c.node)),
                    Some(&Fate::GoesWith { item, target }) => {
                        let PlanAction::Paths(of) = &built.plan.items()[item].action else {
                            panic!("no paths");
                        };
                        assert!(crate::cleanup::path::is_within(&path, &of[target].path));
                        assert!(of[target].copy_of.is_none());
                    }
                    Some(Fate::HeldBack) => assert!(built.held_back.contains(&c.node)),
                    None => assert!(!b.has_copy(c.node)),
                }
                let stays = matches!(fate, None | Some(Fate::HeldBack));
                assert_eq!(goes(c.node), !stays);
            }
            held += built.held_back.len();
            assert!(built.held_back.iter().all(|&n| !goes(n)));
        }
        assert!(planned > 1000 && held > 100, "{planned} {held}");
    }
}
