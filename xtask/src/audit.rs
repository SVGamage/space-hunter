//! Checks the app against ADR 0003 (no network access) and its size limit.

use std::path::PathBuf;
use std::process::Command;

/// Crates that open connections. `async-net` is not here: `smol` brings it
/// along unused, and the check of the .exe covers it.
const NETWORK_CRATES: &[&str] = &[
    "async-tungstenite",
    "attohttpc",
    "curl",
    "h2",
    "hyper",
    "isahc",
    "minreq",
    "native-tls",
    "openssl",
    "quinn",
    "reqwest",
    "rustls",
    "tungstenite",
    "ureq",
];

/// What Windows needs to be asked for a connection.
const NETWORK_DLLS: &[&str] = &["ws2_32.dll", "wsock32.dll", "winhttp.dll", "wininet.dll"];

/// The spec's limit.
const MAX_BYTES: usize = 20 * 1000 * 1000;

/// Builds the release app for `target` (default: this machine) and checks it.
pub fn audit(target: Option<&str>) {
    let mut build = vec!["build", "--release", "-p", "space-hunter-app"];
    let mut exe = target_dir();
    if let Some(t) = target {
        build.extend(["--target", t]);
        exe.push(t);
    }
    exe.extend(["release", "space-hunter.exe"]);
    super::run(&build);
    let bytes = std::fs::read(&exe)
        .unwrap_or_else(|e| fail(&format!("cannot read {}: {e}", exe.display())));
    println!("{}: {:.1} MB", exe.display(), bytes.len() as f64 / 1e6);
    let wrong = problems(target.unwrap_or("x86_64-pc-windows-msvc"), &bytes);
    if !wrong.is_empty() {
        fail(&wrong.join("\naudit failed: "));
    }
    println!("no network access found");
}

/// Where cargo builds.
pub fn target_dir() -> PathBuf {
    std::env::var_os("CARGO_TARGET_DIR").map_or_else(|| "target".into(), PathBuf::from)
}

/// What is wrong with a finished .exe, and with the crates it is built from.
pub fn problems(target: &str, exe: &[u8]) -> Vec<String> {
    let mut wrong = Vec::new();
    let mut tree = vec!["tree", "--color", "never", "-p", "space-hunter-app"];
    tree.extend(["-e", "normal", "--prefix", "none", "--target", target]);
    match Command::new("cargo").args(&tree).output() {
        Ok(out) if out.status.success() => {
            let crates = network_crates(&String::from_utf8_lossy(&out.stdout));
            if !crates.is_empty() {
                wrong.push(format!(
                    "crates that open connections: {}",
                    crates.join(", ")
                ));
            }
        }
        Ok(out) => wrong.push(String::from_utf8_lossy(&out.stderr).into_owned()),
        Err(e) => wrong.push(format!("cannot run cargo: {e}")),
    }
    let dlls = network_dlls(exe);
    if !dlls.is_empty() {
        wrong.push(format!("the .exe names {}", dlls.join(", ")));
    }
    if exe.len() >= MAX_BYTES {
        wrong.push("the .exe is 20 MB or more".into());
    }
    wrong.extend(crate::licenses::check().err());
    wrong
}

fn fail(why: &str) -> ! {
    eprintln!("audit failed: {why}");
    std::process::exit(1);
}

/// The network crates in what `cargo tree --prefix none` prints.
fn network_crates(tree: &str) -> Vec<&'static str> {
    let names: Vec<&str> = tree
        .lines()
        .filter_map(|l| l.split_whitespace().next())
        .collect();
    let used = |c: &&&str| names.contains(*c);
    NETWORK_CRATES.iter().filter(used).copied().collect()
}

/// The network DLLs an .exe names, in its import table or as text.
fn network_dlls(exe: &[u8]) -> Vec<&'static str> {
    let lower = exe.to_ascii_lowercase();
    let has = |needle: &[u8]| lower.windows(needle.len()).any(|w| w == needle);
    NETWORK_DLLS
        .iter()
        .filter(|d| {
            let wide: Vec<u8> = d.bytes().flat_map(|b| [b, 0]).collect();
            has(d.as_bytes()) || has(&wide)
        })
        .copied()
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_network_crates_by_whole_name() {
        let tree = "space-hunter-app v0.1.0\nhyper v1.0.0\nureq-proto v0.1.0\nsmol v2.0.2 (*)\n";
        assert_eq!(network_crates(tree), ["hyper"]);
    }

    #[test]
    fn finds_network_dlls_in_any_spelling() {
        assert!(network_dlls(b"..KERNEL32.dll..").is_empty());
        assert_eq!(network_dlls(b"..WS2_32.dll\0"), ["ws2_32.dll"]);
        let wide: Vec<u8> = "WinHttp.dll".bytes().flat_map(|b| [b, 0]).collect();
        assert_eq!(network_dlls(&wide), ["winhttp.dll"]);
    }
}
