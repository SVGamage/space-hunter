//! Lists the Tunables of a Volume, changes one, or puts one back.
//! Usage: `cargo run --release -p space-hunter-core --example tunables -- C: [--list] [--set <id>=<choice number>] [--revert <id> [--force]] [--run]`
//!
//! - `--list` (the default) prints each Tunable with its id and choices.
//! - `--set` prints what a choice would do; `--revert` what it would put
//!   back. Nothing is changed.
//! - `--run` also asks for `yes` on stdin and then does it.
//! - `--force` reverts even if something else changed the setting since.

#[cfg(windows)]
mod common;

#[cfg(not(windows))]
fn main() {
    eprintln!("tunables example requires Windows");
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
const USAGE: &str = "usage: tunables <volume, e.g. C:> [--list] [--set <id>=<choice number>] [--revert <id> [--force]] [--run]";

#[cfg(windows)]
fn run() -> Result<(), String> {
    use common::{confirmed, human, value};
    use space_hunter_core::cleanup::{
        CleanupPlan, CleanupProgress, Environment, PlanContext, PlanWarning, Protect,
        ProtectedPaths, ProtectionIndex, RevertOptions, RunContext, recycle_capacity,
        revert_tunable, run_plan,
    };
    use space_hunter_core::config::{LOG_FILE, config_dir, load_config, revert_path, snapshot_dir};
    use space_hunter_core::scan::CancelToken;
    use space_hunter_core::system::is_elevated;
    use space_hunter_core::tunable::revert::{RevertStatus, load_reverts};
    use space_hunter_core::tunable::{TunableState, propose, read_facts, revert_loses};
    use space_hunter_core::volume::list_volumes;

    let (mut target, mut set, mut revert) = (None, None, None);
    let (mut execute, mut force) = (false, false);
    let mut args = std::env::args().skip(1);
    while let Some(a) = args.next() {
        match a.as_str() {
            "--list" => {}
            "--set" => set = Some(args.next().ok_or(USAGE)?),
            "--revert" => revert = Some(args.next().ok_or(USAGE)?),
            "--force" => force = true,
            "--run" => execute = true,
            s if s.starts_with("--") => return Err(format!("unknown option {s}\n{USAGE}")),
            _ => target = Some(a),
        }
    }
    if set.is_some() && revert.is_some() {
        return Err(USAGE.into());
    }
    if execute && set.is_none() && revert.is_none() {
        return Err(format!("--run needs --set or --revert\n{USAGE}"));
    }
    let letter = target
        .ok_or(USAGE)?
        .chars()
        .next()
        .filter(char::is_ascii_alphabetic)
        .ok_or("volume must look like C: or C:\\")?
        .to_ascii_uppercase();
    let volume = list_volumes()
        .into_iter()
        .find(|v| v.root.starts_with(letter))
        .ok_or(format!("volume {letter}: not found"))?;
    let facts = read_facts(&volume);
    let states = propose(&facts);
    let find = |id: &str| -> Result<&TunableState, String> {
        states
            .iter()
            .find(|s| s.id.to_string().eq_ignore_ascii_case(id))
            .ok_or(format!("no Tunable `{id}` on {} (see --list)", volume.root))
    };

    let mut env = Environment::detect(&volume.root);
    let dir = config_dir().map_err(|e| format!("config folder: {e}"))?;
    let revert_path = revert_path().map_err(|e| format!("revert records: {e}"))?;
    env.add_app_files(&dir, &revert_path, snapshot_dir().ok().as_deref());
    let mut protected = ProtectedPaths::builtin(&env);
    for p in &load_config(&dir, &env).protect {
        protected.add_resolved(p, Protect::Hard);
    }
    let protection = ProtectionIndex::new(&protected);
    let ctx = RunContext {
        volume: &volume,
        env: &env,
        protection: &protection,
        log_path: dir.join(LOG_FILE),
        revert_path,
    };
    let store = load_reverts(&ctx.revert_path).map_err(|e| e.to_string())?;

    if let Some(id) = revert {
        let s = find(&id)?;
        let current = s.current.as_ref().ok_or("it could not be read")?;
        let to = match store.status(&s.id, &volume.root, current) {
            RevertStatus::Available(v) => {
                println!("{}: {} -> {}", s.name, value(current), value(&v));
                v
            }
            RevertStatus::ChangedSince(v) => {
                println!(
                    "{}: {} -> {}, but something else changed it since (needs --force)",
                    s.name,
                    value(current),
                    value(&v)
                );
                v
            }
            RevertStatus::None | RevertStatus::NeverApplied => {
                println!("{}: there is nothing to revert", s.name);
                return Ok(());
            }
        };
        let accepted = revert_loses(&facts, &s.id, &to);
        for l in &accepted {
            println!("warning: {l}");
        }
        if !execute {
            println!("nothing was changed (add --run to revert it)");
            return Ok(());
        }
        if !confirmed("revert it")? {
            println!("not reverted");
            return Ok(());
        }
        let how = RevertOptions {
            even_if_changed: force,
            accepted,
        };
        let r = revert_tunable(&s.id, &ctx, &how).map_err(|e| e.to_string())?;
        println!("reverted: it is {} now", value(&r.now));
        if r.restart_needed {
            println!("restart Windows for it to take effect");
        }
        return Ok(());
    }

    let Some(set) = set else {
        for s in &states {
            println!("{}", common::tunable(s));
            if let Some(RevertStatus::Available(v)) = s
                .current
                .as_ref()
                .map(|c| store.status(&s.id, &volume.root, c))
            {
                println!("    can be reverted to: {}\n", value(&v));
            }
        }
        if !is_elevated() {
            println!("not running as administrator: some Tunables could not be read");
        }
        return Ok(());
    };

    // A disk's id holds a path, which may contain `=`.
    let (id, choice) = set.rsplit_once('=').ok_or(USAGE)?;
    let choice: usize = choice.parse().map_err(|_| USAGE)?;
    let s = find(id)?;
    let mut plan = CleanupPlan::new(&env.volume_root);
    let item = plan.add_tunable(s, choice).map_err(|e| match &s.blocked {
        Some(b) => format!("it cannot be changed: {b}"),
        None => format!("{e:?} (see --list)"),
    })?;
    let c = &s.choices[choice];
    println!(
        "{}: {} -> {}",
        s.name,
        s.current.as_ref().map_or("?".into(), value),
        value(&c.value)
    );
    let summary = plan.summary(&PlanContext {
        elevated: is_elevated(),
        running: Vec::new(),
        recycle: recycle_capacity(&volume),
    });
    println!(
        "frees now: {}, after a restart: {}",
        c.gain
            .map_or("unknown".into(), |_| human(summary.freed_now)),
        human(summary.freed_after_restart)
    );
    for l in &plan.items()[item].loses {
        println!("warning: {l}");
    }
    if summary
        .warnings
        .iter()
        .any(|w| matches!(w, PlanWarning::NeedsElevation { .. }))
    {
        println!("warning: it needs administrator rights");
    }
    if !execute {
        println!("dry run: nothing was changed (add --run to change it)");
        return Ok(());
    }
    if !confirmed("change it")? {
        println!("not changed");
        return Ok(());
    }
    plan.confirm_permanent(item);
    let report = run_plan(
        &plan,
        &ctx,
        &CleanupProgress::default(),
        &CancelToken::default(),
    )
    .map_err(|e| e.to_string())?;
    println!(
        "{:?}: freed {} in {:.2?}",
        report.items[item].status,
        human(report.freed_now),
        report.elapsed
    );
    if report.restart_needed {
        println!("restart Windows for it to take effect");
    }
    println!("log: {}", report.log_path.display());
    Ok(())
}
