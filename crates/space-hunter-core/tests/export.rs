//! Exported files on real disks.
//!
//! See `equivalence.rs` for how to make them, then run
//! `cargo test -p space-hunter-core --test export -- --include-ignored`,
//! elevated.
#![cfg(windows)]

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::Command;

use space_hunter_core::export::{NewFile, PlaceError, Target};
use space_hunter_core::system::free_bytes;
use space_hunter_core::volume::{VolumeInfo, is_elevated, list_volumes};

const MIB: u64 = 1 << 20;

/// The Volume with the letter in `var`. These tests fill it up, so it must be
/// one of the small ones made for tests.
fn test_disk(var: &str) -> VolumeInfo {
    let letter = std::env::var(var)
        .unwrap_or_else(|_| panic!("{var} not set (run `cargo xtask fixtures create`)"))
        .to_ascii_uppercase();
    let volume = list_volumes()
        .into_iter()
        .find(|v| v.root.to_ascii_uppercase().starts_with(&letter))
        .unwrap_or_else(|| panic!("no volume for {letter}"));
    assert!(volume.total_bytes < 4096 * MIB, "not a test disk");
    volume
}

/// A folder that is removed again, whatever happens.
struct Folder(PathBuf);

impl Folder {
    fn new(path: PathBuf) -> Self {
        fs::create_dir_all(&path).unwrap();
        Folder(path)
    }

    fn names(&self) -> Vec<String> {
        let entries = fs::read_dir(&self.0).unwrap();
        let mut names: Vec<String> = entries
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .collect();
        names.sort();
        names
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn save(file: &Path, replace: bool) -> Result<PathBuf, PlaceError> {
    let target = Target {
        file: file.to_path_buf(),
        replace,
    };
    let mut new = NewFile::create(&target, 10, true)?;
    new.write_all(b"new")?;
    new.finish()
}

/// Files made as administrator can be opened and deleted by the user.
#[test]
fn permissions_come_from_the_folder() {
    let name = format!("sh-export-{}", std::process::id());
    let temp = fs::canonicalize(std::env::temp_dir()).unwrap();
    let temp = temp
        .to_string_lossy()
        .trim_start_matches(r"\\?\")
        .to_string();
    let folder = Folder::new(Path::new(&temp).join(name));
    // What a new folder in the temp folder passes on is not the same on every
    // PC. So this one gets a right to pass on. It may keep others as well.
    let set = Command::new("icacls")
        .arg(&folder.0)
        .args(["/inheritance:r", "/grant", "*S-1-5-32-545:(OI)(CI)F"])
        .output()
        .unwrap();
    assert!(set.status.success(), "{set:?}");
    let file = save(&folder.0.join("a.csv"), false).unwrap();
    let out = Command::new("icacls").arg(&file).output().unwrap();
    let text = String::from_utf8_lossy(&out.stdout);
    let rights: Vec<&str> = text.lines().filter(|l| l.contains(":(")).collect();
    // The defaults of the account would not be marked as inherited.
    assert!(!rights.is_empty(), "{text}");
    assert!(rights.iter().all(|l| l.contains(":(I)(F)")), "{text}");
}

#[test]
#[ignore = "needs the fixture disks (cargo xtask fixtures create)"]
fn a_full_volume_leaves_the_old_file() {
    let volume = test_disk("SPACE_HUNTER_FIXTURE");
    let folder = Folder::new(Path::new(&volume.root).join("export-full"));
    let file = folder.0.join("a.csv");
    fs::write(&file, "old").unwrap();
    let target = Target {
        file: file.clone(),
        replace: true,
    };
    let mut new = NewFile::create(&target, 10, is_elevated()).unwrap();
    // Others fill the disk after the export has begun.
    let free = free_bytes(&volume.root).unwrap();
    let filler = fs::File::create(folder.0.join("filler")).unwrap();
    filler.set_len(free.saturating_sub(16 * MIB)).unwrap();
    let part = vec![b'x'; MIB as usize];
    let failed = (0..64).find_map(|_| new.write_all(&part).err());
    assert!(failed.is_some(), "the disk was not full");
    drop(new);
    assert_eq!(fs::read(&file).unwrap(), b"old");
    assert_eq!(folder.names(), ["a.csv", "filler"]);
}

#[test]
#[ignore = "needs the fixture disks (cargo xtask fixtures create)"]
fn works_on_exfat() {
    let volume = test_disk("SPACE_HUNTER_FIXTURE_EXFAT");
    let folder = Folder::new(Path::new(&volume.root).join("export-exfat"));
    let file = folder.0.join("a.csv");
    save(&file, false).unwrap();
    assert!(matches!(save(&file, false), Err(PlaceError::Exists)));
    save(&file, true).unwrap();
    assert_eq!(fs::read(&file).unwrap(), b"new");
    assert_eq!(folder.names(), ["a.csv"]);
    // And right in the Volume's own folder.
    let file = Path::new(&volume.root).join("export-root.csv");
    let saved = save(&file, true);
    let _ = fs::remove_file(&file);
    saved.unwrap();
}
