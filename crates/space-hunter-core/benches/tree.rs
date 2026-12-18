//! Builds a synthetic 2M-entry tree and checks the memory budget.
//! Run: `cargo bench -p space-hunter-core --bench tree`.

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

const ENTRIES: usize = 2_000_000;
const DIRS: usize = ENTRIES / 10;
const ROOT_KEY: u64 = 1 << 40;
/// Dir index boundaries of the 6 levels; level L's parents are in level L-1.
const LEVELS: [usize; 7] = [0, 100, 1_000, 10_000, 50_000, 120_000, DIRS];

fn main() {
    let mut rng = Rng(0x9E37_79B9_7F4A_7C15);

    // Scaffolding: parent of each dir/file, then a shuffled push order.
    let dir_parent: Vec<u64> = (0..DIRS)
        .map(|j| {
            let level = LEVELS.iter().rposition(|&b| b <= j).unwrap();
            if level == 0 {
                ROOT_KEY
            } else {
                1 + LEVELS[level - 1] as u64 + rng.below((LEVELS[level] - LEVELS[level - 1]) as u64)
            }
        })
        .collect();
    let files = ENTRIES - 1 - DIRS;
    let file_parent: Vec<u32> = (0..files)
        .map(|_| rng.below(DIRS as u64 + 1) as u32)
        .collect();
    let mut order: Vec<u32> = (0..(DIRS + files) as u32).collect();
    for i in (1..order.len()).rev() {
        order.swap(i, rng.below(i as u64 + 1) as usize);
    }

    let mut b = TreeBuilder::with_capacity(ROOT_KEY, &[u16::from(b'C')], ENTRIES, ENTRIES * 22);
    let mut name = [0u16; 40];
    for &i in &order {
        let len = 4 + rng.below(37) as usize;
        for c in &mut name[..len] {
            *c = 97 + rng.below(26) as u16;
        }
        let i = i as usize;
        if i < DIRS {
            b.push_dir(
                i as u64 + 1,
                dir_parent[i],
                &name[..len],
                1,
                NodeFlags::empty(),
            );
        } else {
            let p = file_parent[i - DIRS] as u64;
            let parent = if p == 0 { ROOT_KEY } else { p };
            let sz = 4096 * (1 + rng.below(64));
            let sizes = Sizes {
                allocated: sz,
                logical: sz - rng.below(4096),
            };
            b.push_file(parent, &name[..len], sizes, 1, NodeFlags::empty(), None);
        }
    }
    drop((dir_parent, file_parent, order));

    let before = CURRENT.load(Relaxed);
    PEAK.store(before, Relaxed);
    let t = Instant::now();
    let tree = b.build();
    let elapsed = t.elapsed();
    let peak = PEAK.load(Relaxed);

    let n = tree.len();
    let name_bytes = tree.name_pool_units() * 2;
    let per_entry = (Tree::NODE_SIZE * n + name_bytes) as f64 / n as f64;
    let avg_name = name_bytes as f64 / n as f64;
    println!("entries:          {n}");
    println!("build time:       {elapsed:.2?}");
    println!(
        "node size:        {} B; avg name {avg_name:.1} B",
        Tree::NODE_SIZE
    );
    println!("final bytes/entry: {per_entry:.1}");
    println!(
        "peak bytes/entry:  {:.1} (builder input included: {:.1} before build)",
        peak as f64 / n as f64,
        before as f64 / n as f64
    );
    assert!(n >= ENTRIES, "tree has {n} entries");
    assert!(
        per_entry <= 64.0 + avg_name,
        "bytes/entry {per_entry:.1} exceeds 64 + avg name {avg_name:.1}"
    );
}
