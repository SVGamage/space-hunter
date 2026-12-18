//! Raw volume reads. Windows only.
//!
//! A volume handle only accepts reads whose offset and length are whole
//! sectors, into sector-aligned memory; [`AlignedBuf`] and [`Volume::read_at`]
//! uphold that.

use std::alloc::{Layout, alloc_zeroed, dealloc};
use std::io;
use std::ptr::{self, NonNull};

use windows_sys::Win32::Foundation::{
    CloseHandle, ERROR_ACCESS_DENIED, GENERIC_READ, HANDLE, INVALID_HANDLE_VALUE,
};
use windows_sys::Win32::Storage::FileSystem::{
    CreateFileW, FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING, ReadFile,
};
use windows_sys::Win32::System::IO::OVERLAPPED;

use crate::scan::ScanError;

use super::layout::{Segment, map_range, round_up};
use crate::ntfs::Run;

/// Buffer alignment; covers every sector size the geometry check accepts
/// up to 4 KiB, and larger sectors fall back to their own size.
const MIN_ALIGN: usize = 4096;

/// Zero-initialised heap memory aligned for unbuffered volume reads.
pub(crate) struct AlignedBuf {
    ptr: NonNull<u8>,
    layout: Layout,
}

// SAFETY: AlignedBuf uniquely owns its allocation, like a Vec<u8>.
unsafe impl Send for AlignedBuf {}

impl AlignedBuf {
    pub fn new(len: usize, align: usize) -> Self {
        let layout =
            Layout::from_size_align(len.max(1), align.max(MIN_ALIGN)).expect("valid buffer layout");
        // SAFETY: the layout has a non-zero size.
        let raw = unsafe { alloc_zeroed(layout) };
        let ptr = NonNull::new(raw).unwrap_or_else(|| std::alloc::handle_alloc_error(layout));
        Self { ptr, layout }
    }

    pub fn len(&self) -> usize {
        self.layout.size()
    }

    pub fn as_slice(&self) -> &[u8] {
        // SAFETY: `ptr` owns `len` initialised bytes (zeroed at allocation).
        unsafe { std::slice::from_raw_parts(self.ptr.as_ptr(), self.len()) }
    }

    pub fn as_mut_slice(&mut self) -> &mut [u8] {
        // SAFETY: as above, and `&mut self` makes the access unique.
        unsafe { std::slice::from_raw_parts_mut(self.ptr.as_ptr(), self.len()) }
    }
}

impl Drop for AlignedBuf {
    fn drop(&mut self) {
        // SAFETY: allocated in `new` with this exact layout.
        unsafe { dealloc(self.ptr.as_ptr(), self.layout) };
    }
}

/// An open `\\.\X:` volume.
pub(crate) struct Volume {
    handle: HANDLE,
    pub sector: u64,
}

// SAFETY: the handle is only used for positional ReadFile calls, which are
// safe from any thread.
unsafe impl Send for Volume {}
unsafe impl Sync for Volume {}

impl Volume {
    /// Opens the volume whose root is e.g. `C:\`. Access denied maps to
    /// `NeedsElevation`.
    pub fn open(root: &str) -> Result<Self, ScanError> {
        let device = format!(r"\\.\{}", root.trim_end_matches('\\'));
        let wide: Vec<u16> = device.encode_utf16().chain(Some(0)).collect();
        // SAFETY: `wide` is NUL terminated; no security attributes/template.
        let handle = unsafe {
            CreateFileW(
                wide.as_ptr(),
                GENERIC_READ,
                FILE_SHARE_READ | FILE_SHARE_WRITE,
                ptr::null(),
                OPEN_EXISTING,
                0,
                ptr::null_mut(),
            )
        };
        if handle == INVALID_HANDLE_VALUE {
            let err = io::Error::last_os_error();
            return Err(if err.raw_os_error() == Some(ERROR_ACCESS_DENIED as i32) {
                ScanError::NeedsElevation
            } else {
                ScanError::Io(err)
            });
        }
        Ok(Self {
            handle,
            sector: MIN_ALIGN as u64,
        })
    }

    /// Reads exactly `buf.len()` bytes at `offset`. Both must be whole
    /// sectors and `buf` sector-aligned.
    pub fn read_at(&self, offset: u64, buf: &mut [u8]) -> io::Result<()> {
        let mut done = 0usize;
        while done < buf.len() {
            let want = u32::try_from(buf.len() - done).unwrap_or(0xFFFF_0000);
            let at = offset + done as u64;
            let mut ov = OVERLAPPED::default();
            ov.Anonymous.Anonymous.Offset = at as u32;
            ov.Anonymous.Anonymous.OffsetHigh = (at >> 32) as u32;
            let mut got = 0u32;
            // SAFETY: the destination is a live, writable slice of at least
            // `want` bytes; `ov` lives across this synchronous call.
            let ok = unsafe {
                ReadFile(
                    self.handle,
                    buf[done..].as_mut_ptr(),
                    want,
                    &mut got,
                    &mut ov,
                )
            };
            if ok == 0 {
                return Err(io::Error::last_os_error());
            }
            if got == 0 {
                return Err(io::Error::new(
                    io::ErrorKind::UnexpectedEof,
                    "volume read returned no data",
                ));
            }
            done += got as usize;
        }
        Ok(())
    }

    /// Reads `[start, start + len)` of a stream described by `runs` into
    /// `buf` (`len` bytes). `start` and `len` must be whole sectors.
    pub fn read_stream(
        &self,
        runs: &[Run],
        cluster: u64,
        start: u64,
        buf: &mut [u8],
    ) -> io::Result<()> {
        let segments = map_range(runs, cluster, start, buf.len() as u64).ok_or_else(|| {
            io::Error::new(io::ErrorKind::InvalidData, "MFT range outside its runlist")
        })?;
        let mut pos = 0usize;
        for Segment { volume_offset, len } in segments {
            let dst = &mut buf[pos..pos + len as usize];
            match volume_offset {
                Some(off) => self.read_at(off, dst)?,
                None => dst.fill(0),
            }
            pos += len as usize;
        }
        Ok(())
    }

    /// Reads any byte range of a stream, widening the read to whole sectors.
    pub fn read_stream_range(
        &self,
        runs: &[Run],
        cluster: u64,
        start: u64,
        len: u64,
    ) -> io::Result<Vec<u8>> {
        let sector = self.sector;
        let from = start / sector * sector;
        let to = round_up(start + len, sector);
        let mut buf = AlignedBuf::new((to - from) as usize, sector as usize);
        self.read_stream(runs, cluster, from, buf.as_mut_slice())?;
        let skip = (start - from) as usize;
        Ok(buf.as_slice()[skip..skip + len as usize].to_vec())
    }
}

impl Drop for Volume {
    fn drop(&mut self) {
        // SAFETY: the handle is valid and closed exactly once.
        unsafe { CloseHandle(self.handle) };
    }
}
