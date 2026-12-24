//! Developer tasks: `cargo xtask <task>`.
//! Tasks: `fixtures create|destroy` (NTFS VHDX test disk). `bench` (tree benchmark, plus the scan example on Windows). `audit [target]` (network access and size of the release app). `licenses` (what is built in and its licence texts, for the About page). Planned: `dist`.

mod audit;
mod fixtures;
mod licenses;

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    match args.as_slice() {
        ["fixtures", "create"] => fixtures::create(),
        ["fixtures", "destroy"] => fixtures::destroy(),
        ["bench"] => bench(),
        ["audit"] => audit::audit(None),
        ["audit", target] => audit::audit(Some(target)),
        ["licenses"] => licenses::write(),
        [] => eprintln!(
            "usage: cargo xtask fixtures create|destroy | bench | audit [target] | licenses"
        ),
        other => {
            eprintln!("unknown task: {}", other.join(" "));
            std::process::exit(1);
        }
    }
}

fn run(args: &[&str]) {
    let status = std::process::Command::new("cargo")
        .args(args)
        .status()
        .unwrap_or_else(|e| {
            eprintln!("cannot run cargo: {e}");
            std::process::exit(1);
        });
    if !status.success() {
        std::process::exit(status.code().unwrap_or(1));
    }
}

fn bench() {
    run(&["bench", "-p", "space-hunter-core", "--bench", "tree"]);
    if cfg!(windows) {
        let drive = std::env::var("SystemDrive").unwrap_or_else(|_| "C:".into());
        run(&[
            "run",
            "--release",
            "-p",
            "space-hunter-core",
            "--example",
            "scan",
            "--",
            &drive,
        ]);
    }
}
