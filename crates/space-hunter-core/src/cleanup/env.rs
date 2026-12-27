//! The machine a Cleanup runs against: where Windows, the profiles and the
//! cloud folders are, and placeholder expansion for rule templates.
//!
//! [`Environment`] is a plain value so that everything which decides can be
//! tested against fake locations; only [`Environment::detect`] asks Windows.

use std::fmt;

/// A user profile folder on the Volume.
#[derive(Clone, Debug)]
pub struct UserProfile {
    /// The account's SID, as named in the `ProfileList` registry key.
    pub sid: String,
    /// Normalized profile folder, such as `C:\Users\alice`.
    pub path: Vec<u16>,
}

/// The variables a template may name (R103): where people move the stores of
/// their tools to.
pub const STORE_VARIABLES: [&str; 10] = [
    "HF_HOME",
    "HF_HUB_CACHE",
    "OLLAMA_MODELS",
    "TORCH_HOME",
    "GOCACHE",
    "GOMODCACHE",
    "GOPATH",
    "CARGO_HOME",
    "PUB_CACHE",
    "PLAYWRIGHT_BROWSERS_PATH",
];

/// The value of a store variable as a normalized folder. `None` for anything
/// that isn't plainly one folder on a drive: a list, a relative or network
/// path, a bare drive, a `~` or `%NAME%` that nobody expanded, a wildcard.
#[cfg_attr(not(windows), allow(dead_code))]
fn store_folder(value: &[u16]) -> Option<Vec<u16>> {
    let odd = |u: &u16| char::from_u32(u32::from(*u)).is_some_and(|c| ";*?%{}\"<>|".contains(c));
    if value.iter().any(odd) {
        return None;
    }
    let path = super::path::normalize(value).ok()?;
    let tilde = [u16::from(b'~')];
    let names: Vec<&[u16]> = super::path::segments(&path).skip(1).collect();
    let plain = !names.is_empty() && !names.contains(&&tilde[..]);
    plain.then_some(path)
}

/// Where things are on one Volume. All paths are normalized (`C:\a\b`) and
/// lie on that Volume.
#[derive(Clone, Debug, Default)]
pub struct Environment {
    /// `C:`: the Tree's root name.
    pub volume_root: Vec<u16>,
    pub windir: Option<Vec<u16>>,
    pub program_data: Option<Vec<u16>>,
    /// Program Files, Program Files (x86) and Program Files (Arm), where present.
    pub program_files: Vec<Vec<u16>>,
    /// Profiles on this Volume; not the service accounts S-1-5-18/19/20.
    pub users: Vec<UserProfile>,
    /// Index into `users`.
    pub current_user: Option<usize>,
    /// Cloud sync roots on this Volume.
    pub sync_roots: Vec<Vec<u16>>,
    /// Of [`STORE_VARIABLES`], those with a usable value on this Volume.
    pub stores: Vec<(String, Vec<u16>)>,
    /// The running .exe, `space-hunter.toml`, the log.
    pub app_files: Vec<Vec<u16>>,
    /// Now, as a FILETIME.
    pub now: i64,
}

/// Why a template could not be expanded.
#[derive(Debug, Eq, PartialEq)]
pub enum ExpandError {
    /// `{name}` is not a known placeholder.
    Unknown(String),
    /// The expanded result is not an absolute `X:\…` path.
    NotAbsolute(String),
}

impl fmt::Display for ExpandError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unknown(name) => write!(f, "unknown placeholder `{{{name}}}`"),
            Self::NotAbsolute(path) => write!(f, "`{path}` is not an absolute path"),
        }
    }
}

impl std::error::Error for ExpandError {}

/// `{name}` or `{env:NAME}`, with a name made of letters, digits and `_`.
/// Anything else in braces (`{exe,msi}`) is pattern alternation and passes
/// through.
fn is_placeholder(name: &str) -> bool {
    let name = name.strip_prefix("env:").unwrap_or(name);
    !name.is_empty() && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
}

