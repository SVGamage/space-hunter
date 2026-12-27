//! What a release says about itself: the file `update.txt` (R157).

use super::version::Version;

/// How long `update.txt` may be, signature included.
pub const MAX_NOTICE: usize = 128 * 1024;

const FIRST_LINE: &str = "space-hunter-update 1";
const MAX_FILE: u64 = 100_000_000;

/// A processor type that releases have a file for.
#[derive(Copy, Clone, Debug, Eq, PartialEq)]
pub enum Machine {
    X64,
    Arm64,
}

impl Machine {
    /// What this app was built for, also where Windows translates it (R161).
    pub const fn of_this_app() -> Self {
        if cfg!(target_arch = "aarch64") {
            Machine::Arm64
        } else {
            Machine::X64
        }
    }

    /// The name of its file in every release (R46).
    pub const fn file(self) -> &'static str {
        match self {
            Machine::X64 => "space-hunter-x64.exe",
            Machine::Arm64 => "space-hunter-arm64.exe",
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Notice {
    pub version: Version,
    /// Such as `2026-12-30`.
    pub date: String,
    pub files: Vec<Offered>,
    /// What is new, as plain text.
    pub notes: String,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Offered {
    pub machine: Machine,
    pub size: u64,
    pub sha256: [u8; 32],
}

#[derive(Debug, Eq, PartialEq)]
pub enum NoticeError {
    TooLong,
    /// There is no signature, or not one of the kind the app knows.
    NotSigned,
    /// The signature is by another key, or for another text.
    WrongSignature,
    /// Rightly signed, but this version can't read it.
    Unreadable,
}

impl std::fmt::Display for NoticeError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::TooLong => "the notice is too long",
            Self::NotSigned => "the notice is not signed",
            Self::WrongSignature => "the signature is wrong",
            Self::Unreadable => "the notice can't be read",
        })
    }
}

impl std::error::Error for NoticeError {}

/// Reads `update.txt`. Nothing in it is looked at before the signature is
/// right and by one of `keys`.
#[cfg(windows)]
pub fn read(file: &[u8], keys: &[&str]) -> Result<Notice, NoticeError> {
    use super::cng::{is_signed, sha256, sha512};
    use super::keys::point;
    use super::signature::{parse, signed_bytes, split};

    if file.len() > MAX_NOTICE {
        return Err(NoticeError::TooLong);
    }
    let (text, lines) = split(file).ok_or(NoticeError::NotSigned)?;
    let signature = parse(lines).ok_or(NoticeError::NotSigned)?;
    let known = keys.iter().any(|k| point(k) == Some(signature.key));
    let hash = sha512(text).and_then(|h| sha256(&signed_bytes(&h)));
    let right = hash.is_ok_and(|h| is_signed(&h, &signature.numbers, &signature.key));
    if !known || !right {
        return Err(NoticeError::WrongSignature);
    }
    parse_text(text).ok_or(NoticeError::Unreadable)
}

/// Reads the text that was signed.
pub(super) fn parse_text(text: &[u8]) -> Option<Notice> {
    let text = std::str::from_utf8(text).ok()?;
    let mut rest = text;
    let mut line = || {
        let (line, after) = rest.split_once('\n')?;
        rest = after;
        Some(line)
    };
    if line()? != FIRST_LINE {
        return None;
    }
    let version = Version::parse(line()?.strip_prefix("version ")?)?;
    let date = line()?.strip_prefix("date ")?;
    let mut files: Vec<Offered> = Vec::new();
    loop {
        match line()? {
            "notes" => break,
            file => {
                let file = offered(file.strip_prefix("file ")?)?;
                if files.iter().any(|f| f.machine == file.machine) {
                    return None;
                }
                files.push(file);
            }
        }
    }
    let notice = Notice {
        version,
        date: is_date(date).then(|| date.into())?,
        files,
        notes: plain(rest),
    };
    Some(notice)
}

/// Name, size and SHA-256, with one space between.
fn offered(line: &str) -> Option<Offered> {
    let mut words = line.split(' ');
    let (name, size, hash) = (words.next()?, words.next()?, words.next()?);
    if words.next().is_some() || !size.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let machine = [Machine::X64, Machine::Arm64]
        .into_iter()
        .find(|m| m.file() == name)?;
    let size = size.parse().ok().filter(|s| (1..=MAX_FILE).contains(s))?;
    let digit = |b: u8| match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        _ => None,
    };
    let hash: &[u8; 64] = hash.as_bytes().try_into().ok()?;
    let mut sha256 = [0; 32];
    for (out, pair) in sha256.iter_mut().zip(hash.chunks_exact(2)) {
        *out = digit(pair[0])? << 4 | digit(pair[1])?;
    }
    Some(Offered {
        machine,
        size,
        sha256,
    })
}

