//! Fetches a release from GitHub. The only code of the app that connects,
//! and only when the user asks for it (ADR 0007). Nothing here decides
//! whether what comes is genuine: the signature does.

use std::io::{self, Write};
use std::ptr;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::Duration;

use windows_sys::Win32::Networking::WinHttp::{
    ERROR_WINHTTP_CANNOT_CONNECT, ERROR_WINHTTP_CONNECTION_ERROR, ERROR_WINHTTP_NAME_NOT_RESOLVED,
    ERROR_WINHTTP_SECURE_FAILURE, ERROR_WINHTTP_SECURE_FAILURE_PROXY, ERROR_WINHTTP_TIMEOUT,
    WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY, WINHTTP_DISABLE_AUTHENTICATION, WINHTTP_DISABLE_COOKIES,
    WINHTTP_DISABLE_REDIRECTS, WINHTTP_FLAG_SECURE, WINHTTP_FLAG_SECURE_PROTOCOL_TLS1_2,
    WINHTTP_FLAG_SECURE_PROTOCOL_TLS1_3, WINHTTP_OPTION_DISABLE_FEATURE,
    WINHTTP_OPTION_SECURE_PROTOCOLS, WINHTTP_QUERY_FLAG_NUMBER, WINHTTP_QUERY_LOCATION,
    WINHTTP_QUERY_STATUS_CODE, WinHttpCloseHandle, WinHttpConnect, WinHttpOpen, WinHttpOpenRequest,
    WinHttpQueryHeaders, WinHttpReadData, WinHttpReceiveResponse, WinHttpSendRequest,
    WinHttpSetOption, WinHttpSetTimeouts,
};

use super::notice::{MAX_NOTICE, Offered};
use super::version::Version;
use crate::scan::CancelToken;
use crate::volume::is_elevated;

const HOST: &str = "github.com";
const PORT: u16 = 443;
const RELEASES: &str = "/SVGamage/space-hunter/releases";

/// All that the app says about itself (R163).
const NAME: &str = "Space Hunter";

const MAX_HOPS: usize = 5;
const CONNECT_MS: i32 = 10_000;
const SILENCE_MS: i32 = 30_000;

#[derive(Debug)]
pub enum WebError {
    /// The app is administrator, and then it never connects (R158).
    Administrator,
    NoConnection,
    /// The other side could not prove that it is who it should be.
    NotTrusted,
    TimedOut,
    /// The release has no such file.
    NotFound,
    Status(u32),
    /// GitHub sent the app to an address that isn't GitHub's.
    WrongPlace,
    TooLong,
    /// The connection ended before everything was there.
    TooShort,
    Cancelled,
    Io(io::Error),
}

impl std::fmt::Display for WebError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Administrator => f.write_str("the app never connects as administrator"),
            Self::NoConnection => f.write_str("no connection"),
            Self::NotTrusted => f.write_str("the connection is not secure"),
            Self::TimedOut => f.write_str("no answer in time"),
            Self::NotFound => f.write_str("the release has no such file"),
            Self::Status(code) => write!(f, "the server answered with {code}"),
            Self::WrongPlace => f.write_str("sent to an unknown address"),
            Self::TooLong => f.write_str("more came than announced"),
            Self::TooShort => f.write_str("less came than announced"),
            Self::Cancelled => f.write_str("cancelled"),
            Self::Io(e) => write!(f, "I/O error: {e}"),
        }
    }
}

impl std::error::Error for WebError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Io(e) => Some(e),
            _ => None,
        }
    }
}

impl From<io::Error> for WebError {
    fn from(e: io::Error) -> Self {
        Self::Io(e)
    }
}

/// Fetches `update.txt` of the newest release that is no pre-release.
pub fn notice(cancel: &CancelToken) -> Result<Vec<u8>, WebError> {
    not_as_administrator()?;
    let mut to = Limited::new(Vec::new(), MAX_NOTICE as u64);
    let path = format!("{RELEASES}/latest/download/update.txt");
    get(&path, &mut to, &AtomicU64::new(0), cancel)?;
    Ok(to.to)
}

/// Fetches the .exe that a signed notice names, and writes it to `to`.
/// `done` counts the bytes.
pub fn download(
    version: &Version,
    file: &Offered,
    to: &mut dyn Write,
    done: &AtomicU64,
    cancel: &CancelToken,
) -> Result<(), WebError> {
    not_as_administrator()?;
    let mut to = Limited::new(to, file.size);
    let path = format!("{RELEASES}/download/v{version}/{}", file.machine.file());
    get(&path, &mut to, done, cancel)?;
    if to.left == 0 {
        Ok(())
    } else {
        Err(WebError::TooShort)
    }
}

