//! Reads files so that nobody notices: nothing on the Volume changes, last
//! access times included, nothing is downloaded, and a file is let go as
//! soon as another program wants it for itself.

use std::io;
use std::ops::ControlFlow;
use std::ptr;

use windows_sys::Win32::Foundation::{
    CloseHandle, ERROR_ACCESS_DENIED, ERROR_FILE_NOT_FOUND, ERROR_HANDLE_EOF, ERROR_IO_PENDING,
    ERROR_LOCK_VIOLATION, ERROR_PATH_NOT_FOUND, ERROR_SHARING_VIOLATION, HANDLE, WAIT_OBJECT_0,
};
use windows_sys::Win32::Storage::FileSystem::{
    FILE_FLAG_OPEN_NO_RECALL, FILE_FLAG_OVERLAPPED, FILE_FLAG_SEQUENTIAL_SCAN,
    FILE_IO_PRIORITY_HINT_INFO, FILE_READ_ATTRIBUTES, FILE_WRITE_ATTRIBUTES,
    FileIoPriorityHintInfo, IoPriorityHintLow, ReadFile, SYNCHRONIZE, SetFileInformationByHandle,
};
use windows_sys::Win32::System::IO::{
    CancelIoEx, DeviceIoControl, GetOverlappedResult, OVERLAPPED, OVERLAPPED_0, OVERLAPPED_0_0,
};
use windows_sys::Win32::System::Ioctl::{
    FSCTL_REQUEST_OPLOCK, OPLOCK_LEVEL_CACHE_HANDLE, OPLOCK_LEVEL_CACHE_READ,
    REQUEST_OPLOCK_CURRENT_VERSION, REQUEST_OPLOCK_INPUT_BUFFER, REQUEST_OPLOCK_INPUT_FLAG_REQUEST,
    REQUEST_OPLOCK_OUTPUT_BUFFER,
};
use windows_sys::Win32::System::Threading::{
    CreateEventW, INFINITE, WaitForMultipleObjects, WaitForSingleObject,
};

use super::{Contents, Facts, FileId, Part, SAMPLE, Unread};
use crate::cleanup::path::eq_ignore_case;
use crate::fs::{
    FileFacts, Handle, SHARE_ALL, file_facts, final_path, has_more_streams, keep_access_time,
    open_contents, open_entry,
};
use crate::scan::walk_policy::{FILE_ATTRIBUTE_REPARSE_POINT, IO_REPARSE_TAG_WOF, is_cloud};
use crate::system::ExposePlaceholders;

const FILE_ATTRIBUTE_SYSTEM: u32 = 0x4;
const FILE_ATTRIBUTE_ENCRYPTED: u32 = 0x4000;

const PIECE: u64 = 1 << 20;

/// The files of this PC.
pub struct OnVolume(());

impl OnVolume {
    /// An error where Windows can't tell which files are in the cloud.
    pub fn new() -> io::Result<Self> {
        ExposePlaceholders::new()?;
        Ok(OnVolume(()))
    }
}

