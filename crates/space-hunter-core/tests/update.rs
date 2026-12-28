//! Replacing a program while it runs, with small programs made here.
#![cfg(windows)]

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Child, Command};
use std::sync::OnceLock;
use std::time::Duration;

use sha2::{Digest, Sha256};
use space_hunter_core::update::web::WebError;
use space_hunter_core::update::{
    CannotUpdate, Machine, Offered, PrepareError, StartError, SwapError, Waiting, is_this_program,
    possible, prepare, tidy,
};

/// Runs until it is stopped, but at most 30 seconds.
const STAYS: &str = "fn main() { std::thread::sleep(std::time::Duration::from_secs(30)) }";
/// Another one, to tell them apart.
const ALSO_STAYS: &str = "fn main() { std::thread::sleep(std::time::Duration::from_secs(31)) }";
const ENDS: &str = "fn main() { std::process::exit(7) }";

/// A folder that is removed again, whatever happens.
struct Folder(PathBuf);

impl Folder {
    fn new(name: &str) -> Self {
        Self::at(std::env::temp_dir(), name)
    }

    fn at(parent: PathBuf, name: &str) -> Self {
        let path = parent.join(format!("space-hunter-{name}-{}", std::process::id()));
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
        // A program that was just stopped may hold its file for a moment.
        for _ in 0..40 {
            if fs::remove_dir_all(&self.0).is_ok() {
                return;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
    }
}

/// A program that is stopped again, whatever happens.
struct Running(Child);

impl Drop for Running {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn run(exe: &Path) -> Running {
    Running(Command::new(exe).spawn().unwrap())
}

/// The bytes of the three programs above, built once.
fn programs() -> &'static [Vec<u8>; 3] {
    static BUILT: OnceLock<[Vec<u8>; 3]> = OnceLock::new();
    BUILT.get_or_init(|| {
        let folder = Folder::new("programs");
        [STAYS, ALSO_STAYS, ENDS].map(|source| {
            let (file, exe) = (folder.0.join("p.rs"), folder.0.join("p.exe"));
            fs::write(&file, source).unwrap();
            let rustc = std::env::var_os("RUSTC").unwrap_or_else(|| "rustc".into());
            let built = Command::new(rustc).arg(&file).arg("-o").arg(&exe).status();
            assert!(built.unwrap().success());
            fs::read(&exe).unwrap()
        })
    })
}

fn offered(bytes: &[u8]) -> Offered {
    Offered {
        machine: Machine::of_this_app(),
        size: bytes.len() as u64,
        sha256: Sha256::digest(bytes).into(),
    }
}

fn load(exe: &Path, bytes: &[u8]) -> Result<Waiting, PrepareError> {
    prepare(
        exe,
        &offered(bytes),
        false,
        |_| Ok(true),
        |to| Ok(to.write_all(bytes)?),
    )
}

/// A folder with a program that runs under `name`.
fn installed(folder: &Folder, name: &str) -> (PathBuf, Running) {
    let exe = folder.0.join(name);
    fs::write(&exe, &programs()[0]).unwrap();
    let running = run(&exe);
    (exe, running)
}

fn replaces(folder: &Folder, name: &str) {
    let (exe, old) = installed(folder, name);
    let new = &programs()[1];
    let waiting = load(&exe, new).unwrap();
    assert_eq!(
        fs::read(&exe).unwrap(),
        programs()[0],
        "not before the swap"
    );
    let started = Running(waiting.put_in_place().unwrap());
    assert_eq!(&fs::read(&exe).unwrap(), new);
    let kept = format!("{name}.{}.old", std::process::id());
    let mut expected = [name.to_string(), kept];
    expected.sort();
    assert_eq!(folder.names(), expected);
    drop((started, old));
}

#[test]
fn the_new_one_has_the_name_and_runs() {
    replaces(&Folder::new("swap"), "app.exe");
}

#[test]
fn an_unusual_name_is_kept() {
    replaces(
        &Folder::new("swap-name"),
        "Mein \u{dc}bersicht \u{65e5}\u{672c} (2).exe",
    );
}

/// Has `file` open for a moment, as a virus scanner does. Others may read and
/// write it, but not rename it.
fn hold(file: &Path, ms: u64) -> std::thread::JoinHandle<()> {
    use std::os::windows::fs::OpenOptionsExt;
    const READ_AND_WRITE: u32 = 3;
    let mut how = fs::OpenOptions::new();
    let held = how.read(true).share_mode(READ_AND_WRITE).open(file);
    let held = held.unwrap();
    std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(ms));
        drop(held);
    })
}

