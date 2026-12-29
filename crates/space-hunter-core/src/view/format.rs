//! Numbers, dates and names as text.

use std::char::DecodeUtf16Error;
use std::ops::Range;

use crate::cleanup::format_timestamp;

/// `1.2 GiB`, `812 B`. Rounded down, like Explorer, so a size never shows
/// as more than it is.
pub fn size(bytes: u64) -> String {
    const UNITS: [&str; 6] = ["KiB", "MiB", "GiB", "TiB", "PiB", "EiB"];
    if bytes < 1024 {
        return format!("{bytes} B");
    }
    let unit = (bytes.ilog2() / 10) as usize;
    let tenths = (u128::from(bytes) * 10) >> (10 * unit);
    format!("{}.{} {}", tenths / 10, tenths % 10, UNITS[unit - 1])
}

/// `+1.2 GiB`, `−340.0 MiB`, `0 B`.
pub fn change(bytes: i64) -> String {
    let sign = match bytes {
        0 => "",
        1.. => "+",
        // A real minus, as wide as the plus.
        _ => "\u{2212}",
    };
    format!("{sign}{}", size(bytes.unsigned_abs()))
}

/// `1,234,567`.
pub fn count(n: u64) -> String {
    let digits = n.to_string();
    let mut out = String::with_capacity(digits.len() + digits.len() / 3);
    for (i, d) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i) % 3 == 0 {
            out.push(',');
        }
        out.push(d);
    }
    out
}

/// `12.3%`, rounded down; `<0.1%` for a little; empty when `whole` is 0.
pub fn percent(part: u64, whole: u64) -> String {
    if whole == 0 {
        return String::new();
    }
    match u128::from(part) * 1000 / u128::from(whole) {
        0 if part > 0 => "<0.1%".into(),
        tenths => format!("{}.{}%", tenths / 10, tenths % 10),
    }
}

/// A FILETIME as `2026-12-23 14:05`, `utc_offset_minutes` east of UTC;
/// empty when there is none.
pub fn date(filetime: i64, utc_offset_minutes: i32) -> String {
    const TICKS_PER_MINUTE: i64 = 60 * 10_000_000;
    if filetime <= 0 {
        return String::new();
    }
    let local = filetime.saturating_add(i64::from(utc_offset_minutes) * TICKS_PER_MINUTE);
    // `2026-12-23T14:05:59Z`, but the year may have five digits.
    let text = format_timestamp(local);
    text[..text.len() - 4].replace('T', " ")
}

/// A file name that is safe to show: what would break the line or turn the
/// text around (`exe.txt` that is really `txt.exe`) becomes `␦`.
pub fn display_name(name: &[u16]) -> String {
    char::decode_utf16(name.iter().copied())
        .map(display_char)
        .collect()
}

fn display_char(c: Result<char, DecodeUtf16Error>) -> char {
    match c {
        Ok(c) if c.is_control() || is_layout(c) => '␦',
        Ok(c) => c,
        Err(_) => char::REPLACEMENT_CHARACTER,
    }
}

/// The same, with the bytes of it that stand for the `marks`, which are units
/// of the name. What is one character to the reader is marked as a whole.
pub fn display_marked(name: &[u16], marks: &[Range<usize>]) -> (String, Vec<Range<usize>>) {
    let mut shown = String::with_capacity(name.len());
    // The bytes of each character, and whether it is marked.
    let mut parts: Vec<(Range<usize>, bool)> = Vec::new();
    let (mut at, mut joined) = (0, false);
    for c in char::decode_utf16(name.iter().copied()) {
        let units = at..at + c.as_ref().map_or(1, |c| c.len_utf16());
        at = units.end;
        let is_in = |m: &Range<usize>| m.start < units.end && units.start < m.end;
        let marked = marks.iter().any(is_in);
        let c = display_char(c);
        let start = shown.len();
        shown.push(c);
        match parts.last_mut() {
            Some(last) if joined || belongs_to_last(c) => {
                last.0.end = shown.len();
                last.1 |= marked;
            }
            _ => parts.push((start..shown.len(), marked)),
        }
        joined = c == ZERO_WIDTH_JOINER;
    }
    let mut bytes: Vec<Range<usize>> = Vec::new();
    for (part, _) in parts.into_iter().filter(|p| p.1) {
        match bytes.last_mut() {
            Some(last) if last.end == part.start => last.end = part.end,
            _ => bytes.push(part),
        }
    }
    (shown, bytes)
}

const ZERO_WIDTH_JOINER: char = '\u{200D}';

/// Accents, the look of a sign and the skin of an emoji: they are drawn on
/// what is before them.
fn belongs_to_last(c: char) -> bool {
    matches!(
        c,
        ZERO_WIDTH_JOINER
            | '\u{300}'..='\u{36F}'
            | '\u{1AB0}'..='\u{1AFF}'
            | '\u{1DC0}'..='\u{1DFF}'
            | '\u{20D0}'..='\u{20FF}'
            | '\u{3099}'..='\u{309A}'
            | '\u{FE00}'..='\u{FE0F}'
            | '\u{FE20}'..='\u{FE2F}'
            | '\u{1F3FB}'..='\u{1F3FF}'
    )
}