impl Contents for OnVolume {
    fn read(
        &self,
        path: &[u16],
        part: Part,
        each: &mut dyn FnMut(&[u8]) -> ControlFlow<()>,
    ) -> Result<Facts, Unread> {
        // For each file, because a thread can't take it along.
        let _expose = ExposePlaceholders::new().map_err(|e| why(&e))?;

        // Touches no data, so this is safe whatever the file is.
        let entry = open_entry(path, FILE_READ_ATTRIBUTES | SYNCHRONIZE).map_err(|e| why(&e))?;
        let seen = file_facts(&entry).map_err(|e| why(&e))?;
        may_read(&seen)?;
        // A link above it was not there when the Scan came by.
        if !final_path(&entry).is_ok_and(|real| eq_ignore_case(&real, path)) {
            return Err(Unread::Changed);
        }
        drop(entry);

        let file = open(path).map_err(|e| why(&e))?;
        let before = file_facts(&file).map_err(|e| why(&e))?;
        // It can have become another file or a placeholder since.
        may_read(&before)?;
        if (before.volume, before.id) != (seen.volume, seen.id) {
            return Err(Unread::Changed);
        }
        let more_streams = has_more_streams(&file).map_err(|e| why(&e))?;
        low_priority(&file);

        let mut reader = Reader::new(file)?;
        let size = before.logical;
        let third = SAMPLE / 3;
        let parts = match part {
            Part::Sample if size > SAMPLE => {
                vec![
                    (0, third),
                    ((size - third) / 2, third),
                    (size - third, third),
                ]
            }
            _ => vec![(0, size)],
        };
        for (mut at, len) in parts {
            let end = at + len;
            while at < end {
                let piece = reader.piece(at, (end - at).min(PIECE) as usize)?;
                if piece.is_empty() {
                    return Err(Unread::Changed);
                }
                at += piece.len() as u64;
                if each(piece).is_break() {
                    return Err(Unread::Cancelled);
                }
            }
        }

        let after = file_facts(&reader.file).map_err(|e| why(&e))?;
        if after != before {
            return Err(Unread::Changed);
        }
        Ok(Facts {
            file: FileId {
                volume: before.volume,
                id: before.id,
            },
            logical: size,
            links: before.links,
            more_streams,
        })
    }
}

/// Whether the contents are here, and somebody's own.
pub(crate) fn may_read(f: &FileFacts) -> Result<(), Unread> {
    if is_cloud(f.attributes, f.tag) {
        return Err(Unread::Cloud);
    }
    let link = f.attributes & FILE_ATTRIBUTE_REPARSE_POINT != 0 && f.tag != IO_REPARSE_TAG_WOF;
    if link || f.is_folder {
        return Err(Unread::Changed);
    }
    if f.attributes & FILE_ATTRIBUTE_ENCRYPTED != 0 {
        return Err(Unread::Encrypted);
    }
    if f.attributes & FILE_ATTRIBUTE_SYSTEM != 0 {
        return Err(Unread::System);
    }
    Ok(())
}

pub(crate) fn why(e: &io::Error) -> Unread {
    match e.raw_os_error().map(|c| c as u32) {
        Some(ERROR_SHARING_VIOLATION | ERROR_LOCK_VIOLATION) => Unread::InUse,
        Some(ERROR_ACCESS_DENIED) => Unread::AccessDenied,
        Some(ERROR_FILE_NOT_FOUND | ERROR_PATH_NOT_FOUND) => Unread::Gone,
        code => Unread::Other(code.unwrap_or(0)),
    }
}

fn open(path: &[u16]) -> io::Result<Handle> {
    let flags = FILE_FLAG_OPEN_NO_RECALL | FILE_FLAG_SEQUENTIAL_SCAN | FILE_FLAG_OVERLAPPED;
    match open_contents(path, FILE_WRITE_ATTRIBUTES, flags, SHARE_ALL) {
        Ok(file) => {
            keep_access_time(&file);
            Ok(file)
        }
        // Reading may be allowed where changing attributes is not.
        Err(_) => open_contents(path, 0, flags, SHARE_ALL),
    }
}

/// Lets other programs go first at the disk. Only a hint.
fn low_priority(file: &Handle) {
    // Windows wants it aligned like a u64.
    #[repr(align(8))]
    struct Aligned(FILE_IO_PRIORITY_HINT_INFO);
    let low = Aligned(FILE_IO_PRIORITY_HINT_INFO {
        PriorityHint: IoPriorityHintLow,
    });
    // SAFETY: the handle is open and `low` is valid for the size passed.
    unsafe {
        SetFileInformationByHandle(
            file.raw(),
            FileIoPriorityHintInfo,
            ptr::from_ref(&low.0).cast(),
            size_of::<FILE_IO_PRIORITY_HINT_INFO>() as u32,
        )
    };
}

struct Event(HANDLE);

impl Event {
    fn new() -> io::Result<Self> {
        // SAFETY: no attributes and no name.
        let event = unsafe { CreateEventW(ptr::null(), 1, 0, ptr::null()) };
        if event.is_null() {
            return Err(io::Error::last_os_error());
        }
        Ok(Event(event))
    }
}

impl Drop for Event {
    fn drop(&mut self) {
        // SAFETY: valid, and closed exactly once.
        unsafe { CloseHandle(self.0) };
    }
}

