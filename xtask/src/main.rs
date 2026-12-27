//! Developer tasks: `cargo xtask <task>`.
//! Tasks: `fixtures create|destroy` (NTFS VHDX test disk). `bench` (tree benchmark, plus the scan example on Windows). `audit [target]` (network access and size of the release app). `licenses` (what is built in and its licence texts, for the About page). `dist <target> [--tag <tag>]` (a checked .exe for a release, in `target/dist`). `sign <tag> --key <file>` (signs a draft release, so that the app can update to it).

mod audit;
mod dist;
mod fixtures;
mod licenses;
mod pe;
#[cfg(windows)]
mod sign;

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
        ["dist", target] => dist::dist(target, None),
        ["dist", target, "--tag", tag] => dist::dist(target, Some(tag)),
        #[cfg(windows)]
        ["sign", tag, "--key", key] => sign::sign(tag, key),
        [] => eprintln!(
            "usage: cargo xtask fixtures create|destroy | bench | audit [target] | licenses | dist <target> [--tag <tag>] | sign <tag> --key <file>"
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
