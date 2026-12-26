//! Small facts about the running system that a cleanup run needs: the
//! time, running processes, free space, elevation, and the backup/restore
//! privileges (R18), and seeing cloud files for what they are.

use std::ffi::OsString;
use std::io;
use std::marker::PhantomData;
use std::mem::size_of;
use std::os::windows::ffi::{OsStrExt, OsStringExt};
use std::path::PathBuf;
use std::ptr;

use windows_sys::Wdk::Storage::FileSystem::RtlSetThreadPlaceholderCompatibilityMode;
use windows_sys::Wdk::System::SystemServices::RtlGetVersion;
use windows_sys::Win32::Foundation::{
    CloseHandle, ERROR_CANCELLED, ERROR_NOT_ALL_ASSIGNED, FILETIME, GetLastError, HANDLE, HMODULE,
    HWND, INVALID_HANDLE_VALUE, LUID, SYSTEMTIME,
};
use windows_sys::Win32::Globalization::{GetLocaleInfoEx, LOCALE_SLIST};
use windows_sys::Win32::Graphics::Gdi::{
    COLOR_BTNFACE, COLOR_BTNTEXT, COLOR_GRAYTEXT, COLOR_HIGHLIGHT, COLOR_HIGHLIGHTTEXT,
    COLOR_HOTLIGHT, COLOR_WINDOW, COLOR_WINDOWTEXT, GetSysColor,
};
use windows_sys::Win32::Security::{
    AdjustTokenPrivileges, GetTokenInformation, LUID_AND_ATTRIBUTES, LookupAccountSidW,
    LookupPrivilegeValueW, SE_BACKUP_NAME, SE_CREATE_PAGEFILE_NAME, SE_PRIVILEGE_ENABLED,
    SE_RESTORE_NAME, TOKEN_ADJUST_PRIVILEGES, TOKEN_PRIVILEGES, TOKEN_QUERY, TOKEN_USER, TokenUser,
};
use windows_sys::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;
use windows_sys::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx, CoUninitialize};
use windows_sys::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS,
};
use windows_sys::Win32::System::LibraryLoader::{
    GetModuleFileNameW, LOAD_LIBRARY_SEARCH_SYSTEM32, SetDefaultDllDirectories,
};
use windows_sys::Win32::System::ProcessStatus::K32EnumProcessModules;
use windows_sys::Win32::System::RemoteDesktop::{
    WTS_CURRENT_SESSION, WTSDomainName, WTSFreeMemory, WTSQuerySessionInformationW, WTSUserName,
};
use windows_sys::Win32::System::SystemInformation::{GetSystemTimeAsFileTime, OSVERSIONINFOW};
use windows_sys::Win32::System::Threading::{
    GetCurrentProcess, OpenProcessToken, ProcessImageLoadPolicy, SetProcessMitigationPolicy,
};

use windows_sys::Win32::System::Time::{
    FileTimeToSystemTime, SystemTimeToFileTime, SystemTimeToTzSpecificLocalTimeEx,
};
use windows_sys::Win32::UI::Accessibility::{HCF_HIGHCONTRASTON, HIGHCONTRASTW};
use windows_sys::Win32::UI::Shell::{
    ILFree, SEE_MASK_FLAG_NO_UI, SEE_MASK_NOASYNC, SHELLEXECUTEINFOW, SHOpenFolderAndSelectItems,
    SHParseDisplayName, ShellExecuteExW,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    GetForegroundWindow, GetWindowThreadProcessId, SPI_GETCLIENTAREAANIMATION, SPI_GETHIGHCONTRAST,
    SW_SHOWNORMAL, SystemParametersInfoW,
};

use crate::export::Separator;
use crate::tunable::reg::{self, Hive};

pub use crate::volume::is_elevated;

/// From now on, DLLs loaded by name come from System32 only, never from the
/// .exe's folder. Call it before anything else: a portable .exe often sits
/// in Downloads, next to files from anyone. DLLs in the import table are
/// loaded before `main`; the app's linker flags cover those.
pub fn restrict_dll_search() -> io::Result<()> {
    // Windows' own DLLs load others with search flags of their own, which
    // the call below does not change. This makes System32 win for those too.
    let prefer_system32_images = 1u32 << 2;
    // SAFETY: the policy is a struct of one u32 of flags.
    let preferred = unsafe {
        SetProcessMitigationPolicy(
            ProcessImageLoadPolicy,
            (&raw const prefer_system32_images).cast(),
            size_of::<u32>(),
        )
    };
    let preferred = if preferred == 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(())
    };
    // SAFETY: only sets a process-wide flag.
    if unsafe { SetDefaultDllDirectories(LOAD_LIBRARY_SEARCH_SYSTEM32) } == 0 {
        return Err(io::Error::last_os_error());
    }
    preferred
}

