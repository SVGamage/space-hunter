//! Reading [`Facts`] from Windows. Nothing here changes anything, and what
//! cannot be read never stops the rest.

use std::ffi::OsString;
use std::io;
use std::os::windows::ffi::{OsStrExt, OsStringExt};
use std::path::Path;
use std::sync::atomic::AtomicBool;
use std::time::Duration;

use windows_sys::Win32::Storage::FileSystem::{
    FILE_ATTRIBUTE_COMPRESSED, FILE_ATTRIBUTE_ENCRYPTED, FILE_ATTRIBUTE_SPARSE_FILE,
    FILE_LIST_DIRECTORY, FILE_READ_ATTRIBUTES, SYNCHRONIZE,
};
use windows_sys::Win32::System::Power::{GetPwrCapabilities, SYSTEM_POWER_CAPABILITIES};
use windows_sys::Win32::System::ProcessStatus::{GetPerformanceInfo, PERFORMANCE_INFORMATION};
use windows_sys::Win32::System::SystemServices::{HIBERFILE_TYPE_FULL, HIBERFILE_TYPE_REDUCED};

use super::parse::parse_paging_files;
use super::propose::*;
use super::reg::{self, Hive};
use super::reserved::{self, DismError};
use super::wmi;
use crate::cleanup::delete::{attribute_tag, entry_sizes, os_code};
use crate::cleanup::path::{eq_ignore_case, normalize};
use crate::cleanup::shell::{BITBUCKET, EXPLORER_POLICIES, volume_guid_of};
use crate::cleanup::{Environment, query_recycle_bin};
use crate::fs::dirlist::Lister;
use crate::fs::{final_path, long_path, open_dir, open_entry, used_by_others};
use crate::scan::walk_policy::{FILE_ATTRIBUTE_DIRECTORY, is_name_surrogate};
use crate::system::{is_elevated, is_session_user};
use crate::volume::VolumeInfo;

const POWER: &str = r"SYSTEM\CurrentControlSet\Control\Power";
pub(super) const MEMORY: &str =
    r"SYSTEM\CurrentControlSet\Control\Session Manager\Memory Management";
const CRASH: &str = r"SYSTEM\CurrentControlSet\Control\CrashControl";
const RESERVE: &str = r"SOFTWARE\Microsoft\Windows\CurrentVersion\ReserveManager";
const LXSS: &str = r"Software\Microsoft\Windows\CurrentVersion\Lxss";
/// Docker Desktop's data disk, now and in older versions, under the user's
/// local app data.
const DOCKER: [&str; 2] = [
    r"Docker\wsl\disk\docker_data.vhdx",
    r"Docker\wsl\data\ext4.vhdx",
];
/// A link on the way could not be followed.
const ERROR_CANT_RESOLVE_FILENAME: u32 = 1921;

/// Everything the Tunables of the Volume depend on.
pub fn read_facts(volume: &VolumeInfo) -> Facts {
    let elevated = is_elevated();
    let session_user = is_session_user();
    let has_windows = Environment::detect(volume.root.trim_end_matches('\\'))
        .windir
        .is_some();
    let (ram_bytes, commit_peak_bytes) = memory();
    Facts {
        volume: VolumeFacts {
            root: volume.root.clone(),
            total_bytes: volume.total_bytes,
            has_windows,
        },
        elevated,
        session_user,
        ram_bytes,
        commit_peak_bytes,
        hibernation: fact(hibernation(&volume.root)),
        pagefile: fact(pagefile()),
        shadow: if elevated {
            fact(shadow(volume))
        } else {
            Fact::NeedsElevation
        },
        reserved: if has_windows {
            reserved_storage(elevated)
        } else {
            Fact::Unsupported
        },
        bin: fact(bin(volume)),
        disks: disks(volume, LXSS),
    }
}

fn fact<T>(r: io::Result<T>) -> Fact<T> {
    match r {
        Ok(v) => Fact::Known(v),
        Err(e) if e.kind() == io::ErrorKind::PermissionDenied && !is_elevated() => {
            Fact::NeedsElevation
        }
        Err(e) => Fact::Failed(e.to_string()),
    }
}

/// RAM, and the most memory committed since startup.
fn memory() -> (u64, u64) {
    let mut info = PERFORMANCE_INFORMATION {
        cb: size_of::<PERFORMANCE_INFORMATION>() as u32,
        ..Default::default()
    };
    // SAFETY: `info` is valid for the size passed.
    if unsafe { GetPerformanceInfo(&mut info, info.cb) } == 0 {
        return (0, 0);
    }
    let page = info.PageSize as u64;
    (
        info.PhysicalTotal as u64 * page,
        info.CommitPeak as u64 * page,
    )
}

