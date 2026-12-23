//! Reserved Storage through the DISM API.
//!
//! The functions only exist since Windows 10 2004, so they are looked up at
//! run time: linking to them would keep the app from starting on older ones.

use std::ffi::c_void;
use std::io;
use std::ptr::null;
use std::sync::{Mutex, PoisonError};

use windows_sys::Win32::Foundation::{FreeLibrary, HMODULE};
use windows_sys::Win32::System::LibraryLoader::{
    GetProcAddress, LOAD_LIBRARY_SEARCH_SYSTEM32, LoadLibraryExW,
};
use windows_sys::core::{HRESULT, PCWSTR};

/// `DISM_ONLINE_IMAGE`: the running Windows.
const ONLINE: &str = "DISM_{53BFAE52-B167-4E2F-A258-0A37B57FF845}";
const LOG_ERRORS_ONLY: i32 = 0;
/// `DISM_RESERVED_STORAGE_DISABLED` and `_ENABLED`.
const DISABLED: u32 = 0;
const ENABLED: u32 = 1;
/// An update is using the reserve.
const IN_USE: u32 = 0x800F_0975;
const ACCESS_DENIED: u32 = 0x8007_0005;
const ELEVATION_REQUIRED: u32 = 0x8007_02E4;

type Initialize = unsafe extern "system" fn(i32, PCWSTR, PCWSTR) -> HRESULT;
type OpenSession = unsafe extern "system" fn(PCWSTR, PCWSTR, PCWSTR, *mut u32) -> HRESULT;
type CloseSession = unsafe extern "system" fn(u32) -> HRESULT;
type Shutdown = unsafe extern "system" fn() -> HRESULT;
type GetState = unsafe extern "system" fn(u32, *mut u32) -> HRESULT;
type SetState = unsafe extern "system" fn(u32, u32) -> HRESULT;

#[derive(Debug)]
pub(crate) enum DismError {
    /// This Windows has no Reserved Storage functions.
    Unsupported,
    NeedsElevation,
    InUse,
    Other(io::Error),
}

impl DismError {
    fn from_hresult(hr: HRESULT) -> Self {
        match hr as u32 {
            IN_USE => DismError::InUse,
            ACCESS_DENIED | ELEVATION_REQUIRED => DismError::NeedsElevation,
            hr => DismError::Other(io::Error::other(format!("DISM error 0x{hr:08X}"))),
        }
    }
}

fn check(hr: HRESULT) -> Result<(), DismError> {
    if hr >= 0 {
        Ok(())
    } else {
        Err(DismError::from_hresult(hr))
    }
}

/// `dismapi.dll`, unloaded on drop.
struct Library(HMODULE);

impl Library {
    fn load(name: &str) -> Result<Self, DismError> {
        let name: Vec<u16> = name.encode_utf16().chain([0]).collect();
        // SAFETY: `name` is NUL terminated; only System32 is searched.
        let h = unsafe {
            LoadLibraryExW(
                name.as_ptr(),
                std::ptr::null_mut(),
                LOAD_LIBRARY_SEARCH_SYSTEM32,
            )
        };
        if h.is_null() {
            Err(DismError::Unsupported)
        } else {
            Ok(Library(h))
        }
    }

    /// The address of an exported function; `name` ends in NUL.
    fn function(&self, name: &'static [u8]) -> Result<*const c_void, DismError> {
        debug_assert_eq!(name.last(), Some(&0));
        // SAFETY: the library is loaded and `name` is NUL terminated.
        unsafe { GetProcAddress(self.0, name.as_ptr()) }
            .map(|f| f as *const c_void)
            .ok_or(DismError::Unsupported)
    }
}

impl Drop for Library {
    fn drop(&mut self) {
        // SAFETY: loaded once, freed once; no function outlives `self`.
        unsafe { FreeLibrary(self.0) };
    }
}

