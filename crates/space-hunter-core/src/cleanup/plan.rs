//! The Cleanup Plan: the reviewed basket of Cleanup Actions the user runs as
//! one batch, with its "freed now" and "freed after emptying Recycle Bin"
//! estimates and the warnings the UI shows before a run.
//!
//! Disposal follows ADR 0005: Safe items are deleted permanently, everything
//! else (hand-picked items included) is recycled, and commands are neither.
//! No target lies inside another anywhere in the plan, so no space is
//! counted twice.

use super::category::{Category, CategoryAction, KindFilter, Rule, builtin_categories};
use super::find::{Finding, Source};
use super::path::is_within;
use super::protect::ProtectionIndex;
use super::{Disposal, RiskLevel, Scope};
use crate::tree::{NodeId, Sizes, Tree};
use crate::tunable::{Loss, TunableChange, TunableId, TunableState, TunableValue};

/// The rule filters a run re-checks for a target.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct Filter {
    pub kind: KindFilter,
    pub min_age_days: Option<u32>,
    pub requires_sibling: Option<String>,
}

impl From<&Rule> for Filter {
    fn from(rule: &Rule) -> Self {
        Filter {
            kind: rule.kind,
            min_age_days: rule.min_age_days,
            requires_sibling: rule.requires_sibling.clone(),
        }
    }
}

/// One path a plan item disposes of.
#[derive(Clone, Debug)]
pub struct PlanTarget {
    pub path: Vec<u16>,
    pub scope: Scope,
    pub filter: Filter,
    pub estimate: Sizes,
}

/// What running a plan item does.
#[derive(Clone, Debug)]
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
#[derive(Clone, Debug)]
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

#[derive(Debug, Eq, PartialEq)]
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
}

impl CleanupPlan {
    pub fn new(volume_root: &[u16]) -> Self {
        CleanupPlan {
            volume_root: volume_root.to_vec(),
            items: Vec::new(),
        }
    }

    pub fn items(&self) -> &[PlanItem] {
        &self.items
    }

    /// Lets run tests set fields no public method sets.
    #[cfg(test)]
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
        let category = match &finding.source {
            Source::Category(id) => builtin_categories().iter().find(|c| &c.id == id),
            Source::CustomRule(_) | Source::HandPicked | Source::Tunable(_) => None,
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
            needs_confirmation: always_delete,
            confirmed: false,
            restart: false,
            loses: Vec::new(),
            bin_limit: None,
            always_delete,
        };
        if let Some(action) = command {
            if self.items.iter().any(|i| i.source == finding.source) {
                return Err(PlanError::AlreadyIncluded);
            }
            item.disposal = Disposal::Command;
            item.estimate = finding.estimate.map(|s| s.allocated);
            item.action = action;
            self.items.push(item);
            return Ok(self.items.len() - 1);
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
        let item = PlanItem {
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
            needs_confirmation: false,
            confirmed: false,
            restart: false,
            loses: Vec::new(),
            bin_limit: None,
            always_delete: false,
        };
        let target = PlanTarget {
            path,
            scope: Scope::Whole,
            filter: Filter::default(),
            estimate,
        };
        self.push_paths(item, vec![target])
    }