/// The full paths of the DLLs (and the .exe) loaded in this process.
pub fn loaded_modules() -> io::Result<Vec<PathBuf>> {
    let mut modules: Vec<HMODULE> = vec![ptr::null_mut(); 1024];
    let mut needed = 0u32;
    // SAFETY: `modules` is writable for the size passed.
    let ok = unsafe {
        K32EnumProcessModules(
            GetCurrentProcess(),
            modules.as_mut_ptr(),
            size_of_val(modules.as_slice()) as u32,
            &mut needed,
        )
    };
    if ok == 0 {
        return Err(io::Error::last_os_error());
    }
    modules.truncate(needed as usize / size_of::<HMODULE>());
    Ok(modules
        .into_iter()
        .map(|m| {
            let mut path = vec![0u16; 32 * 1024];
            // SAFETY: `path` is writable for its length.
            let len = unsafe { GetModuleFileNameW(m, path.as_mut_ptr(), path.len() as u32) };
            PathBuf::from(OsString::from_wide(&path[..len as usize]))
        })
        .collect())
}

/// The colours of a contrast theme, as red, green, blue. Text is readable
/// only on the colour that it belongs to.
#[derive(Copy, Clone, Debug, Default, Eq, PartialEq)]
pub struct SystemColours {
    pub window: [u8; 3],
    pub window_text: [u8; 3],
    pub highlight: [u8; 3],
    pub highlight_text: [u8; 3],
    pub button: [u8; 3],
    pub button_text: [u8; 3],
    /// On `window`.
    pub link: [u8; 3],
    /// On `window`.
    pub disabled: [u8; 3],
}

/// How the user wants all apps to look.
#[derive(Copy, Clone, Debug, Default, Eq, PartialEq)]
pub struct Appearance {
    pub accent: Option<[u8; 3]>,
    /// If a contrast theme is on.
    pub contrast: Option<SystemColours>,
    /// "Animation effects" are off.
    pub still: bool,
}

/// Asks Windows, which takes microseconds.
pub fn appearance() -> Appearance {
    Appearance {
        accent: accent_colour(),
        contrast: contrast_theme(),
        still: !animations(),
    }
}

/// The colours of the contrast theme, if one is on.
pub fn contrast_theme() -> Option<SystemColours> {
    let mut contrast = HIGHCONTRASTW {
        cbSize: size_of::<HIGHCONTRASTW>() as u32,
        ..HIGHCONTRASTW::default()
    };
    // SAFETY: `contrast` lives through the call and says how large it is.
    // This only reads. The name that it points to is not used.
    let ok = unsafe {
        SystemParametersInfoW(
            SPI_GETHIGHCONTRAST,
            contrast.cbSize,
            (&raw mut contrast).cast(),
            0,
        )
    };
    if ok == 0 || contrast.dwFlags & HCF_HIGHCONTRASTON == 0 {
        return None;
    }
    let colour = |index| {
        // SAFETY: takes and returns plain numbers.
        let [r, g, b, _] = unsafe { GetSysColor(index) }.to_le_bytes();
        [r, g, b]
    };
    Some(SystemColours {
        window: colour(COLOR_WINDOW),
        window_text: colour(COLOR_WINDOWTEXT),
        highlight: colour(COLOR_HIGHLIGHT),
        highlight_text: colour(COLOR_HIGHLIGHTTEXT),
        button: colour(COLOR_BTNFACE),
        button_text: colour(COLOR_BTNTEXT),
        link: colour(COLOR_HOTLIGHT),
        disabled: colour(COLOR_GRAYTEXT),
    })
}

/// Whether Windows shows animations. They are on if it can't be told.
fn animations() -> bool {
    let mut on = 1i32;
    // SAFETY: `on` is a BOOL that lives through the call, which only reads.
    let ok =
        unsafe { SystemParametersInfoW(SPI_GETCLIENTAREAANIMATION, 0, (&raw mut on).cast(), 0) };
    ok == 0 || on != 0
}

