//! Getting space back: Removable Categories, Custom Rules, Protected Paths
//! and Cleanup Plans.
//!
//! The parts that decide are pure and build on every OS. Disposal follows
//! ADR 0005: Safe items are deleted permanently, everything else is recycled.

mod basket;
mod category;
#[cfg(windows)]
mod copies;
#[cfg(windows)]
pub(crate) mod delete;
pub(crate) mod env;
mod find;
mod log;
pub mod path;
mod pattern;
mod plan;
mod protect;
mod run;
#[cfg(windows)]
pub(crate) mod shell;

pub use basket::{Answers, Basket, Built, CannotTick, ChoiceId, Fate, Sources};
pub use category::{Category, CategoryAction, CustomRule, KindFilter, Rule, builtin_categories};
pub use env::{Environment, ExpandError, STORE_VARIABLES, UserProfile};
pub use find::{Finding, FoundTarget, Freeable, Rules, Source, find, freeable};
pub use log::{escape_path, format_timestamp};
pub use path::PathError;
pub use pattern::{Pattern, PatternError};
pub use plan::{
    CleanupPlan, CopyOf, Filter, PlanAction, PlanContext, PlanError, PlanItem, PlanSummary,
    PlanTarget, PlanWarning, RecycleCapacity,
};
pub use protect::{Protect, ProtectedPaths, ProtectionIndex};
pub use run::{
    CleanupError, CleanupProgress, CleanupReport, ItemReport, ItemStatus, MAX_SKIPPED, SkipReason,
    Skipped, TargetOutcome,
};
#[cfg(windows)]
pub use run::{RevertError, RevertOptions, RevertReport, RunContext, revert_tunable, run_plan};
#[cfg(windows)]
pub use shell::{RecycleBinInfo, query_recycle_bin, recycle_capacity};

/// How much a Cleanup Action could hurt.
#[derive(Copy, Clone, Eq, PartialEq, Ord, PartialOrd, Hash, Debug, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum RiskLevel {
    /// Regenerated automatically.
    Safe,
    /// User data: check first.
    Review,
    /// A system trade-off.
    Expert,
}

/// What running a plan item does with its targets.
#[derive(Copy, Clone, Eq, PartialEq, Debug)]
pub enum Disposal {
    /// Deleted permanently.
    Delete,
    /// Sent to the Recycle Bin.
    Recycle,
    /// Neither: a command such as emptying the Recycle Bin or DISM.
    Command,
}

impl RiskLevel {
    /// Safe → [`Disposal::Delete`], anything else → [`Disposal::Recycle`]
    /// (ADR 0005).
    pub fn default_disposal(self) -> Disposal {
        match self {
            RiskLevel::Safe => Disposal::Delete,
            RiskLevel::Review | RiskLevel::Expert => Disposal::Recycle,
        }
    }
}

/// What a matched folder target covers.
#[derive(Copy, Clone, Eq, PartialEq, Debug, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Scope {
    /// The folder and everything in it.
    Whole,
    /// What is inside; the folder itself is kept.
    Contents,
}

impl Scope {
    /// The default for a rule: [`Scope::Whole`].
    pub(crate) fn whole() -> Scope {
        Scope::Whole
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn safe_deletes_others_recycle() {
        assert_eq!(RiskLevel::Safe.default_disposal(), Disposal::Delete);
        assert_eq!(RiskLevel::Review.default_disposal(), Disposal::Recycle);
        assert_eq!(RiskLevel::Expert.default_disposal(), Disposal::Recycle);
    }
}