/// The drive letter of an `X:` or `X:\…` path (after any `\\?\`).
fn drive_of(path: &str) -> Option<u8> {
    let path = path.strip_prefix(r"\\?\").unwrap_or(path);
    match path.as_bytes() {
        [d, b':'] => Some(*d),
        [d, b':', sep, ..] if *sep == b'\\' || *sep == b'/' => Some(*d),
        _ => None,
    }
    .filter(u8::is_ascii_alphabetic)
}

impl Environment {
    /// Expands `{volume}`, `{windir}`, `{programdata}`, `{users}` (one path
    /// per profile), `{user}` (the current profile) and `{env:NAME}` (one of
    /// [`STORE_VARIABLES`]).
    ///
    /// An unknown placeholder, or a result that is not an absolute drive
    /// path, is an error. A known but unset placeholder, or a result not on
    /// this Volume, gives no paths. A value that would read as a glob (a
    /// profile named `a{b}`) is skipped rather than matched wrongly.
    pub fn expand(&self, template: &str) -> Result<Vec<String>, ExpandError> {
        let mut outs = vec![String::new()];
        let mut rest = template;
        while let Some(open) = rest.find('{') {
            let after = &rest[open + 1..];
            let name = match after.find('}') {
                Some(close) if is_placeholder(&after[..close]) => &after[..close],
                _ => {
                    for o in &mut outs {
                        o.push_str(&rest[..=open]);
                    }
                    rest = after;
                    continue;
                }
            };
            let values = self.values(name)?;
            let values: Vec<String> = values
                .into_iter()
                .filter(|v| !v.is_empty())
                .filter_map(|v| String::from_utf16(v).ok())
                .filter(|v| !v.contains(['*', '?', '{', '}']))
                .collect();
            outs = outs
                .iter()
                .flat_map(|o| {
                    values
                        .iter()
                        .map(move |v| format!("{o}{}{v}", &rest[..open]))
                })
                .collect();
            rest = &after[name.len() + 1..];
        }
        for o in &mut outs {
            o.push_str(rest);
        }
        let volume = String::from_utf16_lossy(&self.volume_root);
        let volume = drive_of(&volume).map(|d| d.to_ascii_uppercase());
        let mut kept = Vec::with_capacity(outs.len());
        for o in outs {
            let Some(drive) = drive_of(&o) else {
                return Err(ExpandError::NotAbsolute(o));
            };
            if Some(drive.to_ascii_uppercase()) == volume {
                kept.push(o);
            }
        }
        Ok(kept)
    }

    fn values(&self, name: &str) -> Result<Vec<&[u16]>, ExpandError> {
        Ok(match name {
            "volume" => vec![&self.volume_root[..]],
            "windir" => self.windir.as_deref().into_iter().collect(),
            "programdata" => self.program_data.as_deref().into_iter().collect(),
            "users" => self.users.iter().map(|p| &p.path[..]).collect(),
            "user" => self
                .current_user
                .and_then(|i| self.users.get(i))
                .map(|p| &p.path[..])
                .into_iter()
                .collect(),
            _ => match name.strip_prefix("env:") {
                Some(var) if STORE_VARIABLES.contains(&var) => {
                    let mine = self.stores.iter().filter(|(n, _)| n == var);
                    mine.map(|(_, path)| &path[..]).collect()
                }
                _ => return Err(ExpandError::Unknown(name.to_string())),
            },
        })
    }
}

#[cfg(windows)]
impl Environment {
    /// Asks Windows where things are on the Volume `volume_root` (`C:` or
    /// `C:\`). Locations that cannot be found are left unset; nothing fails.
    pub fn detect(volume_root: &str) -> Self {
        win::detect(volume_root)
    }

    /// Adds the config file and the log in `dir` (from `config::config_dir`),
    /// the revert records (`config::revert_path`) and the folder of the
    /// Snapshots (`config::snapshot_dir`) to `app_files`, so they become
    /// Protected Paths. None of them has to exist. Those not on this Volume
    /// are left out.
    pub fn add_app_files(
        &mut self,
        dir: &std::path::Path,
        revert_path: &std::path::Path,
        snapshots: Option<&std::path::Path>,
    ) {
        use crate::cleanup::path::eq_ignore_case;
        let files = [
            dir.join(crate::config::CONFIG_FILE),
            dir.join(crate::config::LOG_FILE),
            revert_path.to_path_buf(),
        ];
        for file in files.into_iter().chain(snapshots.map(Into::into)) {
            let path: Vec<u16> =
                std::os::windows::ffi::OsStrExt::encode_wide(file.as_os_str()).collect();
            let Some(p) = win::resolve(&path, &self.volume_root, false) else {
                continue;
            };
            if !self.app_files.iter().any(|o| eq_ignore_case(o, &p)) {
                self.app_files.push(p);
            }
        }
    }
}

#[cfg(windows)]
mod win {
    use std::ffi::c_void;
    use std::ptr::{null, null_mut};

    use windows_sys::Win32::Foundation::{ERROR_MORE_DATA, ERROR_SUCCESS};
    use windows_sys::Win32::System::Com::CoTaskMemFree;
    use windows_sys::Win32::System::Registry::{
        HKEY, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, KEY_READ, RRF_RT_REG_SZ, RegCloseKey,
        RegEnumKeyExW, RegEnumValueW, RegGetValueW, RegOpenKeyExW,
    };
    use windows_sys::Win32::System::SystemInformation::GetWindowsDirectoryW;
    use windows_sys::Win32::UI::Shell::{
        FOLDERID_Profile, FOLDERID_ProgramData, FOLDERID_ProgramFiles, FOLDERID_ProgramFilesX86,
        KF_FLAG_DEFAULT, SHGetKnownFolderPath,
    };
    use windows_sys::core::GUID;

    use super::{Environment, STORE_VARIABLES, UserProfile, store_folder};
    use crate::cleanup::path::{eq_ignore_case, is_within, normalize};
    use crate::fs::long_path;

    const PROFILE_LIST: &str = r"SOFTWARE\Microsoft\Windows NT\CurrentVersion\ProfileList";
    const SYNC_ROOTS: &str = r"SOFTWARE\Microsoft\Windows\CurrentVersion\Explorer\SyncRootManager";
    const ONEDRIVE_ACCOUNTS: &str = r"Software\Microsoft\OneDrive\Accounts";
    /// LocalSystem, LocalService and NetworkService.
    const SERVICE_SIDS: [&str; 3] = ["S-1-5-18", "S-1-5-19", "S-1-5-20"];

    fn until_nul(buf: &[u16]) -> Vec<u16> {
        let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
        buf[..end].to_vec()
    }

    /// Calls `f(buffer, capacity)` with a growing buffer until the returned
    /// length fits. `f` follows the Win32 convention: 0 on failure, the
    /// length without NUL on success, the needed size with NUL when short.
    fn grow(mut f: impl FnMut(*mut u16, u32) -> u32) -> Option<Vec<u16>> {
        let mut cap = 260u32;
        for _ in 0..4 {
            let mut buf = vec![0u16; cap as usize];
            let n = f(buf.as_mut_ptr(), cap);
            if n == 0 {
                return None;
            }
            if n < cap {
                buf.truncate(n as usize);
                return Some(buf);
            }
            cap = n + 1;
        }
        None
    }

    /// Normalizes, turns short names into long ones and keeps the path only
    /// when it is on `volume`. With `must_exist`, a path Windows cannot
    /// resolve is dropped; otherwise as much of it is made long as exists.
    pub(super) fn resolve(path: &[u16], volume: &[u16], must_exist: bool) -> Option<Vec<u16>> {
        let path = normalize(path).ok()?;
        if !is_within(&path, volume) {
            return None;
        }
        if path.len() <= 2 {
            return Some(path);
        }
        match long_path(&path) {
            Some(l) if is_within(&l, volume) => Some(l),
            Some(_) => None,
            None if must_exist => None,
            None => {
                let mut end = path.len();
                while let Some(up) = path[..end].iter().rposition(|&u| u == u16::from(b'\\')) {
                    end = up;
                    if end <= 2 {
                        break;
                    }
                    if let Some(mut long) = long_path(&path[..end]) {
                        long.extend_from_slice(&path[end..]);
                        return is_within(&long, volume).then_some(long);
                    }
                }
                Some(path)
            }
        }
    }

    fn windows_directory() -> Option<Vec<u16>> {
        // SAFETY: `buf` is valid for `cap` units.
        grow(|buf, cap| unsafe { GetWindowsDirectoryW(buf, cap) })
    }

    fn known_folder(id: &GUID) -> Option<Vec<u16>> {
        let mut p: *mut u16 = null_mut();
        // SAFETY: `id` and `p` are valid; a null token means the current user.
        let hr = unsafe { SHGetKnownFolderPath(id, KF_FLAG_DEFAULT as u32, null_mut(), &mut p) };
        let out = if hr >= 0 && !p.is_null() {
            let mut len = 0;
            // SAFETY: on success `p` is a NUL-terminated string.
            while unsafe { *p.add(len) } != 0 {
                len += 1;
            }
            // SAFETY: `p` is valid for `len` units.
            Some(unsafe { std::slice::from_raw_parts(p, len) }.to_vec())
        } else {
            None
        };
        // SAFETY: the result must be freed even on failure; null is allowed.
        unsafe { CoTaskMemFree(p as *const c_void) };
        out
    }

    /// An open registry key, closed on drop.
    struct Key(HKEY);

    impl Drop for Key {
        fn drop(&mut self) {
            // SAFETY: `self.0` is a key this struct opened.
            unsafe { RegCloseKey(self.0) };
        }
    }

    impl Key {
        fn open(parent: HKEY, sub: &[u16]) -> Option<Key> {
            let mut sub = sub.to_vec();
            sub.push(0);
            let mut key: HKEY = null_mut();
            // SAFETY: `sub` is NUL-terminated and `key` is a valid out-pointer.
            let rc = unsafe { RegOpenKeyExW(parent, sub.as_ptr(), 0, KEY_READ, &mut key) };
            (rc == ERROR_SUCCESS).then_some(Key(key))
        }

        fn open_str(parent: HKEY, sub: &str) -> Option<Key> {
            Key::open(parent, &sub.encode_utf16().collect::<Vec<_>>())
        }

        /// The names of the direct subkeys.
        fn subkeys(&self) -> Vec<Vec<u16>> {
            let mut out = Vec::new();
            let mut name = [0u16; 256];
            for i in 0.. {
                let mut len = name.len() as u32;
                // SAFETY: `name` is valid for `len` units; other outs are null.
                let rc = unsafe {
                    RegEnumKeyExW(
                        self.0,
                        i,
                        name.as_mut_ptr(),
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
                out.push(name[..len as usize].to_vec());
            }
            out
        }

        /// The names of the values in this key.
        fn value_names(&self) -> Vec<Vec<u16>> {
            let mut out = Vec::new();
            let mut name = vec![0u16; 16384];
            for i in 0.. {
                let mut len = name.len() as u32;
                // SAFETY: `name` is valid for `len` units; other outs are null.
                let rc = unsafe {
                    RegEnumValueW(
                        self.0,
                        i,
                        name.as_mut_ptr(),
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
                out.push(name[..len as usize].to_vec());
            }
            out
        }

        /// A `REG_SZ` or `REG_EXPAND_SZ` value (the latter expanded) in
        /// subkey `sub` (empty for this key).
        fn string(&self, sub: &[u16], value: &[u16]) -> Option<Vec<u16>> {
            let sub: Vec<u16> = sub.iter().copied().chain(Some(0)).collect();
            let value: Vec<u16> = value.iter().copied().chain(Some(0)).collect();
            let mut bytes = 0u32;
            for _ in 0..4 {
                let mut buf = vec![0u16; (bytes as usize).div_ceil(2) + 1];
                let mut size = (buf.len() * 2) as u32;
                // SAFETY: the names are NUL-terminated and `buf` holds `size` bytes.
                let rc = unsafe {
                    RegGetValueW(
                        self.0,
                        sub.as_ptr(),
                        value.as_ptr(),
                        RRF_RT_REG_SZ,
                        null_mut(),
                        buf.as_mut_ptr().cast(),
                        &mut size,
                    )
                };
                match rc {
                    ERROR_SUCCESS => return Some(until_nul(&buf)),
                    ERROR_MORE_DATA => bytes = size,
                    _ => return None,
                }
            }
            None
        }
    }

    fn profiles(volume: &[u16]) -> Vec<UserProfile> {
        let Some(list) = Key::open_str(HKEY_LOCAL_MACHINE, PROFILE_LIST) else {
            return Vec::new();
        };
        let image: Vec<u16> = "ProfileImagePath".encode_utf16().collect();
        let mut out = Vec::new();
        for sid in list.subkeys() {
            let sid_s = String::from_utf16_lossy(&sid);
            if SERVICE_SIDS.contains(&sid_s.as_str()) {
                continue;
            }
            let Some(path) = list.string(&sid, &image) else {
                continue;
            };
            if let Some(path) = resolve(&path, volume, true) {
                out.push(UserProfile { sid: sid_s, path });
            }
        }
        out
    }

    fn sync_roots(volume: &[u16]) -> Vec<Vec<u16>> {
        let mut raw = Vec::new();
        if let Some(mgr) = Key::open_str(HKEY_LOCAL_MACHINE, SYNC_ROOTS) {
            let user_roots: Vec<u16> = r"\UserSyncRoots".encode_utf16().collect();
            for provider in mgr.subkeys() {
                let mut sub = provider.clone();
                sub.extend_from_slice(&user_roots);
                let Some(roots) = Key::open(mgr.0, &sub) else {
                    continue;
                };
                for name in roots.value_names() {
                    raw.extend(roots.string(&[], &name));
                }
            }
        }
        if let Some(accounts) = Key::open_str(HKEY_CURRENT_USER, ONEDRIVE_ACCOUNTS) {
            let folder: Vec<u16> = "UserFolder".encode_utf16().collect();
            for account in accounts.subkeys() {
                raw.extend(accounts.string(&account, &folder));
            }
        }
        let mut out: Vec<Vec<u16>> = Vec::new();
        for p in raw.iter().filter_map(|r| resolve(r, volume, false)) {
            if !out.iter().any(|o| eq_ignore_case(o, &p)) {
                out.push(p);
            }
        }
        out
    }

    /// FILETIME now: 100 ns ticks since 1601.
    fn now_filetime() -> i64 {
        const UNIX_TO_1601_SECS: i64 = 11_644_473_600;
        let since_unix = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default();
        let ticks = i64::try_from(since_unix.as_nanos() / 100).unwrap_or(i64::MAX);
        ticks.saturating_add(UNIX_TO_1601_SECS * 10_000_000)
    }

    /// The variables of this process. Another account's, when the app runs as
    /// administrator under one: then a moved store is not seen.
    pub(super) fn stores(
        volume: &[u16],
        value: impl Fn(&str) -> Option<Vec<u16>>,
    ) -> Vec<(String, Vec<u16>)> {
        let folder = |name: &&str| {
            let path = store_folder(&value(name)?)?;
            Some((name.to_string(), resolve(&path, volume, false)?))
        };
        STORE_VARIABLES.iter().filter_map(folder).collect()
    }

    pub(super) fn detect(volume_root: &str) -> Environment {
        let volume = normalize(&volume_root.encode_utf16().collect::<Vec<_>>())
            .ok()
            .filter(|v| v.len() == 2)
            .unwrap_or_default();
        let mut env = Environment {
            volume_root: volume.clone(),
            now: now_filetime(),
            ..Environment::default()
        };
        if volume.is_empty() {
            return env;
        }
        env.windir = windows_directory().and_then(|w| resolve(&w, &volume, false));
        env.program_data =
            known_folder(&FOLDERID_ProgramData).and_then(|p| resolve(&p, &volume, false));
        let arm = std::env::var_os("ProgramFiles(Arm)")
            .map(|s| std::os::windows::ffi::OsStrExt::encode_wide(s.as_os_str()).collect());
        for p in [
            known_folder(&FOLDERID_ProgramFiles),
            known_folder(&FOLDERID_ProgramFilesX86),
            arm,
        ]
        .into_iter()
        .flatten()
        .filter_map(|p| resolve(&p, &volume, true))
        {
            if !env.program_files.iter().any(|o| eq_ignore_case(o, &p)) {
                env.program_files.push(p);
            }
        }
        env.users = profiles(&volume);
        if let Some(me) = known_folder(&FOLDERID_Profile).and_then(|p| resolve(&p, &volume, true)) {
            let i = match env.users.iter().position(|u| eq_ignore_case(&u.path, &me)) {
                Some(i) => i,
                None => {
                    // Not in ProfileList (should not happen); keep it without a SID.
                    env.users.push(UserProfile {
                        sid: String::new(),
                        path: me,
                    });
                    env.users.len() - 1
                }
            };
            env.current_user = Some(i);
        }
        env.sync_roots = sync_roots(&volume);
        env.stores = stores(&volume, |name| {
            let value = std::env::var_os(name)?;
            Some(std::os::windows::ffi::OsStrExt::encode_wide(value.as_os_str()).collect())
        });
        // The config file and the log join these through `add_app_files`.
        if let Ok(exe) = std::env::current_exe() {
            let exe: Vec<u16> =
                std::os::windows::ffi::OsStrExt::encode_wide(exe.as_os_str()).collect();
            env.app_files.extend(resolve(&exe, &volume, false));
        }
        env
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    fn u(s: &str) -> Vec<u16> {
        s.encode_utf16().collect()
    }

    /// An `Environment` with every location set, on `C:`.
    pub(crate) fn full_env() -> Environment {
        Environment {
            volume_root: u("C:"),
            windir: Some(u(r"C:\Windows")),
            program_data: Some(u(r"C:\ProgramData")),
            program_files: vec![u(r"C:\Program Files"), u(r"C:\Program Files (x86)")],
            users: vec![
                UserProfile {
                    sid: "S-1-5-21-1-1001".into(),
                    path: u(r"C:\Users\alice"),
                },
                UserProfile {
                    sid: "S-1-5-21-1-1002".into(),
                    path: u(r"C:\Users\bob"),
                },
            ],
            current_user: Some(0),
            sync_roots: vec![u(r"C:\Users\alice\OneDrive")],
            stores: STORE_VARIABLES
                .iter()
                .map(|n| (n.to_string(), u(&format!(r"C:\Stores\{n}"))))
                .collect(),
            app_files: vec![u(r"C:\Tools\space-hunter.exe")],
            now: 0,
        }
    }

    #[test]
    fn expand_users_yields_one_path_per_profile() {
        let env = full_env();
        assert_eq!(
            env.expand(r"{users}\AppData\Local\Temp").unwrap(),
            vec![
                r"C:\Users\alice\AppData\Local\Temp".to_string(),
                r"C:\Users\bob\AppData\Local\Temp".to_string(),
            ]
        );
        assert_eq!(
            env.expand(r"{user}\x").unwrap(),
            vec![r"C:\Users\alice\x".to_string()]
        );
        assert_eq!(
            env.expand(r"{volume}\**\node_modules").unwrap(),
            vec![r"C:\**\node_modules".to_string()]
        );
        // Alternation braces are not placeholders.
        assert_eq!(
            env.expand(r"{windir}\*.{exe,msi}").unwrap(),
            vec![r"C:\Windows\*.{exe,msi}".to_string()]
        );
    }

    #[test]
    fn expand_skips_unset_and_other_volumes() {
        let mut env = full_env();
        env.windir = None;
        assert!(env.expand(r"{windir}\Temp").unwrap().is_empty());
        env.users[1].path = u(r"D:\Users\bob");
        assert_eq!(
            env.expand(r"{users}\x").unwrap(),
            vec![r"C:\Users\alice\x".to_string()]
        );
        assert!(env.expand(r"D:\stuff").unwrap().is_empty());
        assert_eq!(
            env.expand(r"c:\stuff").unwrap(),
            vec![r"c:\stuff".to_string()]
        );
        env.current_user = None;
        assert!(env.expand(r"{user}\x").unwrap().is_empty());
    }

    #[test]
    fn expand_skips_values_that_would_read_as_globs() {
        let mut env = full_env();
        env.users[1].path = u(r"C:\Users\b{o,b}");
        assert_eq!(
            env.expand(r"{users}\x").unwrap(),
            vec![r"C:\Users\alice\x".to_string()]
        );
    }

    #[test]
    fn store_variable_expands() {
        let env = full_env();
        assert_eq!(
            env.expand(r"{env:HF_HOME}\hub\{models,datasets}--*")
                .unwrap(),
            [r"C:\Stores\HF_HOME\hub\{models,datasets}--*"]
        );
        assert_eq!(
            env.expand("{env:GOMODCACHE}").unwrap(),
            [r"C:\Stores\GOMODCACHE"]
        );
    }

    #[test]
    fn unset_variable_gives_nothing() {
        let mut env = full_env();
        env.stores.clear();
        assert!(env.expand(r"{env:HF_HOME}\hub").unwrap().is_empty());
    }

    #[test]
    fn unknown_variable_is_an_error() {
        let env = full_env();
        for name in ["env:PATH", "env:hf_home", "env:", "HF_HOME"] {
            let e = env.expand(&format!(r"{{{name}}}\x"));
            // Without a name it is no placeholder, and no path either.
            assert!(e.is_err(), "{name}");
        }
        let e = env.expand(r"{env:USERPROFILE}\x");
        assert_eq!(e, Err(ExpandError::Unknown("env:USERPROFILE".into())));
    }

    #[test]
    fn a_drive_or_relative_value_gives_nothing() {
        for bad in [
            "",
            "D:",
            r"D:\",
            r"D:\a\..",
            "models",
            r".\models",
            r"\models",
            "D:models",
            r"\\server\share\models",
            r"\\?\Volume{1}\models",
            r"D:\a;D:\b",
            r"D:\a*",
            r"%USERPROFILE%\models",
            r"D:\%X%",
            r"~\models",
            r"D:\~\models",
            "\"D:\\models\"",
        ] {
            assert_eq!(store_folder(&u(bad)), None, "{bad}");
        }
        assert_eq!(store_folder(&u("d:/a//b/")), Some(u(r"D:\a\b")));
        assert_eq!(store_folder(&u(r"D:\AI~1")), Some(u(r"D:\AI~1")));
    }

    #[test]
    fn expand_rejects_unknown_placeholder() {
        let env = full_env();
        assert!(matches!(
            env.expand(r"{home}\x"),
            Err(ExpandError::Unknown(name)) if name == "home"
        ));
        assert!(matches!(
            env.expand(r"relative\x"),
            Err(ExpandError::NotAbsolute(_))
        ));
    }
}

#[cfg(all(test, windows))]
mod windows_tests {
    use super::*;
    use crate::cleanup::path::{eq_ignore_case, normalize};

    #[test]
    fn detect_finds_current_profile_and_windir() {
        let drive = std::env::var("SystemDrive").unwrap();
        let env = Environment::detect(&drive);
        let windir: Vec<u16> = std::env::var("WINDIR").unwrap().encode_utf16().collect();
        let windir = normalize(&windir).unwrap();
        assert!(eq_ignore_case(env.windir.as_deref().unwrap(), &windir));
        assert!(env.current_user.is_some());
        assert!(!env.users.is_empty());
        for p in &env.users {
            let s = String::from_utf16(&p.path).unwrap();
            assert!(std::path::Path::new(&format!(r"{s}\")).is_dir(), "{s}");
        }
        assert!(env.program_data.is_some());
        assert!(!env.program_files.is_empty());
        assert!(env.now > 0);
    }

    /// With made-up values: no test changes a real variable.
    #[test]
    fn a_store_on_another_volume_is_left_out() {
        let value = |name: &str| {
            let v = match name {
                "HF_HOME" => r"Q:\AI\hf",
                "GOPATH" => r"R:\go",
                "TORCH_HOME" => r"Q:\",
                "OLLAMA_MODELS" => r"Q:\one;Q:\two",
                _ => return None,
            };
            Some(v.encode_utf16().collect::<Vec<u16>>())
        };
        let u = |s: &str| s.encode_utf16().collect::<Vec<u16>>();
        assert_eq!(
            win::stores(&u("Q:"), value),
            [("HF_HOME".to_string(), u(r"Q:\AI\hf"))]
        );
        assert_eq!(
            win::stores(&u("R:"), value),
            [("GOPATH".to_string(), u(r"R:\go"))]
        );
    }

    #[test]
    fn add_app_files_adds_config_and_log() {
        let dir = std::env::temp_dir().join("sh-app-files");
        let revert = dir.join("other").join(crate::config::REVERT_FILE);
        let drive: String = dir.to_string_lossy().chars().take(2).collect();
        let mut env = Environment {
            volume_root: drive.encode_utf16().collect(),
            ..Environment::default()
        };
        let snapshots = dir.join("Snapshots");
        env.add_app_files(&dir, &revert, Some(&snapshots));
        env.add_app_files(&dir, &revert, Some(&snapshots));
        assert_eq!(env.app_files.len(), 4);
        let names: Vec<String> = env
            .app_files
            .iter()
            .map(|p| {
                String::from_utf16_lossy(p)
                    .rsplit('\\')
                    .next()
                    .unwrap()
                    .to_string()
            })
            .collect();
        assert_eq!(
            names,
            [
                crate::config::CONFIG_FILE,
                crate::config::LOG_FILE,
                crate::config::REVERT_FILE,
                "Snapshots"
            ]
        );

        // Another Volume: left out.
        env.volume_root = if drive.starts_with(['Q', 'q']) {
            "R:"
        } else {
            "Q:"
        }
        .encode_utf16()
        .collect();
        env.app_files.clear();
        env.add_app_files(&dir, &revert, Some(&snapshots));
        assert!(env.app_files.is_empty());
    }

    /// The first Cleanup Plan may be made before the first Snapshot.
    #[test]
    fn snapshot_folder_is_protected_before_it_exists() {
        use crate::cleanup::delete::tests::{Fixture, norm};
        use crate::cleanup::protect::{ProtectedPaths, ProtectionIndex};

        let mut f = Fixture::new("snap-protect");
        let real = f.mkdir("real");
        // As if the user had moved AppData to another place.
        assert!(f.mklink("/J", "local", &real));
        let folder = f.path("local\\SpaceHunter\\Snapshots");
        let mut env = Environment {
            volume_root: norm(&real)[..2].to_vec(),
            ..Environment::default()
        };
        env.add_app_files(&f.path(""), &f.path("r"), Some(&folder));
        let index = ProtectionIndex::new(&ProtectedPaths::builtin(&env));
        for path in [folder.clone(), real.join("SpaceHunter\\Snapshots")] {
            assert!(!path.exists());
            assert!(!index.may_delete(&norm(&path)), "{path:?}");
            assert!(!index.may_delete(&norm(&path.join("x.snapshot"))));
        }
        assert!(index.may_delete(&norm(&real.join("other"))));
    }
}
