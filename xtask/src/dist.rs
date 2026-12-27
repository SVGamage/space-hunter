//! Builds one finished .exe for a release, and checks that very file.

use std::process::Command;

use sha2::{Digest, Sha256};
use space_hunter_core::update::keys::{KEYS, KEYS_OF_A_RELEASE};

use crate::audit;
use crate::pe::{self, Pe};

/// Target, name of the file in a release (R46), and processor.
const TARGETS: [(&str, &str, u16); 2] = [
    ("x86_64-pc-windows-msvc", "space-hunter-x64.exe", pe::X64),
    (
        "aarch64-pc-windows-msvc",
        "space-hunter-arm64.exe",
        pe::ARM64,
    ),
];

pub const VERSION: &str = env!("CARGO_PKG_VERSION");

/// LOAD_LIBRARY_SEARCH_SYSTEM32, which the app's build.rs sets.
const SYSTEM32_ONLY: u16 = 0x800;

pub fn dist(target: &str, tag: Option<&str>) {
    let known = TARGETS.iter().find(|t| t.0 == target);
    let (_, name, machine) = known.unwrap_or_else(|| fail(&[format!("unknown target {target}")]));
    before(tag).unwrap_or_else(|e| fail(&[e]));

    let secrets = private_folders();
    let config = format!(
        "target.'cfg(all(windows, target_env = \"msvc\"))'.rustflags={}",
        remap_flags(&secrets)
    );
    // `--config` adds to the flags in .cargo/config.toml. The environment
    // variable RUSTFLAGS would replace them, and the static runtime with them.
    let mut build = vec!["--config", &config, "build", "--release", "--locked"];
    build.extend(["-p", "space-hunter-app", "--target", target]);
    crate::run(&build);

    let built = audit::target_dir()
        .join(target)
        .join("release")
        .join("space-hunter.exe");
    let bytes = std::fs::read(&built)
        .unwrap_or_else(|e| fail(&[format!("cannot read {}: {e}", built.display())]));
    let mut wrong = audit::problems(target, &bytes);
    wrong.extend(problems(&bytes, *machine));
    let names: Vec<&str> = secrets.iter().map(|(path, _)| path.as_str()).collect();
    wrong.extend(
        home_folders(&bytes, &names)
            .iter()
            .map(|h| format!("the .exe names the folder {h}")),
    );
    if !wrong.is_empty() {
        fail(&wrong);
    }

    let folder = audit::target_dir().join("dist");
    let file = folder.join(name);
    let sum = folder.join(format!("{name}.sha256"));
    // The bytes that were checked, not a copy made later.
    let written = std::fs::create_dir_all(&folder)
        .and_then(|()| std::fs::write(&file, &bytes))
        .and_then(|()| std::fs::write(&sum, checksum_line(&bytes, name)));
    written.unwrap_or_else(|e| fail(&[format!("cannot write {}: {e}", folder.display())]));
    println!(
        "{}: version {VERSION}, {:.1} MB",
        file.display(),
        bytes.len() as f64 / 1e6
    );
}

/// What has to be right before it is worth building.
fn before(tag: Option<&str>) -> Result<(), String> {
    for (name, _) in std::env::vars_os() {
        let name = name.to_string_lossy();
        if name.ends_with("RUSTFLAGS") {
            return Err(format!(
                "{name} is set. It would replace the flags in .cargo/config.toml"
            ));
        }
    }
    let Some(tag) = tag else { return Ok(()) };
    version_matches(tag, VERSION)?;
    enough_keys(KEYS)?;
    let out = Command::new("git").args(["status", "--porcelain"]).output();
    let out = out.map_err(|e| format!("cannot run git: {e}"))?;
    if !out.status.success() {
        return Err(String::from_utf8_lossy(&out.stderr).into_owned());
    }
    if out.stdout.is_empty() {
        Ok(())
    } else {
        Err("a release is only built from a folder without changes".into())
    }
}

/// Without its keys a release could never be updated from the app.
pub fn enough_keys(keys: &[&str]) -> Result<(), String> {
    if keys.len() == KEYS_OF_A_RELEASE {
        Ok(())
    } else {
        Err(format!(
            "the app knows {} keys for updates, not {KEYS_OF_A_RELEASE}: see update/keys.rs",
            keys.len()
        ))
    }
}

pub fn version_matches(tag: &str, version: &str) -> Result<(), String> {
    if tag == format!("v{version}") {
        Ok(())
    } else {
        Err(format!("the tag is {tag}, but Cargo.toml says {version}"))
    }
}