/// The Allocated Size of `name` in the root folder. Files such as
/// `hiberfil.sys` cannot be opened, but they are listed.
fn root_file_bytes(root: &str, name: &str) -> io::Result<Option<u64>> {
    let root: Vec<u16> = root.encode_utf16().collect();
    let name: Vec<u16> = name.encode_utf16().collect();
    let dir = open_dir(&root, FILE_LIST_DIRECTORY | SYNCHRONIZE)?;
    let mut found = None;
    Lister::default().list(&dir, &AtomicBool::new(false), |e| {
        if eq_ignore_case(e.name, &name) {
            found = Some(e.allocated);
        }
    })?;
    Ok(found)
}

/// Windows keeps its own default beside the value, for when that is missing.
fn hibernate_enabled(hive: Hive, key: &str) -> io::Result<bool> {
    let on = match reg::dword(hive, key, "HibernateEnabled")? {
        Some(v) => Some(v),
        None => reg::dword(hive, key, "HibernateEnabledDefault")?,
    };
    Ok(on.unwrap_or(0) != 0)
}

fn hibernation(root: &str) -> io::Result<HibernationFacts> {
    let mut caps = SYSTEM_POWER_CAPABILITIES::default();
    // SAFETY: `caps` is a valid out-pointer.
    if unsafe { GetPwrCapabilities(&mut caps) } == 0 {
        return Err(io::Error::last_os_error());
    }
    let value = |name: &str| reg::dword(Hive::Machine, POWER, name);
    Ok(HibernationFacts {
        enabled: hibernate_enabled(Hive::Machine, POWER)?,
        // Windows 8.1 and later say which kind of file it is.
        can_hibernate: match u32::from(caps.HiberFileType) {
            HIBERFILE_TYPE_REDUCED => false,
            HIBERFILE_TYPE_FULL => true,
            _ => caps.SystemS4 != 0 && caps.HiberFilePresent != 0,
        },
        percent: value("HiberFileSizePercent")?
            .and_then(|p| u8::try_from(p).ok())
            .unwrap_or(0),
        file_bytes: root_file_bytes(root, "hiberfil.sys")?.unwrap_or(0),
    })
}

/// The configured pagefiles as Windows stores them.
pub(super) fn paging_files() -> io::Result<super::PagefileSetting> {
    let lines = reg::strings(Hive::Machine, MEMORY, "PagingFiles")?.unwrap_or_default();
    parse_paging_files(&lines).map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))
}

