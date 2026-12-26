//! Shared scan plumbing: progress, cancellation, errors and results.

use std::fmt;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::Duration;

use crate::tree::Tree;

// Only the Windows scanners say what they found.
#[cfg_attr(not(windows), allow(dead_code))]
mod breakdown;
pub use breakdown::{Breakdown, Notes, Part, PartKind, Sureness};
#[cfg(windows)]
mod space_facts;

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
    /// Work done and in all: MFT records for MFT Scan, bytes for Walk Scan.
    done: AtomicU64,
    /// 0 while unknown.
    total: AtomicU64,
    building: AtomicBool,
}

#[derive(Copy, Clone, Eq, PartialEq, Debug)]
pub enum ScanPhase {
    /// Reading the Volume; [`ScanProgress::fraction`] moves.
    Reading,
    /// Everything is read, and the Tree is being put together.
    Building,
}

impl ScanProgress {
    pub fn entries(&self) -> u64 {
        self.entries.load(Ordering::Relaxed)
    }

    pub fn bytes(&self) -> u64 {
        self.bytes.load(Ordering::Relaxed)
    }

    pub fn phase(&self) -> ScanPhase {
        if self.building.load(Ordering::Relaxed) {
            ScanPhase::Building
        } else {
            ScanPhase::Reading
        }
    }

    /// How much has been read, 0.0 to 1.0; `None` until that is known. It
    /// never goes back, except to start again when a Walk Scan follows a
    /// failed MFT Scan. For Walk Scan it is an estimate: folders it may not
    /// open leave it short of 1.0.
    pub fn fraction(&self) -> Option<f32> {
        // `total` first: seeing a method's total means `done` was reset.
        let total = self.total.load(Ordering::Acquire);
        let done = self.done.load(Ordering::Relaxed);
        (total > 0).then(|| (done as f64 / total as f64).min(1.0) as f32)
    }
}

// Only the Windows scanners call these.
#[cfg_attr(not(windows), allow(dead_code))]
impl ScanProgress {
    /// A method begins: the counters start from zero.
    pub(crate) fn start(&self, total: u64) {
        self.total.store(0, Ordering::Release);
        self.building.store(false, Ordering::Relaxed);
        self.entries.store(0, Ordering::Relaxed);
        self.bytes.store(0, Ordering::Relaxed);
        self.done.store(0, Ordering::Relaxed);
        self.total.store(total, Ordering::Release);
    }

    pub(crate) fn add(&self, entries: u64, bytes: u64) {
        self.entries.fetch_add(entries, Ordering::Relaxed);
        self.bytes.fetch_add(bytes, Ordering::Relaxed);
    }

    /// Work done, in the unit `start` was given.
    pub(crate) fn advance(&self, done: u64) {
        self.done.fetch_add(done, Ordering::Relaxed);
    }

    pub(crate) fn building(&self) {
        self.building.store(true, Ordering::Relaxed);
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
    /// MFT Scan failed, and so did the Walk Scan that followed it.
    Both {
        mft: Box<ScanError>,
        walk: Box<ScanError>,
    },
}

impl fmt::Display for ScanError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Cancelled => f.write_str("scan cancelled"),
            Self::NeedsElevation => f.write_str("administrator rights are required"),
            Self::NotNtfs => f.write_str("volume is not NTFS"),
            Self::Io(e) => write!(f, "I/O error: {e}"),
            Self::Both { mft, walk } => write!(f, "{walk}; before that, MFT Scan failed: {mft}"),
        }
    }
}

impl std::error::Error for ScanError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Io(e) => Some(e),
            Self::Both { walk, .. } => Some(walk),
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
    /// What `unaccounted` consists of.
    pub breakdown: Breakdown,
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
    use crate::system::free_bytes;
    use crate::volume::{VolumeKind, is_elevated};

    let started = std::time::Instant::now();
    let method = match options.force_method {
        Some(ScanMethod::Mft) if !volume.is_ntfs() => return Err(ScanError::NotNtfs),
        Some(ScanMethod::Mft) if !is_elevated() => return Err(ScanError::NeedsElevation),
        Some(m) => m,
        None if volume.is_ntfs() && is_elevated() => ScanMethod::Mft,
        None => ScanMethod::Walk,
    };
    // Close to the free space that `volume` was read with.
    let facts = space_facts::space_facts(volume);
    let ((tree, found), method, fallback) = run_method(
        method,
        options.force_method,
        || mft::mft_scan_with_stats(volume, progress, cancel).map(|(tree, _, found)| (tree, found)),
        || {
            progress.start(volume.used_bytes());
            let root = std::path::Path::new(&volume.root);
            walk::walk_scan_with_stats(root, has_folder_sizes(volume), progress, cancel)
                .map(|(tree, stats)| (tree, stats.found()))
        },
    )?;
    let used = volume.used_bytes();
    let unaccounted = unaccounted(used, tree.sizes(tree.root()).allocated);
    let mut breakdown = breakdown::explain(used, &tree, &found, &facts);
    if volume.kind != VolumeKind::Network {
        let free = free_bytes(&volume.root).ok();
        breakdown.notes.changed = free.map(|free| {
            let grew = i128::from(volume.free_bytes) - i128::from(free);
            grew.clamp(i128::from(i64::MIN), i128::from(i64::MAX)) as i64
        });
    }
    Ok(ScanResult {
        tree,
        method,
        fallback,
        unaccounted,
        breakdown,
        elapsed: started.elapsed(),
    })
}

