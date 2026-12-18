// No console window in release builds on Windows.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

fn main() {
    // UI arrives with plan 4 in docs/roadmap.md.
}
