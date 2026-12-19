//! Running a Cleanup Plan: the report types (pure, used by deletion and
//! recycling). `run_plan` itself arrives with Task 9.

use std::fmt;
use std::io;
use std::sync::atomic::{AtomicU64, AtomicUsize};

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
    /// It no longer matches the plan: another Volume, another kind, or a
    /// required sibling is gone.
    Changed,
    /// Too long for the shell recycle call.
    TooLong,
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
    /// The log could not be opened or written; nothing runs without one.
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