fn is_date(text: &str) -> bool {
    text.len() == 10
        && text.bytes().enumerate().all(|(i, b)| match i {
            4 | 7 => b == b'-',
            _ => b.is_ascii_digit(),
        })
}

/// Without anything that changes how the text around it looks.
fn plain(text: &str) -> String {
    let turns = |c: char| matches!(c, '\u{61c}' | '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}');
    let keep = |c: &char| *c == '\n' || !(c.is_control() || turns(*c));
    text.trim().chars().filter(keep).collect()
}

impl Notice {
    /// The text to sign. `None` if this version of the app couldn't read it
    /// back as it is.
    pub fn text(&self) -> Option<String> {
        let mut text = format!(
            "{FIRST_LINE}\nversion {}\ndate {}\n",
            self.version, self.date
        );
        for f in &self.files {
            let hash: String = f.sha256.iter().map(|b| format!("{b:02x}")).collect();
            text += &format!("file {} {} {hash}\n", f.machine.file(), f.size);
        }
        text += &format!("notes\n{}\n", self.notes);
        (parse_text(text.as_bytes()).as_ref() == Some(self)).then_some(text)
    }

    /// The file for `machine`, if this is a newer version than `than`.
    pub fn newer(&self, than: &Version, machine: Machine) -> Option<&Offered> {
        let file = self.files.iter().find(|f| f.machine == machine);
        file.filter(|_| self.version > *than)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn notice() -> Notice {
        let file = |machine, size, byte| Offered {
            machine,
            size,
            sha256: [byte; 32],
        };
        Notice {
            version: Version::parse("0.8.0").unwrap(),
            date: "2027-01-15".into(),
            files: vec![
                file(Machine::Arm64, 16_856_576, 0xa1),
                file(Machine::X64, 19_373_056, 0x0b),
            ],
            notes: "New:\n\n- *Duplicates*: \u{fc}ber alles \u{65e5}\u{672c}.".into(),
        }
    }

    #[test]
    fn what_is_written_is_read() {
        let text = notice().text().unwrap();
        assert!(text.starts_with("space-hunter-update 1\nversion 0.8.0\ndate 2027-01-15\nfile "));
        assert_eq!(parse_text(text.as_bytes()), Some(notice()));
        // It would come back changed.
        let mut odd = notice();
        odd.notes.push('\u{202e}');
        assert_eq!(odd.text(), None);
    }

    #[test]
    fn anything_unexpected_is_refused() {
        let text = notice().text().unwrap();
        let x64 = text.lines().nth(4).unwrap();
        for (old, new) in [
            ("update 1", "update 2"),
            ("version 0.8.0", "version 0.8"),
            ("version 0.8.0\n", ""),
            ("2027-01-15", "15/01/2027"),
            ("19373056", "0"),
            ("19373056", "100000001"),
            ("19373056", "+9373056"),
            ("19373056", "99999999999999999999999"),
            ("space-hunter-x64.exe", "..\\x.exe"),
            ("space-hunter-x64.exe", "space-hunter-arm64.exe"),
            ("0b0b", "0B0b"),
            ("0b0b", "0b0"),
            ("notes\n", "command x\nnotes\n"),
            ("\n", "\r\n"),
            (x64, &format!("{x64} more")),
        ] {
            let changed = text.replacen(old, new, if old == "\n" { usize::MAX } else { 1 });
            assert_ne!(changed, text);
            assert_eq!(parse_text(changed.as_bytes()), None, "{old} -> {new}");
        }
        let start = text.find("notes\n").unwrap() + 6;
        for end in 0..start {
            assert_eq!(parse_text(&text.as_bytes()[..end]), None, "{end}");
        }
    }

    #[test]
    fn notes_have_no_control_characters() {
        let odd = "\n a\tb\r\n\u{1b}[31mc\0 \u{202e}d\u{2066}e\u{200f} \n";
        assert_eq!(plain(odd), "ab\n[31mc de");
    }

    #[test]
    fn only_a_higher_version_is_offered() {
        let offers = |than: &str| {
            let than = Version::parse(than).unwrap();
            notice().newer(&than, Machine::X64).is_some()
        };
        assert!(offers("0.7.9") && offers("0.8.0-rc.1"));
        assert!(!offers("0.8.0") && !offers("0.8.1") && !offers("0.10.0"));
    }

    #[test]
    fn each_machine_gets_its_own_file() {
        let than = Version::parse("0.7.0").unwrap();
        for machine in [Machine::X64, Machine::Arm64] {
            assert_eq!(notice().newer(&than, machine).unwrap().machine, machine);
        }
        let mut one = notice();
        one.files.pop();
        assert_eq!(one.newer(&than, Machine::X64), None);
    }

    #[cfg(windows)]
    mod signed {
        use super::super::*;

        // Signed once with keys whose private halves were thrown away.
        const GOOD: &[u8] = include_bytes!("../../tests/golden/update/good.txt");
        /// By the second key.
        const SPARE: &[u8] = include_bytes!("../../tests/golden/update/spare.txt");
        /// One of its two numbers is shorter than 32 bytes.
        const SHORT: &[u8] = include_bytes!("../../tests/golden/update/short.txt");
        /// Signed as if it were a commit.
        const OTHER_USE: &[u8] = include_bytes!("../../tests/golden/update/other-use.txt");
        const KEYS: &str = include_str!("../../tests/golden/update/keys.pub");

        fn keys() -> Vec<&'static str> {
            KEYS.lines().collect()
        }

        #[test]
        fn a_signed_notice_is_read() {
            let notice = read(GOOD, &keys()).unwrap();
            assert_eq!(notice.version.to_string(), "0.8.0");
            assert_eq!(notice.files.len(), 2);
            assert_eq!(notice.notes, "New:\n\n- Something.");
        }

        #[test]
        fn the_spare_key_works() {
            assert!(read(SPARE, &keys()).is_ok());
            assert!(read(SPARE, &keys()[1..]).is_ok());
        }

        #[test]
        fn a_short_number_works() {
            assert!(read(SHORT, &keys()).is_ok());
        }

        #[test]
        fn another_key_is_refused() {
            let wrong = Err(NoticeError::WrongSignature);
            assert_eq!(read(SPARE, &keys()[..1]), wrong);
            assert_eq!(read(GOOD, &keys()[1..]), wrong);
            assert_eq!(read(GOOD, &[]), wrong);
        }

        #[test]
        fn a_signature_for_something_else_is_refused() {
            assert_eq!(read(OTHER_USE, &keys()), Err(NoticeError::NotSigned));
            // A right signature under another text.
            let at = |f: &[u8]| f.windows(5).position(|w| w == b"-----").unwrap();
            let mixed = [&GOOD[..at(GOOD)], &SHORT[at(SHORT)..]].concat();
            assert_eq!(read(&mixed, &keys()), Err(NoticeError::WrongSignature));
        }

        #[test]
        fn one_changed_byte_is_refused() {
            for i in 0..GOOD.len() {
                for bit in [1, 0x20, 0x80] {
                    let mut changed = GOOD.to_vec();
                    changed[i] ^= bit;
                    assert!(read(&changed, &keys()).is_err(), "byte {i}, bit {bit}");
                }
            }
        }

        #[test]
        fn cut_off_or_longer_it_is_refused() {
            for end in 0..GOOD.len() {
                assert!(read(&GOOD[..end], &keys()).is_err(), "{end}");
                assert!(end == 0 || read(&GOOD[end..], &keys()).is_err(), "{end}");
            }
            assert!(read(&[GOOD, b"\n"].concat(), &keys()).is_err());
            let long = vec![b'a'; MAX_NOTICE + 1];
            assert_eq!(read(&long, &keys()), Err(NoticeError::TooLong));
        }

        #[test]
        fn random_bytes_never_panic() {
            let mut x = 1u64;
            let mut random = || {
                x ^= x << 13;
                x ^= x >> 7;
                x ^= x << 17;
                x as usize
            };
            for _ in 0..5_000 {
                let mut file = GOOD.to_vec();
                for _ in 0..1 + random() % 8 {
                    let at = random() % file.len();
                    match random() % 3 {
                        0 => file[at] = random() as u8,
                        1 => drop(file.drain(at..(at + random() % 40).min(file.len()))),
                        _ => file.insert(at, random() as u8),
                    }
                }
                assert!(file == GOOD || read(&file, &keys()).is_err());
            }
        }
    }
}
