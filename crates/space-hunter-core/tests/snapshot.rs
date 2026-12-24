//! Snapshots of real Volumes: the NTFS and the exFAT fixture disk.
//!
//! See `equivalence.rs` for how to make them, then run
//! `cargo test -p space-hunter-core --test snapshot -- --ignored`, elevated.
//! It formats the exFAT disk, so `equivalence` has to run before.
#![cfg(windows)]

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Mutex, MutexGuard, PoisonError};

use space_hunter_core::scan::{
    CancelToken, ScanMethod, ScanOptions, ScanProgress, ScanResult, scan,
};
use space_hunter_core::snapshot::{
    Change, ChangeId, ChangeState, Comparison, Snapshot, SnapshotInfo, Store, compare,
};
use space_hunter_core::system::now_filetime;
use space_hunter_core::tree::Tree;
use space_hunter_core::volume::{VolumeInfo, list_volumes};

const MIB: usize = 1 << 20;

/// The tests change the same two disks.
fn one_at_a_time() -> MutexGuard<'static, ()> {
    static LOCK: Mutex<()> = Mutex::new(());
    LOCK.lock().unwrap_or_else(PoisonError::into_inner)
}

fn volume_at(letter: &str) -> VolumeInfo {
    let letter = letter.to_ascii_uppercase();
    list_volumes()
        .into_iter()
        .find(|v| v.root.to_ascii_uppercase().starts_with(&letter))
        .unwrap_or_else(|| panic!("no volume for {letter}"))
}

fn letter_from_env(var: &str) -> String {
    std::env::var(var)
        .unwrap_or_else(|_| panic!("{var} not set (run `cargo xtask fixtures create`)"))
}

/// Writes dirty NTFS metadata so raw MFT reads see everything.
fn flush_volume(root: &str) {
    use std::os::windows::fs::OpenOptionsExt;
    let device = format!(r"\\.\{}", root.trim_end_matches('\\'));
    let f = fs::OpenOptions::new()
        .read(true)
        .write(true)
        .share_mode(3)
        .open(device)
        .expect("open volume");
    f.sync_all().expect("flush volume");
}

fn scan_with(volume: &VolumeInfo, method: ScanMethod) -> ScanResult {
    let options = ScanOptions {
        force_method: Some(method),
    };
    scan(
        volume,
        &options,
        &ScanProgress::default(),
        &CancelToken::default(),
    )
    .expect("scan")
}

fn info(volume: &VolumeInfo, scan: &ScanResult) -> SnapshotInfo {
    SnapshotInfo::of(volume, scan, now_filetime()).expect("a serial number")
}

fn diff(before: &Snapshot, now: &ScanResult) -> Comparison {
    compare(before, &now.tree, &CancelToken::default()).expect("not cancelled")
}

fn find(c: &Comparison, path: &[&str]) -> Option<Change> {
    let child = |id: ChangeId, name: &&str| {
        let name: Vec<u16> = name.encode_utf16().collect();
        c.children(id).find(|&n| c.name(n) == name)
    };
    path.iter().try_fold(c.root(), child).map(|id| c.get(id))
}

/// A folder that is removed again, whatever happens.
struct Folder(PathBuf);

impl Folder {
    fn new(path: PathBuf) -> Self {
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).unwrap();
        Folder(path)
    }

    fn temp(tag: &str) -> Self {
        let name = format!("sh-snapshot-{}-{tag}", std::process::id());
        Folder::new(std::env::temp_dir().join(name))
    }

    fn write(&self, name: &str, mib: usize) {
        let mut f = fs::File::create(self.0.join(name)).unwrap();
        std::io::Write::write_all(&mut f, &vec![0xA5; mib * MIB]).unwrap();
        f.sync_all().unwrap();
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
#[ignore = "needs the NTFS fixture disk (cargo xtask fixtures create)"]
fn known_changes_are_found() {
    let _alone = one_at_a_time();
    let volume = volume_at(&letter_from_env("SPACE_HUNTER_FIXTURE"));
    for method in [ScanMethod::Walk, ScanMethod::Mft] {
        let saved = Folder::temp("known");
        let store = Store::new(&saved.0);
        let own = Folder::new(Path::new(&volume.root).join("snapshot-test"));
        own.write("grows", 2);
        own.write("goes", 4);
        own.write("a-counted", 3);
        fs::hard_link(own.0.join("a-counted"), own.0.join("b-other")).unwrap();
        flush_volume(&volume.root);
        let first = scan_with(&volume, method);
        store
            .save(&Snapshot::of(&first.tree, info(&volume, &first)))
            .unwrap();
        drop(first);

        own.write("grows", 5);
        own.write("new", 6);
        fs::remove_file(own.0.join("goes")).unwrap();
        fs::remove_file(own.0.join("a-counted")).unwrap();
        flush_volume(&volume.root);
        let second = scan_with(&volume, method);

        let list = store.list().unwrap();
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].info.volume, info(&volume, &second).volume);
        let c = diff(&store.load(&list[0]).unwrap(), &second);
        let at = |name| {
            let found = find(&c, &["snapshot-test", name]);
            let found = found.unwrap_or_else(|| panic!("{method:?}: no {name}"));
            (found.state, found.change / MIB as i64)
        };
        assert_eq!(at("grows"), (ChangeState::Changed, 3));
        assert_eq!(at("new"), (ChangeState::NewOrWasSmall, 6));
        assert_eq!(at("goes"), (ChangeState::Gone, -4));
        // Nothing was freed: the other path has the file still.
        assert_eq!(at("a-counted"), (ChangeState::Gone, -3));
        assert_eq!(at("b-other"), (ChangeState::LinkMoved, 3));
        let whole = find(&c, &["snapshot-test"]).unwrap();
        assert_eq!(whole.change, 5 * MIB as i64, "{method:?}");
    }
}

