//! Drive (Volume) enumeration and elevation check. Windows only.

use std::collections::HashMap;
use std::mem::size_of;
use std::sync::{Arc, Condvar, LazyLock, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use windows_sys::Win32::Foundation::{CloseHandle, FALSE, HANDLE, INVALID_HANDLE_VALUE};
use windows_sys::Win32::Security::{
    GetTokenInformation, TOKEN_ELEVATION, TOKEN_QUERY, TokenElevation,
};
use windows_sys::Win32::Storage::FileSystem::{
    CreateFileW, FILE_SHARE_READ, FILE_SHARE_WRITE, GetDiskFreeSpaceExW, GetDiskFreeSpaceW,
    GetDriveTypeW, GetLogicalDrives, GetVolumeInformationW, OPEN_EXISTING,
};
use windows_sys::Win32::System::Diagnostics::Debug::SetThreadErrorMode;
use windows_sys::Win32::System::IO::DeviceIoControl;
use windows_sys::Win32::System::Ioctl::{
    DEVICE_SEEK_PENALTY_DESCRIPTOR, IOCTL_STORAGE_QUERY_PROPERTY, PropertyStandardQuery,
    STORAGE_PROPERTY_QUERY, StorageDeviceSeekPenaltyProperty,
};
use windows_sys::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};

const DRIVE_REMOVABLE: u32 = 2;
const DRIVE_FIXED: u32 = 3;
const DRIVE_REMOTE: u32 = 4;
const SEM_FAILCRITICALERRORS: u32 = 0x0001;

#[derive(Copy, Clone, Eq, PartialEq, Debug)]
pub enum VolumeKind {
    Fixed,
    Removable,
    Network,
    /// Optical and RAM disks.
    Other,
}

#[derive(Clone, Debug)]
pub struct VolumeInfo {
    /// Root path such as `C:\`.
    pub root: String,
    pub label: String,
    /// "NTFS", "exFAT", ...
    pub file_system: String,
    pub total_bytes: u64,
    pub free_bytes: u64,
    pub bytes_per_cluster: u32,
    pub kind: VolumeKind,
    /// Given when the Volume was formatted; `None` if it has none.
    pub serial: Option<u32>,
}

impl VolumeInfo {
    pub fn used_bytes(&self) -> u64 {
        self.total_bytes.saturating_sub(self.free_bytes)
    }

    pub fn is_fixed(&self) -> bool {
        self.kind == VolumeKind::Fixed
    }

    pub fn is_ntfs(&self) -> bool {
        self.file_system.eq_ignore_ascii_case("NTFS")
    }
}

/// A drive in [`list_volumes_within`].
#[derive(Clone, Debug)]
pub enum VolumeEntry {
    Ready(VolumeInfo),
    /// Windows did not say in time, as with a disconnected network drive.
    NoAnswer {
        /// Root path such as `Z:\`.
        root: String,
    },
}

fn utf16_until_nul(buf: &[u16]) -> String {
    let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    String::from_utf16_lossy(&buf[..end])
}

fn root_of(letter: char) -> String {
    format!("{letter}:\\")
}

/// Asks Windows about one drive, which can take a minute or more. `None`
/// for a drive that cannot be queried, such as an empty card reader.
fn probe(letter: char) -> Option<VolumeInfo> {
    // No "insert disk" dialogs. Each call has a thread of its own, so there
    // is no mode to put back.
    // SAFETY: a null old-mode pointer is allowed.
    unsafe { SetThreadErrorMode(SEM_FAILCRITICALERRORS, std::ptr::null_mut()) };

    let root = root_of(letter);
    let wide: Vec<u16> = root.encode_utf16().chain(Some(0)).collect();

    // SAFETY: `wide` is a valid NUL-terminated UTF-16 string.
    let drive_type = unsafe { GetDriveTypeW(wide.as_ptr()) };

    let mut label = [0u16; 261];
    let mut fs = [0u16; 261];
    let mut serial = 0u32;
    // SAFETY: `wide` is NUL-terminated; buffers are valid for the lengths
    // passed; unused out-parameters are null, which the API permits.
    let ok = unsafe {
        GetVolumeInformationW(
            wide.as_ptr(),
            label.as_mut_ptr(),
            label.len() as u32,
            &mut serial,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            fs.as_mut_ptr(),
            fs.len() as u32,
        )
    };
    if ok == 0 {
        return None;
    }

    let (mut free_to_caller, mut total, mut total_free) = (0u64, 0u64, 0u64);
    // SAFETY: `wide` is NUL-terminated and the out-pointers are valid u64s.
    let ok = unsafe {
        GetDiskFreeSpaceExW(
            wide.as_ptr(),
            &mut free_to_caller,
            &mut total,
            &mut total_free,
        )
    };
    if ok == 0 {
        return None;
    }

    let (mut sectors_per_cluster, mut bytes_per_sector) = (0u32, 0u32);
    let (mut free_clusters, mut total_clusters) = (0u32, 0u32);
    // SAFETY: `wide` is NUL-terminated and the out-pointers are valid u32s.
    let ok = unsafe {
        GetDiskFreeSpaceW(
            wide.as_ptr(),
            &mut sectors_per_cluster,
            &mut bytes_per_sector,
            &mut free_clusters,
            &mut total_clusters,
        )
    };
    let bytes_per_cluster = if ok == 0 {
        0
    } else {
        sectors_per_cluster.saturating_mul(bytes_per_sector)
    };

    Some(VolumeInfo {
        root,
        label: utf16_until_nul(&label),
        file_system: utf16_until_nul(&fs),
        total_bytes: total,
        free_bytes: total_free,
        bytes_per_cluster,
        kind: match drive_type {
            DRIVE_FIXED => VolumeKind::Fixed,
            DRIVE_REMOVABLE => VolumeKind::Removable,
            DRIVE_REMOTE => VolumeKind::Network,
            _ => VolumeKind::Other,
        },
        serial: (serial != 0).then_some(serial),
    })
}

