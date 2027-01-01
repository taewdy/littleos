//! A Qualcomm watchdog that a bootloader may have left running. It stays as it
//! is found: if it runs, it is reset in time, so that a kernel that hangs is
//! ended by a restart into the phone's own system. Register offsets are facts
//! from Linux, drivers/watchdog/qcom-wdt.c.

use core::ops::RangeInclusive;

const RESET: usize = 0x04;
const ENABLE: usize = 0x08;
/// Ticks without a reset until it restarts the phone.
const BITE: usize = 0x14;
/// Of the clock `sleep_clk` (Linux, sdm670.dtsi).
const TICKS_PER_SECOND: u64 = 32_764;
/// Nanoseconds between resets. The longest is far below Google's 9.36 s and
/// still rare. The shortest keeps a strange limit from taking all our time.
const PAUSE: RangeInclusive<u64> = 100_000_000..=2_000_000_000;
/// How long a message stays after the kernel has stopped, in nanoseconds.
pub const READING_TIME: u64 = 60_000_000_000;

pub trait Registers {
    fn read(&self, offset: usize) -> u32;
    fn write(&mut self, offset: usize, value: u32);
}

/// All zero if it does not run.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Watchdog {
    /// Nanoseconds without a reset until it acts.
    pub limit: u64,
    /// Nanoseconds between our resets, 0 if there are none.
    pub pause: u64,
    /// Time of the next one.
    pub due: u64,
}

impl Watchdog {
    /// Look at it once, and reset it if it runs.
    pub fn find(io: &mut impl Registers, now: u64) -> Self {
        if io.read(ENABLE) & 1 == 0 {
            return Watchdog::default();
        }
        let limit = u64::from(io.read(BITE)) * 1_000_000_000 / TICKS_PER_SECOND;
        let pause = (limit / 4).clamp(*PAUSE.start(), *PAUSE.end());
        let mut found = Watchdog {
            limit,
            pause,
            due: now,
        };
        found.tend(io, now);
        found
    }

    /// Reset it if that is due. Returns when to call this again at the latest.
    pub fn tend(&mut self, io: &mut impl Registers, now: u64) -> Option<u64> {
        if self.pause == 0 {
            return None;
        }
        if now >= self.due {
            io.write(RESET, 1);
            self.due = now.saturating_add(self.pause);
        }
        Some(self.due)
    }
}

#[cfg(test)]
mod tests;
