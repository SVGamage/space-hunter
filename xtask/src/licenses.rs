//! What is built into the app and its licence texts, for the About page (R50).

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::process::Command;

use serde_json::Value;

const FILE: &str = "crates/space-hunter-app/src/licenses.txt";
/// The About page shows one line per row, and all rows are equally high.
const WIDTH: usize = 90;
const RULE: &str = "----------------------------------------";

/// The targets of a release. The list covers both.
const TARGETS: [&str; 2] = ["x86_64-pc-windows-msvc", "aarch64-pc-windows-msvc"];

const ACCESSKIT: &[&str] = &["accesskit-MIT", "accesskit-APACHE", "accesskit-chromium"];
const LYON: &[&str] = &["lyon-MIT", "lyon-APACHE"];
const ZUNE: &[&str] = &["zune", "zune-ZLIB"];

/// Crates that were published without a licence file, and the files in
/// `xtask/licenses` that stand in for it. They are copies from the crate's
/// repository at the commit it was published from. With the version, so that
/// an update makes someone look again.
const KEPT: &[(&str, &[&str])] = &[
    // github.com/AccessKit/accesskit
    ("accesskit 0.24.1", ACCESSKIT),
    ("accesskit_consumer 0.38.0", ACCESSKIT),
    ("accesskit_windows 0.34.0", ACCESSKIT),
    // github.com/nical/lyon
    ("lyon_geom 1.0.20", LYON),
    ("lyon_path 1.0.19", LYON),
    // github.com/reem/rust-mac has no file: the standard MIT text, with the
    // author that its Cargo.toml names.
    ("mac 0.1.1", &["mac"]),
    // github.com/aclysma/profiling
    ("profiling 1.0.18", &["profiling-MIT", "profiling-APACHE"]),
    // github.com/longbridge/rust-i18n
    ("rust-i18n-support 4.2.4", &["rust-i18n"]),
    // gitlab.redox-os.org/redox-os/seahash: added after 4.1.0
    ("seahash 4.1.0", &["seahash"]),
    // github.com/nical/rust_debug
    ("svg_fmt 0.4.5", &["svg_fmt"]),
    // github.com/DioxusLabs/taffy
    ("taffy 0.16.1", &["taffy"]),
    // github.com/etemesi254/zune-image
    ("zune-core 0.4.12", ZUNE),
    ("zune-inflate 0.2.54", &["zune-inflate", "zune-ZLIB"]),
    ("zune-jpeg 0.4.21", ZUNE),
];

/// Built in, but not a crate.
const RUST: (&str, &str) = ("The Rust standard library", "MIT OR Apache-2.0");

/// Writes the file.
pub fn write() {
    let (text, crates) = build().unwrap_or_else(|e| fail(&e));
    std::fs::write(FILE, &text).unwrap_or_else(|e| fail(&format!("{FILE}: {e}")));
    println!("{FILE}: {crates} crates, {} lines", text.lines().count());
}

/// Whether the file is what it would be now, or why not.
pub fn check() -> Result<(), String> {
    let (now, _) = build()?;
    let kept = std::fs::read_to_string(FILE).map_err(|e| format!("{FILE}: {e}"))?;
    if kept.lines().eq(now.lines()) {
        Ok(())
    } else {
        Err(format!("{FILE} is out of date: run `cargo xtask licenses`"))
    }
}