/// Reads one file, piece by piece.
struct Reader {
    // Before the file, which it is about: fields go in this order.
    wanted: Option<Wanted>,
    file: Handle,
    done: Event,
    buffer: Vec<u8>,
}

impl Reader {
    fn new(file: Handle) -> Result<Self, Unread> {
        Ok(Reader {
            wanted: Wanted::watch(&file),
            file,
            done: Event::new().map_err(|e| why(&e))?,
            buffer: Vec::new(),
        })
    }

    /// Up to `len` bytes from there; none at the end of the file.
    fn piece(&mut self, at: u64, len: usize) -> Result<&[u8], Unread> {
        if self.wanted.as_ref().is_some_and(Wanted::by_someone) {
            return Err(Unread::InUse);
        }
        if self.buffer.len() < len {
            self.buffer.resize(len, 0);
        }
        let mut call = OVERLAPPED {
            Anonymous: OVERLAPPED_0 {
                Anonymous: OVERLAPPED_0_0 {
                    Offset: at as u32,
                    OffsetHigh: (at >> 32) as u32,
                },
            },
            hEvent: self.done.0,
            ..Default::default()
        };
        let call = ptr::from_mut(&mut call);
        // SAFETY: the buffer is writable for `len` bytes. It and `call` are
        // left alone until `GetOverlappedResult` has waited for the end.
        let started = unsafe {
            ReadFile(
                self.file.raw(),
                self.buffer.as_mut_ptr(),
                len as u32,
                ptr::null_mut(),
                call,
            )
        };
        if started == 0 {
            let e = io::Error::last_os_error();
            match e.raw_os_error().map(|c| c as u32) {
                Some(ERROR_IO_PENDING) => {}
                Some(ERROR_HANDLE_EOF) => return Ok(&[]),
                _ => return Err(why(&e)),
            }
        }
        let mut let_go = false;
        if let Some(wanted) = &self.wanted {
            let either = [self.done.0, wanted.event.0];
            // SAFETY: both events are open.
            let first = unsafe { WaitForMultipleObjects(2, either.as_ptr(), 0, INFINITE) };
            if first != WAIT_OBJECT_0 {
                let_go = true;
                // SAFETY: `call` belongs to this handle and is still valid.
                unsafe { CancelIoEx(self.file.raw(), call) };
            }
        }
        let mut read = 0;
        // SAFETY: as above; this waits until Windows is done with both.
        let ok = unsafe { GetOverlappedResult(self.file.raw(), call, &mut read, 1) };
        let e = io::Error::last_os_error();
        if let_go {
            return Err(Unread::InUse);
        }
        if ok == 0 {
            return match e.raw_os_error().map(|c| c as u32) {
                Some(ERROR_HANDLE_EOF) => Ok(&[]),
                _ => Err(why(&e)),
            };
        }
        Ok(&self.buffer[..read as usize])
    }
}

/// Tells when another program wants the file in a way that this handle
/// prevents. Windows lets that program wait until the handle is closed.
struct Wanted {
    file: HANDLE,
    event: Event,
    /// Windows writes to it until the call has ended.
    call: *mut Call,
}

struct Call {
    overlapped: OVERLAPPED,
    input: REQUEST_OPLOCK_INPUT_BUFFER,
    output: REQUEST_OPLOCK_OUTPUT_BUFFER,
}