#[test]
fn a_scanner_that_looks_into_the_files_is_waited_for() {
    let folder = Folder::new("swap-held");
    let (exe, _old) = installed(&folder, "app.exe");
    let new = &programs()[1];
    let held = hold(&exe, 400);
    let waiting = load(&exe, new).unwrap();
    held.join().unwrap();

    let part = format!("app.exe.{}.part", std::process::id());
    // The second one is still held when the first is free.
    let held = [hold(&exe, 400), hold(&folder.0.join(part), 900)];
    let _new = Running(waiting.put_in_place().unwrap());
    assert_eq!(&fs::read(&exe).unwrap(), new);
    for h in held {
        h.join().unwrap();
    }
}

#[test]
fn a_file_that_stays_in_use_is_reported() {
    use std::os::windows::fs::OpenOptionsExt;
    let folder = Folder::new("swap-kept");
    let (exe, _old) = installed(&folder, "app.exe");
    let waiting = load(&exe, &programs()[1]).unwrap();
    let mut how = fs::OpenOptions::new();
    let held = how.read(true).share_mode(1).open(&exe).unwrap();
    let result = waiting.put_in_place();
    drop(held);
    let nothing = matches!(result, Err(SwapError::NothingChanged(_)));
    assert!(nothing, "{result:?}");
    nothing_happened(&folder, &exe);
}

/// The old one goes on, has its name, and nothing else is there.
fn nothing_happened(folder: &Folder, exe: &Path) {
    assert_eq!(fs::read(exe).unwrap(), programs()[0]);
    assert_eq!(folder.names(), [exe.file_name().unwrap().to_str().unwrap()]);
    drop(run(exe));
}

#[test]
fn a_new_one_that_ends_at_once_is_undone() {
    let folder = Folder::new("swap-ends");
    let (exe, _old) = installed(&folder, "app.exe");
    let result = load(&exe, &programs()[2]).unwrap().put_in_place();
    let ended = matches!(result, Err(SwapError::PutBack(StartError::Ended(Some(7)))));
    assert!(ended, "{result:?}");
    nothing_happened(&folder, &exe);
}

/// Windows would show a box, and the program would last as long as that.
///
/// In a process of its own, because the box is turned off for a whole process.
/// Reading a file's version, as other tests do meanwhile, sets that for a
/// moment and puts back what was there before: here the 0 from below.
#[test]
fn a_new_one_that_lacks_a_dll_is_undone() {
    const ALONE: &str = "SPACE_HUNTER_TEST_ALONE";
    if std::env::var_os(ALONE).is_none() {
        let done = Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "a_new_one_that_lacks_a_dll_is_undone"])
            .env(ALONE, "1")
            .output()
            .unwrap();
        let said = String::from_utf8_lossy(&done.stdout);
        assert!(done.status.success(), "{said}");
        assert!(said.contains("1 passed"), "{said}");
        return;
    }
    use windows_sys::Win32::System::Diagnostics::Debug::{
        GetErrorMode, SEM_FAILCRITICALERRORS, SetErrorMode,
    };
    let folder = Folder::new("swap-dll");
    let (exe, _old) = installed(&folder, "app.exe");
    let mut lacks = programs()[1].clone();
    let name = b"kernel32.dll\0";
    let at = lacks
        .windows(name.len())
        .position(|w| w.eq_ignore_ascii_case(name));
    lacks[at.expect("it uses no kernel32.dll")] = b'q';
    // What a test is started from may have turned the box off already.
    // SAFETY: a plain call.
    unsafe { SetErrorMode(0) };
    let result = load(&exe, &lacks).unwrap().put_in_place();
    let ended = matches!(result, Err(SwapError::PutBack(StartError::Ended(Some(_)))));
    assert!(ended, "{result:?}");
    // Some machines show no box, so the above would pass there anyway.
    // SAFETY: a plain call.
    let mode = unsafe { GetErrorMode() };
    assert_ne!(mode & SEM_FAILCRITICALERRORS, 0, "the box is not off");
    nothing_happened(&folder, &exe);
}

