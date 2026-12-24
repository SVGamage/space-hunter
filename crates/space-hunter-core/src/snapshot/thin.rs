//! Which Snapshots of a Volume stay (R56).

/// FILETIME ticks in a day.
pub(super) const DAY: i64 = 864_000_000_000;

/// The oldest Snapshot in each of these ages stays: under a day, a week, a
/// month, three months, a year. In days.
const AGES: [i64; 5] = [1, 7, 30, 90, 365];
/// One per age, and the newest.
pub const MOST_KEPT: usize = AGES.len() + 1;

/// Which of the Snapshots of one Volume to delete, as indices into `taken`,
/// when it is `now`.
///
/// The newest stays, and the *oldest* in each of the ages, so that one can
/// grow old: it moves on into the next age, and goes only if an older one is
/// there already.
///
/// Times after `now` come from a clock that was wrong, now or then. Those
/// push nothing out, and stay as far as there is room.
pub fn to_drop(taken: &[i64], now: i64) -> Vec<usize> {
    let mut newest_first: Vec<usize> = (0..taken.len()).collect();
    newest_first.sort_by_key(|&i| std::cmp::Reverse(taken[i]));
    let split = newest_first.partition_point(|&i| taken[i] > now);
    let (future, past) = newest_first.split_at(split);

    let mut keep = vec![false; taken.len()];
    if let Some(&newest) = past.first() {
        keep[newest] = true;
    }
    let mut rest = past;
    for age in AGES {
        let end = rest.partition_point(|&i| now.saturating_sub(taken[i]) <= age * DAY);
        let (these, older) = rest.split_at(end);
        if let Some(&oldest) = these.last() {
            keep[oldest] = true;
        }
        rest = older;
    }
    let room = MOST_KEPT - keep.iter().filter(|&&k| k).count();
    // Soonest first.
    for &i in future.iter().rev().take(room) {
        keep[i] = true;
    }
    (0..taken.len()).filter(|&i| !keep[i]).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::view::testing::Rng;

    const NOW: i64 = 400_000 * DAY;

    /// The ages, in days, that stay of these.
    fn left(ages: &[i64]) -> Vec<i64> {
        let taken: Vec<i64> = ages.iter().map(|a| NOW - a * DAY).collect();
        let drop = to_drop(&taken, NOW);
        let stays = (0..ages.len()).filter(|i| !drop.contains(i));
        stays.map(|i| ages[i]).collect()
    }

    #[test]
    fn newest_is_always_kept() {
        assert_eq!(left(&[]), []);
        assert_eq!(left(&[0]), [0]);
        assert_eq!(left(&[500]), [500], "even if it is very old");
        assert_eq!(left(&[900, 500]), [500]);
        // Whatever the order of the list.
        assert_eq!(left(&[4, 0, 3, 2]), [4, 0]);
    }

    #[test]
    fn at_most_six_are_kept() {
        let mut rng = Rng(3);
        for _ in 0..500 {
            let n = rng.below(40);
            // Some of them in the future.
            let taken: Vec<i64> = (0..n)
                .map(|_| NOW + 20 * DAY - rng.below(450) as i64 * DAY)
                .collect();
            let drop = to_drop(&taken, NOW);
            assert!(taken.len() - drop.len() <= MOST_KEPT, "{taken:?}");
            // Doing it again changes nothing.
            let stay: Vec<i64> = (0..taken.len())
                .filter(|i| !drop.contains(i))
                .map(|i| taken[i])
                .collect();
            assert!(to_drop(&stay, NOW).is_empty(), "{stay:?}");
        }
        assert_eq!(left(&[0, 1, 5, 20, 60, 300]), [0, 1, 5, 20, 60, 300]);
    }

    #[test]
    fn many_scans_in_a_day_keep_the_old_ones() {
        let mut taken = vec![NOW - 200 * DAY, NOW - 40 * DAY, NOW - 9 * DAY];
        let old = taken.clone();
        for i in 0..50 {
            let now = NOW + i * DAY / 100;
            taken.push(now);
            for i in to_drop(&taken, now).into_iter().rev() {
                taken.remove(i);
            }
            assert!(old.iter().all(|t| taken.contains(t)), "after {i}");
            assert!(taken.contains(&now));
        }
        assert_eq!(taken.len(), 5);
    }

    #[test]
    fn daily_scans_for_a_year_always_leave_an_old_one() {
        let mut taken: Vec<i64> = Vec::new();
        for day in 0..1200 {
            let now = NOW + day * DAY;
            taken.push(now);
            for i in to_drop(&taken, now).into_iter().rev() {
                taken.remove(i);
            }
            let oldest = (now - taken.iter().min().unwrap()) / DAY;
            assert!(oldest >= day.min(30), "day {day}: {oldest}");
            assert!(taken.contains(&now));
            assert!(taken.len() <= MOST_KEPT);
        }
    }

    #[test]
    fn older_than_a_year_goes() {
        assert_eq!(left(&[0, 365]), [0, 365]);
        assert_eq!(left(&[0, 366]), [0]);
        assert_eq!(left(&[0, 366, 300]), [0, 300]);
    }

    #[test]
    fn future_times_push_nothing_out() {
        // One from a day when the clock was wrong.
        assert_eq!(left(&[-500, 0, 3, 40]), [-500, 0, 3, 40]);
        // The other way round: the clock is wrong today, and all others
        // seem to be from the future.
        assert_eq!(left(&[-900, -800, -700, 0]), [-900, -800, -700, 0]);
        // The present ones go first.
        let ages = [-3, -2, -1, 0, 1, 5, 20, 60];
        assert_eq!(left(&ages), [-1, 0, 1, 5, 20, 60]);
        assert!(to_drop(&[i64::MAX, i64::MIN], NOW).is_empty());
    }
}
