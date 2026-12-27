//! Glob patterns over path segments.
//!
//! `*` and `?` match within one segment, `{a,b}` is alternation, and a
//! segment that is exactly `**` matches zero or more whole segments.
//! Matching is case-insensitive (see [`fold`]).

use std::fmt;

use super::path::{PathError, fold, normalize, segments};

const STAR: u16 = b'*' as u16;
const QUESTION: u16 = b'?' as u16;
const OPEN: u16 = b'{' as u16;
const CLOSE: u16 = b'}' as u16;
const COMMA: u16 = b',' as u16;

/// Why a pattern could not be compiled.
#[derive(Debug)]
pub enum PatternError {
    Empty,
    /// Not an absolute `X:\…` pattern.
    Relative,
    /// A `{` without its `}` in the same segment, or the reverse.
    Unbalanced,
    /// The path part is unusable (UNC, device, `..` above the root).
    BadPath(PathError),
    /// A path, `**` or a name no file can have, where one name is wanted.
    NotAName,
}

impl fmt::Display for PatternError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Empty => f.write_str("pattern is empty"),
            Self::Relative => f.write_str("pattern is not an absolute path"),
            Self::Unbalanced => f.write_str("unbalanced `{` or `}` in pattern"),
            Self::BadPath(e) => write!(f, "bad pattern path: {e}"),
            Self::NotAName => f.write_str("not the name of a file or folder"),
        }
    }
}

impl std::error::Error for PatternError {}

#[derive(Copy, Clone, Debug)]
enum Tok {
    /// One folded unit.
    Lit(u16),
    /// `?`: any one unit.
    One,
    /// `*`: any run of units.
    Star,
}

#[derive(Debug)]
enum Seg {
    /// A folded name.
    Literal(Vec<u16>),
    /// Alternatives, already expanded from `{a,b}`; any one may match.
    Glob(Vec<Vec<Tok>>),
    /// `**`.
    AnyDepth,
}

impl Seg {
    fn matches(&self, name: &[u16]) -> bool {
        match self {
            Seg::Literal(lit) => {
                lit.len() == name.len() && lit.iter().zip(name).all(|(&l, &n)| l == fold(n))
            }
            Seg::Glob(alts) => alts.iter().any(|toks| glob(toks, name)),
            Seg::AnyDepth => true,
        }
    }
}

/// Backtracking match of one segment's tokens against a name.
fn glob(toks: &[Tok], name: &[u16]) -> bool {
    match toks.split_first() {
        None => name.is_empty(),
        Some((Tok::Lit(c), rest)) => {
            name.first().is_some_and(|&n| fold(n) == *c) && glob(rest, &name[1..])
        }
        Some((Tok::One, rest)) => !name.is_empty() && glob(rest, &name[1..]),
        Some((Tok::Star, rest)) => (0..=name.len()).any(|i| glob(rest, &name[i..])),
    }
}

/// Expands `{a,b}` (nesting allowed) into token sequences.
fn expand(seg: &[u16]) -> Result<Vec<Vec<Tok>>, PatternError> {
    let (alts, used) = expand_from(seg, false)?;
    debug_assert_eq!(used, seg.len());
    Ok(alts)
}

/// Parses until the end, or, inside braces, until the matching `}` or a `,`
/// at this level. Returns the alternatives and how many units were consumed.
fn expand_from(seg: &[u16], in_brace: bool) -> Result<(Vec<Vec<Tok>>, usize), PatternError> {
    let mut seqs: Vec<Vec<Tok>> = vec![Vec::new()];
    let mut i = 0;
    while i < seg.len() {
        let u = seg[i];
        match u {
            OPEN => {
                let mut options: Vec<Vec<Tok>> = Vec::new();
                i += 1;
                loop {
                    let (alts, used) = expand_from(&seg[i..], true)?;
                    options.extend(alts);
                    i += used;
                    match seg.get(i) {
                        Some(&COMMA) => i += 1,
                        Some(&CLOSE) => {
                            i += 1;
                            break;
                        }
                        _ => return Err(PatternError::Unbalanced),
                    }
                }
                seqs = seqs
                    .iter()
                    .flat_map(|s| {
                        options.iter().map(move |o| {
                            let mut v = s.clone();
                            v.extend_from_slice(o);
                            v
                        })
                    })
                    .collect();
                continue;
            }
            CLOSE | COMMA if in_brace => return Ok((seqs, i)),
            CLOSE => return Err(PatternError::Unbalanced),
            _ => {
                let tok = match u {
                    STAR => Tok::Star,
                    QUESTION => Tok::One,
                    _ => Tok::Lit(fold(u)),
                };
                for s in &mut seqs {
                    // Runs of `*` mean the same as one.
                    if !(matches!(tok, Tok::Star) && matches!(s.last(), Some(Tok::Star))) {
                        s.push(tok);
                    }
                }
            }
        }
        i += 1;
    }
    if in_brace {
        return Err(PatternError::Unbalanced);
    }
    Ok((seqs, i))
}

