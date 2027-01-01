//! When to restart a service. Times are monotonic nanoseconds.
#![no_std]
#![forbid(unsafe_code)]

use rt::Program;

const SECOND: u64 = 1_000_000_000;
pub const FIRST_DELAY: u64 = SECOND / 10;
/// Running this long clears the history of earlier crashes.
pub const STABLE: u64 = 60 * SECOND;

/// A call may have to wait this long for a service that keeps failing. The
/// reasons are in docs/architecture/service-lifecycle.md.
const fn longest_delay(program: Program) -> u64 {
    match program {
        Program::Phone | Program::Ui => 2 * SECOND,
        Program::Data => 5 * SECOND,
        Program::Init | Program::Location => 30 * SECOND,
    }
}

/// One supervised service. There is no state that gives up.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Service {
    delay: u64,
    longest: u64,
    since: u64,
    due: Option<u64>,
}

impl Service {
    /// Due to start at once.
    pub const fn new(program: Program) -> Self {
        Service {
            delay: FIRST_DELAY,
            longest: longest_delay(program),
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
        self.delay = (self.delay * 2).min(self.longest);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const LIMITS: [(Program, u64); 4] = [
        (Program::Data, 5),
        (Program::Phone, 2),
        (Program::Location, 30),
        (Program::Ui, 2),
    ];

    #[test]
    fn delays_double_to_the_limit_of_the_service_and_never_stop() {
        for (program, seconds) in LIMITS {
            let mut s = Service::new(program);
            assert_eq!(s.due(), Some(0));
            let mut now = 0;
            let mut wanted = FIRST_DELAY;
            for _ in 0..10_000 {
                s.started(now);
                assert_eq!(s.due(), None);
                s.ended(now);
                now += wanted;
                assert_eq!(s.due(), Some(now), "{program:?}");
                wanted = (wanted * 2).min(seconds * SECOND);
            }
            assert_eq!(wanted, seconds * SECOND);
        }
    }

    /// Share of the CPU in percent if every life uses `cost` and then ends.
    fn busy(program: Program, cost: u64) -> u64 {
        let (mut now, mut used) = (0, 0);
        let mut s = Service::new(program);
        while now < 3600 * SECOND {
            now = s.due().unwrap();
            s.started(now);
            now += cost;
            used += cost;
            s.ended(now);
        }
        used * 100 / now
    }

    /// The figures of docs/architecture/service-lifecycle.md, for an hour.
    #[test]
    fn a_service_that_never_works_leaves_time_for_the_others() {
        const MS: u64 = SECOND / 1000;
        for (program, crash, most, hang, most_hanging) in [
            (Program::Data, 450, 8, 5, 50),
            (Program::Phone, 50, 2, 2, 50),
            (Program::Location, 43, 0, 2, 6),
            (Program::Ui, 310, 13, 3, 60),
        ] {
            let share = busy(program, crash * MS);
            assert!(share <= most, "{program:?} crashes: {share}%");
            let share = busy(program, hang * SECOND);
            assert!(share <= most_hanging, "{program:?} hangs: {share}%");
        }
    }

    #[test]
    fn a_stable_run_resets_the_delay() {
        for (ran, expected) in [
            (0, 4 * FIRST_DELAY),
            (STABLE - 1, 4 * FIRST_DELAY),
            (STABLE, FIRST_DELAY),
        ] {
            let mut s = Service::new(Program::Phone);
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
        let mut s = Service::new(Program::Phone);
        let now = STABLE * 2;
        s.ended(now);
        s.ended(now);
        assert_eq!(s.due(), Some(now + 2 * FIRST_DELAY));
    }
}