/// The text of the file, and the number of crates in it.
fn build() -> Result<(String, usize), String> {
    let mut args = vec!["tree", "-p", "space-hunter-app"];
    // CI asks for colours, and their codes would end up in the list.
    args.extend(["--color", "never", "-e", "normal", "--prefix", "none"]);
    args.extend(["-f", "{p}|{l}"]);
    let mut metadata = vec!["metadata", "--format-version", "1"];
    for target in TARGETS {
        args.extend(["--target", target]);
        metadata.extend(["--filter-platform", target]);
    }
    let crates = crates(&cargo(&args)?)?;
    let folders = folders(&cargo(&metadata)?)?;

    let kept = Path::new("xtask/licenses");
    let mut texts = Texts::default();
    texts.add(RUST.0, &read(&kept.join("rust-std"))?);
    texts.add(RUST.0, &read(Path::new("LICENSE-APACHE"))?);
    for name in crates.keys() {
        let folder = folders.get(name).ok_or(format!("{name} has no folder"))?;
        for text in texts_of(name, folder, kept)? {
            texts.add(name, &text);
        }
    }
    let list = std::iter::once(RUST).chain(crates.iter().map(|(n, l)| (n.as_str(), l.as_str())));
    let mut out: String = list.map(|(n, l)| format!("{n}: {l}\n")).collect();
    // The MPL asks to say where the source is.
    for name in crates
        .iter()
        .filter(|(_, l)| l.contains("MPL"))
        .map(|c| c.0)
    {
        let (name, version) = name.split_once(' ').ok_or("no version")?;
        out += &format!(
            "\n{name} {version} is used unchanged. Its source is at\n\
             https://crates.io/crates/{name}/{version}\n"
        );
    }
    out += &texts.write();
    Ok((out, crates.len()))
}

fn cargo(args: &[&str]) -> Result<String, String> {
    let out = Command::new("cargo").args(args).output();
    let out = out.map_err(|e| format!("cannot run cargo: {e}"))?;
    if !out.status.success() {
        return Err(String::from_utf8_lossy(&out.stderr).into_owned());
    }
    String::from_utf8(out.stdout).map_err(|e| e.to_string())
}

/// "name version" and licence of each crate in what `cargo tree` prints.
fn crates(tree: &str) -> Result<BTreeMap<String, String>, String> {
    let mut all = BTreeMap::new();
    // One tree per target, with an empty line between them.
    for line in tree.lines().filter(|l| !l.trim().is_empty()) {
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
        all.insert(format!("{name} {version}"), license.to_string());
    }
    Ok(all)
}

/// Where the source of each crate is, by "name version".
fn folders(metadata: &str) -> Result<HashMap<String, PathBuf>, String> {
    let all: Value = serde_json::from_str(metadata).map_err(|e| e.to_string())?;
    let packages = all["packages"].as_array().ok_or("no packages")?;
    let folder = |p: &Value| {
        let name = format!("{} {}", p["name"].as_str()?, p["version"].as_str()?);
        let manifest = Path::new(p["manifest_path"].as_str()?);
        Some((name, manifest.parent()?.to_path_buf()))
    };
    let found: Option<_> = packages.iter().map(folder).collect();
    found.ok_or_else(|| "cargo metadata: a package without a name or path".into())
}

/// The licence texts of a crate: its own files, or those kept for it.
fn texts_of(name: &str, folder: &Path, kept: &Path) -> Result<Vec<String>, String> {
    let mut files = Vec::new();
    for entry in list(folder)? {
        let file = entry.file_name().unwrap_or_default().to_string_lossy();
        let file = file.to_lowercase();
        if entry.is_dir() {
            if matches!(file.as_str(), "licenses" | ".licenses") {
                files.extend(list(&entry)?.into_iter().filter(|f| f.is_file()));
            }
        } else if is_license(&file) {
            files.push(entry);
        }
    }
    if files.is_empty() {
        let own = KEPT.iter().find(|(n, _)| *n == name);
        let (_, own) = own.ok_or_else(|| {
            format!(
                "{name} has no licence file. Copy it from its repository to {}, \
                 and name it in xtask/src/licenses.rs",
                kept.display()
            )
        })?;
        files.extend(own.iter().map(|f| kept.join(f)));
    }
    files.iter().map(|f| read(f)).collect()
}

fn is_license(file: &str) -> bool {
    let starts = [
        "license",
        "licence",
        "copying",
        "copyright",
        "unlicense",
        "notice",
        "patents",
    ];
    starts.iter().any(|s| file.starts_with(s))
}