/// The user's accent colour in Windows, as red, green, blue.
pub fn accent_colour() -> Option<[u8; 3]> {
    let abgr = reg::dword(Hive::User, r"Software\Microsoft\Windows\DWM", "AccentColor");
    let [r, g, b, _] = abgr.ok()??.to_le_bytes();
    Some([r, g, b])
}

/// The build of this Windows, such as 22621 for Windows 11 22H2, and 0 if it
/// can't be told. Unlike `GetVersionEx`, this one does not pretend to be an
/// older Windows.
pub fn windows_build() -> u32 {
    // SAFETY: all zeros are valid for these integers.
    let mut info: OSVERSIONINFOW = unsafe { std::mem::zeroed() };
    info.dwOSVersionInfoSize = size_of::<OSVERSIONINFOW>() as u32;
    // SAFETY: `info` lives through the call and says how large it is.
    match unsafe { RtlGetVersion(&mut info) } {
        0 => info.dwBuildNumber,
        _ => 0,
    }
}

/// The current time as a FILETIME (100 ns ticks since 1601-01-01 UTC).
pub fn now_filetime() -> i64 {
    let mut ft = FILETIME {
        dwLowDateTime: 0,
        dwHighDateTime: 0,
    };
    // SAFETY: `ft` is a valid out-pointer.
    unsafe { GetSystemTimeAsFileTime(&mut ft) };
    ((u64::from(ft.dwHighDateTime) << 32) | u64::from(ft.dwLowDateTime)) as i64
}

/// Lowercase executable names of the running processes (Toolhelp32
/// snapshot). Empty when the snapshot fails.
pub fn running_processes() -> Vec<String> {
    // SAFETY: plain call; the result is checked below.
    let snap = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) };
    if snap == INVALID_HANDLE_VALUE {
        return Vec::new();
    }
    let mut names = Vec::new();
    let mut entry = PROCESSENTRY32W {
        dwSize: size_of::<PROCESSENTRY32W>() as u32,
        ..Default::default()
    };
    // SAFETY: `snap` is a process snapshot and `entry.dwSize` is set.
    let mut ok = unsafe { Process32FirstW(snap, &mut entry) };
    while ok != 0 {
        let len = entry
            .szExeFile
            .iter()
            .position(|&c| c == 0)
            .unwrap_or(entry.szExeFile.len());
        names.push(String::from_utf16_lossy(&entry.szExeFile[..len]).to_lowercase());
        // SAFETY: as above.
        ok = unsafe { Process32NextW(snap, &mut entry) };
    }
    // SAFETY: opened above, closed once.
    unsafe { CloseHandle(snap) };
    names
}

/// Free bytes on the Volume at `volume_root` (such as `C:\`), for every
/// user: quotas are not applied.
pub fn free_bytes(volume_root: &str) -> io::Result<u64> {
    let mut root: Vec<u16> = volume_root.encode_utf16().collect();
    if root.last() != Some(&u16::from(b'\\')) {
        root.push(u16::from(b'\\'));
    }
    space_at(root).map(|(_, free)| free)
}

/// What this user may still write to a folder, on a Volume of this or
/// another computer.
pub(crate) fn free_for_user(folder: &std::path::Path) -> io::Result<u64> {
    let folder: Vec<u16> = folder.as_os_str().encode_wide().collect();
    let mut folder = crate::fs::verbatim(&folder);
    if folder.last() != Some(&u16::from(b'\\')) {
        folder.push(u16::from(b'\\'));
    }
    space_at(folder).map(|(available, _)| available)
}

/// Bytes that this user may use, and that are free.
fn space_at(mut root: Vec<u16>) -> io::Result<(u64, u64)> {
    root.push(0);
    let (mut avail, mut total, mut free) = (0u64, 0u64, 0u64);
    // SAFETY: `root` is NUL terminated and the out-pointers are valid.
    let ok = unsafe { GetDiskFreeSpaceExW(root.as_ptr(), &mut avail, &mut total, &mut free) };
    if ok == 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok((avail, free))
    }
}

