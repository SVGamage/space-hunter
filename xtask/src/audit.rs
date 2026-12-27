//! Checks the app against ADR 0007 (it connects only when asked, in one
//! place) and its size limit.

use std::path::{Path, PathBuf};
use std::process::Command;

use crate::pe::Pe;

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

/// What Windows needs to be asked for a connection, except [`ALLOWED`].
const NETWORK_DLLS: &[&str] = &["ws2_32.dll", "wsock32.dll", "wininet.dll", "urlmon.dll"];

/// The one way to connect, for updates. It must not be loaded at the start.
const ALLOWED: &str = "winhttp.dll";

/// The one file that may use it.
const CONNECTS: &str = "crates/space-hunter-core/src/update/web.rs";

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
    println!("connects only through {CONNECTS}");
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
    match Pe::read(exe).and_then(|pe| pe.imports_at_start()) {
        Ok(imports) => wrong.extend(loaded_at_start(&imports)),
        Err(e) => wrong.push(e),
    }
    wrong.extend(connects_elsewhere(Path::new(".")));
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

fn loaded_at_start(imports: &[String]) -> Option<String> {
    let there = imports.iter().any(|dll| dll == ALLOWED);
    there.then(|| format!("the .exe loads {ALLOWED} at the start, not on first use"))
}

/// Source files of the app below `root` that name WinHTTP, other than the
/// one that may.
fn connects_elsewhere(root: &Path) -> Vec<String> {
    let mut wrong = Vec::new();
    let mut folders = vec![root.join("crates")];
    while let Some(folder) = folders.pop() {
        let Ok(entries) = std::fs::read_dir(&folder) else {
            wrong.push(format!("cannot read {}", folder.display()));
            continue;
        };
        for path in entries.flatten().map(|e| e.path()) {
            if path.is_dir() {
                folders.push(path);
                continue;
            }
            // Tests are not in the app, and build.rs delays loading it.
            let source = path.extension().is_some_and(|e| e == "rs");
            let inside = path.components().any(|c| c.as_os_str() == "src");
            if !source || !inside || path == root.join(CONNECTS) {
                continue;
            }
            match std::fs::read_to_string(&path) {
                Ok(text) if !text.to_ascii_lowercase().contains("winhttp") => {}
                Ok(_) => wrong.push(format!("{} uses WinHTTP too", path.display())),
                Err(e) => wrong.push(format!("cannot read {}: {e}", path.display())),
            }
        }
    }
    wrong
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
        let wide: Vec<u8> = "WinInet.dll".bytes().flat_map(|b| [b, 0]).collect();
        assert_eq!(network_dlls(&wide), ["wininet.dll"]);
        assert!(network_dlls(b"..WINHTTP.dll\0").is_empty());
    }

    #[test]
    fn winhttp_must_not_be_loaded_at_start() {
        let dlls = |names: &[&str]| names.iter().map(|n| n.to_string()).collect::<Vec<_>>();
        assert!(loaded_at_start(&dlls(&["kernel32.dll", "winhttp.dll"])).is_some());
        assert!(loaded_at_start(&dlls(&["kernel32.dll"])).is_none());
    }

    #[test]
    fn only_one_file_connects() {
        // Tests run in the folder of their crate.
        assert_eq!(connects_elsewhere(Path::new("..")), Vec::<String>::new());
        assert!(Path::new("..").join(CONNECTS).exists());

        let root = std::env::temp_dir().join(format!("space-hunter-audit-{}", std::process::id()));
        let file = root.join("crates/app/src/a.rs");
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(&file, "use x::WinHttp::*;").unwrap();
        let found = connects_elsewhere(&root);
        std::fs::remove_dir_all(&root).unwrap();
        assert_eq!(found.len(), 1);
    }
}