fn pagefile() -> io::Result<PagefileFacts> {
    let mut in_use = Vec::new();
    // `\??\C:\pagefile.sys`, written when Windows starts.
    for path in reg::strings(Hive::Machine, MEMORY, "ExistingPageFiles")?.unwrap_or_default() {
        let path = path.trim_start_matches(r"\??\").to_string();
        let Some((root, name)) = path.rsplit_once('\\') else {
            continue;
        };
        if let Some(bytes) = root_file_bytes(&format!(r"{root}\"), name)? {
            in_use.push((path, bytes));
        }
    }
    Ok(PagefileFacts {
        setting: paging_files()?,
        in_use,
        temporary: reg::dword(Hive::Machine, MEMORY, "TempPageFile")?.unwrap_or(0) != 0,
        crash_dump: reg::dword(Hive::Machine, CRASH, "CrashDumpEnabled")?.unwrap_or(0),
    })
}

fn shadow(volume: &VolumeInfo) -> io::Result<Option<ShadowFacts>> {
    let guid = volume_guid_of(&volume.root)
        .ok_or_else(|| io::Error::other("the Volume has no GUID"))?
        .to_lowercase();
    let is_here = |r: &wmi::Row, prop: &str| {
        r.text(prop)
            .is_some_and(|t| t.to_lowercase().contains(&guid))
    };
    let rows = wmi::query(
        "SELECT * FROM Win32_ShadowStorage",
        &[
            "Volume",
            "DiffVolume",
            "MaxSpace",
            "AllocatedSpace",
            "UsedSpace",
        ],
    )?;
    let Some(row) = rows.iter().find(|r| is_here(r, "Volume")) else {
        return Ok(None);
    };
    let bytes = |name: &str| {
        row.number(name)
            .ok_or_else(|| io::Error::other(format!("Win32_ShadowStorage has no {name}")))
    };
    let copies = wmi::query("SELECT * FROM Win32_ShadowCopy", &["VolumeName"])?
        .iter()
        .filter(|r| is_here(r, "VolumeName"))
        .count();
    Ok(Some(ShadowFacts {
        // No limit is a size no Volume has.
        max: Some(bytes("MaxSpace")?).filter(|&m| m < i64::MAX as u64),
        allocated: bytes("AllocatedSpace")?,
        used: bytes("UsedSpace")?,
        copies: copies as u32,
        on_same_volume: is_here(row, "DiffVolume"),
    }))
}

fn reserved_storage(elevated: bool) -> Fact<ReservedFacts> {
    if !elevated {
        return Fact::NeedsElevation;
    }
    match reserved::is_enabled() {
        Ok(enabled) => {
            let size = |name: &str| reg::qword(Hive::Machine, RESERVE, name).ok().flatten();
            Fact::Known(ReservedFacts {
                enabled,
                about_bytes: size("BaseHardReserveSize")
                    .zip(size("BaseSoftReserveSize"))
                    .map(|(hard, soft)| hard.saturating_add(soft)),
            })
        }
        Err(DismError::Unsupported) => Fact::Unsupported,
        Err(DismError::NeedsElevation) => Fact::NeedsElevation,
        Err(DismError::InUse) => Fact::Failed("an update is using it".into()),
        Err(DismError::Other(e)) => Fact::Failed(e.to_string()),
    }
}

/// The current user's Recycle Bin key for the Volume.
pub(super) fn bin_key(root: &str) -> io::Result<String> {
    volume_guid_of(root)
        .map(|guid| format!("{BITBUCKET}{guid}"))
        .ok_or_else(|| io::Error::other("the Volume has no GUID"))
}

fn bin(volume: &VolumeInfo) -> io::Result<BinFacts> {
    let policy = [Hive::Machine, Hive::User].into_iter().any(|hive| {
        ["NoRecycleFiles", "RecycleBinSize"]
            .iter()
            .any(|v| matches!(reg::dword(hive, EXPLORER_POLICIES, v), Ok(Some(_))))
    });
    if !volume.is_fixed() {
        return Err(io::Error::other("only fixed drives have a Recycle Bin"));
    }
    let key = bin_key(&volume.root)?;
    Ok(BinFacts {
        max: reg::dword(Hive::User, &key, "MaxCapacity")?.map(|mb| u64::from(mb) << 20),
        used: query_recycle_bin(&volume.root)?.bytes,
        policy,
        nuke: reg::dword(Hive::User, &key, "NukeOnDelete")?.unwrap_or(0) != 0,
    })
}

/// The disks on the Volume that WSL registered under `lxss`, and Docker
/// Desktop's at its default place.
fn disks(volume: &VolumeInfo, lxss: &str) -> Vec<DiskFacts> {
    let mut found: Vec<(String, String)> = Vec::new();
    for id in reg::subkeys(Hive::User, lxss) {
        let key = format!(r"{lxss}\{id}");
        let text = |v: &str| reg::string(Hive::User, &key, v).ok().flatten();
        // WSL 1 has no disk.
        if reg::dword(Hive::User, &key, "Version").ok().flatten() == Some(1) {
            continue;
        }
        let Some(base) = text("BasePath") else {
            continue;
        };
        let file = text("VhdFileName").unwrap_or_else(|| "ext4.vhdx".into());
        let name = text("DistributionName").unwrap_or_else(|| "WSL".into());
        found.push((name, format!(r"{base}\{file}")));
    }
    if let Some(local) = std::env::var_os("LOCALAPPDATA") {
        let local = local.to_string_lossy().into_owned();
        // One of them is in use at most.
        let there = DOCKER
            .map(|rel| format!(r"{local}\{rel}"))
            .into_iter()
            .find(|p| {
                let units: Vec<u16> = p.encode_utf16().collect();
                disk_state(&units) != DiskState::Missing
            });
        found.extend(there.map(|p| ("Docker Desktop".into(), p)));
    }
    let mut out: Vec<DiskFacts> = Vec::new();
    for (name, path) in found {
        let units: Vec<u16> = path.encode_utf16().collect();
        let Ok(path) = normalize(&units) else {
            continue;
        };
        let path = long_path(&path).unwrap_or(path);
        let text = String::from_utf16_lossy(&path);
        let here = text
            .get(..volume.root.len())
            .is_some_and(|p| p.eq_ignore_ascii_case(&volume.root));
        if !here || out.iter().any(|d| d.path.eq_ignore_ascii_case(&text)) {
            continue;
        }
        let state = disk_state(&path);
        if state == DiskState::Missing {
            continue;
        }
        out.push(DiskFacts {
            path: text,
            name,
            allocated: entry_sizes(&path).map_or(0, |s| s.allocated),
            state,
        });
    }
    out
}

/// Whether the file at `path` (normalized) can be compacted, as far as that
/// shows without opening it as a virtual disk. Never keeps another program
/// from opening it.
pub(super) fn disk_state(path: &[u16]) -> DiskState {
    let not_found = |e: &io::Error| matches!(os_code(e), 2 | 3);
    let h = match open_entry(path, FILE_READ_ATTRIBUTES | SYNCHRONIZE) {
        Ok(h) => h,
        Err(e) if not_found(&e) => return DiskState::Missing,
        // The open does not go through links, so ask again in a way that does.
        Err(_) => {
            return match std::fs::canonicalize(OsString::from_wide(path)) {
                Ok(real) if !same_path(&real, path) => DiskState::Redirected,
                Err(e) if not_found(&e) => DiskState::Missing,
                Err(e) if os_code(&e) == ERROR_CANT_RESOLVE_FILENAME => DiskState::Redirected,
                _ => DiskState::Unreadable,
            };
        }
    };
    let Ok(info) = attribute_tag(&h) else {
        return DiskState::Unreadable;
    };
    let attrs = info.FileAttributes;
    if is_name_surrogate(attrs, info.ReparseTag)
        || !final_path(&h).is_ok_and(|f| eq_ignore_case(&f, path))
    {
        return DiskState::Redirected;
    }
    if attrs & FILE_ATTRIBUTE_DIRECTORY != 0 {
        return DiskState::Unreadable;
    }
    for (flag, state) in [
        (FILE_ATTRIBUTE_SPARSE_FILE, DiskState::Sparse),
        (FILE_ATTRIBUTE_COMPRESSED, DiskState::Compressed),
        (FILE_ATTRIBUTE_ENCRYPTED, DiskState::Encrypted),
    ] {
        if attrs & flag != 0 {
            return state;
        }
    }
    // Virus scanners open files for a moment, so ask more than once. If
    // Windows does not say, `compact` finds out.
    for i in 0..5 {
        if i > 0 {
            std::thread::sleep(Duration::from_millis(50));
        }
        if !used_by_others(&h).unwrap_or(false) {
            return DiskState::Ready;
        }
    }
    DiskState::InUse
}

fn same_path(real: &Path, path: &[u16]) -> bool {
    let real: Vec<u16> = real.as_os_str().encode_wide().collect();
    normalize(&real).is_ok_and(|r| eq_ignore_case(&r, path))
}

#[cfg(test)]
mod tests {
    use super::super::reg::tests::TestKey;
    use super::super::{TunableId, propose};
    use super::*;
    use crate::cleanup::delete::tests::{Fixture, junction, norm};
    use crate::volume::list_volumes;

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().collect()
    }

    fn volume_of(p: &Path) -> VolumeInfo {
        let root = format!(r"{}\", &p.to_string_lossy()[..2]);
        list_volumes()
            .into_iter()
            .find(|v| v.root.eq_ignore_ascii_case(&root))
            .unwrap()
    }

    #[test]
    fn facts_read_without_admin() {
        let windir = std::env::var("SystemRoot").unwrap();
        let f = read_facts(&volume_of(Path::new(&windir)));
        assert!(f.volume.has_windows);
        assert!(f.ram_bytes > 1 << 30 && f.commit_peak_bytes > 0);
        assert!(matches!(f.pagefile, Fact::Known(_)), "{:?}", f.pagefile);
        assert!(
            matches!(f.hibernation, Fact::Known(_)),
            "{:?}",
            f.hibernation
        );
        if !f.elevated {
            assert_eq!(f.shadow, Fact::NeedsElevation);
            assert_eq!(f.reserved, Fact::NeedsElevation);
        }
        let states = propose(&f);
        assert!(states.iter().any(|s| s.id == TunableId::Hibernation));
    }

    #[test]
    fn wmi_reads_ram() {
        let r = wmi::query(
            "SELECT * FROM Win32_ComputerSystem",
            &["TotalPhysicalMemory"],
        )
        .unwrap();
        let ram = r[0].number("TotalPhysicalMemory").unwrap();
        assert!(ram.abs_diff(memory().0) < 1 << 30);
    }

    /// Another program that has a file open, sharing nothing.
    struct OpenElsewhere(std::process::Child);

    impl OpenElsewhere {
        fn new(p: &Path) -> Self {
            use std::io::BufRead;
            let script = "$f=[IO.File]::Open($env:SH_FILE,'Open','Read','None'); \
                          'open'; $null=[Console]::In.ReadLine(); $f.Close()";
            let mut child = std::process::Command::new("powershell.exe")
                .args(["-NoProfile", "-NonInteractive", "-Command", script])
                .env("SH_FILE", p)
                .stdin(std::process::Stdio::piped())
                .stdout(std::process::Stdio::piped())
                .spawn()
                .unwrap();
            let mut line = String::new();
            io::BufReader::new(child.stdout.take().unwrap())
                .read_line(&mut line)
                .unwrap();
            assert_eq!(line.trim(), "open");
            OpenElsewhere(child)
        }
    }

    impl Drop for OpenElsewhere {
        fn drop(&mut self) {
            drop(self.0.stdin.take());
            let _ = self.0.wait();
        }
    }

    #[test]
    fn missing_hibernate_value_uses_the_default() {
        let k = TestKey::new("hib");
        let set = |v: &str, n| reg::set_dword(Hive::User, &k.0, v, n).unwrap();
        let on = || hibernate_enabled(Hive::User, &k.0).unwrap();
        assert!(!on());
        set("HibernateEnabledDefault", 1);
        assert!(on());
        set("HibernateEnabled", 0);
        assert!(!on());
    }

    #[test]
    fn lxss_key_is_read() {
        let f = Fixture::new("lxss");
        f.file(r"a\ext4.vhdx", 4096);
        f.file(r"b\data.vhdx", 4096);
        f.file(r"old\ext4.vhdx", 4096);
        let k = TestKey::new("lxss");
        let base = |rel: &str| f.path(rel).display().to_string();
        k.set_string(r"\{a}", "BasePath", &format!(r"\\?\{}", base("a")));
        k.set_string(r"\{a}", "DistributionName", "Ubuntu");
        k.set_string(r"\{b}", "BasePath", &base("b"));
        k.set_string(r"\{b}", "VhdFileName", "data.vhdx");
        k.set_string(r"\{same}", "BasePath", &base("a"));
        k.set_string(r"\{gone}", "BasePath", &base("none"));
        k.set_string(r"\{old}", "BasePath", &base("old"));
        reg::set_dword(Hive::User, &format!(r"{}\{{old}}", k.0), "Version", 1).unwrap();
        let mut found: Vec<_> = disks(&volume_of(&f.path("a")), &k.0)
            .into_iter()
            .filter(|d| d.path.contains("lxss"))
            .map(|d| (d.path, d.name))
            .collect();
        found.sort();
        let path = |rel: &str| String::from_utf16_lossy(&norm(&f.path(rel)));
        assert_eq!(found.len(), 2, "{found:?}");
        assert_eq!(found[0], (path(r"a\ext4.vhdx"), "Ubuntu".into()));
        assert_eq!(found[1], (path(r"b\data.vhdx"), "WSL".into()));
    }

    #[test]
    fn disk_state_detects_sparse_in_use_and_links() {
        let mut f = Fixture::new("dstate");
        let p = f.file(r"d\a.vhdx", 4096);
        assert_eq!(disk_state(&norm(&p)), DiskState::Ready);
        {
            let _open = OpenElsewhere::new(&p);
            assert_eq!(disk_state(&norm(&p)), DiskState::InUse);
        }
        assert_eq!(disk_state(&norm(&p)), DiskState::Ready);
        let ok = std::process::Command::new("fsutil")
            .args(["sparse", "setflag"])
            .arg(&p)
            .output()
            .unwrap();
        assert!(ok.status.success());
        assert_eq!(disk_state(&norm(&p)), DiskState::Sparse);
        assert_eq!(disk_state(&norm(&f.path("none.vhdx"))), DiskState::Missing);

        f.file(r"real\b.vhdx", 10);
        let link = f.path("link");
        junction(&link, &f.path("real"));
        f.add_link(link);
        let mut through = norm(&f.path("d"));
        through.truncate(through.len() - 1);
        through.extend(r"link\b.vhdx".encode_utf16());
        assert_eq!(disk_state(&through), DiskState::Redirected);
        let none = [&through[..through.len() - 6], &wide("none")].concat();
        assert_eq!(disk_state(&none), DiskState::Missing);
    }
}