/// Folders that must not be named in the .exe, and what to write instead.
/// Of two that match, rustc takes the later one.
fn private_folders() -> Vec<(String, &'static str)> {
    let env = |name: &str| std::env::var(name).ok().filter(|v| !v.is_empty());
    let here = std::env::current_dir().ok();
    let here = here.map(|d| d.to_string_lossy().into_owned());
    let build = std::path::absolute(audit::target_dir()).ok();
    let build = build.map(|d| d.to_string_lossy().into_owned());
    let all = [
        (env("USERPROFILE").or_else(|| env("HOME")), "home"),
        (env("RUSTUP_HOME"), "rustup"),
        (env("CARGO_HOME"), "cargo"),
        (here, "space-hunter"),
        (build, "target"),
    ];
    all.into_iter()
        .filter_map(|(path, to)| Some((path?, to)))
        .collect()
}

/// The flags as a TOML array. rustc sees paths with either kind of slash.
fn remap_flags(folders: &[(String, &str)]) -> String {
    let mut flags = Vec::new();
    for (path, to) in folders {
        for path in [path.replace('/', "\\"), path.replace('\\', "/")] {
            let flag = format!("--remap-path-prefix={path}={to}");
            flags.push(toml_text(&flag));
        }
    }
    format!("[{}]", flags.join(","))
}

fn toml_text(text: &str) -> String {
    format!("\"{}\"", text.replace('\\', "\\\\").replace('"', "\\\""))
}

/// The folders that are named in the .exe, with any slashes and in any case,
/// as UTF-8 or UTF-16.
fn home_folders<'a>(exe: &[u8], folders: &[&'a str]) -> Vec<&'a str> {
    let plain = same_slashes(exe.iter().copied());
    // Without the zeros, UTF-16 reads like UTF-8.
    let wide = same_slashes(exe.iter().copied().filter(|b| *b != 0));
    let mut found = folders.to_vec();
    found.retain(|folder| {
        let folder = same_slashes(folder.bytes());
        let folder = folder.strip_suffix(b"/").unwrap_or(&folder);
        has(&plain, folder) || has(&wide, folder)
    });
    found
}

/// In lower case, and with one `/` for any number of either slash.
fn same_slashes(bytes: impl Iterator<Item = u8>) -> Vec<u8> {
    let mut out: Vec<u8> = Vec::new();
    for b in bytes {
        match b {
            b'\\' | b'/' if out.last() == Some(&b'/') => {}
            b'\\' | b'/' => out.push(b'/'),
            b => out.push(b.to_ascii_lowercase()),
        }
    }
    out
}

fn has(text: &[u8], part: &[u8]) -> bool {
    text.windows(part.len()).any(|w| w == part)
}

/// What is wrong with a finished .exe.
pub fn problems(bytes: &[u8], machine: u16) -> Vec<String> {
    let read = || -> Result<Vec<String>, String> {
        let exe = Pe::read(bytes)?;
        let mut wrong = Vec::new();
        if exe.machine() != machine {
            wrong.push(format!("built for processor {:#x}", exe.machine()));
        }
        wrong.extend(
            dynamic_runtime(&exe.imports()?)
                .iter()
                .map(|dll| format!("needs {dll}, which Windows may not have")),
        );
        if exe.dependent_load_flags()? != SYSTEM32_ONLY {
            wrong.push("would load DLLs from its own folder".into());
        }
        let resources = exe.resources()?;
        let of = |kind| resources.iter().filter(move |r| r.0 == kind);
        let manifests: Vec<&[u8]> = of(pe::RT_MANIFEST).map(|r| r.2).collect();
        wrong.extend(manifest_problem(&manifests));
        // GPUI looks for the icon with this number.
        if !of(pe::RT_GROUP_ICON).any(|r| r.1 == 1) {
            wrong.push("has no icon 1".into());
        }
        let version = of(pe::RT_VERSION).next().ok_or("has no version")?;
        let version = file_version(version.2)?;
        if version != VERSION.split(['-', '+']).next().unwrap_or_default() {
            wrong.push(format!("says version {version}, not {VERSION}"));
        }
        Ok(wrong)
    };
    read().unwrap_or_else(|e| vec![e])
}

/// The DLLs of a C runtime that isn't built in.
fn dynamic_runtime(imports: &[String]) -> Vec<&String> {
    let runtime = ["vcruntime", "msvcp", "ucrtbase", "api-ms-win-crt"];
    let is = |dll: &&String| runtime.iter().any(|r| dll.starts_with(r));
    imports.iter().filter(is).collect()
}

fn manifest_problem(manifests: &[&[u8]]) -> Option<String> {
    let [manifest] = manifests else {
        return Some(format!("has {} manifests, not one", manifests.len()));
    };
    let text = String::from_utf8_lossy(manifest);
    let needed = ["PerMonitorV2", "level=\"asInvoker\""];
    let missing = needed.iter().find(|n| !text.contains(**n))?;
    Some(format!("has a manifest without {missing}"))
}

