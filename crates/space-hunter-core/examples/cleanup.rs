//! Lists what a Volume could clean, dry-runs a Cleanup Plan, or runs it.
//! Usage: `cargo run --release -p space-hunter-core --example cleanup -- C: [--list] [--plan safe|safe,review|<id>,…] [--run]`
//!
//! - `--list` (the default) scans and prints each Finding.
//! - `--plan` builds a plan from Risk Levels (`safe`, `review`, `expert`)
//!   and Category ids or Custom Rule names, and prints its summary and
//!   warnings. Nothing is changed.
//! - `--run` also asks for `yes` on stdin, runs the plan and prints the
//!   report and the log path. It refuses non-Safe items unless they are
//!   named by id.

#[cfg(not(windows))]
fn main() {
    eprintln!("cleanup example requires Windows");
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
const USAGE: &str =
    "usage: cleanup <volume, e.g. C:> [--list] [--plan safe|safe,review|<id>,...] [--run]";

/// A Finding's id: the Category id or the Custom Rule name.
#[cfg(windows)]
fn finding_id(f: &space_hunter_core::cleanup::Finding) -> &str {
    use space_hunter_core::cleanup::Source;
    match &f.source {
        Source::Category(id) | Source::CustomRule(id) => id,
        Source::HandPicked | Source::Tunable(_) => "hand-picked",
    }
}

#[cfg(windows)]
fn finding_group(f: &space_hunter_core::cleanup::Finding) -> String {
    use space_hunter_core::cleanup::{Source, builtin_categories};
    match &f.source {
        Source::Category(id) => builtin_categories()
            .iter()
            .find(|c| &c.id == id)
            .map_or_else(|| "?".to_string(), |c| c.group.clone()),
        Source::CustomRule(_) => "Custom".to_string(),
        Source::HandPicked | Source::Tunable(_) => "Hand-picked".to_string(),
    }
}

#[cfg(windows)]
fn describe(w: &space_hunter_core::cleanup::PlanWarning) -> String {
    use space_hunter_core::cleanup::PlanWarning;
    match w {
        PlanWarning::AppRunning { item, exe } => {
            format!("item {item}: {exe} is running; close it first")
        }
        PlanWarning::NeedsElevation { item } => {
            format!("item {item}: needs an elevated (admin) prompt")
        }
        PlanWarning::RecycleOverflow { item, bytes } => format!(
            "item {item}: {} would not fit in the Recycle Bin; it will not run",
            human(*bytes)
        ),
        PlanWarning::RecycleDisabled { item } => {
            format!("item {item}: the Recycle Bin is off on this drive; it will not run")
        }
        PlanWarning::NeedsConfirmation { item } => {
            format!("item {item}: deleted permanently; needs confirmation")
        }
        PlanWarning::NotCancellable { item } => {
            format!("item {item}: cannot be cancelled once started")
        }
        PlanWarning::NeedsRestart { item } => {
            format!("item {item}: takes effect after a restart")
        }
    }
}

#[cfg(windows)]
fn run() -> Result<(), String> {
    use std::io::BufRead;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::time::Duration;

    use space_hunter_core::cleanup::{
        CleanupPlan, CleanupProgress, Disposal, Environment, ItemStatus, PlanContext, Protect,
        ProtectedPaths, ProtectionIndex, RiskLevel, Rules, RunContext, builtin_categories, find,
        recycle_capacity, run_plan,
    };
    use space_hunter_core::config::{LOG_FILE, REVERT_FILE, config_dir, load_config};
    use space_hunter_core::scan::{CancelToken, ScanOptions, ScanProgress, scan};
    use space_hunter_core::system::{is_elevated, running_processes};
    use space_hunter_core::volume::list_volumes;

    let mut target = None;
    let mut spec: Option<String> = None;
    let mut execute = false;
    let mut args = std::env::args().skip(1);
    while let Some(a) = args.next() {
        match a.as_str() {
            "--list" => {}
            "--plan" => spec = Some(args.next().ok_or(USAGE)?),
            "--run" => execute = true,
            s if s.starts_with("--") => return Err(format!("unknown option {s}\n{USAGE}")),
            _ => target = Some(a),
        }
    }
    let target = target.ok_or(USAGE)?;
    if execute && spec.is_none() {
        return Err(format!("--run needs --plan\n{USAGE}"));
    }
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

    // Where things are, the user's config, and what is protected.
    let mut env = Environment::detect(&volume.root);
    let dir = config_dir().map_err(|e| format!("config folder: {e}"))?;
    env.add_app_files(&dir);
    let config = load_config(&dir, &env);
    for p in &config.problems {
        match p.line {
            Some(line) => eprintln!("space-hunter.toml:{line}: {}", p.message),
            None => eprintln!("space-hunter.toml: {}", p.message),
        }
    }
    let mut protected = ProtectedPaths::builtin(&env);
    for p in &config.protect {
        protected.add_resolved(p, Protect::Hard);
    }
    let protection = ProtectionIndex::new(&protected);

    // Scan.
    let progress = ScanProgress::default();
    let cancel = CancelToken::default();
    let done = AtomicBool::new(false);
    let result = std::thread::scope(|s| {
        s.spawn(|| {
            while !done.load(Ordering::Relaxed) {
                std::thread::sleep(Duration::from_millis(500));
                eprintln!(
                    "scanning... {} entries, {}",
                    progress.entries(),
                    human(progress.bytes())
                );
            }
        });
        let r = scan(&volume, &ScanOptions::default(), &progress, &cancel);
        done.store(true, Ordering::Relaxed);
        r
    })
    .map_err(|e| e.to_string())?;
    println!(
        "scanned {} ({:?}): {} entries in {:.2?}",
        volume.root,
        result.method,
        result.tree.len(),
        result.elapsed
    );
    if let Some(why) = &result.fallback {
        println!("fell back to Walk Scan: {why}");
    }

    let rules = Rules {
        categories: builtin_categories(),
        custom: &config.rules,
    };
    let findings = find(&result.tree, &rules, &protection, &env);

    let Some(spec) = spec else {
        println!(
            "{:<12} {:<34} {:<36} {:<7} {:>11} {:>8} {:>8}",
            "group", "id", "name", "risk", "estimate", "targets", "blocked"
        );
        for f in &findings {
            let estimate = f
                .estimate
                .map_or("unknown".to_string(), |s| human(s.allocated));
            println!(
                "{:<12} {:<34} {:<36} {:<7} {:>11} {:>8} {:>8}",
                finding_group(f),
                finding_id(f),
                f.name,
                format!("{:?}", f.risk),
                estimate,
                f.targets.len(),
                f.blocked
            );
        }
        return Ok(());
    };

    // Which findings the spec picks, and whether each was named by id.
    let mut picked: Vec<(usize, bool)> = Vec::new();
    for token in spec.split(',').map(str::trim).filter(|t| !t.is_empty()) {
        let risk = match token.to_ascii_lowercase().as_str() {
            "safe" => Some(RiskLevel::Safe),
            "review" => Some(RiskLevel::Review),
            "expert" => Some(RiskLevel::Expert),
            _ => None,
        };
        let matched: Vec<usize> = match risk {
            Some(r) => (0..findings.len())
                .filter(|&i| findings[i].risk == r)
                .collect(),
            None => {
                let i = findings
                    .iter()
                    .position(|f| finding_id(f).eq_ignore_ascii_case(token))
                    .ok_or(format!("nothing found for `{token}` (see --list)"))?;
                vec![i]
            }
        };
        for i in matched {
            match picked.iter_mut().find(|(p, _)| *p == i) {
                Some(entry) => entry.1 |= risk.is_none(),
                None => picked.push((i, risk.is_none())),
            }
        }
    }
    if execute {
        let refused: Vec<&str> = picked
            .iter()
            .filter(|&&(i, by_id)| findings[i].risk != RiskLevel::Safe && !by_id)
            .map(|&(i, _)| finding_id(&findings[i]))
            .collect();
        if !refused.is_empty() {
            return Err(format!(
                "--run only takes non-Safe items named by id; name these to include them: {}",
                refused.join(",")
            ));
        }
    }

    let mut plan = CleanupPlan::new(&env.volume_root);
    for &(i, by_id) in &picked {
        let f = &findings[i];
        match plan.add_finding(f, None) {
            Ok(item) => {
                // Naming an always-deleted item by id and typing `yes` is
                // the confirmation R18 asks for.
                if execute && by_id && plan.items()[item].needs_confirmation {
                    plan.confirm_permanent(item);
                }
            }
            Err(e) => eprintln!("skipped {}: {e:?}", finding_id(f)),
        }
    }
    if plan.items().is_empty() {
        println!("the plan is empty");
        return Ok(());
    }

    let ctx = PlanContext {
        elevated: is_elevated(),
        running: running_processes(),
        recycle: recycle_capacity(&volume),
    };
    let summary = plan.summary(&ctx);
    println!("plan for {}:", volume.root);
    for (i, it) in plan.items().iter().enumerate() {
        let how = match it.disposal {
            Disposal::Delete => "delete permanently",
            Disposal::Recycle => "recycle",
            Disposal::Command => "command",
        };
        let estimate = it.estimate.map_or("unknown".to_string(), human);
        println!(
            "  {i:>2}  {:<36} {:<7} {:<18} {:>11}",
            it.name,
            format!("{:?}", it.risk),
            how,
            estimate
        );
    }
    println!("freed now: {}", human(summary.freed_now));
    println!(
        "freed after emptying the Recycle Bin: {}",
        human(summary.freed_after_empty)
    );
    if summary.unknown > 0 {
        println!("items without an estimate: {}", summary.unknown);
    }
    for w in &summary.warnings {
        println!("warning: {}", describe(w));
    }

    if !execute {
        println!("dry run: nothing was changed (add --run to run this plan)");
        return Ok(());
    }

    println!("Type yes to run this plan:");
    let mut answer = String::new();
    std::io::stdin()
        .lock()
        .read_line(&mut answer)
        .map_err(|e| e.to_string())?;
    if answer.trim() != "yes" {
        println!("not run");
        return Ok(());
    }

    let run_ctx = RunContext {
        volume: &volume,
        env: &env,
        protection: &protection,
        log_path: dir.join(LOG_FILE),
        revert_path: dir.join(REVERT_FILE),
    };
    let report = run_plan(
        &plan,
        &run_ctx,
        &CleanupProgress::default(),
        &CancelToken::default(),
    )
    .map_err(|e| e.to_string())?;
    for r in &report.items {
        let it = &plan.items()[r.item];
        let status = match &r.status {
            ItemStatus::NotRun(w) => format!("not run ({})", describe(w)),
            other => format!("{other:?}"),
        };
        println!(
            "  {:>2}  {:<36} {status}: freed {}, to bin {}, {} files, {} skipped",
            r.item,
            it.name,
            human(r.freed_now),
            human(r.sent_to_bin),
            r.files,
            r.skipped_count
        );
        if r.unverified_recycle > 0 {
            println!(
                "        warning: {} recycled, but the Recycle Bin grew by much less; it may have been deleted for good",
                human(r.unverified_recycle)
            );
        }
        for s in r.skipped.iter().take(10) {
            println!(
                "        skipped {:?}: {}",
                s.reason,
                String::from_utf16_lossy(&s.path)
            );
        }
        if r.skipped_count > 10 {
            println!(
                "        ... and {} more (see the log)",
                r.skipped_count - 10
            );
        }
    }
    println!("freed now: {}", human(report.freed_now));
    println!("sent to the Recycle Bin: {}", human(report.sent_to_bin));
    println!("free space change: {} B", report.free_space_delta);
    println!("elapsed: {:.2?}", report.elapsed);
    if report.cancelled {
        println!("cancelled");
    }
    println!("log: {}", report.log_path.display());
    if let Some(e) = &report.log_error {
        println!(
            "warning: the log stopped being writable ({e}); no item started after that, and the log may be incomplete"
        );
    }
    Ok(())
}
