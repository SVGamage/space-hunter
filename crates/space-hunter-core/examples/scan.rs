//! Scans a Volume and prints timings and the largest folders.
//! Usage: `cargo run --release -p space-hunter-core --example scan -- C: [--walk|--mft]`

#[cfg(not(windows))]
fn main() {
    eprintln!("scan example requires Windows");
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
fn human(bytes: u64) -> String {
    const UNITS: [&str; 6] = ["B", "KiB", "MiB", "GiB", "TiB", "PiB"];
    let mut v = bytes as f64;
    let mut u = 0;
    while v >= 1024.0 && u < UNITS.len() - 1 {
        v /= 1024.0;
        u += 1;
    }
    if u == 0 {
        format!("{bytes} B")
    } else {
        format!("{v:.1} {}", UNITS[u])
    }
}

#[cfg(windows)]
fn run() -> Result<(), String> {
    use space_hunter_core::scan::{CancelToken, ScanMethod, ScanOptions, ScanProgress, scan};
    use space_hunter_core::tree::NodeKind;
    use space_hunter_core::volume::list_volumes;
    use std::cmp::Reverse;
    use std::collections::BinaryHeap;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::time::Duration;

    let mut target = None;
    let mut options = ScanOptions::default();
    for a in std::env::args().skip(1) {
        match a.as_str() {
            "--walk" => options.force_method = Some(ScanMethod::Walk),
            "--mft" => options.force_method = Some(ScanMethod::Mft),
            _ => target = Some(a),
        }
    }
    let target = target.ok_or("usage: scan <volume, e.g. C:> [--walk|--mft]")?;
    let letter = target
        .chars()
        .next()
        .filter(char::is_ascii_alphabetic)
        .ok_or("volume must look like C: or C:\\")?
        .to_ascii_uppercase();
    let volume = list_volumes()
        .into_iter()
        .find(|v| v.root.starts_with(letter))
        .ok_or(format!("volume {letter}: not found"))?;

    let progress = ScanProgress::default();
    let cancel = CancelToken::default();
    let done = AtomicBool::new(false);
    let result = std::thread::scope(|s| {
        s.spawn(|| {
            while !done.load(Ordering::Relaxed) {
                std::thread::sleep(Duration::from_millis(250));
                eprintln!(
                    "scanning... {} entries, {}",
                    progress.entries(),
                    human(progress.bytes())
                );
            }
        });
        let r = scan(&volume, &options, &progress, &cancel);
        done.store(true, Ordering::Relaxed);
        r
    })
    .map_err(|e| e.to_string())?;

    let tree = &result.tree;
    let n = tree.len();
    let secs = result.elapsed.as_secs_f64();
    let name_bytes = tree.name_pool_units() * 2;
    let root = tree.sizes(tree.root());
    println!("method: {:?}", result.method);
    if let Some(why) = &result.fallback {
        println!("fell back to Walk Scan: {why}");
    }
    println!("elapsed: {:.2?}", result.elapsed);
    println!("entries: {n}");
    println!("entries/s: {:.0}", n as f64 / secs.max(1e-9));
    println!(
        "root allocated: {} ({} B), logical: {} ({} B)",
        human(root.allocated),
        root.allocated,
        human(root.logical),
        root.logical
    );
    println!(
        "unaccounted: {} ({} B)",
        human(result.unaccounted),
        result.unaccounted
    );
    let b = &result.breakdown;
    for p in &b.parts {
        println!("  {:?}: {:?} {}", p.kind, p.sureness, human(p.bytes));
    }
    let sign = if b.rest < 0 { "-" } else { "" };
    let share = 100.0 * b.rest as f64 / volume.used_bytes().max(1) as f64;
    println!(
        "  not explained: {sign}{} ({share:.2}% of used)",
        human(b.rest.unsigned_abs())
    );
    println!("  {:?}", b.notes);
    println!(
        "bytes/entry: {:.1} (nodes {} B + names {} B)",
        (space_hunter_core::tree::Tree::NODE_SIZE * n + name_bytes) as f64 / n.max(1) as f64,
        space_hunter_core::tree::Tree::NODE_SIZE,
        name_bytes
    );

    // 20 largest folders by allocated size: bounded min-heap.
    let mut heap = BinaryHeap::new();
    let mut stack = vec![tree.root()];
    while let Some(id) = stack.pop() {
        for c in tree.children(id) {
            if tree.kind(c) != NodeKind::Dir {
                continue;
            }
            stack.push(c);
            let a = tree.sizes(c).allocated;
            if heap.len() < 20 {
                heap.push(Reverse((a, c)));
            } else if heap.peek().is_some_and(|Reverse((m, _))| a > *m) {
                heap.pop();
                heap.push(Reverse((a, c)));
            }
        }
    }
    let mut top: Vec<_> = heap.into_iter().map(|Reverse(x)| x).collect();
    top.sort_by_key(|&(a, id)| (Reverse(a), id));
    println!("20 largest folders (allocated):");
    for (a, id) in top {
        let path = String::from_utf16_lossy(&tree.path_utf16(id));
        println!("  {:>10}  {a:>16} B  {path}", human(a));
    }
    Ok(())
}