/// What is in a folder, in the same order on every machine.
fn list(folder: &Path) -> Result<Vec<PathBuf>, String> {
    let entries = std::fs::read_dir(folder).and_then(|d| d.map(|e| Ok(e?.path())).collect());
    let mut entries: Vec<PathBuf> = entries.map_err(|e| format!("{}: {e}", folder.display()))?;
    entries.sort();
    Ok(entries)
}

fn read(file: &Path) -> Result<String, String> {
    std::fs::read_to_string(file).map_err(|e| format!("{}: {e}", file.display()))
}

/// Each different text once, with all it belongs to.
#[derive(Default)]
struct Texts {
    texts: Vec<(BTreeSet<String>, String)>,
    /// Place in `texts`, by the text without its line ends and indents.
    known: HashMap<String, usize>,
}

impl Texts {
    fn add(&mut self, owner: &str, text: &str) {
        let words: Vec<&str> = text.split_whitespace().collect();
        if words.is_empty() {
            return;
        }
        let place = *self.known.entry(words.join(" ")).or_insert_with(|| {
            self.texts.push((BTreeSet::new(), text.to_string()));
            self.texts.len() - 1
        });
        self.texts[place].0.insert(owner.to_string());
    }

    fn write(&self) -> String {
        let mut out = String::new();
        for (owners, text) in &self.texts {
            let owners: Vec<&str> = owners.iter().map(String::as_str).collect();
            let lines = text.trim_start_matches('\u{feff}').lines();
            let lines: Vec<String> = lines.flat_map(wrap).collect();
            let first = lines.iter().position(|l| !l.is_empty()).unwrap_or(0);
            let last = lines.iter().rposition(|l| !l.is_empty()).unwrap_or(0);
            let head = wrap(&owners.join(", "));
            out += &format!("\n{RULE}\n{}\n{RULE}\n\n", head.join("\n"));
            out += &lines[first..=last].join("\n");
            out.push('\n');
        }
        out
    }
}

/// Breaks a line that is too long, and keeps its indent.
fn wrap(line: &str) -> Vec<String> {
    // Tabs, form feeds and the like have no width in a label.
    let line: String = line
        .replace('\t', "    ")
        .chars()
        .filter(|c| !c.is_control())
        .collect();
    let line = line.trim_end();
    if line.chars().count() <= WIDTH {
        return vec![line.to_string()];
    }
    let indent: String = line.chars().take_while(|c| *c == ' ').collect();
    // A centred line is only broken because of its indent.
    let indent = if indent.len() > WIDTH / 2 {
        ""
    } else {
        &indent
    };
    let mut lines = vec![indent.to_string()];
    for word in line.split_whitespace() {
        let last = lines.last_mut().expect("starts with one");
        let used = last.chars().count();
        if used > indent.len() && used + 1 + word.chars().count() > WIDTH {
            lines.push(format!("{indent}{word}"));
        } else {
            if used > indent.len() {
                last.push(' ');
            }
            last.push_str(word);
        }
    }
    lines
}

fn fail(why: &str) -> ! {
    eprintln!("licenses failed: {why}");
    std::process::exit(1);
}

#[cfg(test)]
mod tests {
    use super::*;

    struct TempDir(PathBuf);

