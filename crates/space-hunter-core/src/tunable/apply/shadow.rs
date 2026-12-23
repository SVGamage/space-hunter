//! The System Restore limit, through `vssadmin.exe`.

/// The arguments that set the limit of the shadow copy storage a Volume
/// keeps on itself. `None` unless `root` is a drive such as `C:\`.
pub(super) fn vssadmin_args(root: &str, max: Option<u64>) -> Option<Vec<String>> {
    let drive = root.trim_end_matches('\\');
    let b = drive.as_bytes();
    if !(b.len() == 2 && b[0].is_ascii_alphabetic() && b[1] == b':') {
        return None;
    }
    // A number without a unit is in bytes.
    let max = max.map_or_else(|| "UNBOUNDED".to_string(), |m| m.to_string());
    Some(vec![
        "resize".into(),
        "shadowstorage".into(),
        format!("/for={drive}"),
        format!("/on={drive}"),
        format!("/maxsize={max}"),
    ])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn vssadmin_args_are_exact() {
        let args = |max| vssadmin_args(r"C:\", max).unwrap().join(" ");
        assert_eq!(
            args(Some(20 << 30)),
            "resize shadowstorage /for=C: /on=C: /maxsize=21474836480"
        );
        assert_eq!(
            args(None),
            "resize shadowstorage /for=C: /on=C: /maxsize=UNBOUNDED"
        );
    }

    #[test]
    fn vssadmin_args_reject_bad_drive() {
        for bad in ["", "C", r"C:\x", "1:", r"\\?\C:\", "C: /x"] {
            assert_eq!(vssadmin_args(bad, None), None, "{bad}");
        }
    }
}
