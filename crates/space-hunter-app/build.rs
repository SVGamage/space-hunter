/// Imported by GPUI or the core, and not on Windows' list of DLLs that always come from
/// System32 (`KnownDLLs`).
const DELAYED: &[&str] = &[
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
    "virtdisk.dll",
    "winmm.dll",
    "wtsapi32.dll",
];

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
    }
}
