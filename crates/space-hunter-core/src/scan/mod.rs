//! Shared scan plumbing: progress, cancellation, errors and results.

use std::fmt;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::Duration;

use crate::tree::Tree;

#[cfg(windows)]
pub mod walk;
#[cfg(windows)]
pub use walk::walk_scan;

/// Live counters a Scan updates and the UI polls.
#[derive(Default)]
pub struct ScanProgress {
    entries: AtomicU64,
    bytes: AtomicU64,
}

impl ScanProgress {
    pub fn entries(&self) -> u64 {
        self.entries.load(Ordering::Relaxed)
    }

    pub fn bytes(&self) -> u64 {
        self.bytes.load(Ordering::Relaxed)
    }

    // Only the Windows scanners call this.
    #[cfg_attr(not(windows), allow(dead_code))]
    pub(crate) fn add(&self, entries: u64, bytes: u64) {
        self.entries.fetch_add(entries, Ordering::Relaxed);
        self.bytes.fetch_add(bytes, Ordering::Relaxed);
    }
}

/// Cheaply clonable flag; all clones share one cancellation state.
#[derive(Clone, Default)]
pub struct CancelToken(Arc<AtomicBool>);

impl CancelToken {
    pub fn cancel(&self) {
        self.0.store(true, Ordering::Relaxed);
    }

    pub fn is_cancelled(&self) -> bool {
        self.0.load(Ordering::Relaxed)
    }
}

#[derive(Copy, Clone, Eq, PartialEq, Debug)]
pub enum ScanMethod {
    Mft,
    Walk,
}

#[derive(Debug)]
pub enum ScanError {
    Cancelled,
    NeedsElevation,
    NotNtfs,
    Io(std::io::Error),
}

impl fmt::Display for ScanError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Cancelled => f.write_str("scan cancelled"),
            Self::NeedsElevation => f.write_str("administrator rights are required"),
            Self::NotNtfs => f.write_str("volume is not NTFS"),
            Self::Io(e) => write!(f, "I/O error: {e}"),
        }
    }
}

impl std::error::Error for ScanError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Io(e) => Some(e),
            _ => None,
        }
    }
}

impl From<std::io::Error> for ScanError {
    fn from(e: std::io::Error) -> Self {
        Self::Io(e)
    }
}

pub struct ScanResult {
    pub tree: Tree,
    pub method: ScanMethod,
    /// Volume space in use that the Tree does not account for.
    pub unaccounted: u64,
    pub elapsed: Duration,
}

/// Used space on the volume minus what the Tree accounts for, never negative.
pub fn unaccounted(volume_used: u64, tree_allocated: u64) -> u64 {
    volume_used.saturating_sub(tree_allocated)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unaccounted_saturates() {
        assert_eq!(unaccounted(100, 150), 0);
        assert_eq!(unaccounted(150, 100), 50);
    }

    #[test]
    fn cancel_token_is_shared() {
        let a = CancelToken::default();
        let b = a.clone();
        assert!(!b.is_cancelled());
        a.cancel();
        assert!(b.is_cancelled());
    }

    #[test]
    fn progress_accumulates() {
        let p = ScanProgress::default();
        p.add(2, 10);
        p.add(1, 5);
        assert_eq!((p.entries(), p.bytes()), (3, 15));
    }
}
