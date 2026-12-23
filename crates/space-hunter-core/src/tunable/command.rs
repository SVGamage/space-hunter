//! Running the Windows programs that change a Tunable: by full path, with
//! no window. What they print is localized, so only the exit code counts.

use std::ffi::OsString;
use std::io;
use std::os::windows::ffi::OsStringExt;
use std::os::windows::process::CommandExt;
use std::path::PathBuf;
use std::process::{Command, Stdio};

use windows_sys::Win32::System::SystemInformation::GetSystemDirectoryW;

const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// The full path of a program in `System32`, never looked up in `PATH`.
pub(crate) fn system32(program: &str) -> io::Result<PathBuf> {
    let mut buf = [0u16; 260];
    // SAFETY: `buf` is writable for its length.
    let n = unsafe { GetSystemDirectoryW(buf.as_mut_ptr(), buf.len() as u32) } as usize;
    if n == 0 || n > buf.len() {
        return Err(io::Error::last_os_error());
    }
    Ok(PathBuf::from(OsString::from_wide(&buf[..n])).join(program))
}

/// Runs a `System32` program to its end and returns its exit code.
pub(crate) fn run_system(program: &str, args: &[String]) -> io::Result<i32> {
    let status = Command::new(system32(program)?)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .creation_flags(CREATE_NO_WINDOW)
        .status()?;
    status
        .code()
        .ok_or_else(|| io::Error::other(format!("{program} ended without an exit code")))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn system32_is_absolute_and_exists() {
        for p in ["powercfg.exe", "vssadmin.exe"] {
            let p = system32(p).unwrap();
            assert!(p.is_absolute() && p.is_file(), "{p:?}");
        }
    }

    #[test]
    fn run_system_returns_exit_code() {
        let run = |a: &str| run_system("where.exe", &[a.to_string()]);
        assert_eq!(run("space-hunter-no-such-program").unwrap(), 1);
        assert_eq!(run("where.exe").unwrap(), 0);
        assert!(run_system("space-hunter-no-such-program.exe", &[]).is_err());
    }
}
