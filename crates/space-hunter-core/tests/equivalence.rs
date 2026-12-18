//! MFT Scan vs Walk Scan on a real NTFS fixture disk.
//!
//! Needs `cargo xtask fixtures create` first (elevated), which prints
//! `SPACE_HUNTER_FIXTURE=<letter>:`; export that variable, then run
//! `cargo test -p space-hunter-core --test equivalence -- --ignored`.
#![cfg(windows)]

use std::collections::BTreeMap;
use std::path::Path;

use space_hunter_core::scan::{CancelToken, ScanProgress, mft_scan, walk_scan};
use space_hunter_core::tree::{NodeFlags, NodeId, NodeKind, Tree};
use space_hunter_core::volume::{VolumeInfo, list_volumes};

/// Mirrors `FRAGMENT_COUNT` / `FRAGMENT_CHUNK` in xtask/src/fixtures.rs.
const FRAGMENT_BYTES: u64 = 2000 * 4096;

fn fixture_letter() -> String {
    std::env::var("SPACE_HUNTER_FIXTURE")
        .expect("SPACE_HUNTER_FIXTURE not set (run `cargo xtask fixtures create`)")
}

fn fixture_volume() -> VolumeInfo {
    let letter = fixture_letter();
    list_volumes()
        .into_iter()
        .find(|v| {
            v.root
                .to_ascii_uppercase()
                .starts_with(&letter.to_ascii_uppercase())
        })
        .unwrap_or_else(|| panic!("no volume for {letter}"))
}

/// Writes dirty NTFS metadata so raw MFT reads see everything.
fn flush_volume(root: &str) {
    use std::fs::OpenOptions;
    use std::os::windows::fs::OpenOptionsExt;
    let device = format!(r"\\.\{}", root.trim_end_matches('\\'));
    let f = OpenOptions::new()
        .read(true)
        .write(true)
        .share_mode(3)
        .open(device)
        .expect("open volume");
    f.sync_all().expect("flush volume");
}

fn scan_both() -> (VolumeInfo, Tree, Tree) {
    let vol = fixture_volume();
    flush_volume(&vol.root);
    let walk = walk_scan(
        Path::new(&vol.root),
        &ScanProgress::default(),
        &CancelToken::default(),
    )
    .expect("walk scan");
    let mft = mft_scan(&vol, &ScanProgress::default(), &CancelToken::default()).expect("mft scan");
    (vol, walk, mft)
}

fn ignored(name: &str, depth: usize) -> bool {
    name.starts_with('$') || (depth == 0 && name.eq_ignore_ascii_case("System Volume Information"))
}

#[derive(Debug, PartialEq, Eq)]
struct Entry {
    kind: &'static str,
    flags: NodeFlags,
    logical: u64,
    allocated: u64,
    extra_link: bool,
}

/// Path -> entry for everything except ignored names. Folder sizes are left
/// out (they depend on which hard link is the counted one).
fn collect(t: &Tree, id: NodeId, prefix: &str, depth: usize, out: &mut BTreeMap<String, Entry>) {
    for c in t.children(id) {
        let name = t.name_lossy(c);
        if ignored(&name, depth) {
            continue;
        }
        let path = format!("{prefix}\\{name}");
        let is_file = t.kind(c) == NodeKind::File;
        let s = t.sizes(c);
        out.insert(
            path.clone(),
            Entry {
                kind: if is_file { "file" } else { "dir" },
                flags: t.flags(c) - NodeFlags::EXTRA_LINK,
                logical: if is_file { s.logical } else { 0 },
                allocated: if is_file { s.allocated } else { 0 },
                extra_link: t.flags(c).contains(NodeFlags::EXTRA_LINK),
            },
        );
        collect(t, c, &path, depth + 1, out);
    }
}

/// Root totals without the ignored top-level entries.
fn root_totals(t: &Tree) -> (u64, u64) {
    let r = t.root();
    let mut a = t.sizes(r).allocated;
    let mut l = t.sizes(r).logical;
    for c in t.children(r) {
        if ignored(&t.name_lossy(c), 0) {
            a -= t.sizes(c).allocated;
            l -= t.sizes(c).logical;
        }
    }
    (a, l)
}