    impl TempDir {
        fn new(name: &str) -> Self {
            let dir = std::env::temp_dir().join(format!("sh-lic-{name}-{}", std::process::id()));
            std::fs::create_dir_all(&dir).unwrap();
            TempDir(dir)
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn lists_each_crate_once() {
        let tree = "space-hunter-app v0.1.0 (E:\\x)|MIT\nb v1.0.0|MIT\na v2.0.0|Apache-2.0\n\
                    b v1.0.0|MIT (*)\nm v1.0.0 (proc-macro)|MIT\n\nb v1.0.0|MIT\n";
        let found = crates(tree).unwrap();
        let found: Vec<_> = found.iter().map(|(n, l)| format!("{n}: {l}")).collect();
        assert_eq!(found, ["a 2.0.0: Apache-2.0", "b 1.0.0: MIT"]);
        assert!(crates("c v1.0.0|\n").is_err());
    }

    #[test]
    fn finds_the_folder_of_a_crate() {
        let json =
            r#"{"packages":[{"name":"a","version":"1.0.0","manifest_path":"x/a/Cargo.toml"}]}"#;
        assert_eq!(folders(json).unwrap()["a 1.0.0"], Path::new("x/a"));
        assert!(folders(r#"{"packages":[{"name":"a"}]}"#).is_err());
    }

    #[test]
    fn every_kind_of_license_file_is_found() {
        let dir = TempDir::new("kinds");
        std::fs::create_dir_all(dir.0.join(".licenses")).unwrap();
        let files = [
            "LICENSE-MIT",
            "license",
            "COPYING",
            "NOTICE.txt",
            ".licenses/other",
        ];
        for f in files {
            std::fs::write(dir.0.join(f), f).unwrap();
        }
        std::fs::write(dir.0.join("Cargo.toml"), "no").unwrap();
        // "license" and "LICENSE-MIT" differ in more than case.
        let mut found = texts_of("a 1.0.0", &dir.0, Path::new("none")).unwrap();
        found.sort();
        let mut files = files.to_vec();
        files.sort_unstable();
        assert_eq!(found, files);
    }

    #[test]
    fn a_missing_text_names_the_crate() {
        let dir = TempDir::new("missing");
        let why = texts_of("nobody 1.2.3", &dir.0, Path::new("xtask/licenses")).unwrap_err();
        assert!(why.contains("nobody 1.2.3") && why.contains("xtask/licenses"));
        // Kept for another version only.
        let kept = Path::new(env!("CARGO_MANIFEST_DIR")).join("licenses");
        assert!(texts_of("taffy 0.0.1", &dir.0, &kept).is_err());
        assert_eq!(texts_of("taffy 0.16.1", &dir.0, &kept).unwrap().len(), 1);
    }

    #[test]
    fn kept_texts_are_all_there_and_all_used() {
        let kept = Path::new(env!("CARGO_MANIFEST_DIR")).join("licenses");
        let mut used: BTreeSet<&str> = KEPT.iter().flat_map(|(_, f)| *f).copied().collect();
        used.insert("rust-std");
        let files = list(&kept).unwrap();
        let files: BTreeSet<_> = files
            .iter()
            .map(|f| f.file_name().unwrap().to_str().unwrap())
            .collect();
        assert_eq!(files, used);
    }

    #[test]
    fn same_text_is_kept_once() {
        let mut texts = Texts::default();
        texts.add("b 1.0.0", "Free\n  for all\n");
        texts.add("c 1.0.0", "Other\n");
        texts.add("a 1.0.0", "Free for\nall");
        texts.add("d 1.0.0", " \n");
        let all = texts.write();
        assert_eq!(all.matches("Free").count(), 1);
        assert!(all.contains("a 1.0.0, b 1.0.0\n") && !all.contains("d 1.0.0"));
    }

    #[test]
    fn line_ends_make_no_difference() {
        let written = |text: &str| {
            let mut texts = Texts::default();
            texts.add("a 1.0.0", text);
            texts.write()
        };
        assert_eq!(written("\r\nOne\r\n\r\nTwo\r\n"), written("One\n\nTwo"));
    }

    #[test]
    fn long_lines_are_wrapped() {
        let long = format!("  {}", "word ".repeat(60));
        let lines = wrap(&long);
        assert!(lines.len() > 1);
        assert!(lines.iter().all(|l| l.chars().count() <= WIDTH));
        assert!(lines.iter().all(|l| l.starts_with("  word")));
        let words = |s: &str| s.split_whitespace().count();
        assert_eq!(lines.iter().map(|l| words(l)).sum::<usize>(), 60);
        assert_eq!(wrap("\tshort\u{c}"), ["    short"]);
        // An address that is too long stays whole.
        let address = "x".repeat(WIDTH + 5);
        assert_eq!(wrap(&address), [address]);
    }
}
