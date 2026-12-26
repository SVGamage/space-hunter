//! Which of two versions is newer.

use std::cmp::Ordering;
use std::fmt;

/// A version such as `0.7.0` or `0.7.0-rc.1`, ordered as SemVer does.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Version {
    numbers: [u32; 3],
    /// What follows the `-`. Such a version comes before the one without.
    suffix: Vec<Part>,
}

/// Numbers come before words, which is the order of the variants.
#[derive(Clone, Debug, Eq, Ord, PartialEq, PartialOrd)]
enum Part {
    Number(u32),
    Word(String),
}

impl Version {
    /// `None` for anything that isn't written as [`fmt::Display`] writes it.
    /// The text becomes part of an address, so only letters, digits, dots
    /// and hyphens get through.
    pub fn parse(text: &str) -> Option<Self> {
        if text.len() > 40 {
            return None;
        }
        let (numbers, suffix) = match text.split_once('-') {
            Some((numbers, suffix)) => (numbers, Some(suffix)),
            None => (text, None),
        };
        let mut found = numbers.split('.').map(number);
        let numbers = [found.next()??, found.next()??, found.next()??];
        if found.next().is_some() {
            return None;
        }
        let part = |p: &str| {
            if p.is_empty() || !p.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-') {
                None
            } else if p.bytes().all(|b| b.is_ascii_digit()) {
                number(p).map(Part::Number)
            } else {
                Some(Part::Word(p.into()))
            }
        };
        let suffix = match suffix {
            Some(suffix) => suffix.split('.').map(part).collect::<Option<_>>()?,
            None => Vec::new(),
        };
        Some(Version { numbers, suffix })
    }
}

/// Without a sign or zeros in front.
fn number(text: &str) -> Option<u32> {
    let plain = text.bytes().all(|b| b.is_ascii_digit()) && (text == "0" || !text.starts_with('0'));
    plain.then(|| text.parse().ok()).flatten()
}

impl Ord for Version {
    fn cmp(&self, other: &Self) -> Ordering {
        let suffix = match (self.suffix.is_empty(), other.suffix.is_empty()) {
            (true, true) => Ordering::Equal,
            (true, false) => Ordering::Greater,
            (false, true) => Ordering::Less,
            (false, false) => self.suffix.cmp(&other.suffix),
        };
        self.numbers.cmp(&other.numbers).then(suffix)
    }
}

impl PartialOrd for Version {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl fmt::Display for Version {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let [major, minor, patch] = self.numbers;
        write!(f, "{major}.{minor}.{patch}")?;
        for (i, part) in self.suffix.iter().enumerate() {
            f.write_str(if i == 0 { "-" } else { "." })?;
            match part {
                Part::Number(n) => write!(f, "{n}")?,
                Part::Word(w) => f.write_str(w)?,
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions_are_in_order() {
        let sorted = [
            "0.6.0",
            "0.7.0-alpha",
            "0.7.0-alpha.1",
            "0.7.0-rc.1",
            "0.7.0-rc.2",
            "0.7.0-rc.10",
            "0.7.0",
            "0.7.1",
            "0.9.0",
            "0.10.0",
            "1.0.0-1",
            "1.0.0-a",
            "1.0.0",
        ];
        let read: Vec<Version> = sorted.iter().map(|v| Version::parse(v).unwrap()).collect();
        assert!(read.is_sorted_by(|a, b| a < b), "{read:?}");
        for (text, version) in sorted.iter().zip(&read) {
            assert_eq!(version.to_string(), *text);
        }
    }

    #[test]
    fn the_app_has_a_version_that_can_be_read() {
        assert!(Version::parse(env!("CARGO_PKG_VERSION")).is_some());
    }

    #[test]
    fn anything_else_is_no_version() {
        for bad in [
            "",
            "1",
            "1.2",
            "1.2.3.4",
            "v1.2.3",
            "1.2.3-",
            "1.2.3-a..b",
            "01.2.3",
            "1.2.3-01",
            "+1.2.3",
            "1.2.x",
            " 1.2.3",
            "1.2.3\n",
            "1.2.3+build",
            "1.2.3-a/../b",
            "1.2.3-ä",
            "4294967296.0.0",
            "1..3",
        ] {
            assert_eq!(Version::parse(bad), None, "{bad:?}");
        }
        assert_eq!(Version::parse(&format!("1.2.3-{}", "a".repeat(40))), None);
    }
}