/// R60. The most important one: the first Scan as administrator must not
/// "find" growth that was there all along.
#[test]
#[ignore = "needs the NTFS fixture disk (cargo xtask fixtures create)"]
fn walk_against_mft_shows_no_change() {
    let _alone = one_at_a_time();
    let volume = volume_at(&letter_from_env("SPACE_HUNTER_FIXTURE"));
    flush_volume(&volume.root);
    let walk = scan_with(&volume, ScanMethod::Walk);
    let mft = scan_with(&volume, ScanMethod::Mft);
    for (before, now) in [(&walk, &mft), (&mft, &walk)] {
        let snapshot = Snapshot::of(&before.tree, info(&volume, before));
        let c = diff(&snapshot, now);
        let root = c.get(c.root());
        println!(
            "{:?} to {:?}: change {}, not compared {}",
            before.method, now.method, root.change, root.not_compared
        );
        for id in c.children(c.root()) {
            let name = String::from_utf16_lossy(c.name(id));
            let change = c.get(id);
            assert_eq!(change.state, ChangeState::NotCompared, "{name}: {change:?}");
        }
        assert_eq!(root.change, 0);
    }
}

fn run(program: &str, args: &[&str]) -> String {
    let out = Command::new(program).args(args).output().unwrap();
    let text = String::from_utf8_lossy(&out.stdout).into_owned();
    assert!(out.status.success(), "{program} {args:?}: {text}");
    text
}

/// Gives a Volume another letter until dropped.
struct Moved {
    device: String,
    from: String,
    to: String,
}

impl Moved {
    fn new(from: &str) -> Self {
        let from = format!("{}\\", from.trim_end_matches('\\'));
        let to = ('D'..='Y')
            .map(|l| format!("{l}:\\"))
            .find(|r| !Path::new(r).exists() && *r != from)
            .expect("a free letter");
        let device = run("mountvol", &[&from, "/L"]).trim().to_string();
        assert!(device.starts_with(r"\\?\Volume{"), "{device}");
        run("mountvol", &[&from, "/D"]);
        let moved = Moved { device, from, to };
        run("mountvol", &[&moved.to, &moved.device]);
        moved
    }
}

impl Drop for Moved {
    fn drop(&mut self) {
        let mount = |args: &[&str]| Command::new("mountvol").args(args).output();
        let _ = mount(&[&self.to, "/D"]);
        let _ = mount(&[&self.from, &self.device]);
    }
}

/// The entries of the root whose size changed, and by how much.
fn changed_at_the_top(before: &Tree, now: &Tree) -> BTreeMap<String, i64> {
    let mut changed = BTreeMap::new();
    for (tree, sign) in [(before, -1), (now, 1)] {
        for id in tree.children(tree.root()) {
            let size = tree.sizes(id).allocated as i64;
            *changed.entry(tree.name_lossy(id)).or_default() += sign * size;
        }
    }
    changed.retain(|_, change| *change != 0);
    changed
}

/// As a USB stick that gets another letter.
#[test]
#[ignore = "needs the exFAT fixture disk (cargo xtask fixtures create)"]
fn exfat_is_recognised_again() {
    let _alone = one_at_a_time();
    let letter = letter_from_env("SPACE_HUNTER_FIXTURE_EXFAT");
    let volume = volume_at(&letter);
    let own = Folder::new(Path::new(&volume.root).join("snapshot-test"));
    own.write("f", 2);
    let first = scan_with(&volume, ScanMethod::Walk);
    let before = Snapshot::of(&first.tree, info(&volume, &first));

    let moved = Moved::new(&letter);
    let there = volume_at(&moved.to);
    let second = scan_with(&there, ScanMethod::Walk);
    let after = info(&there, &second);
    assert_eq!(after.volume, before.info.volume);
    assert_ne!(after.root, before.info.root);
    let c = diff(&before, &second);
    assert!(c.is_empty());
    // Changes this small are not listed, so the Scans have to tell.
    let changed = changed_at_the_top(&first.tree, &second.tree);
    println!("changed: {changed:?}");
    // Windows adds its own folder to a new disk whenever it gets to it.
    let ours = changed
        .iter()
        .find(|(name, _)| *name != "System Volume Information");
    assert_eq!(ours, None);
    let by_windows: i64 = changed.values().sum();
    assert_eq!(c.get(c.root()).change, by_windows);
}

#[test]
#[ignore = "formats the exFAT fixture disk (cargo xtask fixtures create)"]
fn formatted_volume_starts_anew() {
    let _alone = one_at_a_time();
    let letter = letter_from_env("SPACE_HUNTER_FIXTURE_EXFAT");
    let volume = volume_at(&letter);
    // Never anything but the fixture.
    assert_eq!(volume.label, "SHEXFAT");
    assert!(volume.total_bytes <= 64 * MIB as u64);
    let drive = volume.root.trim_end_matches('\\');
    run(
        "format.com",
        &[drive, "/FS:exFAT", "/V:SHEXFAT", "/Q", "/Y"],
    );
    let after = volume_at(&letter);
    assert!(after.serial.is_some());
    assert_ne!(after.serial, volume.serial);
}