/// What separates columns of a CSV file here: Excel takes the list separator
/// of the region settings.
pub fn list_separator() -> Separator {
    let mut text = [0u16; 8];
    // SAFETY: a null name is the user's own locale, and `text` is writable
    // for its length.
    let n = unsafe {
        GetLocaleInfoEx(
            ptr::null(),
            LOCALE_SLIST,
            text.as_mut_ptr(),
            text.len() as i32,
        )
    };
    separator(&text[..usize::try_from(n).unwrap_or(0).saturating_sub(1)])
}

fn separator(text: &[u16]) -> Separator {
    match char::decode_utf16(text.iter().copied()).next() {
        Some(Ok(';')) => Separator::Semicolon,
        Some(Ok('\t')) => Separator::Tab,
        _ => Separator::Comma,
    }
}

/// COM for this thread, until dropped. If the thread has it already in
/// another way, that stays, and the shell works as far as it can.
struct Com(bool, PhantomData<*const ()>);

impl Com {
    fn new() -> Self {
        // SAFETY: undone in `drop`, on the same thread, if it succeeded.
        let com = unsafe { CoInitializeEx(ptr::null(), COINIT_APARTMENTTHREADED as u32) };
        Com(com >= 0, PhantomData)
    }
}

impl Drop for Com {
    fn drop(&mut self) {
        if self.0 {
            // SAFETY: pairs with the successful CoInitializeEx in `new`.
            unsafe { CoUninitialize() };
        }
    }
}

/// Opens a text file in Notepad, and does not wait for it.
pub fn open_in_notepad(path: &std::path::Path) -> io::Result<()> {
    if !path.is_file() {
        return Err(io::ErrorKind::NotFound.into());
    }
    let notepad = crate::tunable::command::system32("notepad.exe")?;
    std::process::Command::new(notepad).arg(path).spawn()?;
    Ok(())
}