#[test]
fn a_file_that_is_no_program_is_undone() {
    let folder = Folder::new("swap-text");
    let (exe, _old) = installed(&folder, "app.exe");
    let result = load(&exe, b"MZ, but not a program").unwrap().put_in_place();
    let refused = matches!(result, Err(SwapError::PutBack(StartError::Refused(_))));
    assert!(refused, "{result:?}");
    nothing_happened(&folder, &exe);
}

#[test]
fn a_name_taken_in_between_is_undone() {
    let folder = Folder::new("swap-taken");
    let (exe, _old) = installed(&folder, "app.exe");
    let waiting = load(&exe, &programs()[1]).unwrap();
    // The name that the old one would get.
    let kept = folder.0.join(format!("app.exe.{}.old", std::process::id()));
    fs::create_dir(&kept).unwrap();
    let result = waiting.put_in_place();
    let nothing = matches!(result, Err(SwapError::NothingChanged(_)));
    assert!(nothing, "{result:?}");
    fs::remove_dir(&kept).unwrap();
    nothing_happened(&folder, &exe);
}

#[test]
fn what_is_not_genuine_is_deleted() {
    let folder = Folder::new("swap-false");
    let (exe, _old) = installed(&folder, "app.exe");
    let good = &programs()[1];
    let mut changed = good.clone();
    changed[1000] ^= 1;
    for bad in [&changed[..], &good[1..], &[&good[..], b"x"].concat(), b""] {
        let result = prepare(
            &exe,
            &offered(good),
            false,
            |_| Ok(true),
            |to| Ok(to.write_all(bad)?),
        );
        assert!(matches!(result, Err(PrepareError::NotGenuine)));
        assert_eq!(folder.names(), ["app.exe"]);
    }
    let result = prepare(
        &exe,
        &offered(good),
        false,
        |_| Ok(true),
        |to| {
            to.write_all(&good[..5000])?;
            Err(WebError::Cancelled)
        },
    );
    assert!(matches!(
        result,
        Err(PrepareError::Web(WebError::Cancelled))
    ));
    nothing_happened(&folder, &exe);
}

#[test]
fn a_waiting_file_cannot_be_changed_and_goes_when_dropped() {
    let folder = Folder::new("swap-wait");
    let (exe, _old) = installed(&folder, "app.exe");
    let waiting = load(&exe, &programs()[1]).unwrap();
    let part = folder
        .0
        .join(format!("app.exe.{}.part", std::process::id()));
    assert!(fs::write(&part, b"x").is_err());
    assert!(fs::remove_file(&part).is_err());
    assert!(fs::rename(&part, folder.0.join("y")).is_err());
    drop(waiting);
    nothing_happened(&folder, &exe);
}

#[test]
fn as_administrator_nothing_is_prepared() {
    let folder = Folder::new("swap-admin");
    let exe = folder.0.join("app.exe");
    fs::write(&exe, b"x").unwrap();
    let result = possible(&exe, 1, true, |_| Ok(true));
    assert!(matches!(result, Err(CannotUpdate::Administrator)));
    let result = prepare(
        &exe,
        &offered(b"y"),
        true,
        |_| Ok(true),
        |_| panic!("asked to load"),
    );
    let refused = matches!(
        result,
        Err(PrepareError::Cannot(CannotUpdate::Administrator))
    );
    assert!(refused);
}