/// What is free now on this Volume. `None` if another one has its drive
/// letter by now, or if nobody can tell: without a serial number a USB drive
/// looks like the one before it.
pub fn free_bytes_of(volume: &VolumeInfo) -> Option<u64> {
    let letter = volume.root.chars().next()?;
    let known = |now: &VolumeInfo| now.serial.is_some() && now.serial == volume.serial;
    let now = probe(letter).filter(known)?;
    // It may have been changed between the two answers.
    probe(letter).filter(known).map(|_| now.free_bytes)
}

/// The answer to one question about a drive, for everyone waiting for it.
#[derive(Default)]
struct Answer {
    /// The outer `None` until there is one.
    value: Mutex<Option<Option<VolumeInfo>>>,
    ready: Condvar,
}

/// Queries drives, each on a thread of its own, and at most one per drive: a
/// drive that never answers costs one thread, however often it is listed.
#[derive(Clone, Default)]
struct Asker {
    asking: Arc<Mutex<HashMap<char, Arc<Answer>>>>,
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Gives the answer when dropped, so a panicking query gives one too.
struct Reply {
    asker: Asker,
    letter: char,
    answer: Arc<Answer>,
    value: Option<VolumeInfo>,
}

impl Drop for Reply {
    fn drop(&mut self) {
        lock(&self.asker.asking).remove(&self.letter);
        *lock(&self.answer.value) = Some(self.value.take());
        self.answer.ready.notify_all();
    }
}

impl Asker {
    /// Joins the question already being asked about `letter`, or asks it.
    fn ask<F>(&self, letter: char, query: F) -> Arc<Answer>
    where
        F: FnOnce(char) -> Option<VolumeInfo> + Send + 'static,
    {
        let mut asking = lock(&self.asking);
        if let Some(a) = asking.get(&letter) {
            return a.clone();
        }
        let answer = Arc::new(Answer::default());
        asking.insert(letter, answer.clone());
        drop(asking);
        let reply = Reply {
            asker: self.clone(),
            letter,
            answer: answer.clone(),
            value: None,
        };
        // Without a thread `reply` is dropped, and the drive is left out.
        let _ = std::thread::Builder::new()
            .name(format!("drive {letter}"))
            .spawn(move || {
                let mut reply = reply;
                reply.value = query(letter);
                drop(reply);
            });
        answer
    }

