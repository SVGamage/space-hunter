//! Puts a new .exe in the place of the one that is running (R160).
//!
//! A running .exe can't be overwritten, but it can be renamed. The old one
//! stays until the new one runs, and gets its name back if it doesn't.

use std::fs;
use std::io::{self, Read, Write};
use std::os::windows::ffi::OsStrExt;
use std::os::windows::io::AsRawHandle;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::ptr;
use std::time::{Duration, Instant};

use windows_sys::Win32::Foundation::{CloseHandle, ERROR_INVALID_PARAMETER, WAIT_OBJECT_0};
use windows_sys::Win32::Foundation::{
    ERROR_ACCESS_DENIED, ERROR_SHARING_VIOLATION, ERROR_WRITE_PROTECT,
};
use windows_sys::Win32::Storage::FileSystem::{
    DELETE, FILE_ATTRIBUTE_REPARSE_POINT, FILE_READ_ATTRIBUTES, GetFileVersionInfoSizeW,
    GetFileVersionInfoW, MOVEFILE_REPLACE_EXISTING, MOVEFILE_WRITE_THROUGH, MoveFileExW,
    VerQueryValueW,
};
use windows_sys::Win32::System::Diagnostics::Debug::{
    GetErrorMode, SEM_FAILCRITICALERRORS, SetErrorMode,
};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::System::ProcessStatus::K32GetMappedFileNameW;
use windows_sys::Win32::System::Threading::{
    GetCurrentProcess, OpenProcess, PROCESS_SYNCHRONIZE, WaitForInputIdle, WaitForSingleObject,
};

use super::cng::Sha256;
use super::notice::Offered;
use super::web::WebError;
use crate::cleanup::path::eq_ignore_case;
use crate::export::{NewFile, PlaceError, Target};
use crate::fs::{open_entry, open_following, real_path, verbatim};

/// How long a new version may take until its window answers.
const TO_START: Duration = Duration::from_secs(20);
/// How long it has to go on running after that.
const TO_STAY: Duration = Duration::from_secs(2);
/// How long a file may be in use by others. Virus scanners look into a new
/// .exe, and nobody can rename it meanwhile.
const TO_LET_GO: Duration = Duration::from_secs(2);

/// Why the app can't update itself where it is.
#[derive(Debug)]
pub enum CannotUpdate {
    Administrator,
    /// The file is another version than the one that runs: another window
    /// has updated the app.
    Replaced,
    /// This user may not change what is in the folder.
    NoRight {
        folder: PathBuf,
    },
    LittleSpace {
        needs: u64,
    },
    Io(io::Error),
}

#[derive(Debug)]
pub enum PrepareError {
    Cannot(CannotUpdate),
    Web(WebError),
    /// What came is not what the owner signed.
    NotGenuine,
}

#[derive(Debug)]
pub enum SwapError {
    /// The new file is no longer what was downloaded. Nothing was changed.
    Changed,
    /// Another window has updated the app meanwhile. Nothing was changed.
    Replaced,
    /// Nothing was changed.
    NothingChanged(io::Error),
    /// The new version didn't run, so the old one is back.
    PutBack(StartError),
    /// The app has no .exe under its name now, only this one.
    Broken { old: PathBuf },
}

#[derive(Debug)]
pub enum StartError {
    /// Windows didn't start it.
    Refused(io::Error),
    /// It ended at once, with this code.
    Ended(Option<i32>),
}

impl From<PlaceError> for CannotUpdate {
    fn from(e: PlaceError) -> Self {
        match e {
            PlaceError::LittleSpace { needs } => Self::LittleSpace { needs },
            PlaceError::Io(e) => Self::Io(e),
            // Only for a name that is taken, and for links as administrator.
            other => Self::Io(io::Error::other(other)),
        }
    }
}

/// Whether an .exe is the program that is running: [`is_this_program`], but
/// not in tests.
pub type IsRunning = fn(&Path) -> io::Result<bool>;