#[test]
fn says_first_whether_it_is_possible() {
    let folder = Folder::new("swap-possible");
    let exe = folder.0.join("app.exe");
    fs::write(&exe, b"x").unwrap();
    possible(&exe, 1, false, |_| Ok(true)).unwrap();
    assert_eq!(folder.names(), ["app.exe"]);
    let result = possible(&exe, u64::MAX / 4, false, |_| Ok(true));
    assert!(matches!(result, Err(CannotUpdate::LittleSpace { .. })));

    // Nobody may add a file here, or delete one.
    let icacls = |args: &[&str]| {
        let out = Command::new("icacls").arg(&folder.0).args(args).output();
        assert!(out.unwrap().status.success());
    };
    icacls(&["/deny", "*S-1-1-0:(WD,DC)"]);
    let result = possible(&exe, 1, false, |_| Ok(true));
    icacls(&["/remove:d", "*S-1-1-0"]);
    let no_right = matches!(&result, Err(CannotUpdate::NoRight { folder: f }) if *f == folder.0);
    assert!(no_right, "{result:?}");
}

#[test]
fn only_our_own_old_file_is_deleted() {
    let folder = Folder::new("swap-tidy");
    let exe = folder.0.join("app.exe");
    let other = PathBuf::from(std::env::var("SystemRoot").unwrap()).join("regedit.exe");
    // The right name, but another program or none. The app's own test looks
    // at a file that really goes.
    let names = ["app.exe", "app.exe.1.old", "app.exe.2.old", "app.exe.old"];
    fs::copy(&other, &exe).unwrap();
    fs::copy(&other, folder.0.join(names[1])).unwrap();
    fs::write(folder.0.join(names[2]), b"x").unwrap();
    fs::write(folder.0.join(names[3]), b"x").unwrap();
    tidy(&exe, false, Duration::ZERO);
    assert_eq!(folder.names(), names);
}

/// Set for the copy of this test program that `renamed_it_knows` starts.
const COPY: &str = "SPACE_HUNTER_TEST_COPY";

/// Does nothing unless it is that copy, which then changes its own name.
#[test]
fn as_a_copy_it_looks_at_its_name() {
    if std::env::var_os(COPY).is_none() {
        return;
    }
    let exe = std::env::current_exe().unwrap();
    assert!(is_this_program(&exe).unwrap());
    let old = exe.with_file_name("app.exe.1.old");
    fs::rename(&exe, &old).unwrap();
    assert!(is_this_program(&old).unwrap());
    // What another window does: a new version under the name.
    fs::copy(&old, &exe).unwrap();
    assert_eq!(std::env::current_exe().unwrap(), exe, "it is not told");
    assert!(!is_this_program(&exe).unwrap());
    // Moved to another folder, it isn't what gets the old name here.
    let away = exe.with_file_name("away");
    fs::create_dir(&away).unwrap();
    fs::rename(&old, away.join("app.exe")).unwrap();
    assert!(
        is_this_program(&exe).unwrap(),
        "only the names are compared"
    );
    fs::rename(&exe, &old).unwrap();
    assert!(!is_this_program(&old).unwrap());
    fs::rename(&old, &exe).unwrap();
    fs::rename(away.join("app.exe"), &old).unwrap();
    fs::remove_dir(&away).unwrap();
    // And when that one didn't run.
    fs::remove_file(&exe).unwrap();
    fs::rename(&old, &exe).unwrap();
    assert!(is_this_program(&exe).unwrap());
}

fn renamed_it_knows(folder: &Folder) {
    let exe = folder.0.join("app.exe");
    fs::copy(std::env::current_exe().unwrap(), &exe).unwrap();
    let test = ["--exact", "as_a_copy_it_looks_at_its_name"];
    let out = Command::new(&exe).args(test).env(COPY, "1").output();
    let out = out.unwrap();
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(out.status.success() && text.contains("1 passed"), "{text}");
}

#[test]
fn a_program_knows_when_it_was_replaced() {
    renamed_it_knows(&Folder::new("swap-knows"));
}