impl Wanted {
    /// `None` where the file system can't do that, or someone else has it
    /// open in a way that rules it out.
    fn watch(file: &Handle) -> Option<Self> {
        let event = Event::new().ok()?;
        let call = Box::into_raw(Box::new(Call {
            overlapped: OVERLAPPED {
                hEvent: event.0,
                ..Default::default()
            },
            input: REQUEST_OPLOCK_INPUT_BUFFER {
                StructureVersion: REQUEST_OPLOCK_CURRENT_VERSION as u16,
                StructureLength: size_of::<REQUEST_OPLOCK_INPUT_BUFFER>() as u16,
                RequestedOplockLevel: OPLOCK_LEVEL_CACHE_READ | OPLOCK_LEVEL_CACHE_HANDLE,
                Flags: REQUEST_OPLOCK_INPUT_FLAG_REQUEST,
            },
            output: REQUEST_OPLOCK_OUTPUT_BUFFER {
                StructureVersion: REQUEST_OPLOCK_CURRENT_VERSION as u16,
                StructureLength: size_of::<REQUEST_OPLOCK_OUTPUT_BUFFER>() as u16,
                ..Default::default()
            },
        }));
        // SAFETY: `call` stays where it is until the call has ended, which
        // dropping waits for.
        let ok = unsafe {
            DeviceIoControl(
                file.raw(),
                FSCTL_REQUEST_OPLOCK,
                ptr::addr_of!((*call).input).cast(),
                size_of::<REQUEST_OPLOCK_INPUT_BUFFER>() as u32,
                ptr::addr_of_mut!((*call).output).cast(),
                size_of::<REQUEST_OPLOCK_OUTPUT_BUFFER>() as u32,
                ptr::null_mut(),
                ptr::addr_of_mut!((*call).overlapped),
            )
        };
        let code = io::Error::last_os_error().raw_os_error();
        if ok == 0 && code == Some(ERROR_IO_PENDING as i32) {
            return Some(Wanted {
                file: file.raw(),
                event,
                call,
            });
        }
        // SAFETY: it was refused, so Windows doesn't keep the pointer.
        drop(unsafe { Box::from_raw(call) });
        None
    }

    fn by_someone(&self) -> bool {
        // SAFETY: the event is open.
        unsafe { WaitForSingleObject(self.event.0, 0) == WAIT_OBJECT_0 }
    }
}

impl Drop for Wanted {
    fn drop(&mut self) {
        // SAFETY: the file is still open, see `Reader`. After waiting for
        // the end of the call, nothing else has the pointer.
        unsafe {
            let overlapped = ptr::addr_of_mut!((*self.call).overlapped);
            CancelIoEx(self.file, overlapped);
            let mut none = 0;
            GetOverlappedResult(self.file, overlapped, &mut none, 1);
            drop(Box::from_raw(self.call));
        }
    }
}

#[cfg(test)]
mod tests {
    use std::fs::{File, OpenOptions};
    use std::os::windows::ffi::OsStrExt;
    use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
    use std::path::Path;
    use std::process::Command;
    use std::time::{Duration, Instant};

    use windows_sys::Win32::Storage::FileSystem::{FILE_ATTRIBUTE_OFFLINE, SetFileAttributesW};

    use super::*;
    use crate::cleanup::delete::tests::Fixture;

    fn wide(p: &Path) -> Vec<u16> {
        p.as_os_str().encode_wide().collect()
    }

    fn read(p: &Path, part: Part) -> Result<(Vec<u8>, Facts), Unread> {
        let mut all = Vec::new();
        let facts = OnVolume::new()
            .unwrap()
            .read(&wide(p), part, &mut |piece| {
                all.extend_from_slice(piece);
                ControlFlow::Continue(())
            })?;
        Ok((all, facts))
    }

    fn write(f: &Fixture, name: &str, len: usize) -> (std::path::PathBuf, Vec<u8>) {
        let p = f.file(name, 0);
        let contents: Vec<u8> = (0..len).map(|i| (i / 7 % 251) as u8).collect();
        std::fs::write(&p, &contents).unwrap();
        (p, contents)
    }

    fn set_attributes(p: &Path, attributes: u32) {
        let mut path = wide(p);
        path.push(0);
        // SAFETY: `path` is NUL terminated.
        assert_ne!(unsafe { SetFileAttributesW(path.as_ptr(), attributes) }, 0);
    }

    fn system32(program: &str) -> Command {
        let root = std::env::var("SystemRoot").unwrap();
        Command::new(format!(r"{root}\System32\{program}"))
    }

