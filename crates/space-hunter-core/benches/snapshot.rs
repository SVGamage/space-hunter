//! Snapshots of a synthetic Volume with 2 million entries: time and memory.
//! Run: `cargo bench -p space-hunter-core --bench snapshot`.

use space_hunter_core::scan::{CancelToken, ScanMethod};
use space_hunter_core::snapshot::{Snapshot, SnapshotInfo, VolumeId, compare};
use space_hunter_core::tree::{NodeFlags, Sizes, Tree, TreeBuilder};
use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};
use std::time::Instant;

/// Tracks live and peak heap bytes.
struct Counting;
static CURRENT: AtomicUsize = AtomicUsize::new(0);
static PEAK: AtomicUsize = AtomicUsize::new(0);

fn add(n: usize) {
    let now = CURRENT.fetch_add(n, Relaxed) + n;
    PEAK.fetch_max(now, Relaxed);
}

// SAFETY: forwards every call to `System`, only adding counters.
unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, l: Layout) -> *mut u8 {
        let p = unsafe { System.alloc(l) };
        if !p.is_null() {
            add(l.size());
        }
        p
    }
    unsafe fn dealloc(&self, p: *mut u8, l: Layout) {
        unsafe { System.dealloc(p, l) };
        CURRENT.fetch_sub(l.size(), Relaxed);
    }
    unsafe fn alloc_zeroed(&self, l: Layout) -> *mut u8 {
        let p = unsafe { System.alloc_zeroed(l) };
        if !p.is_null() {
            add(l.size());
        }
        p
    }
    unsafe fn realloc(&self, p: *mut u8, l: Layout, new: usize) -> *mut u8 {
        let q = unsafe { System.realloc(p, l, new) };
        if !q.is_null() {
            CURRENT.fetch_sub(l.size(), Relaxed);
            add(new);
        }
        q
    }
}

#[global_allocator]
static ALLOC: Counting = Counting;

struct Rng(u64);
impl Rng {
    fn next(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.0 = x;
        x
    }
    fn below(&mut self, n: u64) -> u64 {
        self.next() % n
    }
}

const ENTRIES: u64 = 2_000_000;

/// Shares like those of a real system drive: one entry in seven is a folder,
/// and one in seventy a file of 1 MiB or more. `changed` files in a thousand
/// have another size.
fn volume(changed: u64) -> Tree {
    let mut rng = Rng(0x9E37_79B9_7F4A_7C15);
    let mut other = Rng(77);
    let mut b = TreeBuilder::with_capacity(0, &[67, 58], ENTRIES as usize, ENTRIES as usize * 22);
    let mut folders = vec![0u64];
    let mut name = [0u16; 40];
    for key in 1..=ENTRIES {
        let len = 4 + rng.below(37) as usize;
        for c in &mut name[..len] {
            *c = 97 + rng.below(26) as u16;
        }
        // Rather new folders than old ones, so that it gets deep.
        let back = rng.below(folders.len() as u64).min(rng.below(5000));
        let parent = folders[folders.len() - 1 - back as usize];
        if rng.below(7) == 0 {
            b.push_dir(key, parent, &name[..len], 1, NodeFlags::empty());
            folders.push(key);
            continue;
        }
        let mut allocated = match rng.below(60) {
            0 => (1 << 20) + 4096 * rng.below(20_000),
            _ => 4096 * rng.below(64),
        };
        if other.below(1000) < changed {
            allocated += 2 << 20;
        }
        let sizes = Sizes {
            allocated,
            logical: allocated,
        };
        b.push_file(parent, &name[..len], sizes, 1, NodeFlags::empty(), None);
    }
    b.build()
}

fn timed<T>(what: &str, f: impl FnOnce() -> T) -> T {
    let before = CURRENT.load(Relaxed);
    PEAK.store(before, Relaxed);
    let t = Instant::now();
    let r = f();
    let took = t.elapsed();
    let mb = |n: usize| n.saturating_sub(before) as f64 / 1e6;
    println!(
        "{what:<10} {took:>9.2?}   keeps {:>6.1} MB, at most {:>6.1} MB",
        mb(CURRENT.load(Relaxed)),
        mb(PEAK.load(Relaxed))
    );
    r
}

fn main() {
    let (then, now) = (volume(0), volume(2));
    let info = SnapshotInfo {
        volume: VolumeId {
            serial: 1,
            file_system: "NTFS".into(),
        },
        root: "C:\\".into(),
        label: String::new(),
        taken: 0,
        method: ScanMethod::Mft,
        used_bytes: 0,
        total_bytes: 0,
        allocated: 0,
        unaccounted: 0,
        parts: Vec::new(),
    };
    let snapshot = timed("make", || Snapshot::of(&then, info));
    let mut packed = Vec::new();
    timed("pack", || snapshot.write(&mut packed).unwrap());
    println!(
        "           {} of {} entries in {:.1} MB",
        snapshot.len(),
        then.len(),
        packed.len() as f64 / 1e6
    );
    drop(snapshot);
    let empty = CURRENT.load(Relaxed);
    let back = timed("unpack", || Snapshot::read(&packed).unwrap());
    let loaded = CURRENT.load(Relaxed) - empty;
    let cancel = CancelToken::default();
    let c = timed("compare", || compare(&back, &now, &cancel).unwrap());
    println!("           {} changes listed", c.len() - 1);
    assert!(c.len() > 1000);
    assert!(
        loaded < 40_000_000,
        "a loaded Snapshot takes {loaded} bytes"
    );
}