/// Line separators, and the marks that set the direction of text.
pub(crate) fn is_layout(c: char) -> bool {
    matches!(
        c,
        '\u{61C}' | '\u{200E}' | '\u{200F}' | '\u{2028}'..='\u{202E}' | '\u{2066}'..='\u{2069}'
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::view::testing::u;

    #[test]
    fn change_has_a_sign() {
        assert_eq!(change(0), "0 B");
        assert_eq!(change(1), "+1 B");
        assert_eq!(change(1_288_490_189), "+1.2 GiB");
        assert_eq!(change(-(340 << 20)), "\u{2212}340.0 MiB");
        assert_eq!(change(i64::MIN), "\u{2212}8.0 EiB");
    }

    #[test]
    fn sizes_round_like_explorer_never_up_a_unit() {
        for (bytes, text) in [
            (0, "0 B"),
            (812, "812 B"),
            (1023, "1023 B"),
            (1024, "1.0 KiB"),
            (1_048_570, "1023.9 KiB"),
            (1 << 20, "1.0 MiB"),
            (1_300_000_000, "1.2 GiB"),
            ((1 << 40) - 1, "1023.9 GiB"),
            (u64::MAX, "15.9 EiB"),
        ] {
            assert_eq!(size(bytes), text, "{bytes}");
        }
    }

    #[test]
    fn counts_have_separators() {
        for (n, text) in [
            (0, "0"),
            (999, "999"),
            (1000, "1,000"),
            (123_456, "123,456"),
            (1_234_567, "1,234,567"),
        ] {
            assert_eq!(count(n), text);
        }
    }

    #[test]
    fn percent_edges() {
        for (part, whole, text) in [
            (0, 0, ""),
            (5, 0, ""),
            (0, 5, "0.0%"),
            (1, 1_000_000, "<0.1%"),
            (123, 1000, "12.3%"),
            (9999, 10_000, "99.9%"),
            (u64::MAX, u64::MAX, "100.0%"),
        ] {
            assert_eq!(percent(part, whole), text, "{part} of {whole}");
        }
    }

    #[test]
    fn dates_use_the_offset() {
        // 2026-12-23T23:45:10Z
        let t = (1_798_069_510 + 11_644_473_600) * 10_000_000;
        assert_eq!(date(t, 0), "2026-12-23 23:45");
        assert_eq!(date(t, 330), "2026-12-24 05:15");
        assert_eq!(date(t, -1440), "2026-12-22 23:45");
        assert_eq!(date(0, 330), "");
        assert!(!date(i64::MAX, 840).is_empty());
    }

    #[test]
    fn display_name_shows_control_characters() {
        assert_eq!(display_name(&u("a\nb\u{7f}\u{85}")), "a␦b␦␦");
        // Shows as "photo_exe.jpg" where the override is obeyed.
        assert_eq!(display_name(&u("photo_\u{202E}gpj.exe")), "photo_␦gpj.exe");
        for c in "\u{200E}\u{200F}\u{61C}\u{2028}\u{202A}\u{2066}\u{2069}".chars() {
            assert_eq!(display_name(&u(&c.to_string())), "␦", "{c:?}");
        }
        assert_eq!(display_name(&[0x61, 0xD800, 0x62]), "a\u{FFFD}b");
    }

    #[test]
    fn marks_never_cut_a_character() {
        let marked = |name: &[u16], from: usize, to: usize| {
            let (shown, marks) = display_marked(name, std::slice::from_ref(&(from..to)));
            assert_eq!(shown, display_name(name));
            let of = |m: &Range<usize>| shown[m.clone()].to_string();
            marks.iter().map(of).collect::<Vec<_>>()
        };
        assert_eq!(marked(&u("GRÖßE.txt"), 2, 4), ["Öß"]);
        assert!(marked(&u("abc"), 1, 1).is_empty());
        // Half of a pair, an accent or the letter below it, part of an emoji.
        assert_eq!(marked(&u("a\u{1F600}b"), 2, 3), ["\u{1F600}"]);
        assert_eq!(marked(&u("e\u{301}a"), 0, 1), ["e\u{301}"]);
        assert_eq!(marked(&u("e\u{301}a"), 1, 2), ["e\u{301}"]);
        assert_eq!(marked(&u("👩\u{200D}💻.txt"), 3, 4), ["👩\u{200D}💻"]);
        // What is shown has another length than what is there.
        assert_eq!(marked(&u("a\nb"), 1, 3), ["␦b"]);
        assert_eq!(marked(&[0x61, 0xD800, 0x62], 1, 2), ["\u{FFFD}"]);
        let two = display_marked(&u("a.b.c"), &[1..2, 3..4]);
        assert_eq!(two.1, [1..2, 3..4]);
    }

    #[test]
    fn display_name_keeps_normal_right_to_left_names() {
        for name in ["תמונות", "ملفات", "写真.jpg", "👩\u{200D}💻.txt"] {
            assert_eq!(display_name(&u(name)), name);
        }
    }
}
