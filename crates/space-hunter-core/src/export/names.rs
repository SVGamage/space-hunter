//! Names of files as text that keeps to its place.

use std::fmt::Write;

use crate::view::format::is_layout;

/// Adds a name or a path. Control characters, line ends, marks that turn the
/// direction of text around and unpaired surrogates are written as
/// `\u{202e}`. Unlike on screen they stay apart, so that no two names become
/// the same.
pub(crate) fn push_name(name: &[u16], out: &mut String) {
    for c in char::decode_utf16(name.iter().copied()) {
        let code = match c {
            Ok(c) if c.is_control() || is_layout(c) => u32::from(c),
            Ok(c) => {
                out.push(c);
                continue;
            }
            Err(e) => e.unpaired_surrogate().into(),
        };
        // Writing to a String can't fail.
        let _ = write!(out, "\\u{{{code:x}}}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::view::testing::u;

    fn named(name: &[u16]) -> String {
        let mut out = String::new();
        push_name(name, &mut out);
        out
    }

    #[test]
    fn different_names_stay_different() {
        let mut lone = u("a");
        lone.push(0xD800);
        let names = [
            u("a"),
            u("a\t"),
            u("a\n"),
            u("a\r"),
            u("a\0"),
            u("a\u{202e}"),
            u("a\u{200f}"),
            u("a\u{2028}"),
            u("a\u{85}"),
            lone,
            u("a\u{fffd}"),
            u("a\u{1f600}"),
        ];
        let written: std::collections::HashSet<String> = names.iter().map(|n| named(n)).collect();
        assert_eq!(written.len(), names.len(), "{written:?}");
        assert!(written.contains(r"a\u{202e}") && written.contains(r"a\u{d800}"));
        assert!(written.iter().all(|w| !w.contains(char::is_control)));
        assert!(written.contains("a\u{1f600}"));
    }
}