/// Whether `exe` is still the file that this process was started from. An
/// update from another window gives that one another name, and this process
/// is told its old name for ever.
///
/// Replacing any other file is wrong twice: it may be a newer version, and
/// only one that runs is safe from being deleted until the new one works.
pub fn is_this_program(exe: &Path) -> io::Result<bool> {
    let mut name = vec![0u16; 32 * 1024];
    // SAFETY: the module of this .exe is always loaded, and `name` is
    // writable for its length.
    let len = unsafe {
        K32GetMappedFileNameW(
            GetCurrentProcess(),
            GetModuleHandleW(ptr::null()).cast(),
            name.as_mut_ptr(),
            name.len() as u32,
        )
    };
    if len == 0 {
        return Err(io::Error::last_os_error());
    }
    let last = |path: &[u16]| -> Vec<u16> {
        let name = path.rsplit(|&u| u == u16::from(b'\\')).next();
        name.unwrap_or_default().to_vec()
    };
    // Only the names: an update stays in its folder, and Windows writes the
    // same folder in many ways.
    let runs = last(&name[..len as usize]);
    let path: Vec<u16> = exe.as_os_str().encode_wide().collect();
    if eq_ignore_case(&runs, &last(&path)) {
        return Ok(true);
    }
    // Started through a link or a short name.
    let real = real_path(open_following(&path, FILE_READ_ATTRIBUTES)?.raw())?;
    Ok(eq_ignore_case(&runs, &last(&real)))
}

/// Whether the app could be replaced where it is, by a file of `size` bytes.
/// Makes a file next to it and removes it again.
pub fn possible(
    exe: &Path,
    size: u64,
    elevated: bool,
    is_running: IsRunning,
) -> Result<(), CannotUpdate> {
    place(exe, size, elevated, is_running).map(drop)
}

fn place(
    exe: &Path,
    size: u64,
    elevated: bool,
    is_running: IsRunning,
) -> Result<NewFile, CannotUpdate> {
    if elevated {
        return Err(CannotUpdate::Administrator);
    }
    if !is_running(exe).map_err(CannotUpdate::Io)? {
        return Err(CannotUpdate::Replaced);
    }
    let no_right = |e: CannotUpdate| match e {
        CannotUpdate::Io(e) if is_no_right(&e) => CannotUpdate::NoRight {
            folder: exe.parent().unwrap_or(exe).to_path_buf(),
        },
        other => other,
    };
    let path: Vec<u16> = exe.as_os_str().encode_wide().collect();
    // Renaming needs this right to the file itself.
    once_free(|| open_entry(&path, DELETE), is_in_use)
        .map_err(|e| no_right(CannotUpdate::Io(e)))?;
    let target = Target {
        file: exe.to_path_buf(),
        replace: false,
    };
    NewFile::create(&target, size, false).map_err(|e| no_right(e.into()))
}

fn is_in_use(e: &io::Error) -> bool {
    e.raw_os_error() == Some(ERROR_SHARING_VIOLATION as i32)
}