#[test]
#[ignore = "needs the NTFS fixture disk (cargo xtask fixtures create)"]
fn mft_and_walk_agree() {
    let (_vol, walk, mft) = scan_both();
    let (mut w, mut m) = (BTreeMap::new(), BTreeMap::new());
    collect(&walk, walk.root(), "", 0, &mut w);
    collect(&mft, mft.root(), "", 0, &mut m);

    let mut diffs: Vec<String> = Vec::new();
    for (p, we) in &w {
        match m.get(p) {
            None => diffs.push(format!("only in Walk: {p}")),
            Some(me) if me != we => diffs.push(format!("{p}: walk={we:?} mft={me:?}")),
            _ => {}
        }
    }
    for p in m.keys().filter(|p| !w.contains_key(*p)) {
        diffs.push(format!("only in MFT: {p}"));
    }
    // Which link carries EXTRA_LINK may differ, but the count per file must not.
    let links = |e: &BTreeMap<String, Entry>| e.values().filter(|x| x.extra_link).count();
    if links(&w) != links(&m) {
        diffs.push(format!(
            "EXTRA_LINK count: walk={} mft={}",
            links(&w),
            links(&m)
        ));
    }
    if root_totals(&walk) != root_totals(&mft) {
        diffs.push(format!(
            "root (allocated, logical): walk={:?} mft={:?}",
            root_totals(&walk),
            root_totals(&mft)
        ));
    }
    assert!(
        diffs.is_empty(),
        "{} differences (first 20):\n{}",
        diffs.len(),
        diffs
            .iter()
            .take(20)
            .cloned()
            .collect::<Vec<_>>()
            .join("\n")
    );
    assert!(
        w.len() > 5000,
        "fixture looks too small: {} entries",
        w.len()
    );
}

fn find(t: &Tree, from: NodeId, path: &[&str]) -> NodeId {
    let mut cur = from;
    for seg in path {
        cur = t
            .children(cur)
            .find(|&c| t.name_lossy(c).eq_ignore_ascii_case(seg))
            .unwrap_or_else(|| panic!("missing {seg} in {path:?}"));
    }
    cur
}

#[test]
#[ignore = "needs the NTFS fixture disk (cargo xtask fixtures create)"]
fn fixture_expectations() {
    let (_vol, _walk, t) = scan_both();
    let r = t.root();

    let tiny = find(&t, r, &["tiny.txt"]);
    assert_eq!(t.sizes(tiny).logical, 40);
    assert_eq!(
        t.sizes(tiny).allocated,
        40,
        "resident: logical rounded up to 8"
    );

    let big = find(&t, r, &["big.bin"]);
    assert_eq!(t.sizes(big).logical, 8 << 20);

    let comp = find(&t, r, &["compressed.bin"]);
    assert!(t.flags(comp).contains(NodeFlags::COMPRESSED));
    assert_eq!(t.sizes(comp).logical, 4 << 20);
    assert!(t.sizes(comp).allocated < t.sizes(comp).logical);

    let sp = find(&t, r, &["sparse.bin"]);
    assert!(t.flags(sp).contains(NodeFlags::SPARSE));
    assert_eq!(t.sizes(sp).logical, 1 << 30);
    assert!(t.sizes(sp).allocated <= 64 * 1024);

    let frag = find(&t, r, &["fragmented.bin"]);
    assert_eq!(t.sizes(frag).logical, FRAGMENT_BYTES);
    assert!(t.sizes(frag).allocated >= FRAGMENT_BYTES);

    let links = find(&t, r, &["links"]);
    let h1 = find(&t, links, &["h1"]);
    let h2 = find(&t, links, &["h2"]);
    let extra = [h1, h2]
        .iter()
        .filter(|&&n| t.flags(n).contains(NodeFlags::EXTRA_LINK))
        .count();
    assert_eq!(extra, 1, "exactly one of h1/h2 is the extra link");

    let junction = find(&t, r, &["junction"]);
    assert!(t.flags(junction).contains(NodeFlags::REPARSE));
    assert_eq!(t.sizes(junction).logical, 0);
    assert_eq!(t.sizes(junction).allocated, 0);

    let mut segs: Vec<String> = (0..9)
        .map(|i| format!("level{i:02}_{}", "x".repeat(40)))
        .collect();
    segs.push("leaf.txt".into());
    assert!(segs.iter().map(|s| s.len() + 1).sum::<usize>() > 300);
    let refs: Vec<&str> = segs.iter().map(String::as_str).collect();
    find(&t, find(&t, r, &["deep"]), &refs);

    find(&t, r, &["📦.txt"]);
    assert_eq!(t.children(find(&t, r, &["many"])).len(), 5000);
}
