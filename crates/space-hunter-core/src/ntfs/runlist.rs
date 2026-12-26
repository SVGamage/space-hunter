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

/// How many clusters `runs` occupy on a Volume with `total_clusters`. Holes
/// take none, and neither does a run that ends past the Volume.
pub(crate) fn clusters_in_use(runs: &[Run], total_clusters: u64) -> u64 {
    let real = |r: &Run| {
        let end = r.lcn?.checked_add(r.clusters)?;
        (end <= total_clusters).then_some(r.clusters)
    };
    runs.iter()
        .filter_map(real)
        .fold(0, u64::saturating_add)
        .min(total_clusters)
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

    fn run(lcn: Option<u64>, clusters: u64) -> Run {
        Run { lcn, clusters }
    }

    #[test]
    fn holes_take_no_space() {
        let runs = [run(Some(10), 5), run(None, 1 << 40), run(Some(90), 10)];
        assert_eq!(clusters_in_use(&runs, 100), 15);
        assert_eq!(clusters_in_use(&[run(None, 100)], 100), 0);
    }

    #[test]
    fn a_run_past_the_end_is_not_counted() {
        let runs = [run(Some(95), 6), run(Some(u64::MAX), 2), run(Some(0), 3)];
        assert_eq!(clusters_in_use(&runs, 100), 3);
        // Never more than there is, however often it is claimed.
        assert_eq!(clusters_in_use(&[run(Some(0), 80); 3], 100), 100);
        assert_eq!(
            clusters_in_use(&[run(Some(0), u64::MAX); 3], u64::MAX),
            u64::MAX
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
