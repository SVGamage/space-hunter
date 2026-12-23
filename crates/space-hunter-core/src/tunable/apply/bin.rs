//! The Recycle Bin limit: a value in the user's registry that Explorer reads
//! on every delete.

use std::io;

use super::SetError;
use crate::cleanup::query_recycle_bin;
use crate::tunable::facts::bin_key;
use crate::tunable::propose::default_bin_limit;
use crate::tunable::reg::{self, Hive};
use crate::volume::VolumeInfo;

const MAX_CAPACITY: &str = "MaxCapacity";

pub(super) fn set(volume: &VolumeInfo, max: Option<u64>) -> Result<(), SetError> {
    let key = bin_key(&volume.root).map_err(SetError::unchanged)?;
    // It may have been filled a moment ago.
    let used = query_recycle_bin(&volume.root)
        .map_err(SetError::unchanged)?
        .bytes;
    // Windows' default is a limit too.
    if max.unwrap_or_else(|| default_bin_limit(volume.total_bytes)) < used {
        return Err(SetError::unchanged("the Recycle Bin holds more than that"));
    }
    set_max_capacity(&key, max).map_err(SetError::unchanged)
}

/// Writes the limit in whole MiB, rounded down; `None` goes back to
/// Windows' default.
fn set_max_capacity(key: &str, max: Option<u64>) -> io::Result<()> {
    match max {
        None => reg::delete_value(Hive::User, key, MAX_CAPACITY),
        Some(bytes) => {
            let mb = u32::try_from(bytes >> 20).map_err(io::Error::other)?;
            reg::set_dword(Hive::User, key, MAX_CAPACITY, mb)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tunable::reg::tests::TestKey;

    #[test]
    fn bin_limit_round_trips() {
        let k = TestKey::new("bin");
        let read = || reg::dword(Hive::User, &k.0, MAX_CAPACITY).unwrap();
        set_max_capacity(&k.0, Some((700 << 20) + 5)).unwrap();
        assert_eq!(read(), Some(700));
        set_max_capacity(&k.0, None).unwrap();
        assert_eq!(read(), None);
        assert!(set_max_capacity(&k.0, Some(u64::MAX)).is_err());
    }
}