#[test]
fn what_another_window_put_there_is_left_alone() {
    let folder = Folder::new("swap-other");
    let exe = folder.0.join("app.exe");
    fs::write(&exe, &programs()[0]).unwrap();
    let new = &programs()[1];

    // Before the download.
    let result = possible(&exe, 1, false, |_| Ok(false));
    assert!(matches!(result, Err(CannotUpdate::Replaced)));
    let load_nothing = |_: &mut dyn std::io::Write| panic!("asked to load");
    let result = prepare(&exe, &offered(new), false, |_| Ok(false), load_nothing);
    let replaced = matches!(result, Err(PrepareError::Cannot(CannotUpdate::Replaced)));
    assert!(replaced);

    // Between the download and the restart.
    let is_first = |exe: &Path| Ok(fs::read(exe)? == programs()[0]);
    let write = |to: &mut dyn std::io::Write| Ok(to.write_all(new)?);
    let waiting = prepare(&exe, &offered(new), false, is_first, write).unwrap();
    let newer = &programs()[2];
    fs::write(&exe, newer).unwrap();
    let result = waiting.put_in_place();
    assert!(matches!(result, Err(SwapError::Replaced)), "{result:?}");
    assert_eq!(&fs::read(&exe).unwrap(), newer);
    assert_eq!(folder.names(), ["app.exe"]);
}

/// The check of the name before the swap says yes: this program was moved to
/// another folder under the same name, or another window was a moment faster.
#[test]
fn a_newer_one_that_got_the_name_is_put_back() {
    let folder = Folder::new("swap-newer");
    let exe = folder.0.join("app.exe");
    let newer = &programs()[1];
    fs::write(&exe, newer).unwrap();
    let only_names = |exe: &Path| Ok(exe.extension().is_some_and(|e| e == "exe"));
    let new = &programs()[0];
    let write = |to: &mut dyn std::io::Write| Ok(to.write_all(new)?);
    let waiting = prepare(&exe, &offered(new), false, only_names, write).unwrap();
    let result = waiting.put_in_place();
    assert!(matches!(result, Err(SwapError::Replaced)), "{result:?}");
    assert_eq!(&fs::read(&exe).unwrap(), newer);
    assert_eq!(folder.names(), ["app.exe"]);
}

#[test]
fn downloads_of_an_app_that_is_gone_are_deleted() {
    let folder = Folder::new("swap-part");
    let exe = folder.0.join("app.exe");
    fs::write(&exe, &programs()[0]).unwrap();
    let mut ended = Command::new(&exe).spawn().unwrap();
    ended.kill().unwrap();
    ended.wait().unwrap();
    // Its number is not given to another process as long as `ended` is there.
    let (gone, me) = (ended.id(), std::process::id());
    let stay = [
        "app.exe".to_string(),
        format!("app.exe.{me}.part"),
        "app.exe.part".into(),
        "app.exe.x.part".into(),
        format!("app.exe.{gone}-x.part"),
        format!("app.exe.{gone}-.part"),
        format!("other.exe.{gone}.part"),
    ];
    let go = [
        format!("app.exe.{gone}.part"),
        format!("app.exe.{gone}-2.part"),
    ];
    for name in stay.iter().skip(1).chain(&go) {
        fs::write(folder.0.join(name), b"MZ").unwrap();
    }
    tidy(&exe, true, Duration::ZERO);
    assert_eq!(folder.names().len(), stay.len() + go.len());
    tidy(&exe, false, Duration::ZERO);
    let mut stay = stay;
    stay.sort();
    assert_eq!(folder.names(), stay);
}

/// On the disk of the `fixtures` job; see `equivalence.rs`.
#[test]
#[ignore = "needs the exFAT test disk"]
fn works_on_exfat() {
    let letter = std::env::var("SPACE_HUNTER_FIXTURE_EXFAT").expect("no exFAT disk");
    let root = PathBuf::from(format!("{}:\\", letter.chars().next().unwrap()));
    replaces(&Folder::at(root.clone(), "swap"), "app.exe");
    renamed_it_knows(&Folder::at(root, "swap-knows"));
}