fn not_as_administrator() -> Result<(), WebError> {
    if is_elevated() {
        Err(WebError::Administrator)
    } else {
        Ok(())
    }
}

/// Takes no more than was agreed.
struct Limited<W> {
    to: W,
    left: u64,
}

impl<W: Write> Limited<W> {
    fn new(to: W, left: u64) -> Self {
        Limited { to, left }
    }

    fn take(&mut self, bytes: &[u8]) -> Result<(), WebError> {
        self.left = self
            .left
            .checked_sub(bytes.len() as u64)
            .ok_or(WebError::TooLong)?;
        Ok(self.to.write_all(bytes)?)
    }
}

/// Where a redirect leads: host, and path with its query. `None` if that is
/// not GitHub, or not a plain https address.
fn follow(location: &str) -> Option<(&str, &str)> {
    let rest = location.strip_prefix("https://")?;
    let (host, path) = rest.split_at(rest.find('/')?);
    let ours = host == HOST
        || host
            .strip_suffix(".githubusercontent.com")
            .is_some_and(|name| {
                !name.is_empty()
                    && name
                        .bytes()
                        .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
            });
    let plain = path.bytes().all(|b| b.is_ascii_graphic() && b != b'#');
    (ours && plain).then_some((host, path))
}

/// Fetches a file from github.com, going where it is sent.
fn get<W: Write>(
    path: &str,
    to: &mut Limited<W>,
    done: &AtomicU64,
    cancel: &CancelToken,
) -> Result<(), WebError> {
    let session = Session::open()?;
    let (mut host, mut path) = (HOST.to_string(), path.to_string());
    for _ in 0..=MAX_HOPS {
        if cancel.is_cancelled() {
            return Err(WebError::Cancelled);
        }
        let next = session.ask((&host, PORT), &path, to, done, cancel)?;
        let Some(location) = next else { return Ok(()) };
        let (h, p) = follow(&location).ok_or(WebError::WrongPlace)?;
        (host, path) = (h.into(), p.into());
    }
    Err(WebError::WrongPlace)
}

/// A handle of WinHTTP, closed on drop.
struct Web(*mut core::ffi::c_void);

impl Web {
    fn new(handle: *mut core::ffi::c_void) -> Result<Self, WebError> {
        if handle.is_null() {
            Err(last_error())
        } else {
            Ok(Web(handle))
        }
    }
}

impl Drop for Web {
    fn drop(&mut self) {
        // SAFETY: made by WinHTTP, closed once.
        unsafe { WinHttpCloseHandle(self.0) };
    }
}

// SAFETY: WinHTTP's handles may be used and closed from any thread.
unsafe impl Send for Web {}

struct Session(Web);

impl Session {
    fn open() -> Result<Self, WebError> {
        let name = wide(NAME);
        // SAFETY: `name` ends in NUL. The proxy is the one of Windows'
        // settings.
        let session = Web::new(unsafe {
            WinHttpOpen(
                name.as_ptr(),
                WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY,
                ptr::null(),
                ptr::null(),
                0,
            )
        })?;
        // Windows before 11 may not know TLS 1.3 and then refuses both.
        let newest = WINHTTP_FLAG_SECURE_PROTOCOL_TLS1_2 | WINHTTP_FLAG_SECURE_PROTOCOL_TLS1_3;
        set(&session, WINHTTP_OPTION_SECURE_PROTOCOLS, newest).or_else(|_| {
            let tls = WINHTTP_FLAG_SECURE_PROTOCOL_TLS1_2;
            set(&session, WINHTTP_OPTION_SECURE_PROTOCOLS, tls)
        })?;
        // SAFETY: the handle is open.
        check(unsafe {
            WinHttpSetTimeouts(session.0, CONNECT_MS, CONNECT_MS, SILENCE_MS, SILENCE_MS)
        })?;
        Ok(Session(session))
    }

