/// Imported by GPUI or the core, and not on Windows' list of DLLs that always come from
/// System32 (`KnownDLLs`).
const DELAYED: &[&str] = &[
    "bcrypt.dll",
    "d3d11.dll",
    "dcomp.dll",
    "dwmapi.dll",
    "dwrite.dll",
    "dxgi.dll",
    "icuuc.dll",
    "powrprof.dll",
    "propsys.dll",
    "uiautomationcore.dll",
    "userenv.dll",
    "version.dll",
    "virtdisk.dll",
    // Only when the user asks for an update (ADR 0007).
    "winhttp.dll",
    "winmm.dll",
    "wtsapi32.dll",
];

const ICON: &str = "assets/icon.ico";

/// What Windows shows about the .exe. No manifest: GPUI brings one, and a
/// second one would clash with it.
fn resources() {
    println!("cargo::rerun-if-changed={ICON}");
    let mut res = winresource::WindowsResource::new();
    // GPUI gives its window the icon with this number.
    res.set_icon_with_id(ICON, "1");
    // The version comes from Cargo.toml by itself. 0x409 is US English.
    res.set_language(0x409);
    res.set("ProductName", "Space Hunter");
    res.set("FileDescription", "Space Hunter");
    res.set("OriginalFilename", "space-hunter.exe");
    let copyright = "Copyright (c) 2026 Space Hunter contributors";
    res.set("LegalCopyright", copyright);
    if let Err(e) = res.compile_for("space-hunter") {
        panic!("cannot build in the icon: {e}. It needs rc.exe, a part of the Windows SDK.");
    }
}

fn main() {
    println!("cargo::rerun-if-changed=build.rs");
    let var = |name| std::env::var(name).unwrap_or_default();
    if var("CARGO_CFG_TARGET_OS") == "windows" && var("CARGO_CFG_TARGET_ENV") == "msvc" {
        // Load the DLLs in the import table from System32 only
        // (LOAD_LIBRARY_SEARCH_SYSTEM32), not from the .exe's folder.
        println!("cargo::rustc-link-arg-bins=/DEPENDENTLOADFLAG:0x800");
        // That flag does not cover the DLLs those load in turn. Loading them
        // on first use puts it after `restrict_dll_search`, which does.
        for dll in DELAYED {
            println!("cargo::rustc-link-arg-bins=/DELAYLOAD:{dll}");
        }
        println!("cargo::rustc-link-arg-bins=delayimp.lib");
        resources();
    }
}