/// Opens the folder that `path` is in, in File Explorer, and selects it
/// there. Nothing is opened or run. It waits for Explorer, so call it on a
/// thread of its own.
pub fn show_in_explorer(path: &[u16]) -> io::Result<()> {
    if path.contains(&0) {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    let path: Vec<u16> = path.iter().copied().chain([0]).collect();
    let ok = |hr: i32| match hr {
        0.. => Ok(()),
        // The Windows error inside, which has a better message.
        _ if (hr >> 16) & 0x1FFF == 7 => Err(io::Error::from_raw_os_error(hr & 0xFFFF)),
        _ => Err(io::Error::from_raw_os_error(hr)),
    };
    let _com = Com::new();
    let mut item = ptr::null_mut();
    // SAFETY: `path` ends in NUL and `item` is an out-pointer. `item` is
    // valid once the first call succeeded, and freed once.
    unsafe {
        ok(SHParseDisplayName(
            path.as_ptr(),
            ptr::null_mut(),
            &mut item,
            0,
            ptr::null_mut(),
        ))?;
        let shown = SHOpenFolderAndSelectItems(item, 0, ptr::null(), 0);
        ILFree(item);
        ok(shown)
    }
}

/// How far local time is ahead of UTC at a FILETIME, in minutes, with
/// daylight saving as it was then. 0 when that cannot be told.
pub fn utc_offset_minutes(filetime: i64) -> i32 {
    let utc = FILETIME {
        dwLowDateTime: filetime as u32,
        dwHighDateTime: (filetime >> 32) as u32,
    };
    let (mut there, mut here) = (SYSTEMTIME::default(), SYSTEMTIME::default());
    let (mut whole, mut local) = (FILETIME::default(), FILETIME::default());
    // SAFETY: all pointers are to locals; no time zone means the current one.
    let ok = unsafe {
        FileTimeToSystemTime(&utc, &mut there) != 0
            && SystemTimeToTzSpecificLocalTimeEx(ptr::null(), &there, &mut here) != 0
            && SystemTimeToFileTime(&there, &mut whole) != 0
            && SystemTimeToFileTime(&here, &mut local) != 0
    };
    let ticks = |t: FILETIME| i64::from(t.dwHighDateTime) << 32 | i64::from(t.dwLowDateTime);
    if ok {
        ((ticks(local) - ticks(whole)) / (60 * 10_000_000)) as i32
    } else {
        0
    }
}

/// How [`relaunch_elevated`] went.
#[derive(Copy, Clone, Debug, Eq, PartialEq)]
pub enum Relaunch {
    Started,
    /// The user said no to Windows' prompt.
    Declined,
}

/// Starts this .exe again as administrator, with `args`. Windows asks the
/// user first, and this waits for the answer, so call it on a thread of its
/// own.
pub fn relaunch_elevated(args: &[String]) -> io::Result<Relaunch> {
    let exe = std::env::current_exe()?;
    let exe: Vec<u16> = exe.as_os_str().encode_wide().chain([0]).collect();
    let verb: Vec<u16> = "runas\0".encode_utf16().collect();
    let parameters: Vec<u16> = command_line(args).encode_utf16().chain([0]).collect();
    let mut info = SHELLEXECUTEINFOW {
        cbSize: size_of::<SHELLEXECUTEINFOW>() as u32,
        // Wait until it has started, and leave telling of errors to us.
        fMask: SEE_MASK_NOASYNC | SEE_MASK_FLAG_NO_UI,
        hwnd: own_foreground_window(),
        lpVerb: verb.as_ptr(),
        lpFile: exe.as_ptr(),
        lpParameters: parameters.as_ptr(),
        nShow: SW_SHOWNORMAL,
        ..Default::default()
    };
    let _com = Com::new();
    // SAFETY: `info` has its size set, and its strings end in NUL and
    // outlive the call.
    if unsafe { ShellExecuteExW(&mut info) } != 0 {
        Ok(Relaunch::Started)
    } else {
        match io::Error::last_os_error() {
            e if e.raw_os_error() == Some(ERROR_CANCELLED as i32) => Ok(Relaunch::Declined),
            e => Err(e),
        }
    }
}

/// The window the user is in, if it is one of ours: Windows puts its prompt
/// in front of it, instead of only flashing in the taskbar.
fn own_foreground_window() -> HWND {
    let mut process = 0;
    // SAFETY: no arguments; the second call takes any handle, and `process`
    // is writable.
    let window = unsafe {
        let window = GetForegroundWindow();
        GetWindowThreadProcessId(window, &mut process);
        window
    };
    if process == std::process::id() {
        window
    } else {
        ptr::null_mut()
    }
}

/// `args` as one text that programs split into the same arguments again.
fn command_line(args: &[String]) -> String {
    let mut line = String::new();
    for arg in args {
        if !line.is_empty() {
            line.push(' ');
        }
        if !arg.is_empty() && !arg.contains([' ', '\t', '\n', '\x0b', '"']) {
            line.push_str(arg);
            continue;
        }
        line.push('"');
        // Backslashes count double, but only in front of a quote.
        let mut backslashes = 0;
        for c in arg.chars() {
            if c == '"' {
                line.extend(std::iter::repeat_n('\\', backslashes + 1));
            }
            backslashes = if c == '\\' { backslashes + 1 } else { 0 };
            line.push(c);
        }
        line.extend(std::iter::repeat_n('\\', backslashes));
        line.push('"');
    }
    line
}

/// Whether this process runs as the user signed in to its session, rather
/// than as an administrator whose password they typed (R33). False when
/// that cannot be told.
pub fn is_session_user() -> bool {
    match (process_account(), session_account()) {
        (Some(a), Some(b)) => {
            a.0.to_lowercase() == b.0.to_lowercase() && a.1.to_lowercase() == b.1.to_lowercase()
        }
        _ => false,
    }
}

/// Domain and name of the account this process runs as.
fn process_account() -> Option<(String, String)> {
    let mut token: HANDLE = ptr::null_mut();
    // SAFETY: the pseudo-handle is always valid; `token` is an out-pointer.
    if unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) } == 0 {
        return None;
    }
    // TOKEN_USER and its SID, aligned for the pointer in it.
    let mut buf = [0u64; 32];
    let mut len = 0u32;
    // SAFETY: `token` is open and `buf` is writable for the stated size.
    let ok = unsafe {
        GetTokenInformation(
            token,
            TokenUser,
            buf.as_mut_ptr().cast(),
            size_of_val(&buf) as u32,
            &mut len,
        )
    };
    // SAFETY: opened above, closed once.
    unsafe { CloseHandle(token) };
    if ok == 0 {
        return None;
    }
    // SAFETY: on success `buf` starts with a TOKEN_USER.
    let sid = unsafe { (*buf.as_ptr().cast::<TOKEN_USER>()).User.Sid };
    let (mut name, mut domain) = ([0u16; 257], [0u16; 257]);
    let (mut name_len, mut domain_len) = (name.len() as u32, domain.len() as u32);
    let mut kind = 0;
    // SAFETY: `sid` points into `buf`; the buffers have the stated lengths.
    let ok = unsafe {
        LookupAccountSidW(
            ptr::null(),
            sid,
            name.as_mut_ptr(),
            &mut name_len,
            domain.as_mut_ptr(),
            &mut domain_len,
            &mut kind,
        )
    };
    (ok != 0).then(|| {
        (
            String::from_utf16_lossy(&domain[..domain_len as usize]),
            String::from_utf16_lossy(&name[..name_len as usize]),
        )
    })
}

