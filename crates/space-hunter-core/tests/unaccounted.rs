//! What Unaccounted Space consists of, on real disks.
//!
//! See `equivalence.rs` for how to make them, then run
//! `cargo test -p space-hunter-core --test unaccounted -- --ignored --nocapture`,
//! elevated. Before `snapshot`, which formats the exFAT disk.
#![cfg(windows)]

use std::ffi::c_void;
use std::fs::{self, File, OpenOptions};
use std::io::Write;
use std::os::windows::fs::OpenOptionsExt;
use std::os::windows::io::AsRawHandle;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, PoisonError};

use space_hunter_core::scan::{
    Breakdown, CancelToken, PartKind, ScanMethod, ScanOptions, ScanProgress, ScanResult, Sureness,
    scan,
};
use space_hunter_core::tree::Tree;
use space_hunter_core::tunable::{Fact, read_facts};
use space_hunter_core::volume::{VolumeInfo, list_volumes};
use windows_sys::Win32::Storage::FileSystem::{
    DELETE, FILE_DISPOSITION_FLAG_DELETE, FILE_DISPOSITION_FLAG_POSIX_SEMANTICS,
    FILE_DISPOSITION_INFO_EX, FILE_GENERIC_READ, FileDispositionInfoEx, SetFileInformationByHandle,
};

const MIB: u64 = 1 << 20;

/// The tests change the same disk.
fn one_at_a_time() -> MutexGuard<'static, ()> {
    static LOCK: Mutex<()> = Mutex::new(());
    LOCK.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Read afresh each time, for the free space.
fn volume_at(letter: &str) -> VolumeInfo {
    let letter = letter.to_ascii_uppercase();
    list_volumes()
        .into_iter()
        .find(|v| v.root.to_ascii_uppercase().starts_with(&letter))
        .unwrap_or_else(|| panic!("no volume for {letter}"))
}

fn from_env(var: &str) -> String {
    std::env::var(var)
        .unwrap_or_else(|_| panic!("{var} not set (run `cargo xtask fixtures create`)"))
}

/// Writes dirty NTFS metadata so raw MFT reads see everything.
fn flush_volume(root: &str) {
    let device = format!(r"\\.\{}", root.trim_end_matches('\\'));
    let f = OpenOptions::new()
        .read(true)
        .write(true)
        .share_mode(3)
        .open(device)
        .expect("open volume");
    f.sync_all().expect("flush volume");
}

/// Scans the Volume with this letter and prints its parts to the log.
fn scan_with(letter: &str, method: ScanMethod) -> (VolumeInfo, ScanResult) {
    let volume = volume_at(letter);
    let options = ScanOptions {
        force_method: Some(method),
    };
    let (progress, cancel) = (ScanProgress::default(), CancelToken::default());
    let r = scan(&volume, &options, &progress, &cancel).expect("scan");
    let b = &r.breakdown;
    let used = volume.used_bytes();
    println!("{} {method:?}: used {used}, total {}", volume.root, b.total);
    for p in &b.parts {
        println!("  {:?} {:?} {}", p.kind, p.sureness, p.bytes);
    }
    let share = 100.0 * b.rest as f64 / used as f64;
    println!("  rest {} ({share:.3}%), {:?}", b.rest, b.notes);
    let sum: i64 = b.parts.iter().map(|p| p.bytes as i64).sum();
    assert_eq!(sum + b.rest, b.total);
    assert_eq!(r.unaccounted, b.total.max(0) as u64);
    (volume, r)
}

fn bytes(b: &Breakdown, kind: PartKind) -> u64 {
    b.part(kind).map_or(0, |p| p.bytes)
}

/// Allocated Size of a folder directly in the root.
fn size_of(t: &Tree, name: &str) -> Option<u64> {
    t.children(t.root())
        .find(|&n| t.name_lossy(n).eq_ignore_ascii_case(name))
        .map(|n| t.sizes(n).allocated)
}

/// A folder on the fixture disk that is removed again, whatever happens.
struct Folder(PathBuf);

