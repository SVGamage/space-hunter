//! The cleanup log: timestamps and path escaping (pure), and the log file
//! a run appends to (R23).

use std::fmt::Write as _;

/// FILETIME ticks per second.
const TICKS_PER_SECOND: i64 = 10_000_000;
/// Days from 1601-01-01 to 1970-01-01.
const DAYS_1601_TO_1970: i64 = 134_774;

/// A FILETIME (100 ns ticks since 1601-01-01 UTC) as
/// `2026-12-19T10:22:31Z`. Sub-second ticks are dropped.
pub fn format_timestamp(filetime: i64) -> String {
    let secs = filetime.div_euclid(TICKS_PER_SECOND);
    let days = secs.div_euclid(86_400);
    let rem = secs.rem_euclid(86_400);
    let (y, m, d) = civil_from_days(days - DAYS_1601_TO_1970);
    format!(
        "{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}Z",
        rem / 3600,
        rem % 3600 / 60,
        rem % 60
    )
}

/// Year, month and day of `z` days since 1970-01-01 in the proleptic
/// Gregorian calendar (Howard Hinnant's `civil_from_days`).
fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097); // [0, 146096]
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365; // [0, 399]
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100); // [0, 365]
    let mp = (5 * doy + 2) / 153; // [0, 11], March first
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    let y = yoe + era * 400 + i64::from(m <= 2);
    (y, m, d)
}

/// A UTF-16 path as UTF-8 for the log. Unpaired surrogates and control
/// characters are written as `\u{…}` (lowercase hex), so every entry stays
/// on one line and nothing is lost.
pub fn escape_path(path: &[u16]) -> String {
    let mut s = String::with_capacity(path.len());
    for c in char::decode_utf16(path.iter().copied()) {
        match c {
            Ok(c) if c.is_control() => {
                let _ = write!(s, "\\u{{{:x}}}", u32::from(c));
            }
            Ok(c) => s.push(c),
            Err(e) => {
                let _ = write!(s, "\\u{{{:x}}}", e.unpaired_surrogate());
            }
        }
    }
    s
}

#[cfg(windows)]
pub(crate) use file::CleanupLog;
#[cfg(all(windows, test))]
use file::ROTATE_AT;

#[cfg(windows)]
mod file {
    use std::fmt;
    use std::fs::{self, File, OpenOptions};
    use std::io::{self, BufWriter, Write};
    use std::path::{Path, PathBuf};

    /// A log larger than this moves to `<name>.1` when opened.
    pub(super) const ROTATE_AT: u64 = 10 << 20;

    /// The log file a run appends to, one line per call to
    /// [`CleanupLog::line`]. Lines are buffered until [`CleanupLog::commit`],
    /// which writes them out and syncs them to disk. The first write error
    /// is kept ([`CleanupLog::error`]); after it, nothing more is written.
    pub(crate) struct CleanupLog {
        out: BufWriter<LogFile>,
        error: Option<io::Error>,
    }

    /// The open log file. Tests can make it refuse writes.
    struct LogFile {
        file: File,
        /// Writes containing this text fail.
        #[cfg(test)]
        fail_on: Option<&'static str>,
    }

    impl Write for LogFile {
        fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
            #[cfg(test)]
            if let Some(m) = self.fail_on {
                if buf.windows(m.len()).any(|w| w == m.as_bytes()) {
                    return Err(io::Error::other("injected log write failure"));
                }
            }
            self.file.write(buf)
        }

