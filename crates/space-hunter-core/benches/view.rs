//! Times what the app does with a 2M-entry tree against Plan 4's targets.
//! Run: `cargo bench -p space-hunter-core --bench view`.

use std::time::Instant;

use space_hunter_core::cleanup::{
    Basket, Category, Environment, Filter, Finding, FoundTarget, ProtectedPaths, ProtectionIndex,
    RiskLevel, Rules, Scope, Source, Sources, UserProfile, builtin_categories, find,
};
use space_hunter_core::scan::CancelToken;
use space_hunter_core::tree::{NodeFlags, Sizes, Tree, TreeBuilder};
use space_hunter_core::view::folder_map::{self, Picture};
use space_hunter_core::view::kinds::{MainKinds, by_kind};
use space_hunter_core::view::paint::{COLOURS, paint};
use space_hunter_core::view::rows::{Rows, SortKey};
use space_hunter_core::view::treemap::layout;

struct Rng(u64);

impl Rng {
    fn below(&mut self, n: u64) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0 % n
    }
}

const EXTENSIONS: [&str; 12] = [
    ".js", ".dll", ".mp4", ".jpg", ".json", ".txt", ".zip", ".pdb", ".rs", ".ts", "", ".qqq",
];

fn utf16(s: &str) -> Vec<u16> {
    s.encode_utf16().collect()
}

/// One entry in ten is a folder, somewhere below the earlier ones. Sizes are
/// spread as on a real disk: many small files, few large ones.
fn mixed(entries: u64) -> Tree {
    let mut rng = Rng(0x9E37_79B9_7F4A_7C15);
    let mut b = TreeBuilder::new(0, &utf16("C:"));
    let folders = entries / 10;
    for i in 1..=folders {
        let parent = rng.below(i.min(1 + i / 4));
        b.push_dir(
            i,
            parent,
            &utf16(&format!("folder{i}")),
            1,
            NodeFlags::empty(),
        );
    }
    for i in folders..entries {
        let ext = EXTENSIONS[rng.below(12) as usize];
        let allocated = 4096 << (rng.below(4) + rng.below(12) / 2 + rng.below(12) / 2);
        let sizes = Sizes {
            allocated,
            logical: allocated - 7,
        };
        let name = utf16(&format!("some file {i}{ext}"));
        let parent = rng.below(folders + 1);
        b.push_file(parent, &name, sizes, i as i64, NodeFlags::empty(), None);
    }
    b.build()
}

/// One folder with everything in it.
fn flat(entries: u64) -> Tree {
    let mut b = TreeBuilder::new(0, &utf16("C:"));
    b.push_dir(1, 0, &utf16("huge"), 1, NodeFlags::empty());
    for i in 0..entries {
        let sizes = Sizes {
            allocated: i,
            logical: i,
        };
        let name = utf16(&i.to_string());
        b.push_file(1, &name, sizes, 1, NodeFlags::empty(), None);
    }
    b.build()
}

/// The best of five, so that other programs matter less.
fn time<T>(what: &str, target_ms: f64, mut f: impl FnMut() -> T) -> T {
    let mut best = f64::MAX;
    let mut last = None;
    for _ in 0..5 {
        let t = Instant::now();
        let r = f();
        best = best.min(t.elapsed().as_secs_f64() * 1000.0);
        last = Some(r);
    }
    let mark = if best < target_ms { "ok" } else { "TOO SLOW" };
    println!("{what:<38} {best:>8.2} ms  (target {target_ms} ms)  {mark}");
    last.unwrap()
}