impl Folder {
    fn new(letter: &str) -> Self {
        let root = volume_at(letter).root;
        let path = Path::new(&root).join(format!("unaccounted-{}", std::process::id()));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).unwrap();
        Folder(path)
    }

    fn write(&self, name: &str, len: u64) {
        let mut f = File::create(self.0.join(name)).unwrap();
        f.write_all(&vec![0xA5; len as usize]).unwrap();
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
fn an_mft_scan_leaves_almost_nothing() {
    let _one = one_at_a_time();
    let letter = from_env("SPACE_HUNTER_FIXTURE");
    flush_volume(&volume_at(&letter).root);
    let (volume, r) = scan_with(&letter, ScanMethod::Mft);
    let b = &r.breakdown;
    for kind in [
        PartKind::FileTable,
        PartKind::FolderIndexes,
        PartKind::Journals,
    ] {
        let part = b.part(kind).unwrap_or_else(|| panic!("no {kind:?}"));
        assert_eq!(part.sureness, Sureness::Exact);
    }
    assert!(
        b.rest.unsigned_abs() < volume.used_bytes() / 100,
        "rest {}",
        b.rest
    );
}

#[test]
#[ignore = "needs the NTFS fixture disk (cargo xtask fixtures create)"]
fn extra_streams_are_measured() {
    let _one = one_at_a_time();
    let letter = from_env("SPACE_HUNTER_FIXTURE");
    let folder = Folder::new(&letter);
    let root = volume_at(&letter).root;
    flush_volume(&root);
    let (_, before) = scan_with(&letter, ScanMethod::Mft);
    // With one letter, "f:more" would be a file on drive F:.
    fs::create_dir(folder.0.join("dir")).unwrap();
    folder.write("file", 10);
    folder.write("file:more", MIB);
    folder.write("dir:more", MIB);
    flush_volume(&root);
    let (_, after) = scan_with(&letter, ScanMethod::Mft);
    let streams = |r: &ScanResult| bytes(&r.breakdown, PartKind::ExtraStreams);
    assert_eq!(streams(&after) - streams(&before), 2 * MIB);
    // The files themselves keep their size (R113).
    let name = folder.0.file_name().unwrap().to_str().unwrap();
    assert_eq!(size_of(&after.tree, name), Some(16));
}

/// Deletes the file at once, as Windows 10 does, though it stays open. Its
/// name goes when the handle that deleted it is closed.
fn delete_open(path: &Path) -> File {
    let open = |access| {
        let mut options = OpenOptions::new();
        options
            .access_mode(access)
            .share_mode(7)
            .open(path)
            .unwrap()
    };
    let (stays, f) = (open(FILE_GENERIC_READ), open(DELETE));
    let info = FILE_DISPOSITION_INFO_EX {
        Flags: FILE_DISPOSITION_FLAG_DELETE | FILE_DISPOSITION_FLAG_POSIX_SEMANTICS,
    };
    // SAFETY: the handle is open and `info` is valid for the size passed.
    let ok = unsafe {
        SetFileInformationByHandle(
            f.as_raw_handle(),
            FileDispositionInfoEx,
            std::ptr::from_ref(&info).cast::<c_void>(),
            size_of_val(&info) as u32,
        )
    };
    assert_ne!(ok, 0, "{}", std::io::Error::last_os_error());
    stays
}

#[test]
#[ignore = "needs the NTFS fixture disk (cargo xtask fixtures create)"]
fn an_open_deleted_file_is_named() {
    let _one = one_at_a_time();
    let letter = from_env("SPACE_HUNTER_FIXTURE");
    let folder = Folder::new(&letter);
    folder.write("open.bin", 3 * MIB);
    let path = folder.0.join("open.bin");
    let open = delete_open(&path);
    assert!(!path.exists());
    let root = volume_at(&letter).root;
    flush_volume(&root);
    let (_, r) = scan_with(&letter, ScanMethod::Mft);
    let deleted = bytes(&r.breakdown, PartKind::DeletedOpen);
    assert_eq!(deleted, 3 * MIB);
    drop(open);
    flush_volume(&root);
    let (_, r) = scan_with(&letter, ScanMethod::Mft);
    let deleted = bytes(&r.breakdown, PartKind::DeletedOpen);
    assert_eq!(deleted, 0);
}

#[test]
#[ignore = "needs the NTFS fixture disk (cargo xtask fixtures create)"]
fn both_ways_agree() {
    let _one = one_at_a_time();
    let letter = from_env("SPACE_HUNTER_FIXTURE");
    let folder = Folder::new(&letter);
    for i in 0..5000 {
        let name = format!("{i:05} {}", "long name ".repeat(12));
        File::create(folder.0.join(name)).unwrap();
    }
    flush_volume(&volume_at(&letter).root);
    let (_, walk) = scan_with(&letter, ScanMethod::Walk);
    let (_, mft) = scan_with(&letter, ScanMethod::Mft);
    let of = |r: &ScanResult, kind| bytes(&r.breakdown, kind);
    let index = PartKind::FolderIndexes;
    assert!(of(&walk, index) > MIB);
    // System Volume Information stays closed for a Walk Scan.
    let more = of(&mft, index) - of(&walk, index);
    assert!(more < 256 << 10, "{more}");
    for kind in [PartKind::UpdateReserve, PartKind::SetAside] {
        assert_eq!(of(&walk, kind), of(&mft, kind), "{kind:?}");
    }
    let table = PartKind::FileTable;
    assert!(of(&walk, table) > 0);
    assert!(of(&walk, table) <= of(&mft, table));
}

#[test]
#[ignore = "needs the exFAT fixture disk (cargo xtask fixtures create)"]
fn exfat_folders_answer_or_are_missing() {
    let _one = one_at_a_time();
    let letter = from_env("SPACE_HUNTER_FIXTURE_EXFAT");
    let (volume, r) = scan_with(&letter, ScanMethod::Walk);
    let b = &r.breakdown;
    if let Some(index) = b.part(PartKind::FolderIndexes) {
        assert_eq!(index.bytes % u64::from(volume.bytes_per_cluster), 0);
        assert!(index.bytes <= volume.used_bytes());
    }
    assert_eq!(b.part(PartKind::FileTable), None);
    assert!(b.part(PartKind::OtherRecords).is_some());
}

/// Only reads. Nothing is tested if the Volume has no shadow storage of its
/// own, and the log says so.
#[test]
#[ignore = "scans the system Volume, elevated"]
fn restore_points_are_files_after_an_mft_scan() {
    let _one = one_at_a_time();
    let letter = std::env::var("SystemDrive").unwrap();
    let (volume, r) = scan_with(&letter, ScanMethod::Mft);
    assert_eq!(r.breakdown.part(PartKind::ShadowCopies), None);
    let facts = read_facts(&volume);
    match facts.shadow {
        Fact::Known(Some(s)) if s.on_same_volume => {
            let files = size_of(&r.tree, "System Volume Information").expect("no folder");
            println!("shadow storage {}, files {files}", s.allocated);
            assert!(files >= s.allocated);
        }
        _ => println!("NOT TESTED: no shadow storage on {}", volume.root),
    }
}