fn compile(seg: &[u16]) -> Result<Seg, PatternError> {
    if seg == [STAR, STAR] {
        return Ok(Seg::AnyDepth);
    }
    let alts = expand(seg)?;
    match &alts[..] {
        [only] if only.iter().all(|t| matches!(t, Tok::Lit(_))) => Ok(Seg::Literal(
            only.iter()
                .map(|t| match t {
                    Tok::Lit(c) => *c,
                    _ => unreachable!(),
                })
                .collect(),
        )),
        _ => Ok(Seg::Glob(alts)),
    }
}

/// Whether a file or folder can have this name, wildcards and braces aside.
fn can_be_a_name(name: &str) -> bool {
    !matches!(name, "" | "." | "..") && !name.contains(['\\', '/', ':', '"', '<', '>', '|'])
}

/// One name with `*`, `?` and `{a,b}`, matched case-insensitively.
#[derive(Debug)]
pub(crate) struct NamePattern {
    seg: Seg,
    #[cfg_attr(not(windows), allow(dead_code))]
    literal: bool,
}

impl NamePattern {
    pub(crate) fn parse(s: &str) -> Result<Self, PatternError> {
        if !can_be_a_name(s) || s == "**" {
            return Err(PatternError::NotAName);
        }
        Ok(NamePattern {
            seg: compile(&s.encode_utf16().collect::<Vec<_>>())?,
            literal: !s.contains(['*', '?', '{', '}']),
        })
    }

    /// Written without wildcards and braces, so the text is the name itself.
    #[cfg_attr(not(windows), allow(dead_code))]
    pub(crate) fn literal(&self) -> bool {
        self.literal
    }

    pub(crate) fn matches(&self, name: &[u16]) -> bool {
        self.seg.matches(name)
    }
}

/// The names in a short path such as `cache\download`, from the outside in.
pub(crate) fn child_names(path: &str) -> Result<Vec<Vec<u16>>, PatternError> {
    path.split(['\\', '/'])
        .map(|name| {
            if can_be_a_name(name) && !name.contains(['*', '?', '{', '}']) {
                Ok(name.encode_utf16().collect())
            } else {
                Err(PatternError::NotAName)
            }
        })
        .collect()
}

/// A compiled glob over path segments, matched case-insensitively.
#[derive(Debug)]
pub struct Pattern {
    segs: Vec<Seg>,
}

/// The set of pattern positions reached so far: bit `i` means the first `i`
/// segments of the pattern have matched.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct States(Vec<u64>);

impl States {
    fn empty(positions: usize) -> Self {
        States(vec![0; positions.div_ceil(64)])
    }

    fn has(&self, i: usize) -> bool {
        self.0[i / 64] & (1 << (i % 64)) != 0
    }

    fn set(&mut self, i: usize) {
        self.0[i / 64] |= 1 << (i % 64);
    }
}

impl Pattern {
    /// Compiles a pattern. It must be absolute (`X:\…`) once placeholders
    /// are expanded; `/`, `.`, `..` and a `\\?\` prefix are normalized first.
    pub fn parse(s: &str) -> Result<Self, PatternError> {
        let units: Vec<u16> = s.trim().encode_utf16().collect();
        if units.is_empty() {
            return Err(PatternError::Empty);
        }
        let path = normalize(&units).map_err(|e| match e {
            PathError::Relative => PatternError::Relative,
            e => PatternError::BadPath(e),
        })?;
        let segs = segments(&path)
            .map(compile)
            .collect::<Result<Vec<_>, _>>()?;
        Ok(Pattern { segs })
    }

