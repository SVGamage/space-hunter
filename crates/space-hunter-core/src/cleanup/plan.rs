//! The Cleanup Plan: the reviewed basket of Cleanup Actions the user runs as
//! one batch, with its "freed now" and "freed after emptying Recycle Bin"
//! estimates and the warnings the UI shows before a run.
//!
//! Disposal follows ADR 0005: Safe items are deleted permanently, everything
//! else (hand-picked items included) is recycled, and commands are neither.
//! No target lies inside another anywhere in the plan, so no space is
//! counted twice.

use std::collections::HashSet;
use std::sync::Arc;

use super::category::{Category, CategoryAction, KindFilter, Rule, builtin_categories};
use super::find::{Finding, Source};
use super::path::{fold, segments};
use super::protect::ProtectionIndex;
use super::{Disposal, RiskLevel, Scope};
use crate::search::is_empty_folder;
use crate::tree::{NodeId, Sizes, Tree};
use crate::tunable::{Loss, TunableChange, TunableId, TunableState, TunableValue};

/// The rule filters a run re-checks for a target.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct Filter {
    pub kind: KindFilter,
    pub min_age_days: Option<u32>,
    pub requires_sibling: Option<String>,
    pub requires_child: Vec<String>,
    pub without_child: Vec<String>,
    pub nothing_but: Vec<String>,
    /// A folder that was picked as empty. It goes only if it still is; no
    /// rule asks for this.
    pub still_empty: bool,
}

impl From<&Rule> for Filter {
    fn from(rule: &Rule) -> Self {
        Filter {
            kind: rule.kind,
            min_age_days: rule.min_age_days,
            requires_sibling: rule.requires_sibling.clone(),
            requires_child: rule.requires_child.clone(),
            without_child: rule.without_child.clone(),
            nothing_but: rule.nothing_but.clone(),
            still_empty: false,
        }
    }
}

/// One path a plan item disposes of.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PlanTarget {
    pub path: Vec<u16>,
    pub scope: Scope,
    pub filter: Filter,
    pub estimate: Sizes,
    /// It goes only if one of these is still the same.
    pub copy_of: Option<CopyOf>,
}

/// The copies of a file that are to stay.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CopyOf {
    /// All of those in its group that nothing in the plan removes.
    pub staying: Arc<[Vec<u16>]>,
}

/// What running a plan item does.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum PlanAction {
    /// Deletes or recycles these targets.
    Paths(Vec<PlanTarget>),
    EmptyRecycleBin,
    ComponentStoreCleanup,
    /// Changes a Windows setting, or compacts a virtual disk.
    Tunable(TunableChange),
}

/// One Cleanup Action in a plan.
#[derive(Clone, Debug)]
pub struct PlanItem {
    pub source: Source,
    pub name: String,
    pub risk: RiskLevel,
    pub disposal: Disposal,
    pub action: PlanAction,
    /// Allocated bytes; `None` is unknown.
    pub estimate: Option<u64>,
    pub elevated: bool,
    pub system_owned: bool,
    /// Lowercase exe names.
    pub warn_if_running: Vec<String>,
    /// The UI warned and the user went ahead.
    pub acknowledged_running: bool,
    /// The programs that this was about. Another one is warned of again.
    pub acknowledged_apps: Vec<String>,
    /// Permanent delete of non-Safe content (R18, or switched by the user),
    /// or a Tunable (R25).
    pub needs_confirmation: bool,
    pub confirmed: bool,
    /// Takes effect, and frees its estimate, after a restart.
    pub restart: bool,
    /// What the user gives up.
    pub loses: Vec<Loss>,
    /// What the Recycle Bin will hold at most, and holds already, once this
    /// item has lowered its limit.
    bin_limit: Option<(u64, u64)>,
    /// Never recycled (R18).
    always_delete: bool,
    /// Never deleted for good (R137).
    always_recycle: bool,
    /// Whoever adds the item knows it by this; see [`Adding`].
    tag: usize,
}

impl PlanItem {
    pub(crate) fn tag(&self) -> usize {
        self.tag
    }

    fn set_disposal(&mut self, d: Disposal) -> Result<(), PlanError> {
        if self.disposal == Disposal::Command || d == Disposal::Command {
            return Err(PlanError::DisposalFixed);
        }
        if d == self.disposal {
            return Ok(());
        }
        let fixed = match d {
            Disposal::Recycle => self.always_delete,
            Disposal::Delete => self.always_recycle,
            Disposal::Command => true,
        };
        if fixed {
            return Err(PlanError::DisposalFixed);
        }
        self.needs_confirmation = d == Disposal::Delete && self.risk != RiskLevel::Safe;
        self.confirmed = false;
        self.disposal = d;
        Ok(())
    }
}

/// How an item goes into the plan.
#[derive(Copy, Clone, Debug, Default)]
pub(crate) struct Adding {
    /// Other than its own. It counts from the start, so that an item never
    /// absorbs another one's targets and then disposes of them differently.
    pub disposal: Option<Disposal>,
    pub tag: usize,
}

/// The folded segments of a path, each two parted by a zero, which sorts
/// before anything a name can hold. So whatever lies inside a folder comes
/// right after it.
type Key = Vec<u16>;

fn key(path: &[u16]) -> Key {
    let mut key = Vec::with_capacity(path.len());
    for s in segments(path) {
        if !key.is_empty() {
            key.push(0);
        }
        key.extend(s.iter().map(|&u| fold(u)));
    }
    key
}

/// Whether `inner` is `outer` or inside it.
fn covers(outer: &Key, inner: &Key) -> bool {
    inner
        .strip_prefix(outer.as_slice())
        .is_some_and(|rest| rest.first().is_none_or(|&u| u == 0))
}

/// Where `k` belongs in `sorted`, whose keys are never inside one another,
/// and whether one of them covers it. That would be the last one up to `k`,
/// as anything between the two is inside it as well.
fn find(sorted: &[Key], k: &Key) -> (usize, bool) {
    let at = sorted.partition_point(|c| c <= k);
    (at, at > 0 && covers(&sorted[at - 1], k))
}

/// The targets of a plan, to look up what each path goes with.
pub(crate) struct Takes {
    /// Sorted, each with its item and its place there.
    targets: Vec<(Key, usize, usize)>,
}

impl Takes {
    pub(crate) fn new(plan: &CleanupPlan) -> Self {
        let mut targets = Vec::new();
        for (i, item) in plan.items.iter().enumerate() {
            if let PlanAction::Paths(paths) = &item.action {
                let paths = paths.iter().enumerate();
                targets.extend(paths.map(|(t, target)| (key(&target.path), i, t)));
            }
        }
        targets.sort_unstable();
        Takes { targets }
    }

    /// The item and its target that `path` is, or is inside of. As with
    /// [`CleanupPlan::covers`], filters don't count.
    pub(crate) fn find(&self, path: &[u16]) -> Option<(usize, usize)> {
        let k = key(path);
        let at = self.targets.partition_point(|t| t.0 <= k);
        let (outer, item, target) = self.targets.get(at.checked_sub(1)?)?;
        covers(outer, &k).then_some((*item, *target))
    }
}

/// How much the Recycle Bin can still take.
#[derive(Copy, Clone, Debug, Eq, PartialEq)]
pub enum RecycleCapacity {
    /// Recycling deletes permanently (`NukeOnDelete`, or no bin).
    Disabled,
    /// Bytes until the bin overflows.
    Free(u64),
}

