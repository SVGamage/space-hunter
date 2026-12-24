# GPUI for the UI, with all logic in a UI-independent core crate

The UI is built on GPUI + gpui-component (GPU-rendered via DirectX on Windows, retained element tree, built-in virtualised lists) rather than egui, Slint, iced or Tauri, because it gives a native-feeling, keyboard-friendly desktop app at Zed-level performance. GPUI is pre-1.0 with thin docs and frequent API churn, so it is pinned to an exact version (`=x.y.z` from crates.io, or a git revision if needed) and upgraded only on purpose, and everything that is not drawing — scanning, the in-memory tree, Cleanup Actions, Custom Rules — lives in a `core` crate with no UI dependency, so the UI can be replaced if GPUI fails us.

Versions in use since 2026-12-23: `gpui` and `gpui_platform` 0.3.0, `gpui-component` and `gpui-kit-assets` 1.1.0, all from crates.io.

## Considered Options

- **egui**: simplest and fast, but immediate-mode and visibly non-native.
- **Tauri**: WebView2 memory cost contradicts the "fully optimized" goal.
- **Raw Win32**: most native, far too slow to build.