    /// Asks for one address. Gives where to go instead, or writes what comes.
    fn ask<W: Write>(
        &self,
        (host, port): (&str, u16),
        path: &str,
        to: &mut Limited<W>,
        done: &AtomicU64,
        cancel: &CancelToken,
    ) -> Result<Option<String>, WebError> {
        let (host, path, verb) = (wide(host), wide(path), wide("GET"));
        // SAFETY: the texts end in NUL and outlive the calls.
        let connection = Web::new(unsafe { WinHttpConnect(self.0.0, host.as_ptr(), port, 0) })?;
        // SAFETY: as above. Without a list of types, anything is accepted.
        let request = Web::new(unsafe {
            WinHttpOpenRequest(
                connection.0,
                verb.as_ptr(),
                path.as_ptr(),
                ptr::null(),
                ptr::null(),
                ptr::null(),
                WINHTTP_FLAG_SECURE,
            )
        })?;
        // Redirects are followed by hand, to look at each address.
        let off =
            WINHTTP_DISABLE_REDIRECTS | WINHTTP_DISABLE_COOKIES | WINHTTP_DISABLE_AUTHENTICATION;
        set(&request, WINHTTP_OPTION_DISABLE_FEATURE, off)?;
        let handle = Request(request.0);
        // Closing the request is the only way to end a call that waits.
        let request = Mutex::new(Some(request));
        let ended = AtomicBool::new(false);
        std::thread::scope(|scope| {
            scope.spawn(|| {
                while !ended.load(Ordering::Acquire) {
                    if cancel.is_cancelled() {
                        drop(request.lock().map(|mut r| r.take()));
                        return;
                    }
                    std::thread::park_timeout(Duration::from_millis(50));
                }
            });
            let result = handle.answer(to, done);
            ended.store(true, Ordering::Release);
            match result {
                // A closed request ends with whatever error Windows likes.
                Err(_) if cancel.is_cancelled() => Err(WebError::Cancelled),
                result => result,
            }
        })
    }
}

/// A request that is open, unless another thread closed it. WinHTTP then
/// answers every call with an error.
struct Request(*mut core::ffi::c_void);

impl Request {
    fn answer<W: Write>(
        &self,
        to: &mut Limited<W>,
        done: &AtomicU64,
    ) -> Result<Option<String>, WebError> {
        // SAFETY: no further headers and nothing to send.
        check(unsafe { WinHttpSendRequest(self.0, ptr::null(), 0, ptr::null(), 0, 0, 0) })?;
        // SAFETY: the second argument is reserved.
        check(unsafe { WinHttpReceiveResponse(self.0, ptr::null_mut()) })?;
        match self.status()? {
            200 => self.body(to, done).map(|()| None),
            301 | 302 | 303 | 307 | 308 => self.location().map(Some),
            404 => Err(WebError::NotFound),
            other => Err(WebError::Status(other)),
        }
    }

    fn status(&self) -> Result<u32, WebError> {
        let (mut status, mut size) = (0u32, 4u32);
        // SAFETY: `status` has room for the four bytes stated.
        check(unsafe {
            WinHttpQueryHeaders(
                self.0,
                WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER,
                ptr::null(),
                (&raw mut status).cast(),
                &mut size,
                ptr::null_mut(),
            )
        })?;
        Ok(status)
    }

    fn location(&self) -> Result<String, WebError> {
        // GitHub's have about 900 characters.
        let mut text = vec![0u16; 8 * 1024];
        let mut size = size_of_val(text.as_slice()) as u32;
        // SAFETY: `text` is writable for `size` bytes.
        check(unsafe {
            WinHttpQueryHeaders(
                self.0,
                WINHTTP_QUERY_LOCATION,
                ptr::null(),
                text.as_mut_ptr().cast(),
                &mut size,
                ptr::null_mut(),
            )
        })
        .map_err(|_| WebError::WrongPlace)?;
        let text = &text[..size as usize / 2];
        String::from_utf16(text).map_err(|_| WebError::WrongPlace)
    }

    fn body<W: Write>(&self, to: &mut Limited<W>, done: &AtomicU64) -> Result<(), WebError> {
        let mut buffer = vec![0u8; 64 * 1024];
        loop {
            let mut got = 0;
            // SAFETY: `buffer` is writable for its length.
            check(unsafe {
                WinHttpReadData(
                    self.0,
                    buffer.as_mut_ptr().cast(),
                    buffer.len() as u32,
                    &mut got,
                )
            })?;
            if got == 0 {
                return Ok(());
            }
            to.take(&buffer[..got as usize])?;
            done.fetch_add(u64::from(got), Ordering::Relaxed);
        }
    }
}

fn set(handle: &Web, option: u32, value: u32) -> Result<(), WebError> {
    // SAFETY: both options that are set here take a number of four bytes.
    check(unsafe { WinHttpSetOption(handle.0, option, (&raw const value).cast(), 4) })
}

fn check(ok: windows_sys::core::BOOL) -> Result<(), WebError> {
    if ok == 0 { Err(last_error()) } else { Ok(()) }
}

