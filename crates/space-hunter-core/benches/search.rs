//! Times searches in trees of 2 and 10 million entries against the targets
//! of the Find plan, and how long picking files takes that could be
//! Duplicates. Run: `cargo bench -p space-hunter-core --bench search`,
//! with `-- 2` for the smaller tree only.

use std::time::Instant;

use space_hunter_core::cleanup::{Environment, ProtectedPaths, ProtectionIndex};
use space_hunter_core::duplicates::{SearchOptions, candidates};
use space_hunter_core::scan::CancelToken;
use space_hunter_core::search::{Changed, LIMIT, Query, Text, What, search};
use space_hunter_core::tree::{NodeFlags, Sizes, Tree, TreeBuilder};
use space_hunter_core::view::rows::SortKey;

struct Rng(u64);

impl Rng {
    fn below(&mut self, n: u64) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0 % n
    }
}

const EXTENSIONS: [&str; 8] = [
    ".js", ".dll", ".mp4", ".jpg", ".json", ".iso", ".zip", ".pdb",
];

/// One entry in seven is a folder; names have about 18 units.
fn made_up(entries: u64) -> Tree {
    let mut rng = Rng(0x9E37_79B9_7F4A_7C15);
    let utf16 = |s: &str| -> Vec<u16> { s.encode_utf16().collect() };
    let mut b =
        TreeBuilder::with_capacity(0, &utf16("C:"), entries as usize, entries as usize * 19);
    let folders = entries / 7;
    for i in 1..=folders {
        let parent = rng.below(i.min(1 + i / 4));
        let name = utf16(&format!("folder {i:08} x"));
        b.push_dir(i, parent, &name, 1, NodeFlags::empty());
    }
    for _ in folders..entries {
        let allocated = 4096 << (rng.below(4) + rng.below(12) / 2 + rng.below(12) / 2);
        let sizes = Sizes {
            allocated,
            logical: allocated - 7,
        };
        let ext = EXTENSIONS[rng.below(8) as usize];
        let name = utf16(&format!("some {:08x}{ext}", rng.below(1 << 32)));
        let parent = rng.below(folders + 1);
        let modified = 1 + rng.below(1000) as i64;
        b.push_file(parent, &name, sizes, modified, NodeFlags::empty(), None);
    }
    b.build()
}

fn main() {
    let only: Option<u64> = std::env::args().find_map(|a| a.parse().ok());
    for (millions, target_ms) in [(2, 100.0), (10, 400.0)] {
        if only.is_none_or(|m| m == millions) {
            run(millions, target_ms);
        }
    }
}

fn run(millions: u64, target_ms: f64) {
    let tree = made_up(millions * 1_000_000);
    let nothing = ProtectionIndex::new(&ProtectedPaths::default());
    let ask = |text: &str, what| Query {
        text: Text::new(text),
        what,
        kind: None,
        at_least: 0,
        changed: Changed::Any,
        under: tree.root(),
    };
    let all = What::FilesAndFolders;
    let (size, name) = ((SortKey::Allocated, true), (SortKey::Name, false));
    let mut old = ask("", What::Files);
    (old.at_least, old.changed) = (1 << 20, Changed::NotSince(500));
    let searches = [
        ("one letter", ask("7", all), size, target_ms),
        ("three letters", ask("abc", all), size, target_ms),
        ("*.iso", ask("*.iso", all), size, target_ms),
        ("eight stars", ask("*s*o*m*e*1*2*3*.", all), size, target_ms),
        ("largest files", ask("", What::Files), size, target_ms),
        ("size and age", old, size, target_ms),
        (
            "empty folders",
            ask("", What::EmptyFolders),
            name,
            target_ms,
        ),
        ("everything, by name", ask("", all), name, f64::MAX),
    ];
    println!("{millions} million entries");
    for (what, query, order, target) in searches {
        // The best of five, so that other programs matter less.
        let mut best = f64::MAX;
        let mut count = 0;
        for _ in 0..5 {
            let t = Instant::now();
            let cancel = CancelToken::default();
            let found = search(&tree, &query, order, LIMIT, Some(&nothing), &cancel).unwrap();
            best = best.min(t.elapsed().as_secs_f64() * 1000.0);
            count = found.count;
        }
        let mark = match best < target {
            _ if target == f64::MAX => String::new(),
            true => format!("(target {target} ms)  ok"),
            false => format!("(target {target} ms)  TOO SLOW"),
        };
        println!("  {what:<22} {count:>9} found {best:>8.1} ms  {mark}");
    }
    let options = SearchOptions {
        under: tree.root(),
        min_size: 64 << 10,
    };
    let (mut best, mut count) = (f64::MAX, 0);
    for _ in 0..5 {
        let t = Instant::now();
        let files = candidates(&tree, &Environment::default(), &nothing, &[], &options);
        best = best.min(t.elapsed().as_secs_f64() * 1000.0);
        count = files.files();
    }
    println!("  could be Duplicates    {count:>9} found {best:>8.1} ms");
}
