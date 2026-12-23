//! Shared scan plumbing: progress, cancellation, errors and results.

use std::fmt;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::Duration;

use crate::tree::Tree;

#[cfg(windows)]
pub mod walk;
pub(crate) mod walk_policy;
#[cfg(windows)]
pub use walk::walk_scan;

pub mod mft;
#[cfg(windows)]
pub use mft::mft_scan;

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
    /// The method that produced `tree`.
    pub method: ScanMethod,
    /// Why MFT Scan was abandoned for Walk Scan; `None` normally.
    pub fallback: Option<ScanError>,
    /// Volume space in use that the Tree does not account for.
    pub unaccounted: u64,
    pub elapsed: Duration,
}

/// How to run [`scan`].
#[cfg(windows)]
#[derive(Clone, Debug, Default)]
pub struct ScanOptions {
    /// `None` picks MFT Scan when elevated on NTFS, Walk Scan otherwise.
    pub force_method: Option<ScanMethod>,
}

/// Scans a Volume with the best available method. Forcing MFT Scan on a
/// non-NTFS volume gives `NotNtfs`, without elevation `NeedsElevation`.
/// Unforced, a failed MFT Scan (other than a cancel) is followed by a Walk
/// Scan, and `ScanResult::fallback` says why.
#[cfg(windows)]
pub fn scan(
    volume: &crate::volume::VolumeInfo,
    options: &ScanOptions,
    progress: &ScanProgress,
    cancel: &CancelToken,
) -> Result<ScanResult, ScanError> {
    use crate::volume::is_elevated;

    let started = std::time::Instant::now();
    let method = match options.force_method {
        Some(ScanMethod::Mft) if !volume.is_ntfs() => return Err(ScanError::NotNtfs),
        Some(ScanMethod::Mft) if !is_elevated() => return Err(ScanError::NeedsElevation),
        Some(m) => m,
        None if volume.is_ntfs() && is_elevated() => ScanMethod::Mft,
        None => ScanMethod::Walk,
    };
    let walk = || walk_scan(std::path::Path::new(&volume.root), progress, cancel);
    let (tree, method, fallback) = match method {
        ScanMethod::Walk => (walk()?, ScanMethod::Walk, None),
        ScanMethod::Mft => match mft_scan(volume, progress, cancel) {
            Ok(tree) => (tree, ScanMethod::Mft, None),
            Err(e) if falls_back_to_walk(options.force_method, &e) => {
                (walk()?, ScanMethod::Walk, Some(e))
            }
            Err(e) => return Err(e),
        },
    };
    let unaccounted = unaccounted(volume.used_bytes(), tree.sizes(tree.root()).allocated);
    Ok(ScanResult {
        tree,
        method,
        fallback,
        unaccounted,
        elapsed: started.elapsed(),
    })
}

/// Whether `scan` retries with Walk Scan after MFT Scan failed with
/// `err`: only when the caller let it choose, and never after a cancel.
#[cfg_attr(not(windows), allow(dead_code))]
pub(crate) fn falls_back_to_walk(forced: Option<ScanMethod>, err: &ScanError) -> bool {
    forced.is_none() && !matches!(err, ScanError::Cancelled)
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
    fn failed_mft_scan_falls_back_only_when_not_forced_or_cancelled() {
        let io = || ScanError::Io(std::io::Error::new(std::io::ErrorKind::InvalidData, "bad"));
        for e in [ScanError::NeedsElevation, ScanError::NotNtfs, io()] {
            assert!(falls_back_to_walk(None, &e), "{e}");
            assert!(!falls_back_to_walk(Some(ScanMethod::Mft), &e), "{e}");
            assert!(!falls_back_to_walk(Some(ScanMethod::Walk), &e), "{e}");
        }
        for forced in [None, Some(ScanMethod::Mft), Some(ScanMethod::Walk)] {
            assert!(!falls_back_to_walk(forced, &ScanError::Cancelled));
        }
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

#[cfg(all(test, windows))]
mod windows_tests {
    use super::*;
    use crate::volume::{VolumeInfo, is_elevated, list_volumes};

    fn system_volume() -> VolumeInfo {
        let root = format!("{}\\", std::env::var("SystemDrive").unwrap());
        list_volumes()
            .into_iter()
            .find(|v| v.root.eq_ignore_ascii_case(&root))
            .expect("system volume listed")
    }

    #[test]
    fn scan_picks_walk_when_not_elevated() {
        let vol = system_volume();
        let r = scan(
            &vol,
            &ScanOptions::default(),
            &ScanProgress::default(),
            &CancelToken::default(),
        )
        .unwrap();
        if is_elevated() {
            assert_eq!(r.method, ScanMethod::Mft, "fell back: {:?}", r.fallback);
            assert!(r.fallback.is_none());
        } else {
            assert_eq!(r.method, ScanMethod::Walk);
            assert!(r.fallback.is_none());
        }
    }
}