/// Runs `f` in a DISM session for the running Windows.
fn with_session<T>(f: impl FnOnce(&Library, u32) -> Result<T, DismError>) -> Result<T, DismError> {
    // Setting DISM up and shutting it down is for the whole process.
    static ONE_AT_A_TIME: Mutex<()> = Mutex::new(());
    let _one = ONE_AT_A_TIME.lock().unwrap_or_else(PoisonError::into_inner);
    let lib = Library::load("dismapi.dll")?;
    // Before anything is set up: older versions lack this one.
    lib.function(b"DismGetReservedStorageState\0")?;
    // SAFETY: the signatures are those of dismapi.h.
    let (initialize, open, close, shutdown) = unsafe {
        (
            std::mem::transmute::<*const c_void, Initialize>(lib.function(b"DismInitialize\0")?),
            std::mem::transmute::<*const c_void, OpenSession>(lib.function(b"DismOpenSession\0")?),
            std::mem::transmute::<*const c_void, CloseSession>(
                lib.function(b"DismCloseSession\0")?,
            ),
            std::mem::transmute::<*const c_void, Shutdown>(lib.function(b"DismShutdown\0")?),
        )
    };
    let image: Vec<u16> = ONLINE.encode_utf16().chain([0]).collect();
    // SAFETY: null paths mean the defaults; the session is closed and DISM
    // shut down on every path, on the thread that set it up.
    unsafe {
        check(initialize(LOG_ERRORS_ONLY, null(), null()))?;
        let mut session = 0u32;
        let r = match check(open(image.as_ptr(), null(), null(), &mut session)) {
            Ok(()) => {
                let r = f(&lib, session);
                close(session);
                r
            }
            Err(e) => Err(e),
        };
        shutdown();
        r
    }
}

/// Whether Reserved Storage is on. Needs admin rights.
pub(crate) fn is_enabled() -> Result<bool, DismError> {
    with_session(|lib, session| {
        let mut state = u32::MAX;
        // SAFETY: the signature is that of dismapi.h; `state` is valid.
        check(unsafe {
            std::mem::transmute::<*const c_void, GetState>(
                lib.function(b"DismGetReservedStorageState\0")?,
            )(session, &mut state)
        })?;
        match state {
            DISABLED => Ok(false),
            ENABLED => Ok(true),
            n => Err(DismError::Other(io::Error::other(format!(
                "unknown Reserved Storage state {n}"
            )))),
        }
    })
}

pub(crate) fn set_enabled(on: bool) -> Result<(), DismError> {
    with_session(|lib, session| {
        // SAFETY: the signature is that of dismapi.h.
        check(unsafe {
            std::mem::transmute::<*const c_void, SetState>(
                lib.function(b"DismSetReservedStorageState\0")?,
            )(session, if on { ENABLED } else { DISABLED })
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dism_missing_function_is_unsupported() {
        assert!(matches!(
            Library::load("space-hunter-no-such.dll"),
            Err(DismError::Unsupported)
        ));
        let lib = Library::load("dismapi.dll").unwrap();
        assert!(matches!(
            lib.function(b"DismNoSuchFunction\0"),
            Err(DismError::Unsupported)
        ));
        assert!(lib.function(b"DismInitialize\0").is_ok());
    }

    #[test]
    fn sessions_run_one_at_a_time() {
        // Not elevated, DISM refuses each of them, but for the same reason.
        let kind = |r: Result<bool, DismError>| match r {
            Ok(_) => "ok".to_string(),
            Err(e) => format!("{e:?}"),
        };
        let first = kind(is_enabled());
        std::thread::scope(|s| {
            let all: Vec<_> = (0..4).map(|_| s.spawn(|| kind(is_enabled()))).collect();
            for t in all {
                assert_eq!(t.join().unwrap(), first);
            }
        });
    }

    #[test]
    fn reserved_in_use_is_blocked() {
        let e = |hr: u32| DismError::from_hresult(hr as i32);
        assert!(matches!(e(0x800F_0975), DismError::InUse));
        assert!(matches!(e(0x8007_02E4), DismError::NeedsElevation));
        assert!(matches!(e(0x8000_4005), DismError::Other(_)));
    }
}