/// The Recycle Bin capacity from its settings (R19): `max_mb` is the
/// `MaxCapacity` value in MiB (5% of `total_bytes` when absent) and a
/// non-zero `nuke` (`NukeOnDelete`) means recycling deletes permanently.
/// Group Policy wins over both: `policy_disabled` (`NoRecycleFiles`) turns
/// recycling off, and `policy_percent` (`RecycleBinSize`, a percentage of
/// the Volume, capped at 100) replaces the size. `bin_bytes` is what the
/// bin already holds.
#[cfg_attr(not(windows), allow(dead_code))]
pub(crate) fn capacity(
    max_mb: Option<u32>,
    nuke: Option<u32>,
    policy_percent: Option<u32>,
    policy_disabled: bool,
    total_bytes: u64,
    bin_bytes: u64,
) -> RecycleCapacity {
    if policy_disabled || nuke.is_some_and(|n| n != 0) {
        return RecycleCapacity::Disabled;
    }
    let cap = match (policy_percent, max_mb) {
        (Some(pct), _) => {
            let pct = u128::from(pct.min(100));
            (u128::from(total_bytes) * pct / 100) as u64
        }
        (None, Some(mb)) => u64::from(mb) << 20,
        (None, None) => total_bytes / 20,
    };
    RecycleCapacity::Free(cap.saturating_sub(bin_bytes))
}

/// What [`CleanupPlan::summary`] checks the plan against.
#[derive(Clone, Debug)]
pub struct PlanContext {
    pub elevated: bool,
    /// Lowercase exe names.
    pub running: Vec<String>,
    pub recycle: RecycleCapacity,
}

