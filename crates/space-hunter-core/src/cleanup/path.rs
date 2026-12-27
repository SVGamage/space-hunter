//! Path handling for cleanup: case folding, segments and normalization.
//!
//! All paths are UTF-16 and absolute, in the `C:\a\b` form the [`Tree`]
//! uses; a Volume root is just `C:`. Nothing here touches the OS.
//!
//! [`Tree`]: crate::tree::Tree

use std::fmt;

const BACKSLASH: u16 = b'\\' as u16;
const SLASH: u16 = b'/' as u16;
const COLON: u16 = b':' as u16;
const DOT: u16 = b'.' as u16;

/// The shell's path limit in UTF-16 units, terminating NUL included.
pub const MAX_PATH: usize = 260;

/// Why a path could not be normalized.
#[derive(Debug, Eq, PartialEq)]
pub enum PathError {
    /// No drive letter, or a drive-relative path such as `C:foo`.
    Relative,
    /// A UNC, device or other path that is not `X:\…`.
    Unsupported,
    /// `..` would climb above the drive root.
    AboveRoot,
}

impl fmt::Display for PathError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Relative => "path is not absolute",
            Self::Unsupported => "UNC and device paths are not supported",
            Self::AboveRoot => "`..` climbs above the drive root",
        })
    }
}

impl std::error::Error for PathError {}

/// Case-folds one UTF-16 unit: its uppercase mapping when that is a single
/// BMP unit, else the unit unchanged (unpaired surrogates included).
pub fn fold(unit: u16) -> u16 {
    if unit < 0x80 {
        return u16::from((unit as u8).to_ascii_uppercase());
    }
    let Some(c) = char::from_u32(u32::from(unit)) else {
        return unit;
    };
    let mut up = c.to_uppercase();
    match (up.next(), up.next()) {
        (Some(u), None) => u16::try_from(u32::from(u)).unwrap_or(unit),
        _ => unit,
    }
}

/// Compares two names or paths unit by unit after [`fold`].
pub fn eq_ignore_case(a: &[u16], b: &[u16]) -> bool {
    a.len() == b.len() && a.iter().zip(b).all(|(&x, &y)| fold(x) == fold(y))
}

fn is_sep(unit: u16) -> bool {
    unit == BACKSLASH || unit == SLASH
}

/// Splits on `\` and `/`, skipping empty segments.
pub fn segments(path: &[u16]) -> impl Iterator<Item = &[u16]> + '_ {
    path.split(|&u| is_sep(u)).filter(|s| !s.is_empty())
}

/// Brings a path to the `C:\a\b` form: strips `\\?\`, turns `/` into `\`,
/// drops `.` and empty segments, resolves `..` (never above the drive),
/// upper-cases the drive letter and drops any trailing `\`. A drive root
/// becomes `C:`. Relative, UNC and device paths are rejected.
pub fn normalize(path: &[u16]) -> Result<Vec<u16>, PathError> {
    let verbatim: Vec<u16> = r"\\?\".encode_utf16().collect();
    let path = match path.strip_prefix(&verbatim[..]) {
        // `\\?\UNC\server\share`, `\\?\Volume{…}` and other non-drive forms.
        Some(rest) if !matches!(rest, [_, COLON, ..]) => return Err(PathError::Unsupported),
        Some(rest) => rest,
        None => path,
    };
    if path.len() >= 2 && is_sep(path[0]) && is_sep(path[1]) {
        return Err(PathError::Unsupported);
    }
    let drive = match path {
        [d, c, rest @ ..] if *c == COLON && (rest.is_empty() || is_sep(rest[0])) => {
            let d = *d;
            if !(d < 0x80 && (d as u8).is_ascii_alphabetic()) {
                return Err(PathError::Relative);
            }
            d
        }
        _ => return Err(PathError::Relative),
    };
    let mut kept: Vec<&[u16]> = Vec::new();
    for seg in segments(&path[2..]) {
        match seg {
            [DOT] => {}
            [DOT, DOT] => {
                if kept.pop().is_none() {
                    return Err(PathError::AboveRoot);
                }
            }
            _ => kept.push(seg),
        }
    }
    let mut out = Vec::with_capacity(path.len());
    out.push(fold(drive));
    out.push(COLON);
    for seg in kept {
        out.push(BACKSLASH);
        out.extend_from_slice(seg);
    }
    Ok(out)
}

/// True when `ancestor`'s segments are a prefix of `path`'s, compared
/// case-insensitively. A path is within itself.
pub fn is_within(path: &[u16], ancestor: &[u16]) -> bool {
    let mut p = segments(path);
    segments(ancestor).all(|a| p.next().is_some_and(|s| eq_ignore_case(s, a)))
}

