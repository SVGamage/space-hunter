//! The app replaced by a copy of itself. Opens a window for a moment.
#![cfg(windows)]

use std::fs;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use space_hunter_core::update::{Machine, Offered, prepare, tidy};
use space_hunter_core::volume::is_elevated;

const EXE: &str = env!("CARGO_BIN_EXE_space-hunter");

struct Folder(PathBuf);

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn sha256(file: &str) -> [u8; 32] {
    let out = std::process::Command::new("certutil")
        .args(["-hashfile", file, "SHA256"])
        .output()
        .unwrap();
    let text = String::from_utf8_lossy(&out.stdout).into_owned();
    let hex = text.lines().nth(1).unwrap().trim();
    std::array::from_fn(|i| u8::from_str_radix(&hex[2 * i..2 * i + 2], 16).unwrap())
}

#[test]
fn the_app_starts_in_the_place_of_the_old_one_which_goes() {
    let name = format!("space-hunter-update-{}", std::process::id());
    let folder = Folder(std::env::temp_dir().join(name));
    fs::create_dir_all(&folder.0).unwrap();
    let exe = folder.0.join("my app.exe");
    fs::copy(EXE, &exe).unwrap();
    let offered = Offered {
        machine: Machine::of_this_app(),
        size: fs::metadata(EXE).unwrap().len(),
        sha256: sha256(EXE),
    };
    let waiting = prepare(
        &exe,
        &offered,
        false,
        |_| Ok(true),
        |to| {
            std::io::copy(&mut fs::File::open(EXE)?, to)?;
            Ok(())
        },
    );
    let start = Instant::now();
    let mut new = waiting.unwrap().put_in_place().unwrap();
    println!("counted as running after {:?}", start.elapsed());
    let count = || fs::read_dir(&folder.0).unwrap().count();
    // The new one deletes what it replaced, but not as administrator.
    let until = Instant::now() + Duration::from_secs(if is_elevated() { 3 } else { 20 });
    while count() > 1 && Instant::now() < until {
        std::thread::sleep(Duration::from_millis(100));
    }
    let left = count();
    let still_runs = new.try_wait().unwrap().is_none();
    new.kill().unwrap();
    new.wait().unwrap();
    assert!(still_runs);
    assert_eq!(left, if is_elevated() { 2 } else { 1 });
    fs::copy(EXE, folder.0.join("my app.exe.7.old")).unwrap();
    let before = count();
    tidy(&exe, true, Duration::from_secs(2));
    assert_eq!(count(), before, "nothing goes as administrator");
    tidy(&exe, false, Duration::from_secs(2));
    assert_eq!(count(), 1);
    assert!(exe.exists());
}
