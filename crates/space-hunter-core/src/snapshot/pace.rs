//! How soon a Volume is full, if it goes on as since a Snapshot.

use super::SnapshotInfo;
use super::thin::DAY;

/// A twelfth of 365.25 days, in FILETIME ticks.
const MONTH: u128 = DAY as u128 * 304_375 / 10_000;
/// A younger Snapshot says too little: one large download would decide.
const MIN_AGE: i64 = 14 * DAY;
/// Less growth than this share of the Volume is noise.
const MIN_GROWTH_PERCENT: u128 = 1;
/// Nobody can tell what happens later than that.
const MAX_MONTHS: u128 = 24;

#[derive(Copy, Clone, Eq, PartialEq, Debug)]
pub enum Months {
    LessThanOne,
    /// Rounded to whole months, 1 to 24.
    About(u32),
}

/// When the Volume is full at the pace since `before`, a Snapshot of the
/// same Volume. `used` and `total` are its bytes `now`, a FILETIME.
///
/// `None` if that would promise too much: the Snapshot is younger than 14
/// days or from the future, the Volume has another size than then, is full
/// already, grew by less than 1% of its size, or has room for over 24 months.
pub fn pace(before: &SnapshotInfo, used: u64, total: u64, now: i64) -> Option<Months> {
    let age = now.checked_sub(before.taken).filter(|&a| a >= MIN_AGE)?;
    if total != before.total_bytes {
        return None;
    }
    let left = total.checked_sub(used).filter(|&left| left > 0)?;
    let grown = u128::from(used.checked_sub(before.used_bytes)?);
    if grown * 100 < u128::from(total) * MIN_GROWTH_PERCENT {
        return None;
    }
    // Fits: 64 bits times 63 bits. And `grown` is not 0, because `total` isn't.
    let time = u128::from(left) * age as u128 / grown;
    if time > MAX_MONTHS * MONTH {
        return None;
    }
    if time < MONTH {
        return Some(Months::LessThanOne);
    }
    Some(Months::About(((time + MONTH / 2) / MONTH) as u32))
}

#[cfg(test)]
mod tests {
    use super::super::testing::info;
    use super::*;

    const NOW: i64 = 400_000 * DAY;
    const TOTAL: u64 = 1_000_000;

    fn before(age: i64, used: u64) -> SnapshotInfo {
        SnapshotInfo {
            taken: NOW - age,
            used_bytes: used,
            total_bytes: TOTAL,
            ..info()
        }
    }

    /// From `then` to `used` bytes in `age` ticks.
    fn months(age: i64, then: u64, used: u64) -> Option<Months> {
        pace(&before(age, then), used, TOTAL, NOW)
    }

    #[test]
    fn no_pace_without_a_reason() {
        // Too young.
        assert!(months(14 * DAY, 500_000, 600_000).is_some());
        assert_eq!(months(14 * DAY - 1, 500_000, 600_000), None);
        // Another size.
        let b = before(30 * DAY, 500_000);
        assert!(pace(&b, 600_000, TOTAL, NOW).is_some());
        assert_eq!(pace(&b, 600_000, TOTAL + 1, NOW), None);
        assert_eq!(pace(&b, 600_000, TOTAL - 1, NOW), None);
        // Too little growth, none, or less than before.
        assert!(months(30 * DAY, 900_000, 910_000).is_some());
        assert_eq!(months(30 * DAY, 900_000, 909_999), None);
        assert_eq!(months(30 * DAY, 900_000, 900_000), None);
        assert_eq!(months(30 * DAY, 900_000, 800_000), None);
        // Too far away: as much again takes one month.
        let month = MONTH as i64;
        assert_eq!(months(month, 740_000, 750_000), None);
        assert_eq!(months(month, 750_000, 760_000), Some(Months::About(24)));
        assert_eq!(months(month + 1, 750_000, 760_000), None);
    }

    #[test]
    fn rounded_to_whole_months() {
        let month = MONTH as i64;
        assert_eq!(MONTH * 12, 36_525 * DAY as u128 / 100);
        let of = |left: u64| months(month, TOTAL - left - 100_000, TOTAL - left);
        assert_eq!(of(1), Some(Months::LessThanOne));
        assert_eq!(of(99_999), Some(Months::LessThanOne));
        assert_eq!(of(100_000), Some(Months::About(1)));
        assert_eq!(of(149_999), Some(Months::About(1)));
        assert_eq!(of(150_000), Some(Months::About(2)));
        assert_eq!(of(500_000), Some(Months::About(5)));
    }

    #[test]
    fn strange_numbers_have_no_pace() {
        // Full, or more than full.
        assert_eq!(months(30 * DAY, 500_000, TOTAL), None);
        assert_eq!(months(30 * DAY, 500_000, TOTAL + 1), None);
        // The clock ran backwards, or was wrong.
        assert_eq!(months(-30 * DAY, 500_000, 600_000), None);
        let mut b = before(0, 500_000);
        for (taken, now) in [(i64::MIN, i64::MAX), (i64::MAX, i64::MIN)] {
            b.taken = taken;
            assert_eq!(pace(&b, 600_000, TOTAL, now), None);
        }
        // Nothing there at all.
        (b.taken, b.used_bytes, b.total_bytes) = (0, 0, 0);
        assert_eq!(pace(&b, 0, 0, NOW), None);
        // The largest there are.
        b.total_bytes = u64::MAX;
        let full = u64::MAX - 1;
        assert_eq!(pace(&b, full, u64::MAX, NOW), Some(Months::LessThanOne));
        assert_eq!(pace(&b, u64::MAX / 2, u64::MAX, i64::MAX), None);
    }
}