    #[test]
    fn reads_what_was_written() {
        let f = Fixture::new("dup-read");
        for len in [0, 1, 48 << 10, (48 << 10) + 1, (1 << 20) + 5, 3_000_000] {
            let (p, contents) = write(&f, &format!("f{len}"), len);
            let (all, facts) = read(&p, Part::Whole).unwrap();
            assert!(all == contents, "{len}");
            assert_eq!((facts.logical, facts.links), (len as u64, 1));
            assert!(!facts.more_streams);
            let sample = read(&p, Part::Sample).unwrap().0;
            if len > 48 << 10 {
                let third = 16 << 10;
                let middle = (len - third) / 2;
                let parts = [
                    &contents[..third],
                    &contents[middle..middle + third],
                    &contents[len - third..],
                ];
                assert!(sample == parts.concat(), "{len}");
            }
        }
        assert_eq!(
            read(&f.path("none"), Part::Whole).unwrap_err(),
            Unread::Gone
        );
        let folder = f.mkdir("d");
        assert_eq!(read(&folder, Part::Whole).unwrap_err(), Unread::Changed);
    }

    #[test]
    fn stops_when_told_to() {
        let f = Fixture::new("dup-stop");
        let (p, _) = write(&f, "f", 3 << 20);
        let mut pieces = 0;
        let r = OnVolume::new()
            .unwrap()
            .read(&wide(&p), Part::Whole, &mut |_| {
                pieces += 1;
                ControlFlow::Break(())
            });
        assert_eq!((r.unwrap_err(), pieces), (Unread::Cancelled, 1));
    }

    #[test]
    fn hard_links_are_one_copy() {
        let f = Fixture::new("dup-link");
        let (p, contents) = write(&f, "a", 100);
        std::fs::hard_link(&p, f.path("b")).unwrap();
        std::fs::write(f.path("c"), contents).unwrap();
        let facts = |n| read(&f.path(n), Part::Whole).unwrap().1;
        assert_eq!(facts("a"), facts("b"));
        assert_eq!((facts("a").links, facts("c").links), (2, 1));
        assert_ne!(facts("a").file, facts("c").file);
        assert_eq!(facts("a").file.volume, facts("c").file.volume);
    }

    #[test]
    fn compressed_and_sparse_files_equal_plain_ones() {
        let f = Fixture::new("dup-packed");
        for (n, pack) in [&["/c"][..], &["/c", "/exe:lzx"]].into_iter().enumerate() {
            let (p, contents) = write(&f, &format!("f{n}"), 1_500_000);
            let done = system32("compact.exe").args(pack).arg(&p).output().unwrap();
            assert!(done.status.success());
            let size = || {
                let entry = open_entry(&wide(&p), FILE_READ_ATTRIBUTES | SYNCHRONIZE).unwrap();
                file_facts(&entry).unwrap()
            };
            let before = size();
            let (all, facts) = read(&p, Part::Whole).unwrap();
            assert!(all == contents);
            assert!(!facts.more_streams, "{pack:?}");
            // Opened to write, Windows would have unpacked it.
            assert_eq!(size(), before);
        }
        let p = f.path("sparse");
        std::fs::write(&p, b"start").unwrap();
        let made = system32("fsutil.exe")
            .args(["sparse", "setflag"])
            .arg(&p)
            .output()
            .unwrap();
        assert!(made.status.success());
        let file = OpenOptions::new().write(true).open(&p).unwrap();
        file.set_len(2_000_000).unwrap();
        drop(file);
        let (all, _) = read(&p, Part::Whole).unwrap();
        assert!(all.len() == 2_000_000 && all.starts_with(b"start"));
        assert!(all[5..].iter().all(|&b| b == 0));
    }

    #[test]
    fn other_streams_are_noticed_but_not_the_download_mark() {
        let f = Fixture::new("dup-streams");
        let (p, _) = write(&f, "a", 100);
        let stream = |name: &str| format!("{}:{name}", p.display());
        std::fs::write(stream("Zone.Identifier"), "[ZoneTransfer]").unwrap();
        assert!(!read(&p, Part::Whole).unwrap().1.more_streams);
        // More than fit into the first buffer.
        for i in 0..60 {
            std::fs::write(stream(&format!("{}{i}", "x".repeat(50))), "y").unwrap();
        }
        assert!(read(&p, Part::Whole).unwrap().1.more_streams);
    }