/// Domain and name of the user signed in to this session.
fn session_account() -> Option<(String, String)> {
    let read = |what| {
        let mut p: *mut u16 = ptr::null_mut();
        let mut bytes = 0u32;
        // SAFETY: a null server is this machine; the outs are valid.
        let ok = unsafe {
            WTSQuerySessionInformationW(
                ptr::null_mut(),
                WTS_CURRENT_SESSION,
                what,
                &mut p,
                &mut bytes,
            )
        };
        if ok == 0 || p.is_null() {
            return None;
        }
        // SAFETY: on success `p` holds `bytes` bytes.
        let units = unsafe { std::slice::from_raw_parts(p, bytes as usize / 2) };
        let end = units.iter().position(|&c| c == 0).unwrap_or(units.len());
        let s = String::from_utf16_lossy(&units[..end]);
        // SAFETY: allocated by the call above, freed once.
        unsafe { WTSFreeMemory(p.cast()) };
        (!s.is_empty()).then_some(s)
    };
    Some((read(WTSDomainName)?, read(WTSUserName)?))
}

/// `TOKEN_PRIVILEGES` with room for up to two privileges.
#[repr(C)]
struct TwoPrivileges {
    count: u32,
    privileges: [LUID_AND_ATTRIBUTES; 2],
}

/// Enables privileges for this process while it lives, and puts back their
/// previous state when dropped.
pub(crate) struct PrivilegeGuard {
    token: HANDLE,
    previous: Box<TwoPrivileges>,
}

impl PrivilegeGuard {
    /// `SeBackupPrivilege` and `SeRestorePrivilege`. Only used around a
    /// `system_owned` item such as `Windows.old` (R18).
    pub(crate) fn backup_restore() -> io::Result<Self> {
        Self::enable(&[SE_BACKUP_NAME, SE_RESTORE_NAME])
    }

    /// What writing the pagefile setting needs.
    pub(crate) fn create_pagefile() -> io::Result<Self> {
        Self::enable(&[SE_CREATE_PAGEFILE_NAME])
    }

    /// Enables one or two privileges. Fails, changing nothing, when the
    /// process is not elevated or the token lacks one of them.
    fn enable(names: &[windows_sys::core::PCWSTR]) -> io::Result<Self> {
        assert!(matches!(names.len(), 1 | 2));
        if !is_elevated() {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "these privileges need an elevated process",
            ));
        }
        let mut new = TwoPrivileges {
            count: names.len() as u32,
            privileges: [LUID_AND_ATTRIBUTES {
                Luid: LUID {
                    LowPart: 0,
                    HighPart: 0,
                },
                Attributes: SE_PRIVILEGE_ENABLED,
            }; 2],
        };
        for (slot, name) in new.privileges.iter_mut().zip(names.iter().copied()) {
            // SAFETY: `name` is a static NUL-terminated string; `Luid` is a
            // valid out-pointer.
            if unsafe { LookupPrivilegeValueW(ptr::null(), name, &mut slot.Luid) } == 0 {
                return Err(io::Error::last_os_error());
            }
        }
        let mut token: HANDLE = ptr::null_mut();
        // SAFETY: the pseudo-handle is always valid; `token` is an out-pointer.
        if unsafe {
            OpenProcessToken(
                GetCurrentProcess(),
                TOKEN_ADJUST_PRIVILEGES | TOKEN_QUERY,
                &mut token,
            )
        } == 0
        {
            return Err(io::Error::last_os_error());
        }
        let mut previous = Box::new(TwoPrivileges {
            count: 0,
            privileges: new.privileges,
        });
        let mut len = 0u32;
        // SAFETY: `new` and `previous` are TOKEN_PRIVILEGES-shaped with two
        // entries; `previous` is writable for its stated size.
        let ok = unsafe {
            AdjustTokenPrivileges(
                token,
                0,
                (&new as *const TwoPrivileges).cast::<TOKEN_PRIVILEGES>(),
                size_of::<TwoPrivileges>() as u32,
                (&mut *previous as *mut TwoPrivileges).cast::<TOKEN_PRIVILEGES>(),
                &mut len,
            )
        };
        // SAFETY: trivially safe; read right after the call.
        let err = unsafe { GetLastError() };
        if ok == 0 {
            // Nothing was changed.
            // SAFETY: opened above, closed once.
            unsafe { CloseHandle(token) };
            return Err(io::Error::from_raw_os_error(err as i32));
        }
        let guard = PrivilegeGuard { token, previous };
        if err == ERROR_NOT_ALL_ASSIGNED {
            // Dropping the guard puts back whatever was enabled.
            drop(guard);
            return Err(io::Error::from_raw_os_error(err as i32));
        }
        Ok(guard)
    }
}

