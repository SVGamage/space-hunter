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

use windows_sys::Win32::Foundation::{
    ERROR_ACCESS_DENIED, ERROR_SHARING_VIOLATION, ERROR_WRITE_PROTECT,
};
use windows_sys::Win32::Storage::FileSystem::{
    DELETE, FILE_ATTRIBUTE_REPARSE_POINT, GetFileVersionInfoSizeW, GetFileVersionInfoW,
    MOVEFILE_REPLACE_EXISTING, MOVEFILE_WRITE_THROUGH, MoveFileExW, VerQueryValueW,
};
use windows_sys::Win32::System::Threading::WaitForInputIdle;

use super::cng::Sha256;
use super::notice::Offered;
use super::web::WebError;
use crate::export::{NewFile, PlaceError, Target};
use crate::fs::{open_entry, verbatim};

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

/// Whether the app could be replaced where it is, by a file of `size` bytes.
/// Makes a file next to it and removes it again.
pub fn possible(exe: &Path, size: u64, elevated: bool) -> Result<(), CannotUpdate> {
    place(exe, size, elevated).map(drop)
}

fn place(exe: &Path, size: u64, elevated: bool) -> Result<NewFile, CannotUpdate> {
    if elevated {
        return Err(CannotUpdate::Administrator);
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
}

/// Has `load` write the new .exe, and checks that it is the one `offered`.
pub fn prepare(
    exe: &Path,
    offered: &Offered,
    elevated: bool,
    load: impl FnOnce(&mut dyn Write) -> Result<(), WebError>,
) -> Result<Waiting, PrepareError> {
    let file = place(exe, offered.size, elevated).map_err(PrepareError::Cannot)?;
    let mut waiting = Waiting {
        file,
        offered: offered.clone(),
        exe: exe.to_path_buf(),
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
        let mut old = self.exe.clone().into_os_string();
        old.push(format!(".{}.old", std::process::id()));
        let old = PathBuf::from(old);
        once_free(|| rename(&self.exe, &old, false), is_in_use)
            .map_err(SwapError::NothingChanged)?;
        // From here on, everything that fails has to bring the old one back.
        let back = |then: SwapError| match put_back(&old, &self.exe) {
            Ok(()) => then,
            Err(_) => SwapError::Broken { old: old.clone() },
        };
        let named = once_free(|| self.file.finish(), |e| matches!(e, PlaceError::InUse));
        if let Err(e) = named {
            return Err(back(SwapError::NothingChanged(io::Error::other(e))));
        }
        start(&self.exe).map_err(|e| back(SwapError::PutBack(e)))
    }
}

/// Gives the old .exe its name again, also if a new one that doesn't run has
/// it. A virus scanner may hold that one for a moment.
fn put_back(old: &Path, exe: &Path) -> io::Result<()> {
    let mut tries = 40;
    loop {
        match rename(old, exe, true) {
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

/// Deletes the old versions that updates left next to `exe`. One that still
/// runs is tried again until `patience` is over, and then at the next start.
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

/// Files named like the .exe with a number and `.old` behind it, which say
/// that they are Space Hunter.
fn left_behind(exe: &Path) -> Vec<PathBuf> {
    let (Some(folder), Some(name)) = (exe.parent(), exe.file_name().and_then(|n| n.to_str()))
    else {
        return Vec::new();
    };
    let is_old = |file: &str| {
        let number = file.strip_prefix(name).and_then(|rest| {
            let rest = rest.strip_prefix('.')?;
            rest.strip_suffix(".old")
        });
        number.is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
    };
    let entries = fs::read_dir(folder).into_iter().flatten().flatten();
    entries
        .filter(|e| e.file_name().to_str().is_some_and(is_old))
        .filter(|e| {
            use std::os::windows::fs::MetadataExt;
            // A link has its own attributes here.
            e.metadata().is_ok_and(|m| {
                m.is_file() && m.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT == 0
            })
        })
        .map(|e| e.path())
        .filter(|path| product(path).as_deref() == Some("Space Hunter"))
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
