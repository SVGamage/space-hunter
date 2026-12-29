//! Names against what was typed.

use std::ops::Range;

use crate::cleanup::path::fold;

/// More than this was not typed but pasted by mistake.
const MAX_UNITS: usize = 256;

const STAR: u16 = b'*' as u16;
const ANY_ONE: u16 = b'?' as u16;

/// What was typed, ready for comparing. Empty matches everything.
///
/// Every word has to match: one with `*` or `?` the whole name, any other
/// one a part of it, whatever the case.
#[derive(Clone, Default, Debug)]
pub struct Text {
    /// Folded.
    words: Vec<Vec<u16>>,
    /// Folded.
    patterns: Vec<Vec<u16>>,
}

impl Text {
    pub fn new(typed: &str) -> Self {
        let units: Vec<u16> = typed.encode_utf16().take(MAX_UNITS).collect();
        let space = |u: &u16| char::from_u32((*u).into()).is_some_and(char::is_whitespace);
        let mut text = Text::default();
        for word in units.split(space).filter(|w| !w.is_empty()) {
            let folded = word.iter().map(|&u| fold(u)).collect();
            if word.contains(&STAR) || word.contains(&ANY_ONE) {
                text.patterns.push(folded);
            } else {
                text.words.push(folded);
            }
        }
        text
    }

    pub fn is_empty(&self) -> bool {
        self.words.is_empty() && self.patterns.is_empty()
    }

    pub fn matches(&self, name: &[u16]) -> bool {
        self.words.iter().all(|w| contains(name, w))
            && self
                .patterns
                .iter()
                .all(|p| fits(name, p, &mut 0, |_, _| ()))
    }

    /// Which units of a name that matches were typed, in order and apart.
    /// What only a `*` or `?` stands for is not among them.
    pub fn marks(&self, name: &[u16]) -> Vec<Range<usize>> {
        let mut marked = vec![false; name.len()];
        for word in &self.words {
            let mut from = 0;
            while let Some(at) = position(&name[from..], word) {
                let start = from + at;
                from = start + word.len();
                marked[start..from].fill(true);
            }
        }
        for pattern in &self.patterns {
            // Whatever a `*` takes later, the last place of each unit counts.
            let mut places = vec![None; pattern.len()];
            if fits(name, pattern, &mut 0, |p, n| places[p] = Some(n)) {
                places.into_iter().flatten().for_each(|n| marked[n] = true);
            }
        }
        let mut marks: Vec<Range<usize>> = Vec::new();
        for i in (0..name.len()).filter(|&i| marked[i]) {
            match marks.last_mut() {
                Some(last) if last.end == i => last.end += 1,
                _ => marks.push(i..i + 1),
            }
        }
        marks
    }
}

/// Whether `word`, which is folded and not empty, is somewhere in `name`.
fn contains(name: &[u16], word: &[u16]) -> bool {
    position(name, word).is_some()
}

/// Where it is there first.
fn position(name: &[u16], word: &[u16]) -> Option<usize> {
    let (first, rest) = (word[0], &word[1..]);
    let last_start = name.len().checked_sub(word.len())?;
    (0..=last_start).find(|&i| {
        fold(name[i]) == first && name[i + 1..].iter().zip(rest).all(|(&n, &w)| fold(n) == w)
    })
}

/// How many units the character at the start of `name` has.
fn char_len(name: &[u16]) -> usize {
    match name {
        [0xD800..=0xDBFF, 0xDC00..=0xDFFF, ..] => 2,
        _ => 1,
    }
}