    /// True when the whole path matches.
    pub fn matches(&self, path: &[u16]) -> bool {
        let mut s = self.start();
        for seg in segments(path) {
            s = self.step(&s, seg);
            if self.is_dead(&s) {
                return false;
            }
        }
        self.accepts(&s)
    }

    fn positions(&self) -> usize {
        self.segs.len() + 1
    }

    /// Adds the positions reachable by letting `**` match zero segments.
    fn close(&self, s: &mut States) {
        // In order, so consecutive `**` chain through.
        for (i, seg) in self.segs.iter().enumerate() {
            if s.has(i) && matches!(seg, Seg::AnyDepth) {
                s.set(i + 1);
            }
        }
    }

    /// The states before any segment is consumed.
    pub(crate) fn start(&self) -> States {
        let mut s = States::empty(self.positions());
        s.set(0);
        self.close(&mut s);
        s
    }

    /// The states after consuming one more path segment.
    pub(crate) fn step(&self, s: &States, segment: &[u16]) -> States {
        let mut next = States::empty(self.positions());
        for (i, seg) in self.segs.iter().enumerate() {
            if !s.has(i) {
                continue;
            }
            match seg {
                Seg::AnyDepth => next.set(i),
                _ if seg.matches(segment) => next.set(i + 1),
                _ => {}
            }
        }
        self.close(&mut next);
        next
    }

    /// True when the segments consumed so far form a full match.
    pub(crate) fn accepts(&self, s: &States) -> bool {
        s.has(self.segs.len())
    }

