//! Reading Windows' raw settings, and size arithmetic.

use std::fmt;

use super::{PagefileEntry, PagefileSetting};

/// A line of the `PagingFiles` registry value that was not understood.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ParseError(pub String);

impl fmt::Display for ParseError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "unexpected pagefile setting `{}`", self.0)
    }
}

impl std::error::Error for ParseError {}

/// The `PagingFiles` registry value: `?:\pagefile.sys` for automatic, else
/// `path [initial maximum]` with sizes in MB. The sizes are read from the
/// right, as the path may contain spaces.
pub fn parse_paging_files(lines: &[String]) -> Result<PagefileSetting, ParseError> {
    let mut files = Vec::new();
    for line in lines.iter().map(|l| l.trim()).filter(|l| !l.is_empty()) {
        if line.starts_with(r"?:\") {
            return Ok(PagefileSetting::Automatic);
        }
        files.push(parse_line(line).ok_or_else(|| ParseError(line.to_string()))?);
    }
    Ok(PagefileSetting::Files(files))
}

fn parse_line(line: &str) -> Option<PagefileEntry> {
    let words: Vec<&str> = line.split(' ').collect();
    let number = |w: &str| w.parse::<u32>().ok();
    let last = words.last().and_then(|w| number(w));
    let (path, initial_mb, maximum_mb) = match last {
        None => (line.to_string(), 0, 0),
        Some(maximum) => {
            let initial = number(words.get(words.len().checked_sub(2)?)?)?;
            (words[..words.len() - 2].join(" "), initial, maximum)
        }
    };
    let path = path.trim().to_string();
    if !is_absolute(&path) || maximum_mb < initial_mb {
        return None;
    }
    Some(PagefileEntry {
        path,
        initial_mb,
        maximum_mb,
    })
}

fn is_absolute(path: &str) -> bool {
    let b = path.as_bytes();
    b.len() > 3 && b[0].is_ascii_alphabetic() && &b[1..3] == br":\"
}

/// `bytes` rounded up to a multiple of `step`.
pub fn round_up(bytes: u64, step: u64) -> u64 {
    bytes.div_ceil(step).saturating_mul(step)
}

/// `percent`% of `total`.
pub fn percent_of(total: u64, percent: u64) -> u64 {
    u64::try_from(u128::from(total) * u128::from(percent) / 100).unwrap_or(u64::MAX)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(lines: &[&str]) -> Result<PagefileSetting, ParseError> {
        parse_paging_files(&lines.iter().map(|s| s.to_string()).collect::<Vec<_>>())
    }

    fn entry(path: &str, initial_mb: u32, maximum_mb: u32) -> PagefileEntry {
        PagefileEntry {
            path: path.into(),
            initial_mb,
            maximum_mb,
        }
    }

    #[test]
    fn paging_files_automatic() {
        assert_eq!(parse(&[r"?:\pagefile.sys"]), Ok(PagefileSetting::Automatic));
    }

    #[test]
    fn paging_files_system_managed() {
        for line in [r"c:\pagefile.sys 0 0", r"c:\pagefile.sys"] {
            assert_eq!(
                parse(&[line]),
                Ok(PagefileSetting::Files(vec![entry(
                    r"c:\pagefile.sys",
                    0,
                    0
                )]))
            );
        }
    }

    #[test]
    fn paging_files_custom_and_two_volumes() {
        assert_eq!(
            parse(&[r"C:\pagefile.sys 1024 4096", r"D:\my files\p.sys 0 0"]),
            Ok(PagefileSetting::Files(vec![
                entry(r"C:\pagefile.sys", 1024, 4096),
                entry(r"D:\my files\p.sys", 0, 0),
            ]))
        );
    }

    #[test]
    fn paging_files_empty_is_none_configured() {
        assert_eq!(parse(&[]), Ok(PagefileSetting::Files(vec![])));
        assert_eq!(parse(&[""]), Ok(PagefileSetting::Files(vec![])));
    }

    #[test]
    fn paging_files_garbage_is_an_error() {
        for line in [
            r"C:\pagefile.sys 10",
            r"C:\pagefile.sys 9 5",
            "pagefile.sys 1 2",
            "5",
            "1 2",
        ] {
            assert_eq!(parse(&[line]), Err(ParseError(line.into())), "{line}");
        }
    }

    #[test]
    fn percent_of_does_not_overflow() {
        assert_eq!(percent_of(u64::MAX, 100), u64::MAX);
        assert_eq!(percent_of(1000, 3), 30);
        assert_eq!(round_up(1, 256), 256);
        assert_eq!(round_up(512, 256), 512);
    }
}
