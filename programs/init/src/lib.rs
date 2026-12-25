//! When to restart a service. Times are monotonic nanoseconds.
#![no_std]
#![forbid(unsafe_code)]

const SECOND: u64 = 1_000_000_000;
pub const FIRST_DELAY: u64 = SECOND / 10;
pub const LONGEST_DELAY: u64 = 30 * SECOND;
/// Running this long clears the history of earlier crashes.
pub const STABLE: u64 = 60 * SECOND;

/// One supervised service. There is no state that gives up.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Service {
    delay: u64,
    since: u64,
    due: Option<u64>,
}

impl Service {
    /// Due to start at once.
    pub const fn new() -> Self {
        Service {
            delay: FIRST_DELAY,
            since: 0,
            due: Some(0),
        }
    }

    /// When to start it, or `None` while it runs.
    pub fn due(&self) -> Option<u64> {
        self.due
    }

    pub fn started(&mut self, now: u64) {
        self.since = now;
        self.due = None;
    }

    /// It ended, or could not be started.
    pub fn ended(&mut self, now: u64) {
        if self.due.is_none() && now.saturating_sub(self.since) >= STABLE {
            self.delay = FIRST_DELAY;
        }
        self.due = Some(now.saturating_add(self.delay));
        self.delay = (self.delay * 2).min(LONGEST_DELAY);
    }
}

impl Default for Service {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn delays_double_to_a_limit_and_never_stop() {
        let mut s = Service::new();
        assert_eq!(s.due(), Some(0));
        let mut now = 0;
        for tenths in [1, 2, 4, 8, 16, 32, 64, 128, 256, 300, 300, 300] {
            s.started(now);
            assert_eq!(s.due(), None);
            s.ended(now);
            now += tenths * SECOND / 10;
            assert_eq!(s.due(), Some(now));
        }
        for _ in 0..10_000 {
            s.started(now);
            s.ended(now);
            now += LONGEST_DELAY;
            assert_eq!(s.due(), Some(now));
        }
    }

    #[test]
    fn a_stable_run_resets_the_delay() {
        for (ran, expected) in [
            (0, 4 * FIRST_DELAY),
            (STABLE - 1, 4 * FIRST_DELAY),
            (STABLE, FIRST_DELAY),
        ] {
            let mut s = Service::new();
            for _ in 0..2 {
                s.started(0);
                s.ended(0);
            }
            s.started(1000);
            let now = 1000 + ran;
            s.ended(now);
            assert_eq!(s.due(), Some(now + expected));
        }
    }

    #[test]
    fn failing_to_start_backs_off_too() {
        let mut s = Service::new();
        let now = STABLE * 2;
        s.ended(now);
        s.ended(now);
        assert_eq!(s.due(), Some(now + 2 * FIRST_DELAY));
    }
}