impl Drop for PrivilegeGuard {
    fn drop(&mut self) {
        if self.previous.count > 0 {
            // SAFETY: `previous` is the state AdjustTokenPrivileges reported
            // for exactly the privileges it changed.
            unsafe {
                AdjustTokenPrivileges(
                    self.token,
                    0,
                    (&*self.previous as *const TwoPrivileges).cast::<TOKEN_PRIVILEGES>(),
                    0,
                    ptr::null_mut(),
                    ptr::null_mut(),
                )
            };
        }
        // SAFETY: opened in `enable`, closed once.
        unsafe { CloseHandle(self.token) };
    }
}

/// `PHCM_EXPOSE_PLACEHOLDERS` (ntifs.h).
const PHCM_EXPOSE_PLACEHOLDERS: i8 = 2;

/// While it lives, this thread sees cloud placeholders as what they are.
///
/// Windows hides the cloud reparse tag and attribute from most programs, so
/// a fully downloaded cloud file looks like any other file, in listings and
/// through handles. The setting is per thread: other threads (a Walk Scan)
/// are unaffected, and so the work it is meant for must stay on this one.
/// Dropping it puts the thread's previous mode back; it cannot be sent to
/// another thread.
pub(crate) struct ExposePlaceholders {
    previous: i8,
    _this_thread: PhantomData<*const ()>,
}

impl ExposePlaceholders {
    pub(crate) fn new() -> io::Result<Self> {
        // SAFETY: changes only how this thread sees placeholders.
        let previous =
            unsafe { RtlSetThreadPlaceholderCompatibilityMode(PHCM_EXPOSE_PLACEHOLDERS) };
        if previous < 0 {
            return Err(io::Error::other(format!(
                "RtlSetThreadPlaceholderCompatibilityMode failed with {previous}"
            )));
        }
        Ok(ExposePlaceholders {
            previous,
            _this_thread: PhantomData,
        })
    }
}