/// "1.2.3" from the version details of an .exe (VS_FIXEDFILEINFO).
fn file_version(details: &[u8]) -> Result<String, String> {
    let sign = 0xfeef_04bd_u32.to_le_bytes();
    let at = details.windows(4).position(|w| w == sign);
    let at = at.ok_or("has version details that can't be read")?;
    let (high, low) = (pe::u32_at(details, at + 8)?, pe::u32_at(details, at + 12)?);
    Ok(format!("{}.{}.{}", high >> 16, high & 0xffff, low >> 16))
}

/// As `sha256sum --check` reads it.
fn checksum_line(bytes: &[u8], name: &str) -> String {
    let sum = Sha256::digest(bytes);
    let sum: String = sum.iter().map(|b| format!("{b:02x}")).collect();
    format!("{sum}  {name}\n")
}

fn fail(why: &[String]) -> ! {
    for why in why {
        eprintln!("dist failed: {why}");
    }
    std::process::exit(1);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn version_must_match_the_tag() {
        assert!(version_matches("v0.1.0", "0.1.0").is_ok());
        for tag in ["0.1.0", "v0.1", "v0.1.0-rc.1", "v0.1.1", "V0.1.0", ""] {
            assert!(version_matches(tag, "0.1.0").is_err(), "{tag}");
        }
    }

    #[test]
    fn a_tag_needs_two_keys() {
        assert!(enough_keys(&["a", "b"]).is_ok());
        for keys in [&[][..], &["a"], &["a", "b", "c"]] {
            assert!(enough_keys(keys).is_err(), "{keys:?}");
        }
    }

    #[test]
    fn finds_home_folders() {
        let home = [r"C:\Users\Some One"];
        let wide: Vec<u8> = r"x C:\Users\Some One\y"
            .encode_utf16()
            .flat_map(u16::to_le_bytes)
            .collect();
        for text in [
            br"..C:\Users\Some One\.cargo".as_slice(),
            b"c:/users/some one/x",
            br"C:\\Users\\Some One\\x",
            &wide,
        ] {
            assert_eq!(home_folders(text, &home), home, "{text:?}");
        }
        assert!(home_folders(br"C:\Users\Public home\.cargo", &home).is_empty());
        assert_eq!(home_folders(b"D:/a/b", &["D:\\a\\"]), ["D:\\a\\"]);
    }

    #[test]
    fn flags_name_both_slashes() {
        let flags = remap_flags(&[(r"C:\U".into(), "home")]);
        let expected = r#"["--remap-path-prefix=C:\\U=home","--remap-path-prefix=C:/U=home"]"#;
        assert_eq!(flags, expected);
    }

    #[test]
    fn needs_exactly_one_manifest() {
        let good = br#"<a level="asInvoker"/><b>PerMonitorV2</b>"#.as_slice();
        assert_eq!(manifest_problem(&[good]), None);
        assert!(manifest_problem(&[]).is_some());
        assert!(manifest_problem(&[good, good]).is_some());
        assert!(manifest_problem(&[b"level=\"asInvoker\""]).is_some());
        let admin = br#"<a level="requireAdministrator"/><b>PerMonitorV2</b>"#;
        assert!(manifest_problem(&[admin]).is_some());
    }

    #[test]
    fn finds_a_dynamic_runtime() {
        let dlls = |names: &[&str]| names.iter().map(|n| n.to_string()).collect::<Vec<_>>();
        let fine = dlls(&["kernel32.dll", "api-ms-win-core-synch-l1-2-0.dll"]);
        assert!(dynamic_runtime(&fine).is_empty());
        let bad = dlls(&["vcruntime140_1.dll", "api-ms-win-crt-heap-l1-1-0.dll"]);
        assert_eq!(dynamic_runtime(&bad).len(), 2);
    }

    #[test]
    fn reads_the_version() {
        let mut details = b"VS_VERSION_INFO".to_vec();
        for n in [0xfeef_04bd_u32, 0x10000, 1 << 16 | 2, 3 << 16] {
            details.extend(n.to_le_bytes());
        }
        assert_eq!(file_version(&details).unwrap(), "1.2.3");
        assert!(file_version(&details[..20]).is_err());
    }

    #[cfg(windows)]
    #[test]
    fn another_program_is_refused() {
        let bytes = std::fs::read(std::env::current_exe().unwrap()).unwrap();
        assert!(!problems(&bytes, pe::X64).is_empty());
        assert!(!problems(b"MZ", pe::X64).is_empty());
    }

    #[test]
    fn checksum_line_is_what_sha256sum_reads() {
        assert_eq!(
            checksum_line(b"abc", "a.exe"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad  a.exe\n"
        );
    }
}