/// The plan's estimates and warnings.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PlanSummary {
    /// Delete and command items.
    pub freed_now: u64,
    /// Recycle items, once the Recycle Bin is emptied.
    pub freed_after_empty: u64,
    /// Items that free their space when Windows restarts.
    pub freed_after_restart: u64,
    /// Items without an estimate.
    pub unknown: usize,
    pub warnings: Vec<PlanWarning>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum PlanWarning {
    AppRunning {
        item: usize,
        exe: String,
    },
    NeedsElevation {
        item: usize,
    },
    /// The bin would overflow; `bytes` is the item's estimate.
    RecycleOverflow {
        item: usize,
        bytes: u64,
    },
    RecycleDisabled {
        item: usize,
    },
    NeedsConfirmation {
        item: usize,
    },
    /// DISM (R21).
    NotCancellable {
        item: usize,
    },
    /// Only information: it takes effect after a restart.
    NeedsRestart {
        item: usize,
    },
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum PlanError {
    Protected,
    IsRoot,
    AlreadyIncluded,
    NotADirectory,
    DisposalFixed,
    NoSuchItem,
    /// A new target would absorb a target of another item whose disposal
    /// differs (recycle against permanent delete). Nothing switches between
    /// the two on its own (ADR 0005), so the plan is left unchanged.
    DisposalConflict,
    /// The Tunable is blocked or has no such choice.
    NotOffered,
}

/// A reviewed basket of Cleanup Actions for one Volume.
#[derive(Clone, Debug)]
pub struct CleanupPlan {
    pub volume_root: Vec<u16>,
    items: Vec<PlanItem>,
    /// Every target of every item, sorted.
    index: Vec<Key>,
}

impl CleanupPlan {
    pub fn new(volume_root: &[u16]) -> Self {
        CleanupPlan {
            volume_root: volume_root.to_vec(),
            items: Vec::new(),
            index: Vec::new(),
        }
    }

    pub fn items(&self) -> &[PlanItem] {
        &self.items
    }

    /// Lets run tests set fields no public method sets.
    #[cfg(all(test, windows))]
    pub(crate) fn items_mut(&mut self) -> &mut [PlanItem] {
        &mut self.items
    }

    /// Adds a Finding's targets (`None` = all, else indices into
    /// `finding.targets`). Targets already covered by the plan are skipped;
    /// targets that cover ones already there replace them, unless those
    /// belong to an item with another disposal
    /// ([`PlanError::DisposalConflict`], plan unchanged). Returns the new
    /// item's index.
    pub fn add_finding(
        &mut self,
        finding: &Finding,
        targets: Option<&[usize]>,
    ) -> Result<usize, PlanError> {
        self.add_finding_as(finding, targets, Adding::default())
    }

    pub(crate) fn add_finding_as(
        &mut self,
        finding: &Finding,
        targets: Option<&[usize]>,
        how: Adding,
    ) -> Result<usize, PlanError> {
        let category = match &finding.source {
            Source::Category(id) => builtin_categories().iter().find(|c| &c.id == id),
            Source::CustomRule(_)
            | Source::HandPicked
            | Source::Duplicates
            | Source::Tunable(_) => None,
        };
        let command = category.and_then(|c| match c.action {
            CategoryAction::EmptyRecycleBin => Some(PlanAction::EmptyRecycleBin),
            CategoryAction::ComponentStoreCleanup => Some(PlanAction::ComponentStoreCleanup),
            CategoryAction::Paths(_) => None,
        });
        let always_delete = category.is_some_and(|c| c.always_delete);
        let mut item = PlanItem {
            source: finding.source.clone(),
            name: finding.name.clone(),
            risk: finding.risk,
            disposal: category.map_or(finding.risk.default_disposal(), Category::disposal),
            action: PlanAction::Paths(Vec::new()),
            estimate: None,
            elevated: category.is_some_and(|c| c.elevated),
            system_owned: category.is_some_and(|c| c.system_owned),
            warn_if_running: category
                .map(|c| c.warn_if_running.clone())
                .unwrap_or_default(),
            acknowledged_running: false,
            acknowledged_apps: Vec::new(),
            needs_confirmation: always_delete,
            confirmed: false,
            restart: false,
            loses: Vec::new(),
            bin_limit: None,
            always_delete,
            always_recycle: false,
            tag: how.tag,
        };
        if let Some(action) = command {
            if self.items.iter().any(|i| i.source == finding.source) {
                return Err(PlanError::AlreadyIncluded);
            }
            item.disposal = Disposal::Command;
            item.estimate = finding.estimate.map(|s| s.allocated);
            item.action = action;
            if let Some(d) = how.disposal {
                item.set_disposal(d)?;
            }
            self.items.push(item);
            return Ok(self.items.len() - 1);
        }
        if let Some(d) = how.disposal {
            item.set_disposal(d)?;
        }
        let chosen: Vec<usize> = match targets {
            None => (0..finding.targets.len()).collect(),
            Some(idx) => idx.to_vec(),
        };
        if chosen.is_empty() || chosen.iter().any(|&i| i >= finding.targets.len()) {
            return Err(PlanError::NoSuchItem);
        }
        let new: Vec<PlanTarget> = chosen
            .into_iter()
            .map(|i| {
                let t = &finding.targets[i];
                PlanTarget {
                    path: t.path.clone(),
                    scope: t.scope,
                    filter: finding.filter.clone(),
                    estimate: t.sizes,
                    copy_of: None,
                }
            })
            .collect();
        self.push_paths(item, new)
    }

    /// Adds one entry the user picked in the tree, Review and recycled.
    pub fn add_hand_picked(
        &mut self,
        tree: &Tree,
        node: NodeId,
        protection: &ProtectionIndex,
    ) -> Result<usize, PlanError> {
        self.add_hand_picked_as(tree, node, protection, Adding::default())
    }

    pub(crate) fn add_hand_picked_as(
        &mut self,
        tree: &Tree,
        node: NodeId,
        protection: &ProtectionIndex,
        how: Adding,
    ) -> Result<usize, PlanError> {
        if node == tree.root() || tree.parent(node).is_none() {
            return Err(PlanError::IsRoot);
        }
        let path = tree.path_utf16(node);
        if !protection.may_delete_subtree(&path) {
            return Err(PlanError::Protected);
        }
        // An extra hard link frees nothing, but recycling it still puts
        // its full size in the Recycle Bin, so the overflow check (R19)
        // must see that size. The tree reports an extra link's own sizes.
        let estimate = tree.sizes(node);
        let mut item = PlanItem {
            source: Source::HandPicked,
            name: tree.name_lossy(node),
            risk: RiskLevel::Review,
            disposal: Disposal::Recycle,
            action: PlanAction::Paths(Vec::new()),
            estimate: None,
            elevated: false,
            system_owned: false,
            warn_if_running: Vec::new(),
            acknowledged_running: false,
            acknowledged_apps: Vec::new(),
            needs_confirmation: false,
            confirmed: false,
            restart: false,
            loses: Vec::new(),
            bin_limit: None,
            always_delete: false,
            always_recycle: false,
            tag: how.tag,
        };
        if let Some(d) = how.disposal {
            item.set_disposal(d)?;
        }
        let target = PlanTarget {
            path,
            scope: Scope::Whole,
            filter: Filter {
                still_empty: is_empty_folder(tree, node),
                ..Filter::default()
            },
            estimate,
            copy_of: None,
        };
        self.push_paths(item, vec![target])
    }

    /// Adds copies of files that stay, each with those in `copy_of`. They
    /// are recycled and nothing else (R137).
    pub(crate) fn add_copies_as(
        &mut self,
        copies: Vec<PlanTarget>,
        how: Adding,
    ) -> Result<usize, PlanError> {
        debug_assert!(copies.iter().all(|c| c.copy_of.is_some()));
        let mut item = PlanItem {
            source: Source::Duplicates,
            name: "Extra copies".into(),
            risk: RiskLevel::Review,
            disposal: Disposal::Recycle,
            action: PlanAction::Paths(Vec::new()),
            estimate: None,
            elevated: false,
            system_owned: false,
            warn_if_running: Vec::new(),
            acknowledged_running: false,
            acknowledged_apps: Vec::new(),
            needs_confirmation: false,
            confirmed: false,
            restart: false,
            loses: Vec::new(),
            bin_limit: None,
            always_delete: false,
            always_recycle: true,
            tag: how.tag,
        };
        if let Some(d) = how.disposal {
            item.set_disposal(d)?;
        }
        self.push_paths(item, copies)
    }

    /// What no plan is like: for testing what would stop it.
    #[cfg(all(test, windows))]
    pub(crate) fn force_delete(&mut self, item: usize) {
        self.items[item].disposal = Disposal::Delete;
        self.items[item].confirmed = true;
    }

    /// Whether anything in the plan has this path as a target, or a folder
    /// above it. That says nothing of filters: it may still stay.
    pub(crate) fn covers(&self, path: &[u16]) -> bool {
        find(&self.index, &key(path)).1
    }

    /// Adds one of a Tunable's choices. It is Expert and runs only once
    /// confirmed (R25).
    pub fn add_tunable(&mut self, state: &TunableState, choice: usize) -> Result<usize, PlanError> {
        self.add_tunable_as(state, choice, 0)
    }

    pub(crate) fn add_tunable_as(
        &mut self,
        state: &TunableState,
        choice: usize,
        tag: usize,
    ) -> Result<usize, PlanError> {
        let (Some(from), Some(c), None) =
            (&state.current, state.choices.get(choice), &state.blocked)
        else {
            return Err(PlanError::NotOffered);
        };
        let source = Source::Tunable(state.id.clone());
        let in_deleted_folder =
            |id: &TunableId| disk_path(id).is_some_and(|p| find(&self.index, &key(&p)).1);
        if self.items.iter().any(|i| i.source == source) || in_deleted_folder(&state.id) {
            return Err(PlanError::AlreadyIncluded);
        }
        let bin_limit = match (&state.id, &c.value) {
            (TunableId::RecycleBinLimit, TunableValue::MaxBytes(Some(max))) => {
                Some((*max, state.current_bytes.unwrap_or(0)))
            }
            _ => None,
        };
        self.items.push(PlanItem {
            source,
            name: state.name.clone(),
            risk: RiskLevel::Expert,
            disposal: Disposal::Command,
            action: PlanAction::Tunable(TunableChange {
                id: state.id.clone(),
                from: from.clone(),
                to: c.value.clone(),
            }),
            estimate: c.gain,
            elevated: state.elevated,
            system_owned: false,
            warn_if_running: Vec::new(),
            acknowledged_running: false,
            acknowledged_apps: Vec::new(),
            needs_confirmation: true,
            confirmed: false,
            restart: c.restart,
            loses: c.loses.clone(),
            bin_limit,
            always_delete: false,
            always_recycle: false,
            tag,
        });
        Ok(self.items.len() - 1)
    }

    /// Adds a Paths item with `new` as its targets, keeping every target in
    /// the plan disjoint from every other.
    fn push_paths(&mut self, mut item: PlanItem, new: Vec<PlanTarget>) -> Result<usize, PlanError> {
        // Sorted, a folder comes right before what is inside it.
        let mut new: Vec<(Key, usize, PlanTarget)> = new
            .into_iter()
            .enumerate()
            .map(|(i, t)| (key(&t.path), i, t))
            .collect();
        new.sort_unstable_by(|a, b| (&a.0, a.1).cmp(&(&b.0, b.1)));
        let mut kept: Vec<Key> = Vec::with_capacity(new.len());
        let mut targets: Vec<(usize, PlanTarget)> = Vec::with_capacity(new.len());
        let mut absorbed: HashSet<Key> = HashSet::new();
        for (k, i, t) in new {
            if kept.last().is_some_and(|l| covers(l, &k)) {
                continue;
            }
            let (at, covered) = find(&self.index, &k);
            if !covered {
                let inside = self.index[at..].iter().take_while(|old| covers(&k, old));
                absorbed.extend(inside.cloned());
                kept.push(k);
                targets.push((i, t));
            }
        }
        if kept.is_empty() {
            return Err(PlanError::AlreadyIncluded);
        }
        if !absorbed.is_empty() {
            self.absorb(&absorbed, item.disposal)?;
        }
        // A virtual disk that is about to be deleted is not compacted first.
        self.items.retain(|i| match &i.action {
            PlanAction::Tunable(c) => !disk_path(&c.id).is_some_and(|p| find(&kept, &key(&p)).1),
            PlanAction::Paths(_)
            | PlanAction::EmptyRecycleBin
            | PlanAction::ComponentStoreCleanup => true,
        });
        targets.sort_unstable_by_key(|t| t.0);
        let targets: Vec<PlanTarget> = targets.into_iter().map(|t| t.1).collect();
        self.index.append(&mut kept);
        // Two sorted runs, which this only has to merge.
        self.index.sort();
        item.estimate = Some(total(&targets));
        item.action = PlanAction::Paths(targets);
        self.items.push(item);
        Ok(self.items.len() - 1)
    }

    /// Takes targets out for a new item with `disposal` that covers them;
    /// items left empty go. Absorbing a target recycled by another item into
    /// a permanent delete (or the reverse) would change how its content
    /// goes, so then nothing is taken.
    fn absorb(&mut self, absorbed: &HashSet<Key>, disposal: Disposal) -> Result<(), PlanError> {
        let taken = |t: &PlanTarget| absorbed.contains(&key(&t.path));
        let conflict = self.items.iter().any(|i| {
            i.disposal != disposal
                && matches!(&i.action, PlanAction::Paths(targets) if targets.iter().any(taken))
        });
        if conflict {
            return Err(PlanError::DisposalConflict);
        }
        self.items.retain_mut(|i| {
            let PlanAction::Paths(targets) = &mut i.action else {
                return true;
            };
            let before = targets.len();
            targets.retain(|t| !taken(t));
            if targets.len() != before {
                i.estimate = Some(total(targets));
            }
            !targets.is_empty()
        });
        self.index.retain(|k| !absorbed.contains(k));
        Ok(())
    }

    /// Removes an item; an index past the end does nothing.
    pub fn remove(&mut self, item: usize) {
        if item < self.items.len() {
            let gone = self.items.remove(item);
            if let PlanAction::Paths(targets) = gone.action {
                let keys: HashSet<Key> = targets.iter().map(|t| key(&t.path)).collect();
                self.index.retain(|k| !keys.contains(k));
            }
        }
    }

    /// Switches between recycling and permanent delete. Commands and
    /// always-deleted items can't be switched; permanent delete of non-Safe
    /// content needs the user's confirmation.
    pub fn set_disposal(&mut self, item: usize, d: Disposal) -> Result<(), PlanError> {
        let item = self.items.get_mut(item).ok_or(PlanError::NoSuchItem)?;
        item.set_disposal(d)
    }

    /// The user saw the warning that these apps run and went ahead.
    pub fn acknowledge_running(&mut self, item: usize, apps: &[String]) {
        if let Some(it) = self.items.get_mut(item) {
            it.acknowledged_running = true;
            it.acknowledged_apps = apps.to_vec();
        }
    }

    /// The Recycle Bin's room once the plan has lowered its limit, which
    /// what the plan recycles has to fit in as well.
    fn room_under_new_limit(&self) -> Option<u64> {
        let emptied = self
            .items
            .iter()
            .any(|i| matches!(i.action, PlanAction::EmptyRecycleBin));
        self.items
            .iter()
            // One that is not confirmed does not run.
            .filter(|i| i.confirmed)
            .find_map(|i| i.bin_limit)
            .map(|(max, used)| max.saturating_sub(if emptied { 0 } else { used }))
    }

    /// The user confirmed a permanent delete or a Tunable.
    pub fn confirm_permanent(&mut self, item: usize) {
        if let Some(it) = self.items.get_mut(item) {
            it.confirmed = true;
        }
    }

    /// The estimates and warnings, in plan order.
    pub fn summary(&self, ctx: &PlanContext) -> PlanSummary {
        let mut s = PlanSummary {
            freed_now: 0,
            freed_after_empty: 0,
            freed_after_restart: 0,
            unknown: 0,
            warnings: Vec::new(),
        };
        let mut recycled: u64 = 0;
        let recycle = match (ctx.recycle, self.room_under_new_limit()) {
            (RecycleCapacity::Free(free), Some(room)) => RecycleCapacity::Free(free.min(room)),
            (capacity, _) => capacity,
        };
        for (i, it) in self.items.iter().enumerate() {
            let bytes = it.estimate.unwrap_or(0);
            if it.estimate.is_none() {
                s.unknown += 1;
            }
            match it.disposal {
                Disposal::Command if it.restart => s.freed_after_restart += bytes,
                Disposal::Delete | Disposal::Command => s.freed_now += bytes,
                Disposal::Recycle => {
                    s.freed_after_empty += bytes;
                    recycled = recycled.saturating_add(bytes);
                    match recycle {
                        RecycleCapacity::Disabled => {
                            s.warnings.push(PlanWarning::RecycleDisabled { item: i });
                        }
                        RecycleCapacity::Free(free) if recycled > free => {
                            s.warnings
                                .push(PlanWarning::RecycleOverflow { item: i, bytes });
                        }
                        RecycleCapacity::Free(_) => {}
                    }
                }
            }
            if matches!(it.action, PlanAction::ComponentStoreCleanup) {
                s.warnings.push(PlanWarning::NotCancellable { item: i });
            }
            if it.restart {
                s.warnings.push(PlanWarning::NeedsRestart { item: i });
            }
            if it.elevated && !ctx.elevated {
                s.warnings.push(PlanWarning::NeedsElevation { item: i });
            }
            for exe in &it.warn_if_running {
                let runs = ctx.running.iter().any(|r| r.eq_ignore_ascii_case(exe));
                if runs && !it.acknowledged_apps.contains(exe) {
                    s.warnings.push(PlanWarning::AppRunning {
                        item: i,
                        exe: exe.clone(),
                    });
                }
            }
            if it.needs_confirmation && !it.confirmed {
                s.warnings.push(PlanWarning::NeedsConfirmation { item: i });
            }
        }
        s
    }
}

/// The file of a virtual disk Tunable.
fn disk_path(id: &TunableId) -> Option<Vec<u16>> {
    match id {
        TunableId::VirtualDisk(path) => Some(path.encode_utf16().collect()),
        TunableId::Hibernation
        | TunableId::Pagefile
        | TunableId::SystemRestore
        | TunableId::ReservedStorage
        | TunableId::RecycleBinLimit => None,
    }
}

fn total(targets: &[PlanTarget]) -> u64 {
    targets.iter().map(|t| t.estimate.allocated).sum()
}

#[cfg(test)]
pub(crate) mod tests {
    use std::collections::HashMap;

    use super::super::path::is_within;
    use super::*;
    use crate::cleanup::{
        FoundTarget, Protect, ProtectedPaths, ProtectionIndex, Scope, builtin_categories,
    };
    use crate::tree::{NodeFlags, Sizes, Tree, TreeBuilder};

    const NONE: NodeFlags = NodeFlags::empty();

    pub(crate) fn u(s: &str) -> Vec<u16> {
        s.encode_utf16().collect()
    }

    fn sizes(n: u64) -> Sizes {
        Sizes {
            allocated: n,
            logical: n,
        }
    }

    /// A tree rooted at `C:` from `(file path, allocated)`; parent folders
    /// are made as needed.
    pub(crate) fn tree(files: &[(&str, u64)]) -> Tree {
        let mut b = TreeBuilder::new(1, &u("C:"));
        let mut keys: HashMap<String, u64> = HashMap::from([("C:".to_string(), 1)]);
        let mut next = 2;
        for &(path, alloc) in files {
            let segs: Vec<&str> = path.split('\\').collect();
            let mut parent = 1;
            for i in 1..segs.len() - 1 {
                let prefix = segs[..=i].join("\\");
                parent = match keys.get(&prefix) {
                    Some(&k) => k,
                    None => {
                        let k = next;
                        next += 1;
                        b.push_dir(k, parent, &u(segs[i]), 0, NONE);
                        keys.insert(prefix, k);
                        k
                    }
                };
            }
            b.push_file(
                parent,
                &u(segs[segs.len() - 1]),
                sizes(alloc),
                0,
                NONE,
                None,
            );
        }
        b.build()
    }

    pub(crate) fn node(t: &Tree, path: &str) -> NodeId {
        let mut n = t.root();
        for seg in path.split('\\').skip(1) {
            n = t
                .children(n)
                .find(|&c| t.name_utf16(c) == u(seg).as_slice())
                .unwrap_or_else(|| panic!("no {seg} in {path}"));
        }
        n
    }

    pub(crate) fn protection() -> ProtectionIndex {
        let mut p = ProtectedPaths::default();
        p.add(&u(r"C:\Windows"), Protect::Subtree);
        ProtectionIndex::new(&p)
    }

    fn sample() -> Tree {
        tree(&[
            (r"C:\p\node_modules\x\a.js", 30),
            (r"C:\p\node_modules\y.js", 20),
            (r"C:\p\package.json", 5),
            (r"C:\Windows\System32\k.dll", 40),
            (r"C:\Users\a\big.iso", 50),
            (r"C:\Users\a\other.iso", 50),
        ])
    }

    fn category(id: &str) -> &'static Category {
        builtin_categories().iter().find(|c| c.id == id).unwrap()
    }

    /// A Finding for built-in Category `id` with one target per
    /// `(path, allocated)`.
    pub(crate) fn finding(id: &str, targets: &[(&str, u64)]) -> Finding {
        let c = category(id);
        let dummy = tree(&[]).root();
        let targets: Vec<FoundTarget> = targets
            .iter()
            .map(|&(p, n)| FoundTarget {
                node: dummy,
                path: u(p),
                scope: Scope::Whole,
                sizes: sizes(n),
            })
            .collect();
        let estimate = match c.action {
            CategoryAction::ComponentStoreCleanup => None,
            _ => Some(sizes(targets.iter().map(|t| t.sizes.allocated).sum())),
        };
        Finding {
            source: Source::Category(id.into()),
            name: c.name.clone(),
            risk: c.risk,
            targets,
            estimate,
            blocked: 0,
            filter: match &c.action {
                CategoryAction::Paths(rule) => Filter::from(rule),
                _ => Filter::default(),
            },
        }
    }

    pub(crate) fn ctx() -> PlanContext {
        PlanContext {
            elevated: true,
            running: Vec::new(),
            recycle: RecycleCapacity::Free(u64::MAX),
        }
    }

    #[test]
    fn safe_items_delete_review_items_recycle() {
        let mut plan = CleanupPlan::new(&u("C:"));
        let safe = plan
            .add_finding(&finding("dev.npm_cache", &[(r"C:\npm", 10)]), None)
            .unwrap();
        let review = plan
            .add_finding(
                &finding("windows.old_installers", &[(r"C:\inst", 10)]),
                None,
            )
            .unwrap();
        let bin = plan
            .add_finding(&finding("windows.recycle_bin", &[]), None)
            .unwrap();
        assert_eq!(plan.items()[safe].disposal, Disposal::Delete);
        assert_eq!(plan.items()[review].disposal, Disposal::Recycle);
        assert_eq!(plan.items()[bin].disposal, Disposal::Command);
        assert!(matches!(
            plan.items()[bin].action,
            PlanAction::EmptyRecycleBin
        ));
        assert!(!plan.items()[safe].needs_confirmation);
        assert!(!plan.items()[review].needs_confirmation);
        assert_eq!(
            plan.set_disposal(bin, Disposal::Delete),
            Err(PlanError::DisposalFixed)
        );
    }

    #[test]
    fn summary_splits_now_and_after_empty() {
        let mut plan = CleanupPlan::new(&u("C:"));
        plan.add_finding(&finding("dev.npm_cache", &[(r"C:\npm", 100)]), None)
            .unwrap();
        plan.add_finding(
            &finding("windows.old_installers", &[(r"C:\inst", 50)]),
            None,
        )
        .unwrap();
        let dism = plan
            .add_finding(&finding("windows.component_store", &[]), None)
            .unwrap();
        assert!(matches!(
            plan.items()[dism].action,
            PlanAction::ComponentStoreCleanup
        ));
        let s = plan.summary(&ctx());
        assert_eq!(s.freed_now, 100);
        assert_eq!(s.freed_after_empty, 50);
        assert_eq!(s.unknown, 1);
        assert_eq!(s.warnings, vec![PlanWarning::NotCancellable { item: dism }]);
    }

    #[test]
    fn selected_targets_only() {
        let mut plan = CleanupPlan::new(&u("C:"));
        let f = finding(
            "dev.npm_cache",
            &[(r"C:\a", 30), (r"C:\b", 20), (r"C:\c", 10)],
        );
        let i = plan.add_finding(&f, Some(&[0, 2])).unwrap();
        assert_eq!(plan.items()[i].estimate, Some(40));
        let PlanAction::Paths(targets) = &plan.items()[i].action else {
            panic!("a Paths item");
        };
        assert_eq!(targets.len(), 2);
        assert_eq!(targets[1].path, u(r"C:\c"));
        assert_eq!(plan.add_finding(&f, Some(&[3])), Err(PlanError::NoSuchItem));
    }

    #[test]
    fn hand_picked_is_review_recycle() {
        let t = sample();
        let mut plan = CleanupPlan::new(&u("C:"));
        let i = plan
            .add_hand_picked(&t, node(&t, r"C:\Users\a\big.iso"), &protection())
            .unwrap();
        let item = &plan.items()[i];
        assert_eq!(item.source, Source::HandPicked);
        assert_eq!(item.risk, RiskLevel::Review);
        assert_eq!(item.disposal, Disposal::Recycle);
        assert_eq!(item.estimate, Some(50));
        let PlanAction::Paths(targets) = &item.action else {
            panic!("a Paths item");
        };
        assert_eq!(targets[0].path, u(r"C:\Users\a\big.iso"));
        assert_eq!(targets[0].scope, Scope::Whole);
        let dir = plan
            .add_hand_picked(&t, node(&t, r"C:\p"), &protection())
            .unwrap();
        assert_eq!(plan.items()[dir].estimate, Some(55));
    }

    #[test]
    fn only_an_empty_folder_has_to_stay_empty() {
        let mut b = TreeBuilder::new(1, &u("C:"));
        b.push_dir(2, 1, &u("empty"), 0, NONE);
        b.push_dir(3, 2, &u("in it"), 0, NONE);
        b.push_dir(4, 1, &u("denied"), 0, NodeFlags::ACCESS_DENIED);
        b.push_dir(5, 1, &u("used"), 0, NONE);
        b.push_file(5, &u("no bytes"), sizes(0), 0, NONE, None);
        let t = b.build();
        for (path, still_empty) in [
            (r"C:\empty", true),
            (r"C:\denied", false),
            (r"C:\used", false),
            (r"C:\used\no bytes", false),
        ] {
            let mut plan = CleanupPlan::new(&u("C:"));
            plan.add_hand_picked(&t, node(&t, path), &protection())
                .unwrap();
            let PlanAction::Paths(targets) = &plan.items()[0].action else {
                panic!("a Paths item");
            };
            assert_eq!(targets[0].filter.still_empty, still_empty, "{path}");
        }
    }

    #[test]
    fn rules_never_ask_for_it() {
        for category in builtin_categories() {
            if let CategoryAction::Paths(rule) = &category.action {
                assert!(!Filter::from(rule).still_empty, "{}", category.id);
            }
        }
    }

    #[test]
    fn hand_picked_protected_is_rejected() {
        let t = sample();
        let mut plan = CleanupPlan::new(&u("C:"));
        let prot = protection();
        assert_eq!(
            plan.add_hand_picked(&t, node(&t, r"C:\Windows\System32"), &prot),
            Err(PlanError::Protected)
        );
        // Deletable itself, but a Protected Path lies below.
        assert_eq!(
            plan.add_hand_picked(&t, node(&t, r"C:\Windows"), &prot),
            Err(PlanError::Protected)
        );
        assert!(plan.items().is_empty());
    }

    #[test]
    fn hand_picked_root_is_rejected() {
        let t = sample();
        let mut plan = CleanupPlan::new(&u("C:"));
        assert_eq!(
            plan.add_hand_picked(
                &t,
                t.root(),
                &ProtectionIndex::new(&ProtectedPaths::default())
            ),
            Err(PlanError::IsRoot)
        );
    }

    #[test]
    fn nested_targets_are_not_counted_twice() {
        let t = sample();
        let prot = protection();
        let mut plan = CleanupPlan::new(&u("C:"));
        plan.add_finding(
            &finding("dev.node_modules", &[(r"C:\p\node_modules", 50)]),
            None,
        )
        .unwrap();
        assert_eq!(
            plan.add_hand_picked(&t, node(&t, r"C:\p\node_modules\x"), &prot),
            Err(PlanError::AlreadyIncluded)
        );
        assert_eq!(
            plan.add_finding(
                &finding("dev.node_modules", &[(r"C:\P\NODE_MODULES", 50)]),
                None
            ),
            Err(PlanError::AlreadyIncluded)
        );

        // A hand-picked (recycled) folder around another recycled one.
        let mut plan = CleanupPlan::new(&u("C:"));
        plan.add_hand_picked(&t, node(&t, r"C:\p\node_modules"), &prot)
            .unwrap();
        let i = plan.add_hand_picked(&t, node(&t, r"C:\p"), &prot).unwrap();
        assert_eq!(plan.items().len(), 1, "the nested item is replaced");
        assert_eq!(plan.items()[i].estimate, Some(55));
        let s = plan.summary(&ctx());
        assert_eq!(s.freed_now + s.freed_after_empty, 55);
    }

    #[test]
    fn containing_target_trims_other_items() {
        // Same disposal (both Safe, deleted): the covered target goes.
        let mut plan = CleanupPlan::new(&u("C:"));
        let f = finding("dev.npm_cache", &[(r"C:\a\x", 30), (r"C:\b", 20)]);
        plan.add_finding(&f, None).unwrap();
        let g = finding("dev.node_modules", &[(r"C:\a", 40)]);
        plan.add_finding(&g, None).unwrap();
        assert_eq!(plan.items().len(), 2);
        assert_eq!(plan.items()[0].estimate, Some(20));
        assert_eq!(plan.items()[1].estimate, Some(40));
    }

    #[test]
    fn covering_target_with_other_disposal_is_refused() {
        let t = sample();
        let prot = protection();

        // A Safe Delete around a recycled Category target.
        let mut plan = CleanupPlan::new(&u("C:"));
        let review = finding("windows.old_installers", &[(r"C:\a\x", 30)]);
        plan.add_finding(&review, None).unwrap();
        let before = format!("{:?}", plan.items());
        assert_eq!(
            plan.add_finding(&finding("dev.npm_cache", &[(r"C:\a", 40)]), None),
            Err(PlanError::DisposalConflict)
        );
        assert_eq!(format!("{:?}", plan.items()), before, "plan unchanged");

        // A Safe Delete around a hand-picked target.
        let mut plan = CleanupPlan::new(&u("C:"));
        plan.add_hand_picked(&t, node(&t, r"C:\p\node_modules\x"), &prot)
            .unwrap();
        let before = format!("{:?}", plan.items());
        let safe = finding("dev.node_modules", &[(r"C:\p\node_modules", 50)]);
        assert_eq!(
            plan.add_finding(&safe, None),
            Err(PlanError::DisposalConflict)
        );
        assert_eq!(format!("{:?}", plan.items()), before);

        // A hand-picked (recycled) target around a Safe Delete.
        let mut plan = CleanupPlan::new(&u("C:"));
        plan.add_finding(&safe, None).unwrap();
        let before = format!("{:?}", plan.items());
        assert_eq!(
            plan.add_hand_picked(&t, node(&t, r"C:\p"), &prot),
            Err(PlanError::DisposalConflict)
        );
        assert_eq!(format!("{:?}", plan.items()), before);

        // A recycled item the user switched to delete conflicts with a
        // recycled target around it too.
        let mut plan = CleanupPlan::new(&u("C:"));
        plan.add_finding(&review, None).unwrap();
        plan.set_disposal(0, Disposal::Delete).unwrap();
        let wider = finding("windows.old_installers", &[(r"C:\a", 40)]);
        assert_eq!(
            plan.add_finding(&wider, None),
            Err(PlanError::DisposalConflict)
        );
        assert_eq!(plan.items().len(), 1);
    }

    #[test]
    fn recycle_overflow_warns() {
        let mut plan = CleanupPlan::new(&u("C:"));
        let a = plan
            .add_finding(&finding("windows.old_installers", &[(r"C:\a", 50)]), None)
            .unwrap();
        let safe = plan
            .add_finding(&finding("dev.npm_cache", &[(r"C:\npm", 500)]), None)
            .unwrap();
        let b = plan
            .add_finding(&finding("windows.old_installers", &[(r"C:\b", 50)]), None)
            .unwrap();
        let mut c = ctx();
        c.recycle = RecycleCapacity::Free(60);
        let w = plan.summary(&c).warnings;
        assert_eq!(w, vec![PlanWarning::RecycleOverflow { item: b, bytes: 50 }]);
        c.recycle = RecycleCapacity::Disabled;
        let w = plan.summary(&c).warnings;
        assert_eq!(
            w,
            vec![
                PlanWarning::RecycleDisabled { item: a },
                PlanWarning::RecycleDisabled { item: b }
            ]
        );
        let _ = safe;
    }

    #[test]
    fn switching_to_delete_needs_confirmation() {
        let mut plan = CleanupPlan::new(&u("C:"));
        let i = plan
            .add_finding(&finding("windows.old_installers", &[(r"C:\a", 50)]), None)
            .unwrap();
        plan.set_disposal(i, Disposal::Delete).unwrap();
        assert!(plan.items()[i].needs_confirmation);
        let s = plan.summary(&ctx());
        assert_eq!(s.freed_now, 50);
        assert_eq!(s.warnings, vec![PlanWarning::NeedsConfirmation { item: i }]);
        plan.confirm_permanent(i);
        assert!(plan.summary(&ctx()).warnings.is_empty());
        // And back again.
        plan.set_disposal(i, Disposal::Recycle).unwrap();
        assert!(!plan.items()[i].needs_confirmation);

        let safe = plan
            .add_finding(&finding("dev.npm_cache", &[(r"C:\npm", 5)]), None)
            .unwrap();
        plan.set_disposal(safe, Disposal::Recycle).unwrap();
        assert_eq!(plan.items()[safe].disposal, Disposal::Recycle);
        plan.set_disposal(safe, Disposal::Delete).unwrap();
        assert!(!plan.items()[safe].needs_confirmation);
        assert_eq!(
            plan.set_disposal(safe, Disposal::Command),
            Err(PlanError::DisposalFixed)
        );
        assert_eq!(
            plan.set_disposal(99, Disposal::Delete),
            Err(PlanError::NoSuchItem)
        );
    }

    #[test]
    fn windows_old_needs_confirmation() {
        let mut plan = CleanupPlan::new(&u("C:"));
        let i = plan
            .add_finding(&finding("windows.old", &[(r"C:\Windows.old", 900)]), None)
            .unwrap();
        let item = &plan.items()[i];
        assert_eq!(item.disposal, Disposal::Delete);
        assert!(item.needs_confirmation && !item.confirmed);
        assert!(item.system_owned && item.elevated);
        let s = plan.summary(&ctx());
        assert_eq!(s.freed_now, 900);
        assert_eq!(s.warnings, vec![PlanWarning::NeedsConfirmation { item: i }]);
        assert_eq!(
            plan.set_disposal(i, Disposal::Recycle),
            Err(PlanError::DisposalFixed)
        );
        plan.confirm_permanent(i);
        assert!(plan.summary(&ctx()).warnings.is_empty());
    }

    #[test]
    fn running_browser_warns_until_acknowledged() {
        let mut plan = CleanupPlan::new(&u("C:"));
        let i = plan
            .add_finding(&finding("browser.chrome", &[(r"C:\cache", 10)]), None)
            .unwrap();
        let mut c = ctx();
        assert!(plan.summary(&c).warnings.is_empty());
        c.running = vec!["explorer.exe".into(), "Chrome.EXE".into()];
        assert_eq!(
            plan.summary(&c).warnings,
            vec![PlanWarning::AppRunning {
                item: i,
                exe: "chrome.exe".into()
            }]
        );
        plan.acknowledge_running(i, &["other.exe".into()]);
        assert_eq!(plan.summary(&c).warnings.len(), 1, "it was about another");
        plan.acknowledge_running(i, &["chrome.exe".into()]);
        assert!(plan.summary(&c).warnings.is_empty());
    }

    #[test]
    fn elevated_items_warn_when_not_elevated() {
        let mut plan = CleanupPlan::new(&u("C:"));
        let i = plan
            .add_finding(
                &finding("windows.update_cache", &[(r"C:\Windows\SD\Download", 10)]),
                None,
            )
            .unwrap();
        plan.add_finding(&finding("dev.npm_cache", &[(r"C:\npm", 5)]), None)
            .unwrap();
        assert!(plan.summary(&ctx()).warnings.is_empty());
        let mut c = ctx();
        c.elevated = false;
        assert_eq!(
            plan.summary(&c).warnings,
            vec![PlanWarning::NeedsElevation { item: i }]
        );
    }

    /// The rule in its plainest form: every target against every other.
    /// Items are `(disposal, targets)`.
    fn naive_add(
        items: &mut Vec<(Disposal, Vec<Vec<u16>>)>,
        disposal: Disposal,
        new: &[&str],
    ) -> Result<(), PlanError> {
        let mut kept: Vec<Vec<u16>> = Vec::new();
        for t in new {
            let t = u(t);
            let mut all = items.iter().flat_map(|i| &i.1).chain(&kept);
            if !all.any(|old| is_within(&t, old)) {
                kept.retain(|k| !is_within(k, &t));
                kept.push(t);
            }
        }
        if kept.is_empty() {
            return Err(PlanError::AlreadyIncluded);
        }
        let gone = |old: &Vec<u16>| kept.iter().any(|k| is_within(old, k));
        if items
            .iter()
            .any(|i| i.0 != disposal && i.1.iter().any(gone))
        {
            return Err(PlanError::DisposalConflict);
        }
        for i in items.iter_mut() {
            i.1.retain(|t| !gone(t));
        }
        items.retain(|i| !i.1.is_empty());
        items.push((disposal, kept));
        Ok(())
    }

    #[test]
    fn targets_match_a_simple_version() {
        // Names that are prefixes of each other, in both cases, and one that
        // sorts before `\`.
        const NAMES: [&str; 6] = ["a", "A", "ab", "a b", "é", "É"];
        let mut rng = crate::view::testing::Rng(21);
        for _ in 0..300 {
            let mut plan = CleanupPlan::new(&u("C:"));
            let mut naive = Vec::new();
            for _ in 0..10 {
                if rng.below(6) == 0 && !naive.is_empty() {
                    let i = rng.below(naive.len() as u64) as usize;
                    plan.remove(i);
                    naive.remove(i);
                    continue;
                }
                let paths: Vec<String> = (0..1 + rng.below(4))
                    .map(|_| {
                        (0..1 + rng.below(4)).fold("C:".to_string(), |p, _| {
                            p + "\\" + NAMES[rng.below(6) as usize]
                        })
                    })
                    .collect();
                let targets: Vec<(&str, u64)> = paths.iter().map(|p| (p.as_str(), 1)).collect();
                let (id, disposal) = [
                    ("dev.npm_cache", Disposal::Delete),
                    ("windows.old_installers", Disposal::Recycle),
                ][rng.below(2) as usize];
                let got = plan.add_finding(&finding(id, &targets), None).map(|_| ());
                let new: Vec<&str> = paths.iter().map(String::as_str).collect();
                assert_eq!(got, naive_add(&mut naive, disposal, &new));
                let have: Vec<(Disposal, Vec<Vec<u16>>)> = plan
                    .items()
                    .iter()
                    .map(|i| match &i.action {
                        PlanAction::Paths(t) => {
                            assert_eq!(i.estimate, Some(t.len() as u64));
                            (i.disposal, t.iter().map(|t| t.path.clone()).collect())
                        }
                        _ => unreachable!(),
                    })
                    .collect();
                assert_eq!(have, naive);
            }
        }
    }

    #[test]
    fn remove_drops_an_item() {
        let mut plan = CleanupPlan::new(&u("C:"));
        plan.add_finding(&finding("dev.npm_cache", &[(r"C:\npm", 5)]), None)
            .unwrap();
        plan.remove(7);
        assert_eq!(plan.items().len(), 1);
        plan.remove(0);
        assert!(plan.items().is_empty());
        assert_eq!(plan.volume_root, u("C:"));
    }

    #[test]
    fn capacity_follows_group_policy() {
        const GIB: u64 = 1 << 30;
        // NoRecycleFiles turns recycling off whatever the user set.
        assert_eq!(
            capacity(Some(1000), Some(0), None, true, 100 * GIB, 0),
            RecycleCapacity::Disabled
        );
        assert_eq!(
            capacity(None, None, Some(10), true, 100 * GIB, 0),
            RecycleCapacity::Disabled
        );
        // RecycleBinSize (a percentage) replaces MaxCapacity and the default.
        assert_eq!(
            capacity(Some(1000), None, Some(1), false, 100 * GIB, 0),
            RecycleCapacity::Free(GIB)
        );
        assert_eq!(
            capacity(None, None, Some(2), false, 100 * GIB, GIB / 2),
            RecycleCapacity::Free(2 * GIB - GIB / 2)
        );
        assert_eq!(
            capacity(None, None, Some(0), false, 100 * GIB, 0),
            RecycleCapacity::Free(0)
        );
        // Over 100% is capped at the Volume.
        assert_eq!(
            capacity(None, None, Some(250), false, 100 * GIB, 0),
            RecycleCapacity::Free(100 * GIB)
        );
        // NukeOnDelete still turns it off.
        assert_eq!(
            capacity(None, Some(1), Some(10), false, 100 * GIB, 0),
            RecycleCapacity::Disabled
        );
    }

    #[test]
    fn hand_picked_extra_link_is_estimated_at_its_size() {
        let mut b = TreeBuilder::new(1, &u("C:"));
        b.push_dir(2, 1, &u("d"), 0, NONE);
        b.push_file(2, &u("first"), sizes(70), 0, NONE, None);
        b.push_file(2, &u("second"), sizes(70), 0, NodeFlags::EXTRA_LINK, None);
        let t = b.build();
        let n = node(&t, r"C:\d\second");
        assert!(t.flags(n).contains(NodeFlags::EXTRA_LINK));
        let mut plan = CleanupPlan::new(&u("C:"));
        let i = plan.add_hand_picked(&t, n, &protection()).unwrap();
        assert_eq!(plan.items()[i].estimate, Some(70));
        let mut c = ctx();
        c.recycle = RecycleCapacity::Free(69);
        assert_eq!(
            plan.summary(&c).warnings,
            vec![PlanWarning::RecycleOverflow { item: i, bytes: 70 }]
        );
    }

    #[test]
    fn capacity_from_registry_values() {
        const GIB: u64 = 1 << 30;
        assert_eq!(
            capacity(None, None, None, false, 100 * GIB, GIB),
            RecycleCapacity::Free(4 * GIB)
        );
        assert_eq!(
            capacity(None, Some(1), None, false, 100 * GIB, 0),
            RecycleCapacity::Disabled
        );
        assert_eq!(
            capacity(Some(1000), Some(1), None, false, 100 * GIB, 0),
            RecycleCapacity::Disabled
        );
        // NukeOnDelete = 0 means recycling is on.
        assert_eq!(
            capacity(Some(1000), Some(0), None, false, 100 * GIB, 1 << 20),
            RecycleCapacity::Free(999 << 20)
        );
        // A bin already over its cap.
        assert_eq!(
            capacity(Some(10), None, None, false, 100 * GIB, 11 << 20),
            RecycleCapacity::Free(0)
        );
        assert_eq!(
            capacity(None, None, None, false, 100 * GIB, 6 * GIB),
            RecycleCapacity::Free(0)
        );
    }

    use crate::tunable::propose::tests::{facts, get};
    use crate::tunable::{Fact, Facts};

    const GIB: u64 = 1 << 30;

    /// Adds the first choice `f` offers for `id`.
    fn tune(plan: &mut CleanupPlan, f: &Facts, id: TunableId) -> Result<usize, PlanError> {
        plan.add_tunable(&get(f, id), 0)
    }

    fn disk() -> TunableId {
        TunableId::VirtualDisk(r"C:\w\ext4.vhdx".into())
    }

    #[test]
    fn tunables_need_confirmation() {
        let mut plan = CleanupPlan::new(&u("C:"));
        let i = tune(&mut plan, &facts(), TunableId::Hibernation).unwrap();
        assert_eq!(plan.items()[i].risk, RiskLevel::Expert);
        assert_eq!(plan.items()[i].loses, vec![Loss::Hibernate]);
        let needs = PlanWarning::NeedsConfirmation { item: i };
        assert_eq!(plan.summary(&ctx()).warnings, [needs]);
        plan.confirm_permanent(i);
        assert!(plan.summary(&ctx()).warnings.is_empty());
    }

    #[test]
    fn restart_gain_is_separate() {
        let mut plan = CleanupPlan::new(&u("C:"));
        plan.add_finding(&finding("dev.npm_cache", &[(r"C:\npm", 100)]), None)
            .unwrap();
        let i = tune(&mut plan, &facts(), TunableId::Pagefile).unwrap();
        plan.confirm_permanent(i);
        let s = plan.summary(&ctx());
        assert_eq!((s.freed_now, s.freed_after_restart), (100, 14 * GIB));
        assert_eq!(s.warnings, [PlanWarning::NeedsRestart { item: i }]);
    }

    #[test]
    fn unknown_tunable_gain_counts_as_unknown() {
        let mut plan = CleanupPlan::new(&u("C:"));
        tune(&mut plan, &facts(), TunableId::ReservedStorage).unwrap();
        tune(&mut plan, &facts(), disk()).unwrap();
        let s = plan.summary(&ctx());
        assert_eq!((s.unknown, s.freed_now), (2, 0));
    }

    #[test]
    fn same_tunable_twice_is_rejected() {
        let mut plan = CleanupPlan::new(&u("C:"));
        let s = get(&facts(), TunableId::Hibernation);
        plan.add_tunable(&s, 0).unwrap();
        assert_eq!(plan.add_tunable(&s, 1), Err(PlanError::AlreadyIncluded));
    }

    #[test]
    fn blocked_tunable_is_not_offered() {
        let mut plan = CleanupPlan::new(&u("C:"));
        let mut s = get(&facts(), TunableId::Hibernation);
        assert_eq!(plan.add_tunable(&s, 9), Err(PlanError::NotOffered));
        s.blocked = Some(crate::tunable::Blocked::InUse);
        assert_eq!(plan.add_tunable(&s, 0), Err(PlanError::NotOffered));
        assert!(plan.items().is_empty());
    }

    #[test]
    fn tunable_disposal_is_fixed() {
        let mut plan = CleanupPlan::new(&u("C:"));
        let i = tune(&mut plan, &facts(), TunableId::Hibernation).unwrap();
        for d in [Disposal::Delete, Disposal::Recycle] {
            assert_eq!(plan.set_disposal(i, d), Err(PlanError::DisposalFixed));
        }
    }

    #[test]
    fn tunable_warns_without_elevation() {
        let mut plan = CleanupPlan::new(&u("C:"));
        let h = tune(&mut plan, &facts(), TunableId::Hibernation).unwrap();
        let b = tune(&mut plan, &facts(), TunableId::RecycleBinLimit).unwrap();
        let mut c = ctx();
        c.elevated = false;
        let w = plan.summary(&c).warnings;
        assert!(w.contains(&PlanWarning::NeedsElevation { item: h }));
        assert!(!w.contains(&PlanWarning::NeedsElevation { item: b }));
    }

    #[test]
    fn disk_inside_a_deleted_folder_is_not_counted_twice() {
        let folder = finding("windows.old_installers", &[(r"C:\w", 50)]);
        let mut plan = CleanupPlan::new(&u("C:"));
        plan.add_finding(&folder, None).unwrap();
        assert_eq!(
            tune(&mut plan, &facts(), disk()),
            Err(PlanError::AlreadyIncluded)
        );
        let mut plan = CleanupPlan::new(&u("C:"));
        tune(&mut plan, &facts(), disk()).unwrap();
        tune(&mut plan, &facts(), TunableId::Hibernation).unwrap();
        plan.add_finding(&folder, None).unwrap();
        let left: Vec<_> = plan.items().iter().map(|i| i.source.clone()).collect();
        assert_eq!(left.len(), 2);
        assert!(!left.contains(&Source::Tunable(disk())));
    }

    #[test]
    fn lower_bin_limit_counts_against_recycling() {
        let mut f = facts();
        let Fact::Known(bin) = &mut f.bin else {
            unreachable!()
        };
        // 15 GiB is the lowest choice above what it holds.
        bin.used = 14 * GIB;
        let add = |plan: &mut CleanupPlan, bytes| {
            let r = finding("windows.old_installers", &[(r"C:\inst", bytes)]);
            plan.add_finding(&r, None).unwrap()
        };
        let overflows = |plan: &CleanupPlan| {
            let w = plan.summary(&ctx()).warnings;
            w.iter()
                .any(|w| matches!(w, PlanWarning::RecycleOverflow { .. }))
        };
        for (bytes, over) in [(GIB, false), (GIB + 1, true)] {
            let mut plan = CleanupPlan::new(&u("C:"));
            add(&mut plan, bytes);
            assert!(!overflows(&plan));
            let limit = tune(&mut plan, &f, TunableId::RecycleBinLimit).unwrap();
            assert!(!overflows(&plan));
            plan.confirm_permanent(limit);
            assert_eq!(overflows(&plan), over);
            // Emptying it first makes room.
            plan.add_finding(&finding("windows.recycle_bin", &[]), None)
                .unwrap();
            assert!(!overflows(&plan));
        }
    }
}
