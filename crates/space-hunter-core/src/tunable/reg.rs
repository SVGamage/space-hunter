//! The few registry reads and writes Tunables need.

use std::io;
use std::ptr::{null, null_mut};

use windows_sys::Win32::Foundation::{ERROR_FILE_NOT_FOUND, ERROR_SUCCESS};
use windows_sys::Win32::System::Registry::{
    HKEY, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, KEY_READ, REG_DWORD, RRF_RT_REG_DWORD,
    RRF_RT_REG_MULTI_SZ, RRF_RT_REG_QWORD, RRF_RT_REG_SZ, RegCloseKey, RegDeleteKeyValueW,
    RegEnumKeyExW, RegGetValueW, RegOpenKeyExW, RegSetKeyValueW,
};

#[derive(Copy, Clone, Debug)]
pub(crate) enum Hive {
    Machine,
    User,
}

impl Hive {
    fn raw(self) -> HKEY {
        match self {
            Hive::Machine => HKEY_LOCAL_MACHINE,
            Hive::User => HKEY_CURRENT_USER,
        }
    }
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain([0]).collect()
}

/// `None` when the key or value is missing.
fn check(rc: u32) -> io::Result<Option<()>> {
    match rc {
        ERROR_SUCCESS => Ok(Some(())),
        ERROR_FILE_NOT_FOUND => Ok(None),
        rc => Err(io::Error::from_raw_os_error(rc as i32)),
    }
}

pub(crate) fn dword(hive: Hive, key: &str, value: &str) -> io::Result<Option<u32>> {
    let (key, value) = (wide(key), wide(value));
    let mut data = 0u32;
    let mut size = size_of::<u32>() as u32;
    // SAFETY: the names are NUL terminated and `data` holds `size` bytes.
    let rc = unsafe {
        RegGetValueW(
            hive.raw(),
            key.as_ptr(),
            value.as_ptr(),
            RRF_RT_REG_DWORD,
            null_mut(),
            (&raw mut data).cast(),
            &mut size,
        )
    };
    Ok(check(rc)?.map(|()| data))
}

pub(crate) fn qword(hive: Hive, key: &str, value: &str) -> io::Result<Option<u64>> {
    let (key, value) = (wide(key), wide(value));
    let mut data = 0u64;
    let mut size = size_of::<u64>() as u32;
    // SAFETY: the names are NUL terminated and `data` holds `size` bytes.
    let rc = unsafe {
        RegGetValueW(
            hive.raw(),
            key.as_ptr(),
            value.as_ptr(),
            RRF_RT_REG_QWORD,
            null_mut(),
            (&raw mut data).cast(),
            &mut size,
        )
    };
    Ok(check(rc)?.map(|()| data))
}

/// A string or string list as raw units, without the last NUL.
fn units(hive: Hive, key: &str, value: &str, kind: u32) -> io::Result<Option<Vec<u16>>> {
    let (key, value) = (wide(key), wide(value));
    let mut size = 0u32;
    let mut buf: Vec<u16> = Vec::new();
    // The value may grow between the two calls.
    for _ in 0..4 {
        let data = if buf.is_empty() {
            null_mut()
        } else {
            buf.as_mut_ptr().cast()
        };
        // SAFETY: the names are NUL terminated; `data` is null or holds
        // `size` bytes.
        let rc = unsafe {
            RegGetValueW(
                hive.raw(),
                key.as_ptr(),
                value.as_ptr(),
                kind,
                null_mut(),
                data,
                &mut size,
            )
        };
        const MORE: u32 = windows_sys::Win32::Foundation::ERROR_MORE_DATA;
        if rc == MORE || (rc == ERROR_SUCCESS && buf.is_empty() && size > 0) {
            buf = vec![0; (size as usize).div_ceil(2) + 1];
            size = (buf.len() * 2) as u32;
            continue;
        }
        return Ok(check(rc)?.map(|()| {
            buf.truncate(size as usize / 2);
            buf
        }));
    }
    Err(io::Error::other("the registry value keeps changing"))
}

pub(crate) fn string(hive: Hive, key: &str, value: &str) -> io::Result<Option<String>> {
    Ok(units(hive, key, value, RRF_RT_REG_SZ)?.map(|u| {
        let end = u.iter().position(|&c| c == 0).unwrap_or(u.len());
        String::from_utf16_lossy(&u[..end])
    }))
}

pub(crate) fn strings(hive: Hive, key: &str, value: &str) -> io::Result<Option<Vec<String>>> {
    Ok(units(hive, key, value, RRF_RT_REG_MULTI_SZ)?.map(|u| {
        u.split(|&c| c == 0)
            .filter(|s| !s.is_empty())
            .map(String::from_utf16_lossy)
            .collect()
    }))
}