impl Drop for ExposePlaceholders {
    fn drop(&mut self) {
        // SAFETY: as in `new`; `previous` is the mode it returned.
        unsafe { RtlSetThreadPlaceholderCompatibilityMode(self.previous) };
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use windows_sys::Wdk::Storage::FileSystem::RtlQueryThreadPlaceholderCompatibilityMode;

    #[test]
    fn the_list_separator_of_the_region() {
        let of = |s: &str| separator(&s.encode_utf16().collect::<Vec<_>>());
        assert_eq!(of(";"), Separator::Semicolon);
        assert_eq!(of("\t"), Separator::Tab);
        assert_eq!(of(","), Separator::Comma);
        // Anything else, or no answer.
        assert_eq!(of("|"), Separator::Comma);
        assert_eq!(of(""), Separator::Comma);
        list_separator();
    }

    /// This thread's placeholder mode: 0 is the process default, 2 exposed.
    pub(crate) fn placeholder_mode() -> i8 {
        // SAFETY: no arguments, no side effects.
        unsafe { RtlQueryThreadPlaceholderCompatibilityMode() }
    }

    #[test]
    fn utc_offset_is_a_time_zone() {
        let winter = 134_109_000_000_000_000; // late 2025
        for t in [winter, winter + 182 * 24 * 3600 * 10_000_000] {
            let offset = utc_offset_minutes(t);
            assert!((-12 * 60..=14 * 60).contains(&offset), "{offset}");
            assert_eq!(offset % 15, 0);
        }
        // Not a time at all.
        assert_eq!(utc_offset_minutes(i64::MIN), 0);
    }

    #[test]
    fn explorer_is_not_opened_for_what_is_not_there() {
        let path: Vec<u16> = r"C:\no such folder 7f3a\x".encode_utf16().collect();
        assert!(show_in_explorer(&path).is_err());
        assert!(show_in_explorer(&[67, 58, 92, 0, 65]).is_err());
    }

    /// How Windows splits a command line.
    fn split(line: &str) -> Vec<String> {
        use windows_sys::Win32::Foundation::LocalFree;
        use windows_sys::Win32::UI::Shell::CommandLineToArgvW;
        // The first one is the program, and has rules of its own.
        let line: Vec<u16> = format!("app.exe {line}\0").encode_utf16().collect();
        let mut n = 0;
        // SAFETY: `line` ends in NUL. The result holds `n` pointers to
        // NUL-terminated strings until it is freed.
        unsafe {
            let args = CommandLineToArgvW(line.as_ptr(), &mut n);
            assert!(!args.is_null());
            let text = |i| {
                let start: *const u16 = *args.add(i);
                let len = (0..).take_while(|&u| *start.add(u) != 0).count();
                String::from_utf16(std::slice::from_raw_parts(start, len)).unwrap()
            };
            let all = (1..n as usize).map(text).collect();
            LocalFree(args.cast());
            all
        }
    }

    #[test]
    fn arguments_survive_quoting() {
        let own = |args: &[&str]| args.iter().map(|a| a.to_string()).collect::<Vec<_>>();
        assert_eq!(command_line(&own(&["--scan", r"C:\"])), r"--scan C:\");
        assert_eq!(command_line(&[]), "");
        for args in [
            vec!["--scan", r"C:\"],
            vec![r"C:\with space\", "next"],
            vec!["", "a", ""],
            vec![r#"say "hi""#, r#"\"#, r#"\\""#, r#"a\\ b\"c"#],
            vec!["tab\there", "C:\\ --run"],
        ] {
            let args = own(&args);
            assert_eq!(split(&command_line(&args)), args);
        }
    }

    #[test]
    fn expose_placeholders_is_per_thread_and_restores() {
        let before = placeholder_mode();
        {
            let _outer = ExposePlaceholders::new().unwrap();
            assert_eq!(placeholder_mode(), 2);
            let other = std::thread::spawn(placeholder_mode).join().unwrap();
            assert_ne!(other, 2, "other threads keep their mode");
            drop(ExposePlaceholders::new().unwrap());
            assert_eq!(placeholder_mode(), 2, "a nested guard puts back 2");
        }
        assert_eq!(placeholder_mode(), before);
    }

    #[test]
    fn now_is_after_2026() {
        // 2026-01-01T00:00:00Z as a FILETIME.
        assert!(now_filetime() > 134_116_992_000_000_000);
    }

    #[test]
    fn asking_for_the_contrast_theme_changes_nothing() {
        let first = appearance();
        assert_eq!(first, appearance());
        if let Some(c) = first.contrast {
            assert_ne!(c.window, c.window_text);
            assert_ne!(c.highlight, c.highlight_text);
        }
    }

    #[test]
    fn running_processes_include_this_test() {
        let me = std::env::current_exe().unwrap();
        let me = me.file_name().unwrap().to_string_lossy().to_lowercase();
        assert!(running_processes().contains(&me));
    }

    #[test]
    fn loaded_modules_include_the_exe_and_kernel32() {
        let modules = loaded_modules().unwrap();
        assert!(modules.contains(&std::env::current_exe().unwrap()));
        let system = |m: &PathBuf| {
            m.to_string_lossy()
                .to_lowercase()
                .ends_with(r"\kernel32.dll")
        };
        assert!(modules.iter().any(system));
    }

    #[test]
    fn free_bytes_of_system_drive() {
        let drive = std::env::var("SystemDrive").unwrap();
        assert!(free_bytes(&drive).unwrap() > 0);
    }
}