    #[test]
    fn junction_in_the_path_is_left_out() {
        let mut f = Fixture::new("dup-junction");
        write(&f, r"real\a", 100);
        let link = f.path("link");
        let made = system32("cmd.exe")
            .args(["/c", "mklink", "/J"])
            .args([&link, &f.path("real")])
            .output()
            .unwrap();
        assert!(made.status.success());
        f.add_link(link);
        let r = read(&f.path(r"link\a"), Part::Whole);
        assert_eq!(r.unwrap_err(), Unread::Changed);
    }

    #[test]
    fn changed_while_reading_is_left_out() {
        let f = Fixture::new("dup-changed");
        let (p, _) = write(&f, "a", 3 << 20);
        let mut writer = Some(
            OpenOptions::new()
                .write(true)
                .share_mode(SHARE_ALL)
                .open(&p)
                .unwrap(),
        );
        let r = OnVolume::new()
            .unwrap()
            .read(&wide(&p), Part::Whole, &mut |_| {
                if let Some(mut w) = writer.take() {
                    std::io::Write::write_all(&mut w, b"other").unwrap();
                }
                ControlFlow::Continue(())
            });
        // Told by the lock on it where Windows gave one, else by its time.
        assert!(matches!(r, Err(Unread::Changed | Unread::InUse)), "{r:?}");
    }

    #[test]
    fn locked_file_is_in_use() {
        let f = Fixture::new("dup-locked");
        let (p, _) = write(&f, "a", 100);
        let _held = OpenOptions::new().read(true).share_mode(0).open(&p);
        assert_eq!(read(&p, Part::Whole).unwrap_err(), Unread::InUse);
    }

    #[test]
    fn another_program_gets_its_file_at_once() {
        let f = Fixture::new("dup-wanted");
        let (p, _) = write(&f, "a", 8 << 20);
        let mut other = None;
        let mut pieces = 0;
        let r = OnVolume::new()
            .unwrap()
            .read(&wide(&p), Part::Whole, &mut |_| {
                pieces += 1;
                let p = p.clone();
                other.get_or_insert_with(|| {
                    let (starts, started) = std::sync::mpsc::channel();
                    let open = std::thread::spawn(move || {
                        starts.send(()).unwrap();
                        let mut o = OpenOptions::new();
                        o.read(true).write(true).share_mode(0).open(p).map(drop)
                    });
                    // On a busy PC the start alone can take that long.
                    started.recv().unwrap();
                    std::thread::sleep(Duration::from_millis(100));
                    open
                });
                ControlFlow::Continue(())
            });
        let other = other.unwrap().join().unwrap();
        assert!(
            matches!(r, Err(Unread::InUse)),
            "{r:?}, the other: {other:?}"
        );
        assert_eq!(pieces, 1);
        other.expect("no error for the other");
    }

    #[test]
    fn access_time_is_not_changed() {
        let f = Fixture::new("dup-access");
        let (p, _) = write(&f, "a", 100);
        let long_ago = std::time::SystemTime::now() - Duration::from_secs(90 * 24 * 3600);
        let times = std::fs::FileTimes::new().set_accessed(long_ago);
        let file = File::options().write(true).open(&p).unwrap();
        file.set_times(times).unwrap();
        drop(file);
        let seen = || {
            let entry = open_entry(&wide(&p), FILE_READ_ATTRIBUTES | SYNCHRONIZE).unwrap();
            let accessed = std::fs::metadata(&p).unwrap().last_access_time();
            (accessed, file_facts(&entry).unwrap())
        };
        let before = seen();
        read(&p, Part::Whole).unwrap();
        assert_eq!(seen(), before);
    }

    #[test]
    fn read_only_and_unwritable_attributes_still_read() {
        let f = Fixture::new("dup-readonly");
        let (p, _) = write(&f, "a", 100);
        const FILE_ATTRIBUTE_READONLY: u32 = 1;
        set_attributes(&p, FILE_ATTRIBUTE_READONLY);
        assert!(read(&p, Part::Whole).is_ok());
        set_attributes(&p, 0x80);
        let icacls = |args: &[&str]| {
            let done = system32("icacls.exe").arg(&p).args(args).output().unwrap();
            assert!(done.status.success(), "{done:?}");
        };
        icacls(&["/deny", "*S-1-1-0:(WA)"]);
        assert!(open_entry(&wide(&p), FILE_WRITE_ATTRIBUTES).is_err());
        assert!(read(&p, Part::Whole).is_ok());
        icacls(&["/deny", "*S-1-1-0:(RD)"]);
        assert_eq!(read(&p, Part::Whole).unwrap_err(), Unread::AccessDenied);
        icacls(&["/remove:d", "*S-1-1-0"]);
    }

