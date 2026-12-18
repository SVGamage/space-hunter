//! NTFS runlist (data run) decoding.

use super::NtfsError;

/// A contiguous extent of clusters. `lcn == None` is a sparse hole.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Run {
    pub lcn: Option<u64>,
    pub clusters: u64,
}

/// Decodes a runlist terminated by a `0x00` header byte (or the end of
/// `bytes`). Offsets are signed and relative to the previous run's LCN.
pub fn decode_runlist(bytes: &[u8]) -> Result<Vec<Run>, NtfsError> {
    let mut runs = Vec::new();
    let mut pos = 0usize;
    let mut lcn: i64 = 0;
    while let Some(&header) = bytes.get(pos) {
        if header == 0 {
            break;
        }
        pos += 1;
        let len_size = usize::from(header & 0x0F);
        let off_size = usize::from(header >> 4);
        if len_size == 0 || len_size > 8 || off_size > 8 {
            return Err(NtfsError::BadRunlist);
        }
        let len_bytes = bytes
            .get(pos..pos + len_size)
            .ok_or(NtfsError::BadRunlist)?;
        pos += len_size;
        let off_bytes = bytes
            .get(pos..pos + off_size)
            .ok_or(NtfsError::BadRunlist)?;
        pos += off_size;

        let clusters = len_bytes
            .iter()
            .rev()
            .fold(0u64, |acc, &b| (acc << 8) | u64::from(b));
        if off_size == 0 {
            runs.push(Run {
                lcn: None,
                clusters,
            });
            continue;
        }
        let mut raw = off_bytes
            .iter()
            .rev()
            .fold(0u64, |acc, &b| (acc << 8) | u64::from(b));
        // Sign-extend from the top bit of the last (most significant) byte.
        if off_bytes[off_size - 1] & 0x80 != 0 && off_size < 8 {
            raw |= u64::MAX << (off_size * 8);
        }
        lcn = lcn.checked_add(raw as i64).ok_or(NtfsError::BadRunlist)?;
        if lcn < 0 {
            return Err(NtfsError::BadRunlist);
        }
        runs.push(Run {
            lcn: Some(lcn as u64),
            clusters,
        });
    }
    Ok(runs)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn runlist_decodes_relative_and_sparse() {
        let bytes = [0x21, 0x10, 0x00, 0x01, 0x11, 0x08, 0xF0, 0x01, 0x05, 0x00];
        assert_eq!(
            decode_runlist(&bytes).unwrap(),
            vec![
                Run {
                    lcn: Some(256),
                    clusters: 16
                },
                Run {
                    lcn: Some(240),
                    clusters: 8
                },
                Run {
                    lcn: None,
                    clusters: 5
                },
            ]
        );
    }

    #[test]
    fn truncated_runlist_is_an_error_not_a_panic() {
        assert_eq!(
            decode_runlist(&[0x21, 0x10, 0x00]).unwrap_err(),
            NtfsError::BadRunlist
        );
    }

    #[test]
    fn negative_lcn_is_rejected() {
        assert_eq!(
            decode_runlist(&[0x11, 0x01, 0xFF, 0x00]).unwrap_err(),
            NtfsError::BadRunlist
        );
    }
}