/// Whether the folded `pattern` fits the whole name. On a mismatch only the
/// last `*` takes one character more, as an earlier one could gain nothing,
/// so there are at most name x pattern steps. `same` gets the places of a unit
/// of the pattern and of the name that are the same, for each try.
fn fits(
    name: &[u16],
    pattern: &[u16],
    steps: &mut usize,
    mut same: impl FnMut(usize, usize),
) -> bool {
    let (mut n, mut p) = (0, 0);
    // After the last `*`: where the pattern goes on, and up to where the
    // star has taken the name.
    let mut star: Option<(usize, usize)> = None;
    while n < name.len() {
        *steps += 1;
        match pattern.get(p) {
            Some(&STAR) => {
                p += 1;
                star = Some((p, n));
            }
            Some(&ANY_ONE) => {
                n += char_len(&name[n..]);
                p += 1;
            }
            Some(&u) if u == fold(name[n]) => {
                same(p, n);
                n += 1;
                p += 1;
            }
            _ => {
                let Some((after, taken)) = star else {
                    return false;
                };
                n = taken + char_len(&name[taken..]);
                p = after;
                star = Some((after, n));
            }
        }
    }
    pattern[p..].iter().all(|&u| u == STAR)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::view::testing::{Rng, u};

    fn found(typed: &str, name: &str) -> bool {
        Text::new(typed).matches(&u(name))
    }

    #[test]
    fn text_is_found_anywhere_in_any_case() {
        for typed in ["back", "UP", "Backup", "p.z", "backup.zip"] {
            assert!(found(typed, "BackUp.Zip"), "{typed}");
        }
        for typed in ["backups", "zipp", "backup.zip2", "bck"] {
            assert!(!found(typed, "BackUp.Zip"), "{typed}");
        }
        assert!(!found("a", ""));
        // The start of it once wrongly, then rightly.
        assert!(found("aab", "aaab"));
    }

    #[test]
    fn every_word_has_to_match() {
        assert!(found("photos 2024", "2024 Photos"));
        assert!(found("  photos\t2024 ", "my photos-2024"));
        assert!(!found("photos 2023", "2024 Photos"));
        assert!(found("photos *.zip", "photos.zip"));
        assert!(!found("photos *.zip", "photos.rar"));
    }

    #[test]
    fn a_pattern_fits_the_whole_name() {
        assert!(found("*.iso", "Disk.ISO"));
        assert!(!found("*.iso", "disk.iso.txt"));
        assert!(!found("disk*", "my disk"));
        assert!(found("*disk*", "my disk 2"));
        assert!(found("a*b*c", "a-b-b-c"));
        assert!(!found("a*b*c", "a-b-b"));
        assert!(found("*", ""));
        assert!(!found("?", ""));
    }

    #[test]
    fn question_mark_is_one_character() {
        assert!(found("a?c", "abc"));
        assert!(!found("a?c", "ac"));
        assert!(!found("a?c", "abbc"));
        assert!(found("a?c", "a\u{1F600}c"));
        assert!(!found("a??c", "a\u{1F600}c"));
        assert!(found("*?c", "\u{1F600}c"));
        assert!(!found("*??c", "\u{1F600}c"));
        // An unpaired half is one as well.
        assert!(Text::new("a?c").matches(&[0x61, 0xD83D, 0x63]));
    }

    #[test]
    fn brackets_and_dots_mean_themselves() {
        assert!(found("[1]", "copy [1].txt"));
        assert!(!found("[1]", "copy 1.txt"));
        assert!(found("{a,b}*", "{a,b} x"));
        assert!(!found("{a,b}*", "a"));
        assert!(found("*.*", "a.b"));
        assert!(!found("*.*", "Makefile"));
        assert!(found("\"", "say \"hi\""));
    }

    #[test]
    fn odd_names_never_panic() {
        let mut rng = Rng(7);
        let odd = |rng: &mut Rng, n| -> Vec<u16> {
            let len = rng.below(n);
            (0..len)
                .map(|_| match rng.below(4) {
                    0 => 0xD800 + rng.below(0x800) as u16,
                    1 => [STAR, ANY_ONE, 0x41, 0x61][rng.below(4) as usize],
                    _ => rng.below(0x1_0000) as u16,
                })
                .collect()
        };
        for _ in 0..20_000 {
            let typed = String::from_utf16_lossy(&odd(&mut rng, 8));
            Text::new(&typed).matches(&odd(&mut rng, 12));
        }
    }

    #[test]
    fn non_ascii_ignores_case() {
        assert!(found("größe", "GRÖßE.txt"));
        assert!(found("ПРИВЕТ", "привет"));
        assert!(!found("e", "\u{e9}"));
    }

    #[test]
    fn many_stars_are_fast() {
        let pattern = u(&"*A".repeat(64));
        let name = u(&format!("{}b", "a".repeat(255)));
        let mut steps = 0;
        assert!(!fits(&name, &pattern, &mut steps, |_, _| ()));
        assert!(steps <= 2 * name.len() * pattern.len(), "{steps}");
    }

    #[test]
    fn spaces_only_match_everything() {
        for typed in ["", " ", " \t\u{3000} "] {
            assert!(Text::new(typed).is_empty());
            assert!(found(typed, "anything"));
        }
        assert!(!Text::new("*").is_empty());
    }

    /// The name with `[` and `]` around what is marked.
    fn marked(typed: &str, name: &str) -> String {
        let (name, mut says) = (u(name), Vec::new());
        let marks = Text::new(typed).marks(&name);
        for (i, unit) in name.iter().enumerate() {
            says.extend(marks.iter().any(|m| m.start == i).then_some(0x5B));
            says.push(*unit);
            says.extend(marks.iter().any(|m| m.end == i + 1).then_some(0x5D));
        }
        String::from_utf16(&says).unwrap()
    }

    #[test]
    fn what_was_typed_is_marked() {
        for (typed, name, says) in [
            ("back", "BackUp of back.zip", "[Back]Up of [back].zip"),
            ("photos 2024", "2024 Photos", "[2024] [Photos]"),
            ("ab bc", "abc", "[abc]"),
            ("*.iso", "Disk.ISO", "Disk[.ISO]"),
            ("*.iso", "a.iso.iso", "a.iso[.iso]"),
            ("*disk*2?.*", "my Disk 23.iso", "my [Disk] [2]3[.]iso"),
            ("a*b*c", "a-b-b-c", "[a]-[b]-b-[c]"),
            ("disk *.iso", "disk 1.iso", "[disk] 1[.iso]"),
            ("größe", "GRÖßE.txt", "[GRÖßE].txt"),
            ("ПРИ*", "привет", "[при]вет"),
            ("\u{1F600}", "a\u{1F600}c", "a[\u{1F600}]c"),
            ("a?c", "a\u{1F600}c", "[a]\u{1F600}[c]"),
            ("*", "anything", "anything"),
            ("", "anything", "anything"),
            ("other", "anything", "anything"),
            ("*.zip", "disk.iso", "disk.iso"),
        ] {
            assert_eq!(marked(typed, name), says, "{typed}");
        }
    }

    #[test]
    fn marks_are_what_was_typed() {
        let mut rng = Rng(11);
        for _ in 0..20_000 {
            let mut pick = |from: &str, n| -> String {
                let from: Vec<char> = from.chars().collect();
                let len = rng.below(n);
                let one = |_| from[rng.below(from.len() as u64) as usize];
                (0..len).map(one).collect()
            };
            let (typed, name) = (pick("aB*? ", 6), u(&pick("Abc", 10)));
            let text = Text::new(&typed);
            let marks = text.marks(&name);
            assert!(marks.windows(2).all(|m| m[0].end < m[1].start));
            if !text.matches(&name) {
                continue;
            }
            // Of each part, there are at least as many letters.
            let count = |all: &[u16], c| all.iter().filter(|&&u| fold(u) == c).count();
            let all: Vec<u16> = marks
                .iter()
                .flat_map(|m| name[m.clone()].to_vec())
                .collect();
            for part in text.words.iter().chain(&text.patterns) {
                for c in [0x41, 0x42] {
                    assert!(count(&all, c) >= count(part, c), "{typed}");
                }
            }
        }
    }

    #[test]
    fn long_text_is_cut() {
        assert!(found(&"a".repeat(1000), &"a".repeat(256)));
    }

    /// Slow, but plainly right.
    fn simple(name: &[u16], pattern: &[u16]) -> bool {
        match pattern {
            [] => name.is_empty(),
            [STAR, rest @ ..] => (0..=name.len()).any(|i| simple(&name[i..], rest)),
            [ANY_ONE, rest @ ..] => !name.is_empty() && simple(&name[1..], rest),
            [c, rest @ ..] => name.first() == Some(c) && simple(&name[1..], rest),
        }
    }

    #[test]
    fn same_as_a_simple_matcher() {
        let mut rng = Rng(42);
        for _ in 0..50_000 {
            let mut pick = |from: &[u8], n| -> Vec<u16> {
                let len = rng.below(n);
                (0..len)
                    .map(|_| u16::from(from[rng.below(from.len() as u64) as usize]))
                    .collect()
            };
            let (name, pattern) = (pick(b"AB", 9), pick(b"AB*?*", 7));
            assert_eq!(
                fits(&name, &pattern, &mut 0, |_, _| ()),
                simple(&name, &pattern),
                "{:?} {:?}",
                String::from_utf16_lossy(&name),
                String::from_utf16_lossy(&pattern)
            );
        }
    }
}
