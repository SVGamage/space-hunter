//! The command line. Anyone can start the app with arguments, also as
//! administrator, so all they can ask for is a Scan (R35).

use std::ffi::OsString;

const SCAN: &str = "--scan";

#[derive(Debug, Default, Eq, PartialEq)]
pub struct Args {
    /// The root of a Volume to open and scan, such as `C:\`.
    pub scan: Option<String>,
}

/// Reads the arguments after the program's name. What it does not know is
/// ignored.
pub fn parse(args: impl Iterator<Item = OsString>) -> Args {
    let mut args = args;
    let mut found = Args::default();
    while let Some(a) = args.next() {
        if a == SCAN {
            found.scan = args.next().and_then(|v| volume_root(v.to_str()?));
        }
    }
    found
}

/// The arguments that [`parse`] reads as this.
pub fn build(scan: Option<&str>) -> Vec<String> {
    match scan {
        Some(root) => vec![SCAN.into(), root.into()],
        None => Vec::new(),
    }
}

/// A drive letter with `:\` and nothing else.
fn volume_root(text: &str) -> Option<String> {
    let letter = text.strip_suffix(":\\")?;
    let ok = letter.len() == 1 && letter.as_bytes()[0].is_ascii_alphabetic();
    ok.then(|| text.to_ascii_uppercase())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scan(args: &[&str]) -> Option<String> {
        parse(args.iter().map(OsString::from)).scan
    }

    #[test]
    fn arguments_only_start_a_scan() {
        let c = Some("C:\\".to_string());
        assert_eq!(scan(&["--scan", "C:\\"]), c);
        assert_eq!(scan(&["--scan", "c:\\"]), c);
        assert_eq!(scan(&["--scan", "C:\\", "--run"]), c);
        assert_eq!(scan(&["--run", "x", "--scan", "C:\\"]), c);
        for bad in [
            "",
            " ",
            "C",
            "C:",
            "C:/",
            ":\\",
            "CC:\\",
            "1:\\",
            "é:\\",
            " C:\\",
            "C:\\ ",
            "C:\\Users",
            "C:\\ --run",
            "\"C:\\\"",
            "\\\\server\\x",
            "\\\\?\\C:\\",
            "--scan",
        ] {
            assert_eq!(scan(&["--scan", bad]), None, "{bad:?}");
        }
        assert_eq!(scan(&[]), None);
        assert_eq!(scan(&["--scan"]), None);
        assert_eq!(scan(&["C:\\"]), None);
        assert_eq!(scan(&["--scan=C:\\"]), None);
    }

    #[test]
    fn what_is_built_is_understood() {
        for root in [None, Some("C:\\"), Some("Z:\\")] {
            let args = build(root).into_iter().map(OsString::from);
            assert_eq!(parse(args).scan.as_deref(), root);
        }
    }
}