/// Whether a Walk Scan asks each folder for the size of its index. On a
/// network each question would be a round trip.
#[cfg(windows)]
fn has_folder_sizes(volume: &crate::volume::VolumeInfo) -> bool {
    use crate::volume::VolumeKind;

    let known = ["NTFS", "exFAT", "FAT32"];
    matches!(volume.kind, VolumeKind::Fixed | VolumeKind::Removable)
        && known
            .iter()
            .any(|fs| volume.file_system.eq_ignore_ascii_case(fs))
}

/// Runs `method`; `walk` follows a failed `mft` where that is allowed.
#[cfg_attr(not(windows), allow(dead_code))]
fn run_method<T>(
    method: ScanMethod,
    forced: Option<ScanMethod>,
    mft: impl FnOnce() -> Result<T, ScanError>,
    walk: impl FnOnce() -> Result<T, ScanError>,
) -> Result<(T, ScanMethod, Option<ScanError>), ScanError> {
    if method == ScanMethod::Walk {
        return Ok((walk()?, ScanMethod::Walk, None));
    }
    let why = match mft() {
        Ok(t) => return Ok((t, ScanMethod::Mft, None)),
        Err(e) if falls_back_to_walk(forced, &e) => e,
        Err(e) => return Err(e),
    };
    match walk() {
        Ok(t) => Ok((t, ScanMethod::Walk, Some(why))),
        Err(ScanError::Cancelled) => Err(ScanError::Cancelled),
        Err(walk) => Err(ScanError::Both {
            mft: Box::new(why),
            walk: Box::new(walk),
        }),
    }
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
    fn progress_starts_again_after_fallback() {
        let p = ScanProgress::default();
        assert_eq!(p.fraction(), None);
        let (_, method, why) = run_method(
            ScanMethod::Mft,
            None,
            || {
                p.start(100);
                p.add(7, 70);
                p.advance(90);
                p.building();
                assert_eq!((p.fraction(), p.phase()), (Some(0.9), ScanPhase::Building));
                Err(ScanError::NotNtfs)
            },
            || {
                p.start(1000);
                assert_eq!((p.entries(), p.bytes()), (0, 0));
                assert_eq!((p.fraction(), p.phase()), (Some(0.0), ScanPhase::Reading));
                p.advance(5000);
                assert_eq!(p.fraction(), Some(1.0));
                Ok(())
            },
        )
        .unwrap();
        assert_eq!(method, ScanMethod::Walk);
        assert!(matches!(why, Some(ScanError::NotNtfs)));
    }

    #[test]
    fn both_errors_are_kept() {
        let run = |walk: ScanError| {
            let mft = || Err(ScanError::NotNtfs);
            run_method::<()>(ScanMethod::Mft, None, mft, || Err(walk)).unwrap_err()
        };
        let e = run(ScanError::Io(std::io::Error::other("unplugged")));
        let text = e.to_string();
        assert!(
            text.contains("unplugged") && text.contains("not NTFS"),
            "{text}"
        );
        // A cancel is a cancel, whatever happened before it.
        let e = run(ScanError::Cancelled);
        assert!(matches!(e, ScanError::Cancelled));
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
    use crate::volume::{VolumeInfo, VolumeKind, is_elevated, list_volumes};

    fn system_volume() -> VolumeInfo {
        let root = format!("{}\\", std::env::var("SystemDrive").unwrap());
        list_volumes()
            .into_iter()
            .find(|v| v.root.eq_ignore_ascii_case(&root))
            .expect("system volume listed")
    }

    #[test]
    fn fraction_never_goes_back() {
        let dir = std::env::temp_dir().join(format!("sh-fraction-{}", std::process::id()));
        for d in 0..40 {
            let d = dir.join(d.to_string());
            std::fs::create_dir_all(&d).unwrap();
            for f in 0..10 {
                std::fs::write(d.join(f.to_string()), [1u8; 5000]).unwrap();
            }
        }
        let vol = VolumeInfo {
            root: dir.display().to_string(),
            file_system: "exFAT".into(),
            total_bytes: 400 * 8192,
            free_bytes: 0,
            ..system_volume()
        };
        let (p, done) = (ScanProgress::default(), CancelToken::default());
        let seen = std::thread::scope(|s| {
            let poll = s.spawn(|| {
                let mut seen = Vec::new();
                while !done.is_cancelled() {
                    seen.extend(p.fraction());
                }
                seen
            });
            let r = scan(&vol, &ScanOptions::default(), &p, &CancelToken::default());
            done.cancel();
            assert_eq!(r.unwrap().method, ScanMethod::Walk);
            poll.join().unwrap()
        });
        std::fs::remove_dir_all(&dir).unwrap();
        assert!(seen.is_sorted());
        assert_eq!((p.fraction(), p.phase()), (Some(1.0), ScanPhase::Building));
    }

    /// A folder of files, scanned as if it were a Volume.
    fn volume_at(dir: &std::path::Path, kind: VolumeKind, file_system: &str) -> VolumeInfo {
        VolumeInfo {
            root: dir.display().to_string(),
            kind,
            file_system: file_system.into(),
            total_bytes: 1 << 30,
            free_bytes: 0,
            ..system_volume()
        }
    }

    fn many_files(name: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("sh-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        for f in 0..2000 {
            std::fs::write(dir.join(format!("a file with a long name {f}")), b"x").unwrap();
        }
        dir
    }

    fn walk(volume: &VolumeInfo) -> ScanResult {
        let options = ScanOptions {
            force_method: Some(ScanMethod::Walk),
        };
        let (progress, cancel) = (ScanProgress::default(), CancelToken::default());
        scan(volume, &options, &progress, &cancel).unwrap()
    }

    #[test]
    fn folder_sizes_are_whole_clusters() {
        let dir = many_files("indexes");
        let volume = volume_at(&dir, VolumeKind::Fixed, "NTFS");
        let r = walk(&volume);
        let network = walk(&volume_at(&dir, VolumeKind::Network, "NTFS"));
        std::fs::remove_dir_all(&dir).unwrap();
        let index = r.breakdown.part(PartKind::FolderIndexes).expect("no index");
        assert_eq!(index.sureness, Sureness::Exact);
        assert_eq!(index.bytes % u64::from(volume.bytes_per_cluster), 0);
        // 2000 names of about 27 units, with 80 bytes each beside them.
        assert!((100_000..2_000_000).contains(&index.bytes), "{index:?}");
        // A network Volume only has the total.
        assert!(network.breakdown.parts.is_empty());
        assert_eq!(network.breakdown.notes.changed, None);
        assert_eq!(network.breakdown.rest, network.breakdown.total);
    }

    #[test]
    fn a_refused_question_does_not_fail_the_scan() {
        let dir = many_files("refused");
        // Nobody can answer for a file system without these questions.
        let r = walk(&volume_at(&dir, VolumeKind::Fixed, "UDF"));
        std::fs::remove_dir_all(&dir).unwrap();
        assert_eq!(r.tree.file_count(r.tree.root()), 2000);
        assert_eq!(r.breakdown.part(PartKind::FolderIndexes), None);
        assert_eq!(r.breakdown.part(PartKind::FileTable), None);
    }

    #[test]
    fn unaccounted_is_the_same_as_before() {
        let dir = many_files("before");
        for kind in [VolumeKind::Fixed, VolumeKind::Network] {
            let volume = volume_at(&dir, kind, "NTFS");
            let r = walk(&volume);
            let files = r.tree.sizes(r.tree.root()).allocated;
            assert_eq!(r.unaccounted, (1 << 30) - files);
            assert_eq!(r.breakdown.total as u64, r.unaccounted);
            let parts: i64 = r.breakdown.parts.iter().map(|p| p.bytes as i64).sum();
            assert_eq!(parts + r.breakdown.rest, r.breakdown.total);
        }
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// Both methods, where the rights allow it. The system Volume takes long
    /// enough that the cancel always lands in the middle.
    #[test]
    fn scan_can_be_cancelled_midway() {
        let vol = system_volume();
        for force_method in [None, Some(ScanMethod::Walk)] {
            let (p, cancel) = (ScanProgress::default(), CancelToken::default());
            let r = std::thread::scope(|s| {
                let scan = s.spawn(|| scan(&vol, &ScanOptions { force_method }, &p, &cancel));
                while p.entries() == 0 && !scan.is_finished() {
                    std::thread::yield_now();
                }
                cancel.cancel();
                scan.join().unwrap()
            });
            assert!(p.entries() > 0);
            assert!(matches!(r, Err(ScanError::Cancelled)));
        }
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
