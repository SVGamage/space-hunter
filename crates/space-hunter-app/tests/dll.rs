//! DLLs next to the .exe are never loaded: a portable .exe often sits in
//! Downloads, and it may run as administrator.
//!
//! Opens a window for a moment. Debug builds only: `--exit-after-start`
//! does not exist in a release build.
#![cfg(all(windows, debug_assertions))]

use std::path::{Path, PathBuf};
use std::process::Command;

/// Starts `exe`, and gives the DLLs it had loaded after a few frames.
fn modules(exe: &Path) -> Vec<PathBuf> {
    let out = Command::new(exe)
        .arg("--exit-after-start")
        .output()
        .unwrap();
    let text = String::from_utf8_lossy(&out.stdout);
    let modules: Vec<PathBuf> = text
        .lines()
        .filter_map(|l| l.strip_prefix("module: "))
        .map(PathBuf::from)
        .collect();
    assert!(
        out.status.success() && !modules.is_empty(),
        "{}: {}",
        out.status,
        String::from_utf8_lossy(&out.stderr)
    );
    modules
}

/// Direct3D's debugging aids, which it takes from the .exe's folder by
/// design. GPUI asks for them in debug builds only.
const DEBUG_LAYERS: &[&str] = &["dxgidebug.dll", "d3d11_3sdklayers.dll"];

struct TempDir(PathBuf);

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn lower(p: &Path) -> String {
    p.to_string_lossy().to_lowercase()
}

#[test]
fn planted_dll_is_not_loaded() {
    let dir =
        TempDir(std::env::temp_dir().join(format!("space-hunter-dll-{}", std::process::id())));
    std::fs::create_dir_all(&dir.0).unwrap();
    let exe = dir.0.join("space-hunter.exe");
    std::fs::copy(env!("CARGO_BIN_EXE_space-hunter"), &exe).unwrap();

    // Real copies, which would load without complaint.
    let windows = std::env::var("SystemRoot").unwrap().to_lowercase();
    let mut planted = 0;
    for m in modules(&exe) {
        let is_dll = m.extension().is_some_and(|e| e.eq_ignore_ascii_case("dll"));
        let name = m.file_name().unwrap();
        if is_dll
            && lower(&m).starts_with(&windows)
            && !DEBUG_LAYERS.contains(&lower(Path::new(name)).as_str())
        {
            std::fs::copy(&m, dir.0.join(name)).unwrap();
            planted += 1;
        }
    }
    assert!(planted > 10, "only {planted} DLLs to plant");

    let from_here: Vec<PathBuf> = modules(&exe)
        .into_iter()
        .filter(|m| m.file_name() != exe.file_name() && lower(m).starts_with(&lower(&dir.0)))
        .collect();
    assert!(from_here.is_empty(), "{from_here:?}");
}

/// Nothing connects before the user asks for it (ADR 0007).
#[test]
fn winhttp_is_not_loaded_at_start() {
    let loaded = modules(Path::new(env!("CARGO_BIN_EXE_space-hunter")));
    let web = |m: &&PathBuf| lower(m).ends_with(r"\winhttp.dll");
    assert_eq!(loaded.iter().find(web), None);
}