    #[test]
    fn cloud_attributes_stop_before_reading() {
        let f = Fixture::new("dup-offline");
        let (p, _) = write(&f, "a", 100);
        for (attribute, why) in [
            (FILE_ATTRIBUTE_OFFLINE, Unread::Cloud),
            (FILE_ATTRIBUTE_SYSTEM, Unread::System),
        ] {
            set_attributes(&p, attribute);
            let mut pieces = 0;
            let r = OnVolume::new()
                .unwrap()
                .read(&wide(&p), Part::Whole, &mut |_| {
                    pieces += 1;
                    ControlFlow::Continue(())
                });
            assert_eq!((r.unwrap_err(), pieces), (why, 0));
        }
    }

    #[test]
    fn placeholders_are_never_read() {
        if std::env::var_os("SPACE_HUNTER_SYSTEM_TESTS").is_none() {
            eprintln!("skipped: set SPACE_HUNTER_SYSTEM_TESTS to register a sync root");
            return;
        }
        let f = Fixture::new("dup-cloud");
        let sync = crate::fs::cloud::SyncRoot::new(&f.path(""));
        sync.online_only("a", 200_000);
        let p = f.path("a");
        let seen = || {
            let _expose = ExposePlaceholders::new().unwrap();
            let entry = open_entry(&wide(&p), FILE_READ_ATTRIBUTES | SYNCHRONIZE).unwrap();
            let allocated = crate::cleanup::delete::entry_sizes(&wide(&p)).unwrap();
            (file_facts(&entry).unwrap(), allocated)
        };
        let before = seen();
        const FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS: u32 = 0x0040_0000;
        assert_ne!(
            before.0.attributes & FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS,
            0
        );
        let start = Instant::now();
        for part in [Part::Sample, Part::Whole] {
            assert_eq!(read(&p, part).unwrap_err(), Unread::Cloud);
        }
        // Waiting for a provider that isn't there takes a minute.
        assert!(start.elapsed() < Duration::from_secs(20));
        assert_eq!(seen(), before);

        // One that is here is still the service's business.
        let here = f.file("b", 100);
        sync.convert(&here);
        assert_eq!(read(&here, Part::Whole).unwrap_err(), Unread::Cloud);
    }

    /// Two real files and a real search.
    #[test]
    fn finds_copies_on_a_real_volume() {
        use crate::cleanup::{Environment, ProtectedPaths, ProtectionIndex};
        use crate::duplicates::{SearchOptions, SearchProgress, candidates, search};
        use crate::scan::CancelToken;

        let f = Fixture::new("dup-search");
        let (_, contents) = write(&f, r"x\a", 200_000);
        std::fs::write(f.path("b"), &contents).unwrap();
        std::fs::write(f.path("c"), &contents[1..]).unwrap();
        f.file("d", contents.len());
        let progress = crate::scan::ScanProgress::default();
        let cancel = CancelToken::default();
        let t = crate::scan::walk::walk_scan(&f.path(""), &progress, &cancel).unwrap();
        let options = SearchOptions {
            under: t.root(),
            min_size: 1,
        };
        let open = ProtectionIndex::new(&ProtectedPaths::default());
        let from = candidates(&t, &Environment::default(), &open, &[], &options);
        let progress = SearchProgress::default();
        let files = OnVolume::new().unwrap();
        let d = search(&t, from, &files, 4, &progress, &cancel).unwrap();
        assert!(d.unread().is_empty(), "{:?}", d.unread());
        let groups: Vec<_> = d.groups().map(|g| d.copies(g).len()).collect();
        assert_eq!(groups, [2]);
    }
}
