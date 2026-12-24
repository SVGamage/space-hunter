//! Scans a Volume, shows what grew since the newest Snapshot in a folder, and
//! saves one there. Without `--dir` it only measures.
//!
//! Usage: `cargo run --release -p space-hunter-core --example snapshot -- C:
//! [--dir <folder>] [--walk|--mft]`

#[cfg(not(windows))]
fn main() {
    eprintln!("snapshot example requires Windows");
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
fn signed(change: i64) -> String {
    use space_hunter_core::view::format::size;
    let sign = if change < 0 { "-" } else { "+" };
    format!("{sign}{}", size(change.unsigned_abs()))
}

#[cfg(windows)]
fn run() -> Result<(), Box<dyn std::error::Error>> {
    use space_hunter_core::scan::{CancelToken, ScanMethod, ScanOptions, ScanProgress, scan};
    use space_hunter_core::snapshot::{
        ChangeId, ChangeState, Snapshot, SnapshotInfo, Store, compare,
    };
    use space_hunter_core::system::now_filetime;
    use space_hunter_core::view::format::{date, display_name, size};
    use space_hunter_core::volume::list_volumes;
    use std::time::Instant;

    let (mut target, mut dir) = (None, None);
    let mut options = ScanOptions::default();
    let mut args = std::env::args().skip(1);
    while let Some(a) = args.next() {
        match a.as_str() {
            "--walk" => options.force_method = Some(ScanMethod::Walk),
            "--mft" => options.force_method = Some(ScanMethod::Mft),
            "--dir" => dir = Some(args.next().ok_or("--dir needs a folder")?),
            _ => target = Some(a.to_ascii_uppercase()),
        }
    }
    let target = target.ok_or("usage: snapshot <volume, e.g. C:> [--dir <folder>]")?;
    let volume = list_volumes()
        .into_iter()
        .find(|v| v.root.starts_with(target.trim_end_matches('\\')))
        .ok_or(format!("volume {target}: not found"))?;

    let cancel = CancelToken::default();
    let result = scan(&volume, &options, &ScanProgress::default(), &cancel)?;
    let info = SnapshotInfo::of(&volume, &result, now_filetime())
        .ok_or("the volume has no serial number")?;
    println!(
        "{:?} Scan: {:.2?}, {} entries, {}",
        result.method,
        result.elapsed,
        result.tree.len(),
        size(info.allocated)
    );

    let t = Instant::now();
    let snapshot = Snapshot::of(&result.tree, info);
    let made = t.elapsed();
    let t = Instant::now();
    let mut packed = Vec::new();
    snapshot.write(&mut packed)?;
    println!(
        "Snapshot: {} entries, made in {made:.2?}, packed in {:.2?} to {}",
        snapshot.len(),
        t.elapsed(),
        size(packed.len() as u64)
    );
    let t = Instant::now();
    let back = Snapshot::read(&packed)?;
    println!("read back in {:.2?}", t.elapsed());
    assert!(back == snapshot, "read back something else");
    drop((back, packed));

    let Some(dir) = dir else {
        return Ok(());
    };
    let store = Store::new(dir);
    let mut list = store.list()?;
    list.retain(|s| s.info.volume == snapshot.info.volume);
    if let Some(saved) = list.first() {
        let before = store.load(saved)?;
        let t = Instant::now();
        let c = compare(&before, &result.tree, &cancel).ok_or("cancelled")?;
        let took = t.elapsed();
        let root = c.get(c.root());
        println!(
            "since {} UTC ({:?} Scan): {}, {} not compared; {} changes listed, compared in {took:.2?}",
            date(before.info.taken, 0),
            before.info.method,
            signed(root.change),
            size(root.not_compared),
            c.len() - 1
        );
        println!(
            "used space: {}, Unaccounted Space: {}",
            signed(snapshot.info.used_bytes as i64 - before.info.used_bytes as i64),
            signed(snapshot.info.unaccounted as i64 - before.info.unaccounted as i64)
        );

        // Entries that explain their change themselves, with their paths.
        let mut last: Vec<(i64, ChangeState, String)> = Vec::new();
        let mut moved = (0usize, 0i64);
        let mut open: Vec<(ChangeId, String)> = vec![(c.root(), String::new())];
        while let Some((id, path)) = open.pop() {
            let path = format!("{path}{}", display_name(c.name(id)));
            let change = c.get(id);
            if change.state == ChangeState::LinkMoved {
                moved = (moved.0 + 1, moved.1 + change.change);
            }
            let own = if change.node.is_some() && c.children(id).len() > 0 {
                c.rest(id)
            } else {
                change.change
            };
            last.push((own, change.state, path.clone()));
            open.extend(c.children(id).map(|n| (n, format!("{path}\\"))));
        }
        println!(
            "links that moved: {}, together {}",
            moved.0,
            signed(moved.1)
        );
        last.sort_by_key(|l| std::cmp::Reverse(l.0.unsigned_abs()));
        for (change, state, path) in last.iter().take(25) {
            println!("  {:>12}  {state:?}  {path}", signed(*change));
        }
    }
    let t = Instant::now();
    store.save(&snapshot)?;
    println!("saved in {:.2?}; there are now:", t.elapsed());
    for s in store.list()? {
        println!("  {} UTC  {}", date(s.info.taken, 0), size(s.bytes));
    }
    Ok(())
}