/// Does `what` again while the file is `in_use`, but not for ever.
fn once_free<T, E>(
    mut what: impl FnMut() -> Result<T, E>,
    in_use: impl Fn(&E) -> bool,
) -> Result<T, E> {
    let until = Instant::now() + TO_LET_GO;
    loop {
        match what() {
            Err(e) if in_use(&e) && Instant::now() < until => {}
            result => return result,
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

fn is_no_right(e: &io::Error) -> bool {
    let code = e.raw_os_error().map(|c| c as u32);
    matches!(code, Some(ERROR_ACCESS_DENIED | ERROR_WRITE_PROTECT))
}

/// A new version that is there and genuine, next to the .exe it will
/// replace. Nobody else can write to it. Dropping it deletes it.
pub struct Waiting {
    file: NewFile,
    offered: Offered,
    exe: PathBuf,
    is_running: IsRunning,
}

/// Has `load` write the new .exe, and checks that it is the one `offered`.
pub fn prepare(
    exe: &Path,
    offered: &Offered,
    elevated: bool,
    is_running: IsRunning,
    load: impl FnOnce(&mut dyn Write) -> Result<(), WebError>,
) -> Result<Waiting, PrepareError> {
    let file = place(exe, offered.size, elevated, is_running).map_err(PrepareError::Cannot)?;
    let mut waiting = Waiting {
        file,
        offered: offered.clone(),
        exe: exe.to_path_buf(),
        is_running,
    };
    load(&mut waiting.file).map_err(PrepareError::Web)?;
    let genuine = waiting.is_genuine();
    match genuine.map_err(|e| PrepareError::Cannot(CannotUpdate::Io(e)))? {
        true => Ok(waiting),
        false => Err(PrepareError::NotGenuine),
    }
}

impl Waiting {
    /// Reads from the disk what was written, and compares.
    fn is_genuine(&mut self) -> io::Result<bool> {
        let mut from = self.file.read_back()?.take(self.offered.size + 1);
        let mut hash = Sha256::new()?;
        let mut buffer = vec![0; 1 << 20];
        let mut size = 0;
        loop {
            match from.read(&mut buffer)? {
                0 => break,
                n => {
                    hash.add(&buffer[..n])?;
                    size += n as u64;
                }
            }
        }
        Ok(size == self.offered.size && hash.finish()? == self.offered.sha256)
    }

    /// Replaces the running .exe and starts the new one. Gives the new
    /// process once it runs; the caller should end soon.
    pub fn put_in_place(mut self) -> Result<Child, SwapError> {
        match self.is_genuine() {
            Ok(true) => {}
            Ok(false) => return Err(SwapError::Changed),
            Err(e) => return Err(SwapError::NothingChanged(e)),
        }
        match (self.is_running)(&self.exe) {
            Ok(true) => {}
            Ok(false) => return Err(SwapError::Replaced),
            Err(e) => return Err(SwapError::NothingChanged(e)),
        }
        let mut old = self.exe.clone().into_os_string();
        old.push(format!(".{}.old", std::process::id()));
        let old = PathBuf::from(old);
        once_free(|| rename(&self.exe, &old, false), is_in_use)
            .map_err(SwapError::NothingChanged)?;
        // From here on, everything that fails has to bring the old one back,
        // but not in the place of a file from someone else.
        let back = |then: SwapError, replace: bool| match put_back(&old, &self.exe, replace) {
            Ok(()) => then,
            Err(_) if !replace && self.exe.exists() => SwapError::Replaced,
            Err(_) => SwapError::Broken { old: old.clone() },
        };
        // This program has the old name now, unless it was another file that
        // got it: a newer version from another window or from the user, put
        // there after the check above.
        match (self.is_running)(&old) {
            Ok(true) => {}
            Ok(false) => return Err(back(SwapError::Replaced, false)),
            Err(e) => return Err(back(SwapError::NothingChanged(e), false)),
        }
        let named = once_free(|| self.file.finish(), |e| matches!(e, PlaceError::InUse));
        if let Err(e) = named {
            let why = SwapError::NothingChanged(io::Error::other(e));
            return Err(back(why, false));
        }
        start(&self.exe).map_err(|e| back(SwapError::PutBack(e), true))
    }
}

/// Gives the old .exe its name again. With `replace` also if a new one that
/// doesn't run has it. A virus scanner may hold either for a moment.
fn put_back(old: &Path, exe: &Path, replace: bool) -> io::Result<()> {
    let mut tries = 40;
    loop {
        match rename(old, exe, replace) {
            Err(_) if tries > 0 => tries -= 1,
            result => return result,
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

fn rename(from: &Path, to: &Path, replace: bool) -> io::Result<()> {
    let (from, to) = (long(from), long(to));
    let how = if replace {
        MOVEFILE_REPLACE_EXISTING
    } else {
        0
    } | MOVEFILE_WRITE_THROUGH;
    // SAFETY: both are NUL terminated.
    if unsafe { MoveFileExW(from.as_ptr(), to.as_ptr(), how) } == 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(())
    }
}

fn long(path: &Path) -> Vec<u16> {
    let path: Vec<u16> = path.as_os_str().encode_wide().collect();
    let mut path = verbatim(&path);
    path.push(0);
    path
}

/// Starts a program without arguments and waits until its window answers,
/// but not for ever: one that is only slow counts as running.
fn start(exe: &Path) -> Result<Child, StartError> {
    // Windows shows a box when a program lacks a DLL, and the program would
    // seem to run for as long as that is open. The new process inherits this,
    // which turns the box off. Never undone: two starts at once would undo it
    // for each other, and nothing here relies on such boxes.
    // SAFETY: plain calls.
    unsafe { SetErrorMode(GetErrorMode() | SEM_FAILCRITICALERRORS) };
    let mut child = Command::new(exe)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(StartError::Refused)?;
    // Gives an error at once for a program without a window, or one that
    // ended. The latter is found below.
    // SAFETY: the process is open as long as `child` is.
    unsafe { WaitForInputIdle(child.as_raw_handle(), TO_START.as_millis() as u32) };
    let until = Instant::now() + TO_STAY;
    loop {
        match child.try_wait() {
            Ok(Some(status)) => return Err(StartError::Ended(status.code())),
            _ if Instant::now() >= until => return Ok(child),
            _ => std::thread::sleep(Duration::from_millis(50)),
        }
    }
}

/// Deletes what updates left next to `exe`: old versions, and downloads that
/// were broken off with the app. One that is still in use is tried again until `patience` is over, and then at the next start.
pub fn tidy(exe: &Path, elevated: bool, patience: Duration) {
    if elevated {
        return;
    }
    let until = Instant::now() + patience;
    for old in left_behind(exe) {
        while fs::remove_file(&old).is_err() && Instant::now() < until {
            std::thread::sleep(Duration::from_millis(200));
        }
    }
}

/// What the name of a file next to the .exe says about it.
enum Left {
    /// The .exe's name, a number and `.old`: a version that was replaced.
    Old,
    /// The .exe's name, the process that loads it, maybe another number, and
    /// `.part`, as [`NewFile`] names it.
    Part { process: u32 },
}

fn left(exe: &str, file: &str) -> Option<Left> {
    let rest = file.strip_prefix(exe)?.strip_prefix('.')?;
    let is_number = |n: &str| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit());
    if let Some(number) = rest.strip_suffix(".old") {
        return is_number(number).then_some(Left::Old);
    }
    let part = rest.strip_suffix(".part")?;
    let process = match part.split_once('-') {
        Some((process, again)) if is_number(again) => process,
        Some(_) => return None,
        None => part,
    };
    let process = Some(process).filter(|p| is_number(p))?.parse().ok()?;
    Some(Left::Part { process })
}

/// Whether there is a process with this number. In doubt there is.
fn is_there(process: u32) -> bool {
    // SAFETY: plain calls; the handle is closed once.
    unsafe {
        let handle = OpenProcess(PROCESS_SYNCHRONIZE, 0, process);
        if handle.is_null() {
            let code = io::Error::last_os_error().raw_os_error();
            return code != Some(ERROR_INVALID_PARAMETER as i32);
        }
        let ended = WaitForSingleObject(handle, 0) == WAIT_OBJECT_0;
        CloseHandle(handle);
        !ended
    }
}

/// Old versions that say that they are Space Hunter, and downloads whose
/// process is gone. The end of such a file may be missing, and with it what
/// it says about itself, so only its name counts.
fn left_behind(exe: &Path) -> Vec<PathBuf> {
    let (Some(folder), Some(name)) = (exe.parent(), exe.file_name().and_then(|n| n.to_str()))
    else {
        return Vec::new();
    };
    let entries = fs::read_dir(folder).into_iter().flatten().flatten();
    entries
        .filter_map(|e| {
            let left = left(name, e.file_name().to_str()?)?;
            Some((e, left))
        })
        .filter(|(e, _)| {
            use std::os::windows::fs::MetadataExt;
            // A link has its own attributes here.
            e.metadata().is_ok_and(|m| {
                m.is_file() && m.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT == 0
            })
        })
        .map(|(e, left)| (e.path(), left))
        .filter(|(path, left)| match left {
            Left::Old => product(path).as_deref() == Some("Space Hunter"),
            Left::Part { process } => !is_there(*process),
        })
        .map(|(path, _)| path)
        .collect()
}

/// The product that the version details of an .exe name, in US English, as
/// the app's have it.
fn product(exe: &Path) -> Option<String> {
    let exe: Vec<u16> = exe.as_os_str().encode_wide().chain([0]).collect();
    let what: Vec<u16> = r"\StringFileInfo\040904b0\ProductName"
        .encode_utf16()
        .chain([0])
        .collect();
    // SAFETY: the texts end in NUL, `details` has the size Windows asked
    // for, and `text` points into it for `len` characters.
    unsafe {
        let size = GetFileVersionInfoSizeW(exe.as_ptr(), ptr::null_mut());
        if size == 0 {
            return None;
        }
        let mut details = vec![0u8; size as usize];
        if GetFileVersionInfoW(exe.as_ptr(), 0, size, details.as_mut_ptr().cast()) == 0 {
            return None;
        }
        let (mut text, mut len) = (ptr::null_mut(), 0);
        let found = VerQueryValueW(details.as_ptr().cast(), what.as_ptr(), &mut text, &mut len);
        if found == 0 || text.is_null() {
            return None;
        }
        let text = std::slice::from_raw_parts(text.cast::<u16>(), len as usize);
        Some(String::from_utf16_lossy(text).trim_end_matches('\0').into())
    }
}