    /// True when no continuation can ever match, so a walk may skip the
    /// whole subtree.
    pub(crate) fn is_dead(&self, s: &States) -> bool {
        s.0.iter().all(|&w| w == 0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn u(s: &str) -> Vec<u16> {
        s.encode_utf16().collect()
    }

    fn m(pattern: &str, path: &str) -> bool {
        Pattern::parse(pattern).unwrap().matches(&u(path))
    }

    fn stepped(p: &Pattern, path: &[u16]) -> bool {
        let mut s = p.start();
        for seg in crate::cleanup::path::segments(path) {
            s = p.step(&s, seg);
        }
        p.accepts(&s)
    }

    #[test]
    fn literal_pattern_is_case_insensitive() {
        assert!(m(r"C:\Windows\Temp", r"c:\WINDOWS\temp"));
        assert!(m(r"c:/windows/temp", r"C:\Windows\Temp"));
        assert!(!m(r"C:\Windows\Temp", r"C:\Windows\Temp\x"));
        assert!(!m(r"C:\Windows\Temp", r"C:\Windows"));
    }

    #[test]
    fn star_stays_in_one_segment() {
        assert!(m(r"C:\Users\*\Temp", r"C:\Users\a\Temp"));
        assert!(!m(r"C:\Users\*\Temp", r"C:\Users\a\b\Temp"));
        assert!(!m(r"C:\Users\*\Temp", r"C:\Users\Temp"));
    }

    #[test]
    fn double_star_spans_segments() {
        assert!(m(r"C:\**\node_modules", r"C:\node_modules"));
        assert!(m(r"C:\**\node_modules", r"C:\a\b\node_modules"));
        assert!(!m(r"C:\**\node_modules", r"C:\a\b\node_modules\x"));
        assert!(m(r"C:\**", r"C:\a\b"));
        assert!(m(r"C:\a\**\b\**\c", r"C:\a\x\b\y\z\c"));
    }

    #[test]
    fn alternation_and_question_mark() {
        assert!(m(r"C:\D\*.{exe,msi}", r"C:\D\x.MSI"));
        assert!(m(r"C:\D\*.{exe,msi}", r"C:\D\x.exe"));
        assert!(!m(r"C:\D\*.{exe,msi}", r"C:\D\x.zip"));
        assert!(m(r"C:\*\thumbcache_*.db", r"C:\x\thumbcache_1024.db"));
        assert!(!m(r"C:\*\thumbcache_*.db", r"C:\x\thumbcache_1024.dbx"));
        assert!(m(r"C:\a?c", r"C:\abc"));
        assert!(!m(r"C:\a?c", r"C:\ac"));
        assert!(!m(r"C:\a?c", r"C:\abbc"));
    }

    #[test]
    fn parse_errors() {
        assert!(matches!(Pattern::parse(""), Err(PatternError::Empty)));
        assert!(matches!(
            Pattern::parse(r"Users\*"),
            Err(PatternError::Relative)
        ));
        assert!(matches!(
            Pattern::parse(r"C:\a{b"),
            Err(PatternError::Unbalanced)
        ));
        assert!(matches!(
            Pattern::parse(r"C:\a}b"),
            Err(PatternError::Unbalanced)
        ));
        assert!(matches!(
            Pattern::parse(r"C:\{a\b}"),
            Err(PatternError::Unbalanced)
        ));
        assert!(matches!(
            Pattern::parse(r"C:\.."),
            Err(PatternError::BadPath(PathError::AboveRoot))
        ));
        assert!(matches!(
            Pattern::parse(r"\\server\s\*"),
            Err(PatternError::BadPath(PathError::Unsupported))
        ));
    }

    #[test]
    fn name_pattern_matches_one_name() {
        let p = |s| NamePattern::parse(s).unwrap();
        assert!(p("package.json").matches(&u("Package.JSON")));
        assert!(!p("package.json").matches(&u("package.json5")));
        assert!(p("package.json").literal());
        let project = p("*.{cs,fs,vb}proj");
        assert!(project.matches(&u("App.csproj")) && project.matches(&u("a.b.VBPROJ")));
        assert!(!project.matches(&u("App.sln")) && !project.matches(&u("csproj")));
        assert!(!project.literal() && !p("a?").literal() && !p("{a}").literal());
    }

    #[test]
    fn name_pattern_refuses_paths() {
        for bad in ["", ".", "..", "**", r"a\b", "a/b", "C:", r"\a"] {
            let e = NamePattern::parse(bad);
            assert!(matches!(e, Err(PatternError::NotAName)), "{bad}");
        }
        assert!(matches!(
            NamePattern::parse("a{b"),
            Err(PatternError::Unbalanced)
        ));
        assert_eq!(
            child_names(r"cache\download").unwrap(),
            [u("cache"), u("download")]
        );
        for bad in ["", r"a\", r"\a", r"a\..\b", r"C:\a", "a*", "{a,b}"] {
            assert!(child_names(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn dead_states_prune() {
        let p = Pattern::parse(r"C:\Users\*\Temp").unwrap();
        let s = p.step(&p.start(), &u("C:"));
        assert!(!p.is_dead(&s));
        let s = p.step(&s, &u("Program Files"));
        assert!(p.is_dead(&s));
        let any = Pattern::parse(r"C:\**\x").unwrap();
        let s = any.step(&any.start(), &u("C:"));
        let s = any.step(&s, &u("Program Files"));
        assert!(!any.is_dead(&s));
    }

    #[test]
    fn step_matches_matches() {
        let patterns = [
            r"C:\Users\*\Temp",
            r"C:\**\node_modules",
            r"C:\**",
            r"C:\a\**\b\*.{exe,msi}",
            r"C:\?\**\b",
            r"C:\a",
        ];
        let words = [
            "a",
            "b",
            "Temp",
            "node_modules",
            "x.exe",
            "y.MSI",
            "Users",
            "q",
        ];
        // Deterministic LCG so the generated paths are the same on every run.
        let mut seed: u32 = 12345;
        let mut next = || {
            seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12345);
            (seed >> 16) as usize
        };
        let mut agreed = 0;
        for _ in 0..50 {
            let depth = next() % 6;
            let mut path = String::from("C:");
            for _ in 0..depth {
                path.push('\\');
                path.push_str(words[next() % words.len()]);
            }
            let path = u(&path);
            for p in &patterns {
                let p = Pattern::parse(p).unwrap();
                assert_eq!(p.matches(&path), stepped(&p, &path));
                agreed += usize::from(p.matches(&path));
            }
        }
        assert!(agreed > 0, "the generator should produce some matches");
    }
}