        fn flush(&mut self) -> io::Result<()> {
            self.file.flush()
        }
    }

    impl CleanupLog {
        /// Opens `path` for appending, creating it but not its folder. A
        /// log above 10 MiB is first renamed to `<path>.1`, replacing an
        /// older one.
        pub(crate) fn open(path: &Path) -> io::Result<Self> {
            if fs::metadata(path).is_ok_and(|m| m.is_file() && m.len() > ROTATE_AT) {
                let mut old = PathBuf::from(path);
                old.as_mut_os_string().push(".1");
                fs::rename(path, &old)?;
            }
            let file = OpenOptions::new().create(true).append(true).open(path)?;
            Ok(CleanupLog {
                out: BufWriter::new(LogFile {
                    file,
                    #[cfg(test)]
                    fail_on: None,
                }),
                error: None,
            })
        }

        /// Makes every later write that contains `marker` fail, as a full
        /// or vanished disk would.
        #[cfg(test)]
        pub(crate) fn fail_writes_containing(mut self, marker: &'static str) -> Self {
            self.out.get_mut().fail_on = Some(marker);
            self
        }

        /// Buffers one line; `args` must not contain a newline.
        pub(crate) fn line(&mut self, args: fmt::Arguments<'_>) {
            if self.error.is_some() {
                return;
            }
            if let Err(e) = self
                .out
                .write_fmt(args)
                .and_then(|()| self.out.write_all(b"\n"))
            {
                self.error = Some(e);
            }
        }

        /// Writes out the buffered lines and syncs them to disk. Returns
        /// whether the log is still good.
        pub(crate) fn commit(&mut self) -> bool {
            if self.error.is_none() {
                if let Err(e) = self
                    .out
                    .flush()
                    .and_then(|()| self.out.get_ref().file.sync_data())
                {
                    self.error = Some(e);
                }
            }
            self.error.is_none()
        }

        /// Whether a write has failed.
        pub(crate) fn failed(&self) -> bool {
            self.error.is_some()
        }

        /// The first write error, if any.
        pub(crate) fn error(&self) -> Option<&io::Error> {
            self.error.as_ref()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn timestamp_formats_known_filetime() {
        assert_eq!(
            format_timestamp(133_000_000_000_000_000),
            "2022-06-18T04:26:40Z"
        );
        assert_eq!(format_timestamp(0), "1601-01-01T00:00:00Z");
        // Leap days, including the 400-year rule, and the day after a
        // non-leap century's February.
        assert_eq!(
            format_timestamp(133_537_247_990_000_000),
            "2024-02-29T23:59:59Z"
        );
        assert_eq!(
            format_timestamp(125_962_992_000_000_000),
            "2000-02-29T12:00:00Z"
        );
        assert_eq!(
            format_timestamp(157_520_160_000_000_000),
            "2100-03-01T00:00:00Z"
        );
        assert_eq!(
            format_timestamp(134_421_493_510_000_000),
            "2026-12-19T10:22:31Z"
        );
        // Sub-second ticks are dropped, not rounded.
        assert_eq!(format_timestamp(9_999_999), "1601-01-01T00:00:00Z");
    }

    #[test]
    fn escape_path_keeps_lone_surrogate_visible() {
        let mut p: Vec<u16> = r"C:\a".encode_utf16().collect();
        p.push(0xD800);
        p.extend("b\u{e9}".encode_utf16());
        assert_eq!(escape_path(&p), "C:\\a\\u{d800}b\u{e9}");
        // A valid pair is kept as the character it encodes.
        let pair: Vec<u16> = "x\u{1F600}".encode_utf16().collect();
        assert_eq!(escape_path(&pair), "x\u{1F600}");
        // A trailing lone low surrogate too.
        assert_eq!(escape_path(&[u16::from(b'y'), 0xDC01]), "y\\u{dc01}");
    }

    #[test]
    fn escape_path_escapes_control_chars() {
        let p: Vec<u16> = "a\nb\tc\u{7f}d\u{85}e".encode_utf16().collect();
        assert_eq!(escape_path(&p), "a\\u{a}b\\u{9}c\\u{7f}d\\u{85}e");
    }

    #[cfg(windows)]
    #[test]
    fn log_appends_and_rotates() {
        let dir = std::env::temp_dir().join(format!(
            "sh-log-{}-{}",
            std::process::id(),
            crate::system::now_filetime()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("space-hunter.log");

        let mut log = CleanupLog::open(&path).unwrap();
        log.line(format_args!("first"));
        assert!(log.commit());
        drop(log);
        let mut log = CleanupLog::open(&path).unwrap();
        log.line(format_args!("second"));
        assert!(log.commit());
        drop(log);
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "first\nsecond\n");

        // Above the limit the old log moves to `.1` and a new one starts.
        let f = std::fs::OpenOptions::new().write(true).open(&path).unwrap();
        f.set_len(ROTATE_AT + 1).unwrap();
        drop(f);
        let mut log = CleanupLog::open(&path).unwrap();
        log.line(format_args!("third"));
        assert!(log.commit());
        drop(log);
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "third\n");
        let old = dir.join("space-hunter.log.1");
        assert_eq!(std::fs::metadata(&old).unwrap().len(), ROTATE_AT + 1);

        assert!(CleanupLog::open(&dir.join("missing").join("x.log")).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(windows)]
    #[test]
    fn log_commit_reaches_disk_and_keeps_first_error() {
        let dir = std::env::temp_dir().join(format!(
            "sh-log-commit-{}-{}",
            std::process::id(),
            crate::system::now_filetime()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("space-hunter.log");
        let mut log = CleanupLog::open(&path)
            .unwrap()
            .fail_writes_containing("bad");
        log.line(format_args!("one"));
        // Buffered until committed, then on disk while the log is open.
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "");
        assert!(log.commit());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "one\n");
        log.line(format_args!("bad line"));
        assert!(!log.commit());
        assert!(log.failed());
        assert!(log.error().is_some());
        // Nothing more is written once a write failed.
        log.line(format_args!("two"));
        assert!(!log.commit());
        drop(log);
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "one\n");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
