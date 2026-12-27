//! Scans a Volume and looks for files that are on it more than once. It only
//! reads, and shows counts and times, but no names unless asked to.
//!
//! Usage: `cargo run --release -p space-hunter-core --example duplicates --
//! C: [--under <folder>] [--min <MiB>] [--names]`

mod common;

#[cfg(not(windows))]
fn main() {
    eprintln!("duplicates example requires Windows");
    std::process::exit(1);
}

#[cfg(windows)]
fn main() {
    if let Err(e) = run() {
        eprintln!("error: {e}");
        std::process::exit(1);
    }
}

#[cfg(windows)]
fn run() -> Result<(), Box<dyn std::error::Error>> {
    use common::human;
    use space_hunter_core::cleanup::{
        Environment, ProtectedPaths, ProtectionIndex, Rules, builtin_categories, find,
    };
    use space_hunter_core::duplicates::{
        OnVolume, Place, SearchOptions, SearchProgress, candidates, search, suggested,
    };
    use space_hunter_core::scan::{CancelToken, ScanOptions, ScanProgress, scan};
    use space_hunter_core::volume::{lanes, list_volumes};
    use std::time::Instant;

    let (mut target, mut under, mut min_size, mut names) = (None, None, 1 << 20, false);
    let mut args = std::env::args().skip(1);
    while let Some(a) = args.next() {
        match a.as_str() {
            "--under" => under = Some(args.next().ok_or("--under needs a folder")?),
            "--min" => {
                let mib: u64 = args.next().ok_or("--min needs a number of MiB")?.parse()?;
                min_size = mib << 20;
            }
            "--names" => names = true,
            _ => target = Some(a.to_ascii_uppercase()),
        }
    }
    let target = target.ok_or("usage: duplicates <volume, e.g. C:> [--under <folder>]")?;
    let volume = list_volumes()
        .into_iter()
        .find(|v| v.root.starts_with(target.trim_end_matches('\\')))
        .ok_or(format!("volume {target}: not found"))?;

    let cancel = CancelToken::default();
    let result = scan(
        &volume,
        &ScanOptions::default(),
        &ScanProgress::default(),
        &cancel,
    )?;
    let tree = &result.tree;
    println!("Scan: {:.2?}, {} entries", result.elapsed, tree.len());

    let mut folder = tree.root();
    if let Some(under) = &under {
        let under = under.replace('/', "\\");
        // With or without the drive.
        let names = under
            .split('\\')
            .filter(|s| !s.is_empty() && !s.contains(':'));
        for name in names {
            folder = tree
                .children(folder)
                .find(|&c| tree.name_lossy(c).eq_ignore_ascii_case(name))
                .ok_or(format!("{name}: not found"))?;
        }
    }

    let env = Environment::detect(&volume.root);
    let protection = ProtectionIndex::new(&ProtectedPaths::builtin(&env));
    let rules = Rules {
        categories: builtin_categories(),
        custom: &[],
    };
    let findings = find(tree, &rules, &protection, &env);
    let options = SearchOptions {
        under: folder,
        min_size,
    };
    let t = Instant::now();
    let files = candidates(tree, &env, &protection, &findings, &options);
    println!(
        "{} files share their size, {} at most to read, picked in {:.2?}",
        files.files(),
        human(files.bytes()),
        t.elapsed()
    );
    for place in Place::ALL {
        let left_out = files.left_out(place);
        if left_out.folders > 0 {
            let (n, size) = (left_out.folders, human(left_out.allocated));
            println!("  left out as {place:?}: {n} folders, {size}");
        }
    }

    let (t, progress) = (Instant::now(), SearchProgress::default());
    let contents = OnVolume::new()?;
    let lanes = lanes(&volume);
    let found = search(tree, files, &contents, lanes, &progress, &cancel).ok_or("cancelled")?;
    let gain: u64 = found.groups().map(|g| found.gain(g)).sum();
    println!(
        "{} groups, at least {} to gain, {} at a time in {:.2?}",
        found.groups().len(),
        human(gain),
        lanes,
        t.elapsed()
    );
    for (why, files) in found.unread() {
        println!("  not read, {why:?}: {files}");
    }
    if names {
        for g in found.groups() {
            let (keep, why) = suggested(&found, tree, g);
            println!("{} each:", human(found.logical(g)));
            for c in found.copies(g) {
                let path = String::from_utf16_lossy(&tree.path_utf16(c.node));
                let note = if c.node == keep {
                    format!("  (keep: {why:?})")
                } else {
                    String::new()
                };
                println!("    {path}{note}");
            }
        }
    }
    Ok(())
}