fn last_error() -> WebError {
    let e = io::Error::last_os_error();
    match e.raw_os_error().map(|code| code as u32) {
        Some(
            ERROR_WINHTTP_NAME_NOT_RESOLVED
            | ERROR_WINHTTP_CANNOT_CONNECT
            | ERROR_WINHTTP_CONNECTION_ERROR,
        ) => WebError::NoConnection,
        Some(ERROR_WINHTTP_SECURE_FAILURE | ERROR_WINHTTP_SECURE_FAILURE_PROXY) => {
            WebError::NotTrusted
        }
        Some(ERROR_WINHTTP_TIMEOUT) => WebError::TimedOut,
        _ => WebError::Io(e),
    }
}

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain([0]).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_githubs_names_are_followed() {
        let there = "https://release-assets.githubusercontent.com/a/b?sig=%2F&x=1";
        let expected = ("release-assets.githubusercontent.com", "/a/b?sig=%2F&x=1");
        assert_eq!(follow(there), Some(expected));
        assert_eq!(follow("https://github.com/x"), Some(("github.com", "/x")));
        for bad in [
            "",
            "/x",
            "https://github.com",
            "http://github.com/x",
            "HTTPS://github.com/x",
            "https://github.com.example.org/x",
            "https://example.org/github.com/",
            "https://evilgithubusercontent.com/x",
            "https://.githubusercontent.com/x",
            "https://a.b.githubusercontent.com/x",
            "https://github.com:444/x",
            "https://me@github.com/x",
            "https://example.org\\.githubusercontent.com/x",
            "https://example.org?.githubusercontent.com/x",
            "https://github.com/x y",
            "https://github.com/x\r\nHost: y",
            "https://github.com/x#y",
        ] {
            assert_eq!(follow(bad), None, "{bad:?}");
        }
    }

    #[test]
    fn more_than_announced_stops() {
        let mut to = Limited::new(Vec::new(), 5);
        to.take(b"abc").unwrap();
        to.take(b"de").unwrap();
        to.take(b"").unwrap();
        assert!(matches!(to.take(b"f"), Err(WebError::TooLong)));
        assert_eq!(to.to, b"abcde");
    }

    #[test]
    fn cancelled_before_it_starts_connects_to_nothing() {
        let cancel = CancelToken::default();
        cancel.cancel();
        let mut to = Limited::new(Vec::new(), 1);
        let result = get("/x", &mut to, &AtomicU64::new(0), &cancel);
        assert!(matches!(result, Err(WebError::Cancelled)), "{result:?}");
    }

    /// The server is this test. It takes the connection and never answers.
    #[test]
    fn stops_while_it_waits_for_the_server() {
        let server = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let address = server.local_addr().unwrap();
        let cancel = CancelToken::default();
        let stop = cancel.clone();
        let silent = std::thread::spawn(move || {
            let connection = server.accept().unwrap();
            stop.cancel();
            connection
        });
        let start = std::time::Instant::now();
        let mut to = Limited::new(Vec::new(), 1000);
        let result = Session::open().unwrap().ask(
            ("127.0.0.1", address.port()),
            "/x",
            &mut to,
            &AtomicU64::new(0),
            &cancel,
        );
        let took = start.elapsed();
        // Ends the server, should nobody have come.
        let _ = std::net::TcpStream::connect(address);
        silent.join().unwrap();
        assert!(matches!(result, Err(WebError::Cancelled)), "{result:?}");
        // Without being stopped it would wait for 30 seconds.
        assert!(took < Duration::from_secs(10), "{took:?}");
    }

    /// Needs the internet, so it runs only when asked for: in the `fixtures`
    /// job. 0.6.0 stays as it is, and has no `update.txt`.
    #[test]
    #[ignore = "connects to github.com"]
    fn fetches_a_small_file_from_a_real_release() {
        let ask = |file: &str, most, cancel: &CancelToken| {
            let mut to = Limited::new(Vec::new(), most);
            let done = AtomicU64::new(0);
            let path = format!("{RELEASES}/download/v0.6.0/{file}");
            get(&path, &mut to, &done, cancel).map(|()| {
                assert_eq!(done.into_inner(), to.to.len() as u64);
                String::from_utf8(to.to).unwrap()
            })
        };
        let go = CancelToken::default();
        let sums = ask("SHA256SUMS", 1000, &go).unwrap();
        assert!(sums.ends_with("  space-hunter-x64.exe\n"), "{sums}");
        assert!(matches!(
            ask("SHA256SUMS", 100, &go),
            Err(WebError::TooLong)
        ));
        assert!(matches!(
            ask("update.txt", 100, &go),
            Err(WebError::NotFound)
        ));
    }
}
