//! Decides when a program has stopped answering (REL-001).
//!
//! Two clocks per program, and both stand still while it waits for a device or
//! for another program: the kernel limits the first wait and this module judges
//! the second at the program waited for.
//!
//! - **Turn.** CPU time used since it last came back to `Receive`, that is, was
//!   handed something or went to sleep there. Looking without waiting and
//!   finding nothing does not count, or a loop around it would go unnoticed.
//! - **Hold.** Time since it took a call, without answering any.

/// Both in nanoseconds. See `littleos_abi::manifest` for the values.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Limits {
    pub turn: u64,
    pub hold: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Cause {
    Turn,
    Hold,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Watch {
    turn: u64,
    hold: Option<u64>,
}

impl Watch {
    pub const NEW: Watch = Watch {
        turn: 0,
        hold: None,
    };

    /// It ran for this long.
    pub fn ran(&mut self, time: u64) {
        self.turn = self.turn.saturating_add(time);
    }

    /// This much time passed while it could have answered: it ran, waited for
    /// the CPU or slept in `Receive`.
    pub fn free(&mut self, time: u64) {
        if let Some(hold) = &mut self.hold {
            *hold = hold.saturating_add(time);
        }
    }

    pub fn came_back(&mut self) {
        self.turn = 0;
    }

    pub fn took_call(&mut self) {
        self.hold.get_or_insert(0);
    }

    /// `more` if it still owes another caller an answer.
    pub fn answered(&mut self, more: bool) {
        self.hold = more.then_some(0);
    }

    pub fn turn(&self) -> u64 {
        self.turn
    }

    pub fn hold(&self) -> Option<u64> {
        self.hold
    }

    pub fn overdue(&self, limits: Limits) -> Option<Cause> {
        if self.turn >= limits.turn {
            Some(Cause::Turn)
        } else if self.hold.is_some_and(|hold| hold >= limits.hold) {
            Some(Cause::Hold)
        } else {
            None
        }
    }

    /// Time until it could be overdue if nothing changes. `None`: never.
    pub fn left(&self, limits: Limits, running: bool) -> Option<u64> {
        let turn = running.then(|| limits.turn.saturating_sub(self.turn));
        let hold = self.hold.map(|hold| limits.hold.saturating_sub(hold));
        turn.into_iter().chain(hold).min()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const LIMITS: Limits = Limits { turn: 10, hold: 25 };

    #[test]
    fn a_turn_adds_up_until_it_comes_back() {
        let mut w = Watch::NEW;
        for _ in 0..3 {
            w.ran(3);
            assert_eq!(w.overdue(LIMITS), None);
        }
        assert_eq!(w.left(LIMITS, true), Some(1));
        assert_eq!(w.left(LIMITS, false), None, "nothing to wake for");
        w.came_back();
        w.ran(9);
        assert_eq!(w.overdue(LIMITS), None);
        w.ran(1);
        assert_eq!(w.overdue(LIMITS), Some(Cause::Turn));
        assert_eq!(w.left(LIMITS, true), Some(0));
    }

    #[test]
    fn a_call_is_held_until_any_answer() {
        let mut w = Watch::NEW;
        w.free(1000);
        assert_eq!((w.overdue(LIMITS), w.left(LIMITS, false)), (None, None));
        w.took_call();
        w.free(20);
        w.took_call(); // another one does not hide the first
        assert_eq!(w.left(LIMITS, false), Some(5));
        w.answered(true);
        w.free(24);
        assert_eq!(w.overdue(LIMITS), None);
        w.came_back(); // sleeping is not answering
        w.free(1);
        assert_eq!(w.overdue(LIMITS), Some(Cause::Hold));
        w.answered(false);
        w.free(u64::MAX);
        assert_eq!(w.overdue(LIMITS), None);
    }

    #[test]
    fn huge_times_do_not_wrap() {
        let mut w = Watch::NEW;
        w.took_call();
        for _ in 0..2 {
            w.ran(u64::MAX);
            w.free(u64::MAX);
        }
        assert_eq!(w.overdue(LIMITS), Some(Cause::Turn));
        assert_eq!(w.left(LIMITS, true), Some(0));
    }
}
