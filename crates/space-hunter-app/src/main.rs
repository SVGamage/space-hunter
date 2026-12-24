// No console window in release builds on Windows.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

#[cfg(windows)]
mod app;
#[cfg(windows)]
mod args;
#[cfg(windows)]
mod session;
#[cfg(windows)]
mod strings;
#[cfg(windows)]
mod ui;

#[cfg(windows)]
fn main() {
    app::run();
}

#[cfg(not(windows))]
fn main() {
    eprintln!("Space Hunter runs on Windows only");
    std::process::exit(1);
}