/// The names of the direct subkeys; none when the key is missing.
pub(crate) fn subkeys(hive: Hive, key: &str) -> Vec<String> {
    let name = wide(key);
    let mut h: HKEY = null_mut();
    // SAFETY: `name` is NUL terminated and `h` is a valid out-pointer.
    if unsafe { RegOpenKeyExW(hive.raw(), name.as_ptr(), 0, KEY_READ, &mut h) } != ERROR_SUCCESS {
        return Vec::new();
    }
    let mut out = Vec::new();
    let mut buf = [0u16; 256];
    for i in 0.. {
        let mut len = buf.len() as u32;
        // SAFETY: `buf` is valid for `len` units; the other outs are null.
        let rc = unsafe {
            RegEnumKeyExW(
                h,
                i,
                buf.as_mut_ptr(),
                &mut len,
                null(),
                null_mut(),
                null_mut(),
                null_mut(),
            )
        };
        if rc != ERROR_SUCCESS {
            break;
        }
        out.push(String::from_utf16_lossy(&buf[..len as usize]));
    }
    // SAFETY: opened above, closed once.
    unsafe { RegCloseKey(h) };
    out
}

/// Sets a value, creating the key when missing.
pub(crate) fn set_dword(hive: Hive, key: &str, value: &str, data: u32) -> io::Result<()> {
    let (key, value) = (wide(key), wide(value));
    // SAFETY: the names are NUL terminated and `data` is 4 bytes.
    let rc = unsafe {
        RegSetKeyValueW(
            hive.raw(),
            key.as_ptr(),
            value.as_ptr(),
            REG_DWORD,
            (&raw const data).cast(),
            size_of::<u32>() as u32,
        )
    };
    if rc == ERROR_SUCCESS {
        Ok(())
    } else {
        Err(io::Error::from_raw_os_error(rc as i32))
    }
}

/// Deletes a value; one that is not there is fine.
pub(crate) fn delete_value(hive: Hive, key: &str, value: &str) -> io::Result<()> {
    let (key, value) = (wide(key), wide(value));
    // SAFETY: the names are NUL terminated.
    check(unsafe { RegDeleteKeyValueW(hive.raw(), key.as_ptr(), value.as_ptr()) }).map(|_| ())
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use windows_sys::Win32::System::Registry::{REG_MULTI_SZ, REG_SZ, RegDeleteTreeW};

    /// A key of its own under `HKCU\Software\SpaceHunterTest`, removed on drop.
    pub(crate) struct TestKey(pub(crate) String);

    impl TestKey {
        pub(crate) fn new(tag: &str) -> Self {
            TestKey(format!(
                r"Software\SpaceHunterTest\{tag}-{}",
                std::process::id()
            ))
        }

        pub(crate) fn set_string(&self, sub: &str, value: &str, data: &str) {
            self.set(sub, value, REG_SZ, &wide(data));
        }

        fn set(&self, sub: &str, value: &str, kind: u32, data: &[u16]) {
            let (key, value) = (wide(&format!("{}{sub}", self.0)), wide(value));
            // SAFETY: the names are NUL terminated; `data` has the stated size.
            let rc = unsafe {
                RegSetKeyValueW(
                    HKEY_CURRENT_USER,
                    key.as_ptr(),
                    value.as_ptr(),
                    kind,
                    data.as_ptr().cast(),
                    (data.len() * 2) as u32,
                )
            };
            assert_eq!(rc, ERROR_SUCCESS);
        }
    }

    impl Drop for TestKey {
        fn drop(&mut self) {
            let key = wide(&self.0);
            // SAFETY: `key` is NUL terminated and names only this test's key.
            unsafe { RegDeleteTreeW(HKEY_CURRENT_USER, key.as_ptr()) };
        }
    }

    #[test]
    fn values_round_trip() {
        let k = TestKey::new("reg");
        assert_eq!(dword(Hive::User, &k.0, "n").unwrap(), None);
        set_dword(Hive::User, &k.0, "n", 7).unwrap();
        assert_eq!(dword(Hive::User, &k.0, "n").unwrap(), Some(7));
        delete_value(Hive::User, &k.0, "n").unwrap();
        delete_value(Hive::User, &k.0, "n").unwrap();
        assert_eq!(dword(Hive::User, &k.0, "n").unwrap(), None);
        k.set_string("", "s", "a b");
        assert_eq!(
            string(Hive::User, &k.0, "s").unwrap().as_deref(),
            Some("a b")
        );
        k.set("", "m", REG_MULTI_SZ, &wide("one\0two two\0"));
        assert_eq!(
            strings(Hive::User, &k.0, "m").unwrap().unwrap(),
            ["one", "two two"]
        );
        k.set_string(r"\{sub}", "s", "x");
        assert_eq!(subkeys(Hive::User, &k.0), ["{sub}"]);
        assert!(subkeys(Hive::User, r"Software\SpaceHunterTest\none").is_empty());
    }
}