/// Whether Win32 would re-parse this path component when the shell gets it
/// as a plain path: it ends in `.` or a space, or it is a reserved device
/// name (`CON`, `PRN`, `AUX`, `NUL`, `COM1`-`COM9`, `LPT1`-`LPT9`, their
/// superscript-digit forms too), with or without an extension.
pub fn is_unsafe_name(name: &[u16]) -> bool {
    let Some(&last) = name.last() else {
        return false;
    };
    if last == u16::from(b'.') || last == u16::from(b' ') {
        return true;
    }
    let stem_len = name
        .iter()
        .position(|&u| u == u16::from(b'.'))
        .unwrap_or(name.len());
    let stem = String::from_utf16_lossy(&name[..stem_len]);
    let stem: Vec<char> = stem
        .trim_end_matches(' ')
        .chars()
        .map(|c| c.to_ascii_uppercase())
        .collect();
    match stem.as_slice() {
        ['C', 'O', 'N'] | ['P', 'R', 'N'] | ['A', 'U', 'X'] | ['N', 'U', 'L'] => true,
        ['C', 'O', 'M', d] | ['L', 'P', 'T', d] => {
            matches!(d, '1'..='9' | '\u{b9}' | '\u{b2}' | '\u{b3}')
        }
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn u(s: &str) -> Vec<u16> {
        s.encode_utf16().collect()
    }

    #[test]
    fn normalize_strips_prefix_and_slashes() {
        assert_eq!(
            normalize(&u(r"\\?\c:/Users//a/./b\")),
            Ok(u(r"C:\Users\a\b"))
        );
        assert_eq!(normalize(&u(r"c:\")), Ok(u("C:")));
        assert_eq!(normalize(&u("C:")), Ok(u("C:")));
    }

    #[test]
    fn normalize_resolves_dotdot() {
        assert_eq!(normalize(&u(r"C:\a\..\Windows")), Ok(u(r"C:\Windows")));
        assert_eq!(normalize(&u(r"C:\..")), Err(PathError::AboveRoot));
        assert_eq!(normalize(&u(r"C:\a\..\..\b")), Err(PathError::AboveRoot));
    }

    #[test]
    fn normalize_rejects_relative_and_unc() {
        assert_eq!(normalize(&u(r"a\b")), Err(PathError::Relative));
        assert_eq!(normalize(&u("")), Err(PathError::Relative));
        assert_eq!(normalize(&u(r"\a")), Err(PathError::Relative));
        assert_eq!(normalize(&u("C:a")), Err(PathError::Relative));
        assert_eq!(normalize(&u(r"\\server\s")), Err(PathError::Unsupported));
        assert_eq!(normalize(&u(r"\\.\C:")), Err(PathError::Unsupported));
        assert_eq!(
            normalize(&u(r"\\?\UNC\server\s")),
            Err(PathError::Unsupported)
        );
    }

    #[test]
    fn fold_handles_non_ascii() {
        assert!(eq_ignore_case(&u("é"), &u("É")));
        assert!(eq_ignore_case(&u("Program Files"), &u("PROGRAM FILES")));
        assert!(!eq_ignore_case(&u("a"), &u("ab")));
        assert_eq!(fold(0xD800), 0xD800);
        assert_eq!(fold(0xDC00), 0xDC00);
        // `ß` upper-cases to two units, so it stays as it is.
        assert_eq!(fold(0xDF), 0xDF);
    }

    #[test]
    fn segments_skip_empties() {
        let p = u(r"C:\a//b\");
        let s: Vec<&[u16]> = segments(&p).collect();
        assert_eq!(s, vec![&u("C:")[..], &u("a")[..], &u("b")[..]]);
    }

    #[test]
    fn is_within_is_segment_wise() {
        assert!(!is_within(&u(r"C:\Windows2"), &u(r"C:\Windows")));
        assert!(is_within(&u(r"C:\windows\x"), &u(r"C:\Windows")));
        assert!(is_within(&u(r"C:\Windows"), &u(r"C:\Windows")));
        assert!(!is_within(&u(r"C:\"), &u(r"C:\Windows")));
    }

    #[test]
    fn unsafe_names_are_recognized() {
        for bad in [
            "a.",
            "a ",
            "CON",
            "con",
            "Prn.txt",
            "aux.tar.gz",
            "NUL",
            "nul .x",
            "COM1",
            "com9.txt",
            "LPT1",
            "lpt5.log",
            "COM\u{b9}",
            "LPT\u{b2}.x",
        ] {
            assert!(is_unsafe_name(&u(bad)), "{bad:?}");
        }
        for ok in [
            "a", "a.txt", ".git", "CONSOLE", "con1", "COM0", "COM10", "LPT", "nul_x", "xcon",
            "a.b c",
        ] {
            assert!(!is_unsafe_name(&u(ok)), "{ok:?}");
        }
    }
}
