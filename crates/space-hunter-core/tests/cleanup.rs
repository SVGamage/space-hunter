//! Cleanup end to end on the NTFS fixture disk.
//!
//! Needs `cargo xtask fixtures create` first (elevated), which lays out a
//! fake profile and Windows folder under `cleanup\` and prints
//! `SPACE_HUNTER_FIXTURE=<letter>:`; export it, then run (elevated)
//! `cargo test -p space-hunter-core --test cleanup -- --ignored`.
//!
//! `fixture_duplicates_end_to_end` also needs `SPACE_HUNTER_FIXTURE_EXFAT`.
//!
//! `fixture_recycle_overflow_is_refused` also needs
//! `SPACE_HUNTER_SYSTEM_TESTS=1`: it sets the current user's Recycle Bin
//! settings for the fixture Volume only (`BitBucket\Volume\{guid}`) and puts
//! them back when it ends.
#![cfg(windows)]

use std::path::{Path, PathBuf};
use std::sync::Mutex;

use space_hunter_core::cleanup::{
    Basket, CleanupPlan, CleanupProgress, Environment, ItemStatus, PlanWarning, ProtectedPaths,
    ProtectionIndex, RiskLevel, Rules, RunContext, Sources, UserProfile, builtin_categories, find,
    run_plan,
};
use space_hunter_core::duplicates::{OnVolume, SearchOptions, SearchProgress, candidates, search};
use space_hunter_core::scan::{CancelToken, ScanOptions, ScanProgress, mft_scan, scan};
use space_hunter_core::system::now_filetime;
use space_hunter_core::tree::{NodeId, Tree};
use space_hunter_core::volume::{VolumeInfo, lanes, list_volumes};

/// The tests change the fixture; one at a time.
static FIXTURE: Mutex<()> = Mutex::new(());

fn u16s(s: &str) -> Vec<u16> {
    s.encode_utf16().collect()
}

/// The fixture Volume named by `SPACE_HUNTER_FIXTURE`.
fn fixture_volume() -> VolumeInfo {
    volume_named_by("SPACE_HUNTER_FIXTURE")
}

fn volume_named_by(var: &str) -> VolumeInfo {
    let letter = std::env::var(var)
        .unwrap_or_else(|_| panic!("{var} not set (run `cargo xtask fixtures create`)"));
    list_volumes()
        .into_iter()
        .find(|v| {
            v.root
                .to_ascii_uppercase()
                .starts_with(&letter.to_ascii_uppercase())
        })
        .unwrap_or_else(|| panic!("no volume for {letter}"))
}

/// Writes dirty NTFS metadata so raw MFT reads see everything.
fn flush_volume(root: &str) {
    use std::fs::OpenOptions;
    use std::os::windows::fs::OpenOptionsExt;
    let device = format!(r"\\.\{}", root.trim_end_matches('\\'));
    let f = OpenOptions::new()
        .read(true)
        .write(true)
        .share_mode(3)
        .open(device)
        .expect("open volume");
    f.sync_all().expect("flush volume");
}

fn scan_fixture(vol: &VolumeInfo) -> Tree {
    flush_volume(&vol.root);
    mft_scan(vol, &ScanProgress::default(), &CancelToken::default()).expect("mft scan")
}

/// `X:` from `X:\`.
fn drive(vol: &VolumeInfo) -> String {
    vol.root.trim_end_matches('\\').to_string()
}