fn main() {
    let huge = flat(1_000_000);
    let rows = Rows::new(&huge, huge.root());
    time("open a folder with 1M children", 16.0, || {
        let mut r = rows.clone();
        r.toggle(&huge, 0);
        r
    });
    let mut open = rows.clone();
    open.toggle(&huge, 0);
    time("sort 1M rows by name (in a job)", 1000.0, || {
        let mut r = open.clone();
        r.sort(&huge, SortKey::Name, false);
        r
    });
    let cancel = CancelToken::default();
    let picture = Picture {
        width: 3840,
        height: 2160,
        scale: 1.0,
        heading: 24,
    };
    let kinds = MainKinds::new(&huge);
    let folder = huge.children(huge.root()).next().unwrap();
    time("folder map, 1M files in one folder", 16.0, || {
        folder_map::layout(&huge, &kinds, folder, picture, &cancel)
    });
    drop(huge);

    let tree = mixed(2_000_000);
    time("kinds of 2M entries", 300.0, || by_kind(&tree, tree.root()));
    let kinds = time("main kinds of 2M entries", 100.0, || MainKinds::new(&tree));
    let map = time("folder map, 3840 x 2160", 16.0, || {
        folder_map::layout(&tree, &kinds, tree.root(), picture, &cancel).unwrap()
    });
    let cells: usize = map.groups.iter().map(|g| g.cells.len()).sum();
    println!("  {} groups, {cells} cells", map.groups.len());
    let map = time("treemap layout, 3840 x 2160", 50.0, || {
        layout(&tree, tree.root(), 3840, 2160, 20, &cancel).unwrap()
    });
    println!("  {} cells", map.cells.len());
    let palette = [[90, 140, 200]; COLOURS];
    time("treemap picture, 3840 x 2160", 50.0, || {
        paint(&map, &tree, &palette, 1, &cancel)
    });
    categories(&tree);
    basket();
}

/// The table as it was in 0.4.0, and as it is.
fn categories(tree: &Tree) {
    let env = Environment {
        volume_root: utf16("C:"),
        windir: Some(utf16(r"C:\Windows")),
        program_data: Some(utf16(r"C:\ProgramData")),
        users: ["a", "b", "c"]
            .map(|n| UserProfile {
                sid: n.into(),
                path: utf16(&format!(r"C:\Users\{n}")),
            })
            .into(),
        ..Environment::default()
    };
    let index = ProtectionIndex::new(&ProtectedPaths::builtin(&env));
    let old_dev = [
        "node_modules",
        "cargo_target",
        "npm_cache",
        "pnpm_store",
        "yarn_cache",
        "pip_cache",
        "nuget_cache",
        "gradle_cache",
    ];
    let old = |c: &&Category| match c.id.split_once('.') {
        Some(("dev", rest)) => old_dev.contains(&rest),
        Some((group, _)) => matches!(group, "windows" | "browser"),
        None => false,
    };
    let before: Vec<Category> = builtin_categories().iter().filter(old).cloned().collect();
    for table in [&before[..], builtin_categories()] {
        let what = format!("find with {} Categories", table.len());
        let rules = Rules {
            categories: table,
            custom: &[],
        };
        time(&what, 1000.0, || find(tree, &rules, &index, &env));
    }
}

/// 5,000 + 5,000 targets, as on a developer's PC; built after every click.
fn basket() {
    let tree = flat(1);
    let finding = |id: &str, folder: &str| {
        let sizes = Sizes {
            allocated: 1,
            logical: 1,
        };
        let target = |i: u32| FoundTarget {
            node: tree.root(),
            path: utf16(&format!(
                r"C:\Users\someone\source\group{}\project{i}\{folder}",
                i % 50
            )),
            scope: Scope::Whole,
            sizes,
        };
        Finding {
            source: Source::Category(id.into()),
            name: id.into(),
            risk: RiskLevel::Safe,
            targets: (0..5000).map(target).collect(),
            estimate: Some(sizes),
            blocked: 0,
            filter: Filter::default(),
        }
    };
    let findings = [
        finding("dev.node_modules", "node_modules"),
        finding("dev.cargo_target", "target"),
    ];
    let mut basket = Basket::default();
    basket.select_all_safe(&findings);
    let from = Sources {
        tree: &tree,
        findings: &findings,
        tunables: &[],
        protection: &ProtectionIndex::new(&ProtectedPaths::default()),
        volume_root: &utf16("C:"),
        duplicates: None,
    };
    time("Cleanup Plan with 10,000 targets", 16.0, || {
        basket.build(&from)
    });
}
