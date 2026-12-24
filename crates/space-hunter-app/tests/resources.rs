//! What Windows shows about the .exe: its icon, name and version.
#![cfg(windows)]

use std::os::windows::ffi::OsStrExt;
use std::path::Path;
use std::ptr::null_mut;

use windows_sys::Win32::Foundation::FreeLibrary;
use windows_sys::Win32::Storage::FileSystem::{
    GetFileVersionInfoSizeW, GetFileVersionInfoW, VerQueryValueW,
};
use windows_sys::Win32::System::LibraryLoader::{LOAD_LIBRARY_AS_DATAFILE, LoadLibraryExW};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    DestroyIcon, IMAGE_ICON, LR_DEFAULTCOLOR, LoadImageW,
};

const EXE: &str = env!("CARGO_BIN_EXE_space-hunter");

fn wide(s: impl AsRef<std::ffi::OsStr>) -> Vec<u16> {
    s.as_ref().encode_wide().chain([0]).collect()
}

/// A text of the version details, in US English and Unicode.
fn detail(name: &str) -> String {
    let exe = wide(Path::new(EXE));
    let query = wide(format!(r"\StringFileInfo\040904b0\{name}"));
    // SAFETY: the buffer has the size Windows asked for, and `text` points
    // into it for `len` characters.
    unsafe {
        let size = GetFileVersionInfoSizeW(exe.as_ptr(), null_mut());
        assert!(size > 0, "no version details");
        let mut data = vec![0u8; size as usize];
        let read = GetFileVersionInfoW(exe.as_ptr(), 0, size, data.as_mut_ptr().cast());
        assert_ne!(read, 0);
        let (mut text, mut len) = (null_mut(), 0);
        let found = VerQueryValueW(data.as_ptr().cast(), query.as_ptr(), &mut text, &mut len);
        assert_ne!(found, 0, "no {name}");
        let text = std::slice::from_raw_parts(text.cast::<u16>(), len as usize);
        String::from_utf16_lossy(text)
            .trim_end_matches('\0')
            .to_string()
    }
}

#[test]
fn exe_has_icon_and_version() {
    assert_eq!(detail("ProductName"), "Space Hunter");
    assert_eq!(detail("FileDescription"), "Space Hunter");
    assert_eq!(detail("FileVersion"), env!("CARGO_PKG_VERSION"));
    assert_eq!(detail("ProductVersion"), env!("CARGO_PKG_VERSION"));
    assert_eq!(detail("OriginalFilename"), "space-hunter.exe");
    assert!(detail("LegalCopyright").contains("Space Hunter contributors"));

    let exe = wide(Path::new(EXE));
    // SAFETY: opened as data, so nothing of it runs. GPUI loads the icon of
    // the window by the same number, 1.
    unsafe {
        let module = LoadLibraryExW(exe.as_ptr(), null_mut(), LOAD_LIBRARY_AS_DATAFILE);
        assert!(!module.is_null());
        for size in [16, 32, 256] {
            let number = std::ptr::without_provenance::<u16>(1);
            let icon = LoadImageW(module, number, IMAGE_ICON, size, size, LR_DEFAULTCOLOR);
            assert!(!icon.is_null(), "no icon of {size} pixels");
            DestroyIcon(icon);
        }
        FreeLibrary(module);
    }
}
