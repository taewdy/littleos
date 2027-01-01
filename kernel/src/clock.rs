//! The time of day, for people and records only. It can be wrong and can jump, so
//! the kernel measures and waits with `Hardware::now` alone. Only the calls
//! `WallClock`, `SetWallClock` and `BlockWrite` use this (docs/architecture/clock.md).

use littleos_abi::{CLOCK_RANGE, Error};

const SECOND: u64 = 1_000_000_000;

/// A time somebody has set. Every `now` is in nanoseconds since boot.
pub struct Clock {
    /// Unix time at boot, in nanoseconds: the time that was set less `now`.
    boot: Option<u64>,
}

impl Clock {
    pub const UNSET: Clock = Clock { boot: None };

    /// A time outside `CLOCK_RANGE` changes nothing.
    pub fn set(&mut self, seconds: u64, now: u64) -> Result<(), Error> {
        if !CLOCK_RANGE.contains(&seconds) {
            return Err(Error::BadArgument);
        }
        // Would be below zero only after 50 years without a restart.
        self.boot = Some((seconds * SECOND).saturating_sub(now));
        Ok(())
    }

    /// Unix seconds, or `None` if it was never set.
    pub fn read(&self, now: u64) -> Option<u64> {
        Some(self.boot?.saturating_add(now) / SECOND)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const FIRST: u64 = 1_577_836_800;
    const LAST: u64 = 4_102_444_799;

    #[test]
    fn takes_2020_to_2099_and_nothing_else() {
        let mut clock = Clock::UNSET;
        for bad in [0, 1, FIRST - 1, LAST + 1, u64::MAX / SECOND + 1, u64::MAX] {
            assert_eq!(clock.set(bad, 7), Err(Error::BadArgument), "{bad}");
            assert_eq!(clock.read(7), None);
        }
        for good in [FIRST, FIRST + 1, LAST - 1, LAST] {
            assert_eq!(clock.set(good, 7), Ok(()));
            assert_eq!(clock.read(7), Some(good));
            assert!(clock.set(FIRST - 1, 8).is_err() && clock.set(LAST + 1, 8).is_err());
            assert_eq!(clock.read(7), Some(good));
        }
    }

    #[test]
    fn a_second_starts_when_it_was_set() {
        for now in [0, 1, SECOND - 1, SECOND, 123 * SECOND + 456] {
            let mut clock = Clock::UNSET;
            clock.set(FIRST, now).unwrap();
            assert_eq!(clock.read(now + SECOND - 1), Some(FIRST));
            assert_eq!(clock.read(now + SECOND), Some(FIRST + 1));
            assert_eq!(clock.read(now + 86_400 * SECOND), Some(FIRST + 86_400));
        }
    }

    #[test]
    fn no_running_time_breaks_it() {
        let mut clock = Clock::UNSET;
        clock.set(LAST, u64::MAX).unwrap();
        assert!(clock.read(u64::MAX).is_some());
        clock.set(LAST, 0).unwrap();
        assert!(clock.read(u64::MAX).is_some());
    }
}
