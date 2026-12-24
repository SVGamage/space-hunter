//! The list of what is built into the app, for its About page.

use std::process::Command;

const FILE: &str = "crates/space-hunter-app/src/licenses.txt";

/// Writes the list.
pub fn write() {
    let text = list().unwrap_or_else(|e| fail(&e));
    std::fs::write(FILE, &text).unwrap_or_else(|e| fail(&format!("{FILE}: {e}")));
    println!("{FILE}: {} crates", text.lines().count());
}

/// Whether the list is what it would be now, or why not.
pub fn check() -> Result<(), String> {
    let now = list()?;
    let kept = std::fs::read_to_string(FILE).map_err(|e| format!("{FILE}: {e}"))?;
    if kept.lines().eq(now.lines()) {
        Ok(())
    } else {
        Err(format!("{FILE} is out of date: run `cargo xtask licenses`"))
    }
}

/// The same for every machine, so for one target.
fn list() -> Result<String, String> {
    let args = [
        "tree",
        // CI asks for colours, and their codes would end up in the list.
        "--color",
        "never",
        "-p",
        "space-hunter-app",
        "-e",
        "normal",
        "--prefix",
        "none",
        "--target",
        "x86_64-pc-windows-msvc",
        "-f",
        "{p}|{l}",
    ];
    let out = Command::new("cargo").args(args).output();
    let out = out.map_err(|e| format!("cannot run cargo: {e}"))?;
    if !out.status.success() {
        return Err(String::from_utf8_lossy(&out.stderr).into_owned());
    }
    format(&String::from_utf8_lossy(&out.stdout))
}

fn format(tree: &str) -> Result<String, String> {
    let mut lines = Vec::new();
    for line in tree.lines() {
        let (package, license) = line.split_once('|').ok_or(line)?;
        let mut words = package.split_whitespace();
        let (Some(name), Some(version)) = (words.next(), words.next()) else {
            return Err(format!("not understood: {line}"));
        };
        // Our own, and what only runs while building.
        if name.starts_with("space-hunter") || package.contains("(proc-macro)") {
            continue;
        }
        let license = license.trim_end_matches("(*)").trim();
        if license.is_empty() {
            return Err(format!("{name} does not name its licence"));
        }
        let version = version.trim_start_matches('v');
        lines.push(format!("{name} {version}: {license}\n"));
    }
    lines.sort();
    lines.dedup();
    Ok(lines.concat())
}

fn fail(why: &str) -> ! {
    eprintln!("licenses failed: {why}");
    std::process::exit(1);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lists_each_crate_once() {
        let tree = "space-hunter-app v0.1.0 (E:\\x)|MIT\nb v1.0.0|MIT\na v2.0.0|Apache-2.0\n\
                    b v1.0.0|MIT (*)\nm v1.0.0 (proc-macro)|MIT\n";
        assert_eq!(format(tree).unwrap(), "a 2.0.0: Apache-2.0\nb 1.0.0: MIT\n");
        assert!(format("c v1.0.0|\n").is_err());
    }
}
