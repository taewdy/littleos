use super::*;
use std::vec::Vec;

const SECOND: u64 = 1_000_000_000;

struct Fake {
    enable: u32,
    bite: u32,
    resets: Vec<u64>,
    now: u64,
}

impl Registers for Fake {
    fn read(&self, offset: usize) -> u32 {
        match offset {
            8 => self.enable,
            0x14 => self.bite,
            _ => panic!("read {offset:#x}"),
        }
    }
    fn write(&mut self, offset: usize, value: u32) {
        assert_eq!((offset, value), (4, 1), "only a reset, never on or off");
        assert_eq!(self.enable & 1, 1);
        self.resets.push(self.now);
    }
}

fn fake(enable: u32, bite: u32) -> Fake {
    Fake {
        enable,
        bite,
        resets: Vec::new(),
        now: 5 * SECOND,
    }
}

#[test]
fn one_that_is_off_is_left_alone() {
    // Bit 1 only says that it may wake the phone.
    for enable in [0, 2] {
        let mut io = fake(enable, 9);
        let mut dog = Watchdog::find(&mut io, 0);
        assert_eq!(dog, Watchdog::default());
        assert_eq!(dog.tend(&mut io, u64::MAX), None);
        assert!(io.resets.is_empty());
    }
}

#[test]
fn one_that_runs_is_reset_at_once_and_then_in_time() {
    // Limits in ticks, and the longest pause between resets.
    for (bite, pause) in [
        (12 * 32_764, 2 * SECOND),
        (8 * 32_764, 2 * SECOND),
        (4 * 32_764, SECOND),
        (16_382, SECOND / 8),
        (3, SECOND / 10),
        (0, SECOND / 10),
        (u32::MAX, 2 * SECOND),
    ] {
        let mut io = fake(1, bite);
        let start = io.now;
        let mut dog = Watchdog::find(&mut io, start);
        assert_eq!(dog.pause, pause, "{bite}");
        // Asked too early, it is not reset, and says when to come back.
        while io.now < start + 30 * SECOND {
            let now = io.now;
            let next = dog.tend(&mut io, now).unwrap();
            assert!(next > now && next <= now + pause);
            io.now = (now + SECOND / 100).min(next);
        }
        let gaps: Vec<u64> = io.resets.windows(2).map(|two| two[1] - two[0]).collect();
        assert_eq!(io.resets[0], start);
        assert!(gaps.len() as u64 >= 30 * SECOND / pause - 1);
        assert!(gaps.iter().all(|gap| *gap == pause));
    }
}

#[test]
fn a_late_call_resets_once() {
    let mut io = fake(1, 12 * 32_764);
    let start = io.now;
    let mut dog = Watchdog::find(&mut io, start);
    io.now += 7 * SECOND;
    let now = io.now;
    assert_eq!(dog.tend(&mut io, now), Some(now + 2 * SECOND));
    assert_eq!(io.resets.len(), 2);
    assert_eq!(dog.tend(&mut io, u64::MAX), Some(u64::MAX));
}
