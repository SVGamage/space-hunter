//! Exports of a made-up Volume with 2 million entries: time and memory,
//! against the targets of the Export plan.
//! Run: `cargo bench -p space-hunter-core --bench export`, with `-- C:` for
//! that Volume instead. The files go to the temporary folder and are deleted.

use std::alloc::{GlobalAlloc, Layout, System};
use std::fs::File;
use std::io::BufWriter;
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};
use std::time::{Duration, Instant};

use space_hunter_core::export::{
    CsvStyle, ExportError, ExportProgress, FolderTable, HTML_ROWS, PageHead, Separator, Source,
    Which, Words, write_csv, write_html,
};
use space_hunter_core::scan::CancelToken;
use space_hunter_core::tree::{NodeFlags, Sizes, Tree, TreeBuilder};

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

/// Shares like those of a real system drive: one entry in seven is a folder.
fn volume() -> Tree {
    let mut rng = Rng(0x9E37_79B9_7F4A_7C15);
    let mut b = TreeBuilder::with_capacity(0, &[67, 58], ENTRIES as usize, ENTRIES as usize * 22);
    let mut folders = vec![0u64];
    let mut name = [0u16; 40];
    for key in 1..=ENTRIES {
        let len = 4 + rng.below(37) as usize;
        for c in &mut name[..len] {
            *c = 97 + rng.below(26) as u16;
        }
        // About as deep as a real drive, where a path has 150 characters.
        let parent = match rng.below(50) {
            0 => 0,
            _ => folders[rng.below(1 + folders.len() as u64 / 4) as usize],
        };
        let modified = 134_000_000_000_000_000 + rng.below(1 << 50) as i64;
        if rng.below(7) == 0 {
            b.push_dir(key, parent, &name[..len], modified, NodeFlags::empty());
            folders.push(key);
            continue;
        }
        let allocated = 4096 * rng.below(64);
        let sizes = Sizes {
            allocated,
            logical: allocated,
        };
        b.push_file(
            parent,
            &name[..len],
            sizes,
            modified,
            NodeFlags::empty(),
            None,
        );
    }
    b.build()
}

fn words() -> Words {
    let w = |s: &str| s.to_string();
    Words {
        path: w("Path"),
        kind: w("Kind"),
        level: w("Level"),
        allocated: w("Allocated Size (bytes)"),
        logical: w("Logical Size (bytes)"),
        files: w("Files"),
        modified: w("Modified (local time)"),
        notes: w("Notes"),
        state: w("State"),
        change: w("Change"),
        now: w("Now"),
        before: w("Before"),
        not_compared: w("Not compared"),
        extension: w("Extension"),
        folder: w("Folder"),
        file: w("File"),
        further_link: w("Further hard link"),
        no_access: w("No access"),
        link: w("Link"),
        cloud: w("Cloud"),
        compressed: w("Compressed"),
        changed: w("Changed"),
        new: w("New"),
        new_or_was_small: w("New or small"),
        gone: w("Gone"),
        link_moved: w("Link moved"),
        is_not_compared: w("Not compared"),
        smaller_changes: w("Smaller changes"),
        no_extension: w("(none)"),
        smaller_entry: w("1 smaller entry"),
        smaller_entries: w("{n} smaller entries"),
        kinds: std::array::from_fn(|_| w("Kind")),
    }
}

/// Runs `f` and says how long it took, and how much memory at most.
fn timed<T>(what: &str, target: f64, f: impl FnOnce() -> T) -> T {
    let before = CURRENT.load(Relaxed);
    PEAK.store(before, Relaxed);
    let t = Instant::now();
    let r = f();
    let took = t.elapsed().as_secs_f64();
    let mb = PEAK.load(Relaxed).saturating_sub(before) as f64 / 1e6;
    let mark = match took < target && mb < 30.0 {
        true => "ok",
        false => "TOO MUCH",
    };
    println!("  {what:<26} {took:>7.3} s (target {target} s), {mb:>5.1} MB (target 30 MB)  {mark}");
    r
}

#[cfg(windows)]
fn scanned(root: &str) -> Tree {
    use space_hunter_core::scan::{ScanOptions, ScanProgress, scan};
    let volumes = space_hunter_core::volume::list_volumes();
    let volume = volumes.into_iter().find(|v| v.root.starts_with(root));
    let volume = volume.expect("no such Volume");
    let (options, progress) = (ScanOptions::default(), ScanProgress::default());
    let result = scan(&volume, &options, &progress, &CancelToken::default());
    result.expect("no Scan").tree
}

#[cfg(not(windows))]
fn scanned(_: &str) -> Tree {
    panic!("only on Windows")
}

fn main() {
    let root = std::env::args().skip(1).find(|a| a.ends_with(':'));
    let (tree, target) = match &root {
        Some(root) => (scanned(root), 5.0),
        None => (volume(), 10.0),
    };
    println!("{} entries", tree.len());
    let (words, no) = (words(), CancelToken::default());
    let table =
        |which, levels, most| FolderTable::new(&tree, tree.root(), which, levels, most, &words);
    let style = CsvStyle {
        separator: Separator::Comma,
        utc_offset: |_| 60,
    };
    let path = std::env::temp_dir().join(format!("space-hunter-bench-{}", std::process::id()));
    let file = || BufWriter::new(File::create(&path).expect("no file"));

    let all = table(Which::FoldersAndFiles, None, None);
    let rows = timed("counting all rows", 1.0, || all.count(&no).unwrap());
    let progress = ExportProgress::default();
    let written = timed("everything as CSV", target, || {
        write_csv(&all, &style, &mut file(), &progress, &no).unwrap()
    });
    assert_eq!(written, rows);
    let bytes = std::fs::metadata(&path).unwrap().len();
    println!("  {rows} rows, {:.0} MB", bytes as f64 / 1e6);
    let folders = table(Which::Folders, Some(3), None);
    timed("folders, 3 levels", 1.0, || {
        write_csv(&folders, &style, &mut file(), &progress, &no).unwrap()
    });
    let largest = table(Which::FoldersAndFiles, None, Some(HTML_ROWS));
    let head = PageHead {
        title: "C:".into(),
        facts: Vec::new(),
        notes: Vec::new(),
        cut_off: "There are more.".into(),
    };
    timed("a page of the largest", 0.5, || {
        write_html(&largest, &head, |_| 60, &mut file(), &progress, &no).unwrap()
    });

    let cancel = CancelToken::default();
    let late = std::thread::scope(|s| {
        let writer = s.spawn(|| {
            let stopped = write_csv(&all, &style, &mut file(), &progress, &cancel);
            // A small Volume may be done before.
            assert!(matches!(stopped, Err(ExportError::Cancelled) | Ok(_)));
            Instant::now()
        });
        std::thread::sleep(Duration::from_millis(100));
        let asked = Instant::now();
        cancel.cancel();
        writer.join().unwrap().saturating_duration_since(asked)
    });
    println!("  stops within {late:.1?} (target 200 ms)");
    std::fs::remove_file(&path).expect("the file is still there");
}