    /// Adds one of a Tunable's choices. It is Expert and runs only once
    /// confirmed (R25).
    pub fn add_tunable(&mut self, state: &TunableState, choice: usize) -> Result<usize, PlanError> {
        let (Some(from), Some(c), None) =
            (&state.current, state.choices.get(choice), &state.blocked)
        else {
            return Err(PlanError::NotOffered);
        };
        let source = Source::Tunable(state.id.clone());
        let in_deleted_folder = |id: &TunableId| {
            disk_path(id).is_some_and(|p| self.targets().any(|t| is_within(&p, &t.path)))
        };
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
            needs_confirmation: true,
            confirmed: false,
            restart: c.restart,
            loses: c.loses.clone(),
            bin_limit,
            always_delete: false,
        });
        Ok(self.items.len() - 1)
    }

    /// Adds a Paths item with `new` as its targets, keeping every target in
    /// the plan disjoint from every other.
    fn push_paths(&mut self, mut item: PlanItem, new: Vec<PlanTarget>) -> Result<usize, PlanError> {
        let mut kept: Vec<PlanTarget> = Vec::with_capacity(new.len());
        for t in new {
            let covered = self
                .targets()
                .chain(kept.iter())
                .any(|old| is_within(&t.path, &old.path));
            if !covered {
                // Earlier new targets inside this one give way too.
                kept.retain(|k| !is_within(&k.path, &t.path));
                kept.push(t);
            }
        }
        if kept.is_empty() {
            return Err(PlanError::AlreadyIncluded);
        }
        // Absorbing a target recycled by another item into a permanent
        // delete (or the reverse) would change how its content goes.
        let conflict = self.items.iter().any(|existing| {
            existing.disposal != item.disposal
                && matches!(&existing.action, PlanAction::Paths(targets)
                    if targets.iter().any(|old| kept.iter().any(|k| is_within(&old.path, &k.path))))
        });
        if conflict {
            return Err(PlanError::DisposalConflict);
        }
        // Targets the new ones cover are replaced; items left empty go.
        for existing in &mut self.items {
            if let PlanAction::Paths(targets) = &mut existing.action {
                let before = targets.len();
                targets.retain(|old| !kept.iter().any(|k| is_within(&old.path, &k.path)));
                if targets.len() != before {
                    existing.estimate = Some(total(targets));
                }
            }
        }
        // A virtual disk that is about to be deleted is not compacted first.
        self.items.retain(|i| match &i.action {
            PlanAction::Paths(t) => !t.is_empty(),
            PlanAction::Tunable(c) => {
                !disk_path(&c.id).is_some_and(|p| kept.iter().any(|k| is_within(&p, &k.path)))
            }
            PlanAction::EmptyRecycleBin | PlanAction::ComponentStoreCleanup => true,
        });
        item.estimate = Some(total(&kept));
        item.action = PlanAction::Paths(kept);
        self.items.push(item);
        Ok(self.items.len() - 1)
    }

    fn targets(&self) -> impl Iterator<Item = &PlanTarget> {
        self.items.iter().flat_map(|i| match &i.action {
            PlanAction::Paths(t) => t.as_slice(),
            PlanAction::EmptyRecycleBin
            | PlanAction::ComponentStoreCleanup
            | PlanAction::Tunable(_) => &[],
        })
    }

    /// Removes an item; an index past the end does nothing.
    pub fn remove(&mut self, item: usize) {
        if item < self.items.len() {
            self.items.remove(item);
        }
    }

    /// Switches between recycling and permanent delete. Commands and
    /// always-deleted items can't be switched; permanent delete of non-Safe
    /// content needs the user's confirmation.
    pub fn set_disposal(&mut self, item: usize, d: Disposal) -> Result<(), PlanError> {
        let it = self.items.get_mut(item).ok_or(PlanError::NoSuchItem)?;
        if it.disposal == Disposal::Command || d == Disposal::Command {
            return Err(PlanError::DisposalFixed);
        }
        if d == it.disposal {
            return Ok(());
        }
        match d {
            Disposal::Delete => {
                it.needs_confirmation = it.risk != RiskLevel::Safe;
                it.confirmed = false;
            }
            Disposal::Recycle if it.always_delete => return Err(PlanError::DisposalFixed),
            _ => {
                it.needs_confirmation = false;
                it.confirmed = false;
            }
        }
        it.disposal = d;
        Ok(())
    }

    /// The user saw the running-app warning and went ahead.
    pub fn acknowledge_running(&mut self, item: usize) {
        if let Some(it) = self.items.get_mut(item) {
            it.acknowledged_running = true;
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
            if !it.acknowledged_running {
                for exe in &it.warn_if_running {
                    if ctx.running.iter().any(|r| r.eq_ignore_ascii_case(exe)) {
                        s.warnings.push(PlanWarning::AppRunning {
                            item: i,
                            exe: exe.clone(),
                        });
                    }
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
mod tests {
    use std::collections::HashMap;

    use super::*;
    use crate::cleanup::{
        FoundTarget, Protect, ProtectedPaths, ProtectionIndex, Scope, builtin_categories,
    };
    use crate::tree::{NodeFlags, Sizes, Tree, TreeBuilder};

    const NONE: NodeFlags = NodeFlags::empty();

    fn u(s: &str) -> Vec<u16> {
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
    fn tree(files: &[(&str, u64)]) -> Tree {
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

    fn node(t: &Tree, path: &str) -> NodeId {
        let mut n = t.root();
        for seg in path.split('\\').skip(1) {
            n = t
                .children(n)
                .find(|&c| t.name_utf16(c) == u(seg).as_slice())
                .unwrap_or_else(|| panic!("no {seg} in {path}"));
        }
        n
    }

    fn protection() -> ProtectionIndex {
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
    fn finding(id: &str, targets: &[(&str, u64)]) -> Finding {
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

    fn ctx() -> PlanContext {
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
        plan.acknowledge_running(i);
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