    fn list<F>(&self, letters: &[char], wait: Duration, query: F) -> Vec<VolumeEntry>
    where
        F: Fn(char) -> Option<VolumeInfo> + Clone + Send + 'static,
    {
        let deadline = Instant::now() + wait;
        let answers: Vec<_> = letters
            .iter()
            .map(|&l| (l, self.ask(l, query.clone())))
            .collect();
        let entry = |(letter, answer): (char, Arc<Answer>)| {
            let left = deadline.saturating_duration_since(Instant::now());
            let (value, _) = answer
                .ready
                .wait_timeout_while(lock(&answer.value), left, |v| v.is_none())
                .unwrap_or_else(PoisonError::into_inner);
            match &*value {
                Some(info) => info.clone().map(VolumeEntry::Ready),
                None => Some(VolumeEntry::NoAnswer {
                    root: root_of(letter),
                }),
            }
        };
        answers.into_iter().filter_map(entry).collect()
    }
}

/// Lists mounted drives, in drive order, waiting `wait` at most. A drive
/// that has not answered by then is [`VolumeEntry::NoAnswer`]; asking again
/// later may get its answer. Drives that cannot be queried, such as empty
/// card readers, are left out.
pub fn list_volumes_within(wait: Duration) -> Vec<VolumeEntry> {
    static ASKER: LazyLock<Asker> = LazyLock::new(Asker::default);
    // SAFETY: no arguments; plain query.
    let mask = unsafe { GetLogicalDrives() };
    let letters: Vec<char> = (0..26u8)
        .filter(|bit| mask & (1 << bit) != 0)
        .map(|bit| (b'A' + bit) as char)
        .collect();
    ASKER.list(&letters, wait, probe)
}

/// The mounted drives that answer within ten seconds.
pub fn list_volumes() -> Vec<VolumeInfo> {
    list_volumes_within(Duration::from_secs(10))
        .into_iter()
        .filter_map(|v| match v {
            VolumeEntry::Ready(v) => Some(v),
            VolumeEntry::NoAnswer { .. } => None,
        })
        .collect()
}

/// How many files to read at the same time. More than one only where that is
/// quicker: on a hard disk the head would go back and forth.
pub fn lanes(volume: &VolumeInfo) -> usize {
    if !volume.is_fixed() || has_seek_penalty(&volume.root) != Some(false) {
        return 1;
    }
    std::thread::available_parallelism().map_or(1, |n| n.get().min(8))
}

/// `None` if the disk doesn't say. Needs no administrator.
fn has_seek_penalty(root: &str) -> Option<bool> {
    let device = format!(r"\\.\{}", root.trim_end_matches('\\'));
    let device: Vec<u16> = device.encode_utf16().chain(Some(0)).collect();
    // SAFETY: `device` is NUL-terminated; no attributes and no template.
    let h = unsafe {
        CreateFileW(
            device.as_ptr(),
            0,
            FILE_SHARE_READ | FILE_SHARE_WRITE,
            std::ptr::null(),
            OPEN_EXISTING,
            0,
            std::ptr::null_mut(),
        )
    };
    if h == INVALID_HANDLE_VALUE {
        return None;
    }
    let query = STORAGE_PROPERTY_QUERY {
        PropertyId: StorageDeviceSeekPenaltyProperty,
        QueryType: PropertyStandardQuery,
        ..Default::default()
    };
    let mut answer = DEVICE_SEEK_PENALTY_DESCRIPTOR::default();
    let mut got = 0;
    let size = size_of::<DEVICE_SEEK_PENALTY_DESCRIPTOR>() as u32;
    // SAFETY: the handle is open and synchronous; both structures are valid
    // for the sizes passed.
    let ok = unsafe {
        DeviceIoControl(
            h,
            IOCTL_STORAGE_QUERY_PROPERTY,
            (&raw const query).cast(),
            size_of::<STORAGE_PROPERTY_QUERY>() as u32,
            (&raw mut answer).cast(),
            size,
            &mut got,
            std::ptr::null_mut(),
        )
    };
    // SAFETY: opened above, closed once.
    unsafe { CloseHandle(h) };
    (ok != FALSE && got >= size).then_some(answer.IncursSeekPenalty != 0)
}

/// True when the current process runs with an elevated token.
pub fn is_elevated() -> bool {
    let mut token: HANDLE = std::ptr::null_mut();
    // SAFETY: the pseudo-handle from GetCurrentProcess is always valid and
    // `token` is a valid out-pointer.
    if unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) } == FALSE {
        return false;
    }
    let mut elevation = TOKEN_ELEVATION { TokenIsElevated: 0 };
    let mut returned = 0u32;
    // SAFETY: `token` is open; the buffer and its size match TOKEN_ELEVATION.
    let ok = unsafe {
        GetTokenInformation(
            token,
            TokenElevation,
            (&mut elevation as *mut TOKEN_ELEVATION).cast(),
            size_of::<TOKEN_ELEVATION>() as u32,
            &mut returned,
        )
    };
    // SAFETY: `token` was opened above and is closed exactly once.
    unsafe { CloseHandle(token) };
    ok != FALSE && elevation.TokenIsElevated != 0
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU32, Ordering};
    use std::sync::mpsc::channel;

    fn drive(letter: char) -> VolumeInfo {
        VolumeInfo {
            root: root_of(letter),
            label: String::new(),
            file_system: "NTFS".into(),
            total_bytes: 2,
            free_bytes: 1,
            bytes_per_cluster: 4096,
            kind: VolumeKind::Fixed,
            serial: Some(1),
        }
    }

    fn shown(list: &[VolumeEntry]) -> Vec<String> {
        list.iter()
            .map(|v| match v {
                VolumeEntry::Ready(v) => v.root.clone(),
                VolumeEntry::NoAnswer { root } => format!("{root}?"),
            })
            .collect()
    }

    /// Long enough for a thread to start on a busy machine.
    const WAIT: Duration = Duration::from_millis(500);

    #[test]
    fn only_quick_disks_are_read_in_lanes() {
        for v in list_volumes() {
            let n = lanes(&v);
            assert!((1..=8).contains(&n), "{v:?}");
            for kind in [VolumeKind::Removable, VolumeKind::Network] {
                assert_eq!(lanes(&VolumeInfo { kind, ..v.clone() }), 1);
            }
        }
        assert_eq!(has_seek_penalty(r"?:\"), None);
    }

    #[test]
    fn slow_volume_does_not_hide_the_others() {
        let list = Asker::default().list(&['C', 'D', 'E', 'Z'], WAIT, |l| match l {
            'D' => loop {
                std::thread::park();
            },
            'E' => None,
            l => Some(drive(l)),
        });
        assert_eq!(shown(&list), ["C:\\", "D:\\?", "Z:\\"]);
    }

    #[test]
    fn stuck_volume_is_asked_once() {
        let asker = Asker::default();
        let asked = Arc::new(AtomicU32::new(0));
        let (release, gate) = channel::<()>();
        let gate = Arc::new(Mutex::new(gate));
        let query = {
            let asked = asked.clone();
            move |l| {
                asked.fetch_add(1, Ordering::Relaxed);
                let _ = lock(&gate).recv();
                Some(drive(l))
            }
        };
        for _ in 0..3 {
            let list = asker.list(&['D'], Duration::from_millis(20), query.clone());
            assert_eq!(shown(&list), ["D:\\?"]);
        }
        // A busy machine may not have started the thread yet.
        let start = Instant::now();
        while asked.load(Ordering::Relaxed) == 0 && start.elapsed() < Duration::from_secs(30) {
            std::thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(asked.load(Ordering::Relaxed), 1);
        // Once it answers, the next listing asks anew.
        drop(release);
        let long = Duration::from_secs(30);
        assert_eq!(shown(&asker.list(&['D'], long, query.clone())), ["D:\\"]);
        asker.list(&['D'], long, query);
        assert!(asked.load(Ordering::Relaxed) >= 2);
    }

    #[test]
    fn panicking_query_hides_only_its_drive() {
        let list = Asker::default().list(&['C', 'D'], Duration::from_secs(30), |l| {
            assert_eq!(l, 'C', "expected");
            Some(drive(l))
        });
        assert_eq!(shown(&list), ["C:\\"]);
    }

    /// Snapshots of a Volume are found again by it (R59).
    #[test]
    fn free_space_is_only_that_of_the_same_volume() {
        let drive = std::env::var("SystemDrive").unwrap();
        let sys = probe(drive.chars().next().unwrap()).unwrap();
        assert!(free_bytes_of(&sys).unwrap() > 0);
        for serial in [None, sys.serial.map(|s| s ^ 1)] {
            let other = VolumeInfo {
                serial,
                ..sys.clone()
            };
            assert_eq!(free_bytes_of(&other), None);
        }
    }

    #[test]
    fn volumes_have_a_serial_number() {
        let root = format!("{}\\", std::env::var("SystemDrive").unwrap());
        let serial = || {
            let vols = list_volumes();
            let sys = vols.iter().find(|v| v.root.eq_ignore_ascii_case(&root));
            sys.unwrap().serial
        };
        assert!(serial().is_some());
        assert_eq!(serial(), serial());
    }

    #[test]
    fn system_volume_is_listed() {
        let drive = std::env::var("SystemDrive").unwrap();
        let root = format!("{drive}\\");
        let vols = list_volumes();
        let sys = vols
            .iter()
            .find(|v| v.root.eq_ignore_ascii_case(&root))
            .unwrap_or_else(|| panic!("{root} not in {vols:?}"));
        assert!(sys.is_ntfs());
        assert!(sys.is_fixed());
        assert!(sys.total_bytes > sys.free_bytes && sys.free_bytes > 0);
        assert!(sys.used_bytes() > 0);
    }
}