/// A fresh temp folder for the log, off the fixture.
fn log_path(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("sh-cleanup-e2e-{}-{tag}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("create log folder");
    dir.join("space-hunter.log")
}

/// Windows at `X:\cleanup\Windows`, one profile `X:\cleanup\Users\t`, no
/// sync roots, and the log as the app's only file.
fn fixture_env(vol: &VolumeInfo, log: &Path) -> Environment {
    let x = drive(vol);
    Environment {
        volume_root: u16s(&x),
        windir: Some(u16s(&format!(r"{x}\cleanup\Windows"))),
        program_data: None,
        program_files: Vec::new(),
        users: vec![UserProfile {
            sid: "S-1-5-21-1000-1000-1000-1001".to_string(),
            path: u16s(&format!(r"{x}\cleanup\Users\t")),
        }],
        current_user: Some(0),
        sync_roots: Vec::new(),
        stores: Vec::new(),
        app_files: vec![u16s(&log.display().to_string())],
        now: now_filetime(),
    }
}

fn child(t: &Tree, from: NodeId, name: &str) -> NodeId {
    t.children(from)
        .find(|&c| t.name_lossy(c).eq_ignore_ascii_case(name))
        .unwrap_or_else(|| panic!("missing {name}"))
}

#[test]
#[ignore = "needs the NTFS fixture disk (cargo xtask fixtures create), elevated"]
fn fixture_safe_cleanup() {
    let _one = FIXTURE.lock().unwrap_or_else(|e| e.into_inner());
    let vol = fixture_volume();
    let x = drive(&vol);
    let c = PathBuf::from(format!(r"{x}\cleanup"));
    let p = |rel: &str| c.join(rel);
    assert!(
        p(r"Users\t\AppData\Local\Temp\old.tmp").exists(),
        "the fixture has no cleanup layout (or this test already ran on it)"
    );

    let tree = scan_fixture(&vol);
    let log = log_path("safe");
    let env = fixture_env(&vol, &log);
    let protection = ProtectionIndex::new(&ProtectedPaths::builtin(&env));
    let rules = Rules {
        categories: builtin_categories(),
        custom: &[],
    };
    let findings = find(&tree, &rules, &protection, &env);
    for f in &findings {
        let paths: Vec<String> = f
            .targets
            .iter()
            .map(|t| String::from_utf16_lossy(&t.path))
            .collect();
        println!(
            "finding {:?} {:?} blocked={} {paths:?}",
            f.source, f.risk, f.blocked
        );
    }

    let mut plan = CleanupPlan::new(&env.volume_root);
    for f in findings.iter().filter(|f| f.risk == RiskLevel::Safe) {
        let i = plan.add_finding(f, None).expect("add finding");
        // The runner may have a browser open; the warning is not under test.
        let apps = plan.items()[i].warn_if_running.clone();
        plan.acknowledge_running(i, &apps);
    }
    assert!(!plan.items().is_empty(), "no Safe findings on the fixture");

    let ctx = RunContext {
        volume: &vol,
        env: &env,
        protection: &protection,
        revert_path: log.with_extension("revert"),
        log_path: log.clone(),
    };
    let report = run_plan(
        &plan,
        &ctx,
        &CleanupProgress::default(),
        &CancelToken::default(),
    )
    .expect("run plan");
    for r in &report.items {
        let item = &plan.items()[r.item];
        println!(
            "item {} {}: {:?} freed={} files={} skipped={:?}",
            r.item, item.name, r.status, r.freed_now, r.files, r.skipped
        );
    }

    for gone in [
        r"Users\t\AppData\Local\Temp\old.tmp",
        r"Users\t\AppData\Local\Google\Chrome\User Data\Default\Cache\Cache_Data\f_000001",
        r"Users\t\code\app\node_modules",
        r"Windows\Temp\old.log",
    ] {
        // `symlink_metadata` sees a junction left behind, too.
        assert!(p(gone).symlink_metadata().is_err(), "still there: {gone}");
    }
    for kept in [
        r"Users\t\AppData\Local\Temp\new.tmp",
        r"Users\t\AppData\Local\Temp",
        r"Users\t\AppData\Local\Google\Chrome\User Data\Default\Cache",
        r"Users\t\code\app\package.json",
        r"Users\t\code\lib\node_modules\x",
        r"Windows\System32\keep.dll",
        r"Windows\Temp",
        r"outside\precious.txt",
    ] {
        assert!(p(kept).exists(), "removed: {kept}");
    }

    let text = std::fs::read_to_string(&log).expect("read log");
    assert!(
        text.lines().any(|l| l.starts_with("RUN end ")),
        "no RUN end line:\n{text}"
    );
    assert!(
        report.free_space_delta >= 0,
        "free_space_delta {}",
        report.free_space_delta
    );
    assert!(!report.cancelled);
    assert_eq!(report.log_error, None);
    assert!(
        text.lines().any(|l| l.starts_with("TARGET begin ")),
        "no TARGET begin line:\n{text}"
    );
}

/// The current user's Recycle Bin settings for one Volume, put back on drop.
struct BitBucketGuard {
    key: Vec<u16>,
    key_existed: bool,
    previous: Vec<(&'static str, Option<u32>)>,
}

mod reg {
    use windows_sys::Win32::Foundation::ERROR_SUCCESS;
    use windows_sys::Win32::System::Registry::{
        HKEY, HKEY_CURRENT_USER, KEY_READ, REG_DWORD, RRF_RT_REG_DWORD, RegCloseKey,
        RegDeleteKeyValueW, RegDeleteKeyW, RegGetValueW, RegOpenKeyExW, RegSetKeyValueW,
    };

    pub fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(Some(0)).collect()
    }

    pub fn key_exists(key: &[u16]) -> bool {
        let mut h: HKEY = std::ptr::null_mut();
        // SAFETY: `key` is NUL terminated and `h` is an out-pointer.
        let rc = unsafe { RegOpenKeyExW(HKEY_CURRENT_USER, key.as_ptr(), 0, KEY_READ, &mut h) };
        if rc == ERROR_SUCCESS {
            // SAFETY: opened above, closed once.
            unsafe { RegCloseKey(h) };
            true
        } else {
            false
        }
    }

    pub fn get(key: &[u16], value: &str) -> Option<u32> {
        let value = wide(value);
        let mut data = 0u32;
        let mut size = 4u32;
        // SAFETY: the names are NUL terminated and `data` holds `size` bytes.
        let rc = unsafe {
            RegGetValueW(
                HKEY_CURRENT_USER,
                key.as_ptr(),
                value.as_ptr(),
                RRF_RT_REG_DWORD,
                std::ptr::null_mut(),
                (&mut data as *mut u32).cast(),
                &mut size,
            )
        };
        (rc == ERROR_SUCCESS).then_some(data)
    }

    pub fn set(key: &[u16], value: &str, data: u32) {
        let value = wide(value);
        // SAFETY: the names are NUL terminated and `data` is 4 bytes.
        let rc = unsafe {
            RegSetKeyValueW(
                HKEY_CURRENT_USER,
                key.as_ptr(),
                value.as_ptr(),
                REG_DWORD,
                (&data as *const u32).cast(),
                4,
            )
        };
        assert_eq!(
            rc,
            ERROR_SUCCESS,
            "set {}",
            String::from_utf16_lossy(&value)
        );
    }

    pub fn delete_value(key: &[u16], value: &str) {
        let value = wide(value);
        // SAFETY: the names are NUL terminated.
        unsafe { RegDeleteKeyValueW(HKEY_CURRENT_USER, key.as_ptr(), value.as_ptr()) };
    }

    pub fn delete_key(key: &[u16]) {
        // SAFETY: `key` is NUL terminated.
        unsafe { RegDeleteKeyW(HKEY_CURRENT_USER, key.as_ptr()) };
    }
}

impl BitBucketGuard {
    /// Sets DWORD `values` under `BitBucket\Volume\{guid}` for `vol`.
    fn set(vol: &VolumeInfo, values: &[(&'static str, u32)]) -> Self {
        let guid = volume_guid(&vol.root);
        let key = reg::wide(&format!(
            r"Software\Microsoft\Windows\CurrentVersion\Explorer\BitBucket\Volume\{guid}"
        ));
        let key_existed = reg::key_exists(&key);
        let previous = values
            .iter()
            .map(|&(n, _)| (n, reg::get(&key, n)))
            .collect();
        let guard = BitBucketGuard {
            key,
            key_existed,
            previous,
        };
        for &(name, data) in values {
            reg::set(&guard.key, name, data);
        }
        guard
    }
}

impl Drop for BitBucketGuard {
    fn drop(&mut self) {
        if !self.key_existed {
            reg::delete_key(&self.key);
            return;
        }
        for &(name, old) in &self.previous {
            match old {
                Some(v) => reg::set(&self.key, name, v),
                None => reg::delete_value(&self.key, name),
            }
        }
    }
}

/// `{…}` of the Volume mounted at `root` (`X:\`).
fn volume_guid(root: &str) -> String {
    use windows_sys::Win32::Storage::FileSystem::GetVolumeNameForVolumeMountPointW;
    let mut mount = root.to_string();
    if !mount.ends_with('\\') {
        mount.push('\\');
    }
    let mount = reg::wide(&mount);
    let mut name = [0u16; 64];
    // SAFETY: `mount` is NUL terminated and `name` is writable for its length.
    let ok = unsafe {
        GetVolumeNameForVolumeMountPointW(mount.as_ptr(), name.as_mut_ptr(), name.len() as u32)
    };
    assert_ne!(ok, 0, "{}", std::io::Error::last_os_error());
    let end = name.iter().position(|&c| c == 0).unwrap_or(name.len());
    let s = String::from_utf16_lossy(&name[..end]);
    let open = s.find('{').expect("volume GUID");
    let close = s.find('}').expect("volume GUID");
    s[open..=close].to_string()
}

#[test]
#[ignore = "needs the NTFS fixture disk and SPACE_HUNTER_SYSTEM_TESTS=1"]
fn fixture_recycle_overflow_is_refused() {
    let vol = fixture_volume();
    if std::env::var_os("SPACE_HUNTER_SYSTEM_TESTS").is_none() {
        eprintln!("skipped: set SPACE_HUNTER_SYSTEM_TESTS=1 (changes Recycle Bin settings)");
        return;
    }
    let _one = FIXTURE.lock().unwrap_or_else(|e| e.into_inner());
    let big = PathBuf::from(&vol.root).join("big.bin");
    assert_eq!(std::fs::metadata(&big).expect("big.bin").len(), 8 << 20);

    let _bin = BitBucketGuard::set(&vol, &[("MaxCapacity", 1), ("NukeOnDelete", 0)]);
    let tree = scan_fixture(&vol);
    let log = log_path("overflow");
    let env = fixture_env(&vol, &log);
    let protection = ProtectionIndex::new(&ProtectedPaths::builtin(&env));
    let mut plan = CleanupPlan::new(&env.volume_root);
    let node = child(&tree, tree.root(), "big.bin");
    plan.add_hand_picked(&tree, node, &protection)
        .expect("hand-pick big.bin");

    let ctx = RunContext {
        volume: &vol,
        env: &env,
        protection: &protection,
        revert_path: log.with_extension("revert"),
        log_path: log,
    };
    let report = run_plan(
        &plan,
        &ctx,
        &CleanupProgress::default(),
        &CancelToken::default(),
    )
    .expect("run plan");
    assert!(
        matches!(
            report.items[0].status,
            ItemStatus::NotRun(PlanWarning::RecycleOverflow { item: 0, .. })
        ),
        "{:?}",
        report.items[0].status
    );
    assert!(big.exists(), "big.bin was disposed of");
    assert_eq!(report.sent_to_bin, 0);
}

#[test]
#[ignore = "needs both fixture disks (cargo xtask fixtures create), elevated"]
fn fixture_duplicates_end_to_end() {
    let _one = FIXTURE.lock().unwrap_or_else(|e| e.into_inner());
    for (var, ntfs) in [
        ("SPACE_HUNTER_FIXTURE", true),
        ("SPACE_HUNTER_FIXTURE_EXFAT", false),
    ] {
        copies_go_and_one_stays(&volume_named_by(var), ntfs);
    }
}

fn copies_go_and_one_stays(vol: &VolumeInfo, ntfs: bool) {
    let dir = PathBuf::from(&vol.root).join("duplicates-test");
    let _ = std::fs::remove_dir_all(&dir);
    let len = 300_000;
    let contents = |seed: usize| -> Vec<u8> { (0..len).map(|i| (i / seed % 251) as u8).collect() };
    let write = |name: &str, seed| {
        let p = dir.join(name);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(&p, contents(seed)).unwrap();
        p
    };
    for name in [r"one\a.bin", r"two\a.bin", r"three\a.bin"] {
        write(name, 7);
    }
    write("b.bin", 11);
    write(r"two\b.bin", 11);
    let single = write("single.bin", 13);
    if ntfs {
        std::fs::hard_link(dir.join("b.bin"), dir.join("linked.bin")).unwrap();
        let compact = std::process::Command::new("compact")
            .args(["/C", "/Q"])
            .arg(dir.join(r"two\a.bin"))
            .output()
            .unwrap();
        assert!(compact.status.success());
    }

    flush_volume(&vol.root);
    let cancel = CancelToken::default();
    let options = ScanOptions::default();
    let result = scan(vol, &options, &ScanProgress::default(), &cancel).expect("scan");
    let tree = &result.tree;
    let log = log_path("duplicates");
    let env = fixture_env(vol, &log);
    let protection = ProtectionIndex::new(&ProtectedPaths::builtin(&env));
    let options = SearchOptions {
        under: child(tree, tree.root(), "duplicates-test"),
        min_size: 1,
    };
    let files = candidates(tree, &env, &protection, &[], &options);
    let contents_of = OnVolume::new().expect("cloud files as such");
    let progress = SearchProgress::default();
    let found =
        search(tree, files, &contents_of, lanes(vol), &progress, &cancel).expect("not cancelled");
    let groups: Vec<_> = found.groups().collect();
    assert_eq!(groups.len(), 2, "{}: {:?}", vol.root, found.unread());

    let mut basket = Basket::default();
    assert_eq!(basket.tick_all_but_suggested(&found, tree, &groups), 3);
    let built = basket.build(&Sources {
        tree,
        findings: &[],
        tunables: &[],
        protection: &protection,
        volume_root: &env.volume_root,
        duplicates: Some(&found),
    });
    assert!(built.refused.is_empty() && built.held_back.is_empty());
    let ctx = RunContext {
        volume: vol,
        env: &env,
        protection: &protection,
        revert_path: log.with_extension("revert"),
        log_path: log.clone(),
    };
    let progress = CleanupProgress::default();
    let report = run_plan(&built.plan, &ctx, &progress, &cancel).expect("run plan");
    let item = &report.items[0];
    let text = std::fs::read_to_string(&log).unwrap();
    assert_eq!(item.status, ItemStatus::Done, "{item:?}\n{text}");
    assert_eq!((item.files, item.unverified_recycle), (3, 0), "{item:?}");
    assert_eq!(text.matches("\nCOPY of ").count(), 3, "{text}");

    let mut left: Vec<PathBuf> = Vec::new();
    let mut folders = vec![dir.clone()];
    while let Some(folder) = folders.pop() {
        for e in std::fs::read_dir(folder).unwrap() {
            let p = e.unwrap().path();
            if p.is_dir() {
                folders.push(p);
            } else {
                left.push(p);
            }
        }
    }
    for seed in [7, 11] {
        let same = |p: &&PathBuf| std::fs::read(p).unwrap() == contents(seed);
        let names = 1 + usize::from(ntfs && seed == 11);
        assert_eq!(left.iter().filter(same).count(), names, "{left:?}");
    }
    assert!(single.exists());
    std::fs::remove_dir_all(dir).unwrap();
}
