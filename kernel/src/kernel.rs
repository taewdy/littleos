//! Processes, scheduling, messages and system calls.
//!
//! The kernel runs with interrupts masked and never blocks. A trap saves the
//! caller's registers here, changes some states, and `resume` picks who runs.
//! User memory is only reached by walking the owner's own tables.

use crate::clock::Clock;
use crate::elf;
use crate::frames::{FRAME, Frames};
use crate::hardware::{Device, Devices, Hardware, Operation, Physical};
use crate::paging::{self, Access, Kind};
use crate::watch::{Cause, Limits, Watch};
use core::fmt::Write;
use littleos_abi::manifest::{Manifest, Program, manifest};
use littleos_abi::{
    DisplayInfo, Error, ExitInfo, FOREVER, KERNEL_SENDER, MAX_MESSAGE, SECTOR, Syscall, ended,
    notify,
};

pub const PROGRAMS: usize = Program::ALL.len();
pub const SLICE: u64 = 10_000_000;
/// A device that takes longer than this is treated as broken.
pub const OPERATION_TIMEOUT: u64 = 5_000_000_000;
/// Pause before the kernel starts init again after it ends.
pub const INIT_RESTART: u64 = 1_000_000_000;
/// While one program runs on and on, look at the clock this often. If the whole
/// machine is held up, as when its host is busy, at most this much is counted.
pub const LAP: u64 = 100_000_000;
pub const MAX_TRANSFER: u64 = 64 << 10;
/// One page above the stack stays unmapped, as does everything below it.
pub const STACK_TOP: u64 = paging::USER_END - FRAME;
pub const STACK_SIZE: u64 = 256 << 10;
pub const DISPLAY_ADDRESS: u64 = paging::PROGRAM_END;
/// The crash-test image maps one instruction here that jumps to itself, in the
/// last page a program could use.
#[cfg(any(test, feature = "crash-test"))]
const LOOP_ADDRESS: u64 = paging::PROGRAM_END - FRAME;
#[cfg(feature = "crash-test")]
const LOOP: [u8; 4] = 0x1400_0000_u32.to_le_bytes();

/// Saved EL0 registers. The trap entry code depends on this layout.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Frame {
    pub x: [u64; 31],
    pub sp: u64,
    pub pc: u64,
    pub pstate: u64,
    /// TPIDR_EL0, writable by user code.
    pub tls: u64,
    pub reserved: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Trap {
    Interrupt,
    SystemCall,
    Fault { syndrome: u64, address: u64 },
}

/// When the kernel needs control back, in nanoseconds since boot.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Next {
    Run { until: Option<u64> },
    Idle { until: Option<u64> },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Call {
    to: usize,
    address: u64,
    len: u64,
    reply_address: u64,
    reply_capacity: u64,
    /// Queue position among callers of the same program.
    arrival: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum State {
    /// No process. An unread `ended` record may remain.
    Free,
    Ready,
    Receiving {
        address: u64,
        capacity: u64,
    },
    /// Queued until the target receives.
    Sending(Call),
    /// Delivered. Only the holder of `token` in `call.to` may answer.
    Waiting {
        call: Call,
        token: u64,
    },
    /// A device is working. `address` is the destination of a read.
    Operating {
        operation: Operation,
        address: u64,
    },
}

#[derive(Clone, Copy)]
struct Slot {
    state: State,
    frame: Frame,
    root: u64,
    deadline: Option<u64>,
    pending: u64,
    /// Frames to get back when the process ends.
    charged: usize,
    display_mapped: bool,
    ended: Option<ExitInfo>,
    watch: Watch,
}

const EMPTY: Slot = Slot {
    state: State::Free,
    frame: Frame {
        x: [0; 31],
        sp: 0,
        pc: 0,
        pstate: 0,
        tls: 0,
        reserved: 0,
    },
    root: 0,
    deadline: None,
    pending: 0,
    charged: 0,
    display_mapped: false,
    ended: None,
    watch: Watch::NEW,
};

const INIT: usize = Program::Init as usize;

pub struct Kernel<'a, H, D> {
    pub hardware: H,
    pub devices: D,
    frames: Frames<'a>,
    root: u64,
    images: [&'a [u8]; PROGRAMS],
    slots: [Slot; PROGRAMS],
    current: Option<usize>,
    /// Who ran last, for round robin.
    last: usize,
    slice_end: u64,
    tokens: u64,
    arrivals: u64,
    init_due: Option<u64>,
    /// The time that phone has set.
    clock: Clock,
    /// Who has had the CPU since `counted`.
    running: Option<usize>,
    /// Time up to which every `Watch` is right.
    counted: u64,
    /// When the kernel asked to be back. Being later is not a program's doing.
    alarm: Option<u64>,
    /// Longest turn and hold so far of each program, to check the limits by.
    #[cfg(feature = "trace")]
    longest: [[u64; 2]; PROGRAMS],
    /// Where programs shall go astray as soon as they next start.
    #[cfg(any(test, feature = "crash-test"))]
    doomed: [Option<u64>; PROGRAMS],
}

/// What a system call leaves behind.
enum Outcome {
    Return(u64),
    /// The state already says what the caller waits for, or it has ended.
    Blocked,
}

impl<'a, H: Hardware, D: Devices> Kernel<'a, H, D> {
    /// `root` holds the kernel mappings that every process shares.
    pub fn new(
        hardware: H,
        devices: D,
        frames: Frames<'a>,
        root: u64,
        images: [&'a [u8]; PROGRAMS],
    ) -> Self {
        Kernel {
            hardware,
            devices,
            frames,
            root,
            images,
            slots: [EMPTY; PROGRAMS],
            current: None,
            last: PROGRAMS - 1,
            slice_end: 0,
            tokens: 0,
            arrivals: 0,
            init_due: None,
            clock: Clock::UNSET,
            running: None,
            counted: 0,
            alarm: None,
            #[cfg(feature = "trace")]
            longest: [[0; 2]; PROGRAMS],
            #[cfg(any(test, feature = "crash-test"))]
            doomed: [None; PROGRAMS],
        }
    }

    /// Start init.
    pub fn boot(&mut self) -> Result<(), Error> {
        self.spawn(INIT)
    }

    pub fn current(&self) -> Option<Program> {
        self.current.map(|index| Program::ALL[index])
    }

    pub fn free_frames(&self) -> usize {
        self.frames.free_count()
    }

    /// Take over from EL0 with its registers.
    pub fn trap(&mut self, frame: &Frame, trap: Trap) {
        let me = self.current.expect("trap without a process");
        self.slots[me].frame = *frame;
        self.count_time();
        if trap == Trap::SystemCall {
            // What the kernel now does for it is charged at the next look.
            self.alarm = Some(self.counted.saturating_add(LAP));
        } else {
            self.running = None;
        }
        match trap {
            Trap::Interrupt => {}
            Trap::Fault { syndrome, address } => {
                let _ = writeln!(
                    Log(&mut self.hardware),
                    "user fault: program={me} esr={syndrome:#x} elr={:#x} far={address:#x}",
                    frame.pc
                );
                self.end(me, ended::FAULT, syndrome as i64);
            }
            Trap::SystemCall => match self.system_call(me, &frame.x) {
                Ok(Outcome::Return(value)) => self.slots[me].frame.x[0] = value,
                Ok(Outcome::Blocked) => {}
                Err(error) => self.slots[me].frame.x[0] = failure(error),
            },
        }
    }

    /// Handle finished device work and timeouts, then choose who runs.
    pub fn resume(&mut self, frame: &mut Frame) -> Next {
        let now = self.count_time();
        self.collect_events();
        self.expire(now);
        self.end_stuck();
        let ready = |slot: &Slot| slot.state == State::Ready;
        let keep = self
            .current
            .filter(|&me| ready(&self.slots[me]) && now < self.slice_end);
        let chosen = keep.or_else(|| {
            (1..=PROGRAMS)
                .map(|step| (self.last + step) % PROGRAMS)
                .find(|&index| ready(&self.slots[index]))
        });
        let until = self
            .slots
            .iter()
            .filter_map(|slot| slot.deadline)
            .chain(self.init_due)
            .chain((0..PROGRAMS).filter_map(|index| {
                let slot = &self.slots[index];
                let left = slot.watch.left(limits(index), false)?;
                could_answer(&slot.state).then(|| now.saturating_add(left))
            }))
            .min();
        if keep.is_none() {
            self.current = chosen;
            self.slice_end = now.saturating_add(SLICE);
        }
        self.running = chosen;
        let Some(me) = chosen else {
            self.alarm = until;
            return Next::Idle { until };
        };
        self.last = me;
        self.hardware.activate(self.slots[me].root, asid(me));
        *frame = self.slots[me].frame;
        // A program that comes back soon never sees this alarm.
        let left = self.slots[me].watch.left(limits(me), true).unwrap_or(LAP);
        let lap = now.saturating_add(left.min(LAP));
        let mut until = until.unwrap_or(u64::MAX).min(lap);
        // A lone process needs no other tick.
        if self.slots.iter().filter(|slot| ready(slot)).count() > 1 {
            until = until.min(self.slice_end);
        }
        self.alarm = Some(until);
        Next::Run { until: Some(until) }
    }

    /// Make a program fault as soon as it is next in user mode, by resuming it
    /// at an unmapped address. Ends any wait except one for a device.
    /// If it is not running, this happens to its next instance.
    #[cfg(any(test, feature = "crash-test"))]
    pub fn crash(&mut self, program: Program) {
        self.lead_astray(program, 0);
    }

    /// As `crash`, but it loops for ever from then on.
    #[cfg(any(test, feature = "crash-test"))]
    pub fn hang(&mut self, program: Program) {
        self.lead_astray(program, LOOP_ADDRESS);
    }

    #[cfg(any(test, feature = "crash-test"))]
    fn lead_astray(&mut self, program: Program, pc: u64) {
        let index = program as usize;
        match self.slots[index].state {
            State::Free => {
                self.doomed[index] = Some(pc);
                return;
            }
            State::Ready | State::Operating { .. } => {}
            _ => self.finish(index, Err(Error::TimedOut)),
        }
        self.slots[index].frame.pc = pc;
    }

    fn system_call(&mut self, me: usize, x: &[u64; 31]) -> Result<Outcome, Error> {
        let rights = manifest(Program::ALL[me]);
        let allow = |right: bool| if right { Ok(()) } else { Err(Error::Denied) };
        let done = Ok(Outcome::Return(0));
        match syscall(x[8]).ok_or(Error::BadSyscall)? {
            Syscall::Exit => {
                self.end(me, ended::EXIT, x[0] as i64);
                Ok(Outcome::Blocked)
            }
            Syscall::Yield => {
                self.slice_end = 0;
                done
            }
            Syscall::Monotonic => Ok(Outcome::Return(self.hardware.now())),
            Syscall::WallClock => {
                let time = self.wall_clock().ok_or(Error::Unavailable)?;
                Ok(Outcome::Return(time))
            }
            Syscall::SetWallClock => {
                allow(rights.clock)?;
                self.set_wall_clock(x[0])?;
                done
            }
            Syscall::Log => {
                if x[1] > MAX_MESSAGE as u64 {
                    return Err(Error::TooLarge);
                }
                self.check(me, x[0], x[1], false)?;
                self.each_chunk(me, x[0], x[1], |this, _, chunk| {
                    this.hardware.log(chunk);
                    Ok(chunk.len())
                })?;
                done
            }
            Syscall::Call => self.call(me, &rights, x),
            Syscall::Receive => {
                self.check(me, x[0], x[1], true)?;
                self.slots[me].state = State::Receiving {
                    address: x[0],
                    capacity: x[1],
                };
                self.slots[me].deadline = self.deadline(x[2]);
                if x[2] > 0 {
                    self.came_back(me);
                }
                self.deliver(me);
                Ok(Outcome::Blocked)
            }
            Syscall::Reply => self.reply(me, x[0], x[1], x[2]),
            Syscall::Notify => {
                let to = Program::from_raw(x[0]).ok_or(Error::BadArgument)?;
                allow(rights.may_notify.contains(&to) && x[1] & 0xffff == 0)?;
                if self.slots[to as usize].state == State::Free {
                    return Err(Error::PeerGone);
                }
                self.notify(to as usize, x[1]);
                done
            }
            Syscall::DisplayMap => {
                allow(rights.display)?;
                self.map_display(me, x[0])?;
                done
            }
            Syscall::DisplayFlush => {
                allow(rights.display)?;
                let screen = self.devices.display().ok_or(Error::Unavailable)?;
                let fits = |start: u64, len: u64, limit: u32| {
                    len != 0
                        && start
                            .checked_add(len)
                            .is_some_and(|end| end <= u64::from(limit))
                };
                if !fits(x[0], x[2], screen.width) || !fits(x[1], x[3], screen.height) {
                    return Err(Error::BadArgument);
                }
                let operation = Operation::Present {
                    x: x[0] as u32,
                    y: x[1] as u32,
                    width: x[2] as u32,
                    height: x[3] as u32,
                };
                self.operate(me, operation, 0)
            }
            Syscall::InputRead => {
                allow(rights.input)?;
                self.read_input(me, x[0], x[1])
            }
            Syscall::BlockSize => {
                allow(rights.block)?;
                let sectors = self.devices.sectors().ok_or(Error::Unavailable)?;
                Ok(Outcome::Return(sectors))
            }
            Syscall::BlockRead => {
                allow(rights.block)?;
                let (sector, len) = self.check_transfer(me, x, true)?;
                self.operate(me, Operation::Read { sector, len }, x[1])
            }
            Syscall::BlockWrite => {
                allow(rights.block)?;
                let (sector, len) = self.check_transfer(me, x, false)?;
                // Until records without a time are put in order (clock.md), nothing
                // is stored while the time is not known.
                self.wall_clock().ok_or(Error::Unavailable)?;
                self.operate(me, Operation::Write { sector, len }, x[1])
            }
            Syscall::BlockFlush => {
                allow(rights.block)?;
                self.devices.sectors().ok_or(Error::Unavailable)?;
                self.operate(me, Operation::Flush, 0)
            }
            Syscall::PortRead => {
                allow(rights.port)?;
                self.check(me, x[0], x[1], true)?;
                if x[1] == 0 {
                    // Still reports a missing link.
                    self.devices.port_read(&mut [])?;
                }
                self.read_port(me, x[0], x[1])
            }
            Syscall::PortWrite => {
                allow(rights.port)?;
                self.check(me, x[0], x[1], false)?;
                self.devices.port_write(&[])?;
                let sent = self.each_chunk(me, x[0], x[1], |this, _, chunk| {
                    this.devices.port_write(chunk)
                })?;
                Ok(Outcome::Return(sent))
            }
            Syscall::Spawn => {
                allow(rights.spawn)?;
                let program = Program::from_raw(x[0]).ok_or(Error::BadArgument)?;
                self.spawn(program as usize)?;
                done
            }
            Syscall::ReapChild => {
                allow(rights.spawn)?;
                self.check(me, x[0], size_of::<ExitInfo>() as u64, true)?;
                let Some(info) = self.slots.iter_mut().find_map(|slot| slot.ended.take()) else {
                    return done;
                };
                let mut bytes = [0; size_of::<ExitInfo>()];
                bytes[..4].copy_from_slice(&info.program.to_le_bytes());
                bytes[4..8].copy_from_slice(&info.reason.to_le_bytes());
                bytes[8..].copy_from_slice(&info.code.to_le_bytes());
                self.write_user(me, x[0], &bytes)?;
                Ok(Outcome::Return(1))
            }
        }
    }

    // Messages

    fn call(&mut self, me: usize, rights: &Manifest, x: &[u64; 31]) -> Result<Outcome, Error> {
        let to = Program::from_raw(x[0]).ok_or(Error::BadArgument)?;
        if !rights.may_call.contains(&to) {
            return Err(Error::Denied);
        }
        if x[2] > MAX_MESSAGE as u64 {
            return Err(Error::TooLarge);
        }
        self.check(me, x[1], x[2], false)?;
        self.check(me, x[3], x[4], true)?;
        let to = to as usize;
        if self.slots[to].state == State::Free {
            return Err(Error::PeerGone);
        }
        self.arrivals += 1;
        self.slots[me].state = State::Sending(Call {
            to,
            address: x[1],
            len: x[2],
            reply_address: x[3],
            reply_capacity: x[4],
            arrival: self.arrivals,
        });
        self.slots[me].deadline = self.deadline(x[5]);
        self.deliver(to);
        Ok(Outcome::Blocked)
    }

    /// Hand a waiting receiver its notifications or the oldest call that fits.
    fn deliver(&mut self, to: usize) {
        while let State::Receiving { address, capacity } = self.slots[to].state {
            let pending = core::mem::take(&mut self.slots[to].pending);
            if pending != 0 {
                self.finish_receive(to, 0, KERNEL_SENDER, pending);
                return;
            }
            let oldest = (0..PROGRAMS)
                .filter_map(|from| match self.slots[from].state {
                    State::Sending(call) if call.to == to => Some((from, call)),
                    _ => None,
                })
                .min_by_key(|(_, call)| call.arrival);
            let Some((from, call)) = oldest else { return };
            if call.len > capacity {
                self.finish(from, Err(Error::TooLarge));
                continue;
            }
            match self.copy_between(from, call.address, to, address, call.len) {
                Ok(()) => {
                    self.tokens += 1;
                    let token = self.tokens;
                    self.slots[from].state = State::Waiting { call, token };
                    self.finish_receive(to, call.len, from as u64, token);
                    self.slots[to].watch.took_call(token);
                }
                Err(error) => self.finish(from, Err(error)),
            }
        }
    }

    fn reply(&mut self, me: usize, token: u64, address: u64, len: u64) -> Result<Outcome, Error> {
        let caller = (0..PROGRAMS).find_map(|from| match self.slots[from].state {
            State::Waiting { call, token: held } if call.to == me && held == token => {
                Some((from, call))
            }
            _ => None,
        });
        let Some((from, call)) = caller else {
            // Answering a caller that has given up is a sign of life too.
            self.answered(me, token);
            return Err(Error::BadArgument);
        };
        if len > MAX_MESSAGE as u64 {
            return Err(Error::TooLarge);
        }
        self.check(me, address, len, false)?;
        let result = if len > call.reply_capacity {
            Err(Error::TooLarge)
        } else {
            self.copy_between(me, address, from, call.reply_address, len)
        };
        self.finish(from, result.map(|()| len));
        self.answered(me, token);
        result.map(|()| Outcome::Return(0))
    }

    fn notify(&mut self, to: usize, bits: u64) {
        if self.slots[to].state != State::Free {
            self.slots[to].pending |= bits;
            self.deliver(to);
        }
    }

    /// End a blocked system call.
    fn finish(&mut self, who: usize, result: Result<u64, Error>) {
        let slot = &mut self.slots[who];
        slot.state = State::Ready;
        slot.deadline = None;
        slot.frame.x[0] = result.unwrap_or_else(failure);
    }

    fn finish_receive(&mut self, who: usize, len: u64, sender: u64, extra: u64) {
        self.finish(who, Ok(len));
        self.came_back(who);
        self.slots[who].frame.x[1] = sender;
        self.slots[who].frame.x[2] = extra;
    }

    // Time

    /// For programs only, see `clock`. A time that was set counts for more than the
    /// board's own clock, which is never written.
    fn wall_clock(&self) -> Option<u64> {
        self.clock
            .read(self.hardware.now())
            .or_else(|| self.hardware.wall_clock())
    }

    fn set_wall_clock(&mut self, seconds: u64) -> Result<(), Error> {
        self.clock.set(seconds, self.hardware.now())?;
        for program in [Program::Phone, Program::Location, Program::Ui] {
            self.notify(program as usize, notify::CLOCK_CHANGED);
        }
        Ok(())
    }

    fn deadline(&self, timeout: u64) -> Option<u64> {
        (timeout != FOREVER).then(|| self.hardware.now().saturating_add(timeout))
    }

    fn expire(&mut self, now: u64) {
        for index in 0..PROGRAMS {
            if self.slots[index].deadline.is_none_or(|at| now < at) {
                continue;
            }
            if let State::Operating { operation, .. } = self.slots[index].state {
                self.devices.abandon(operation.device());
                self.finish(index, Err(Error::Io));
            } else {
                self.finish(index, Err(Error::TimedOut));
            }
        }
        if self.init_due.is_some_and(|at| at <= now) {
            // Keep trying: nothing else can restart services.
            self.init_due = self
                .spawn(INIT)
                .is_err()
                .then(|| now.saturating_add(INIT_RESTART));
        }
    }

    // Programs that stop answering. See `watch`.

    /// Charge the time since the last look to whoever had it. Returns the time.
    fn count_time(&mut self) -> u64 {
        let now = self.hardware.now();
        let alarm = self.alarm.take().unwrap_or(now);
        let mut passed = alarm.min(now).saturating_sub(self.counted);
        if now.saturating_sub(alarm) > LAP {
            // The machine was held up, and nothing tells since when.
            passed = passed.min(LAP);
        }
        self.counted = now;
        if let Some(running) = self.running {
            self.slots[running].watch.ran(passed);
        }
        for slot in &mut self.slots {
            if could_answer(&slot.state) {
                slot.watch.free(passed);
            }
        }
        now
    }

    fn came_back(&mut self, me: usize) {
        #[cfg(feature = "trace")]
        self.note(me, 0, self.slots[me].watch.turn());
        self.slots[me].watch.came_back();
    }

    /// It has done what it can about this token. Its caller no longer waits.
    fn answered(&mut self, me: usize, token: u64) {
        #[cfg(feature = "trace")]
        self.note(me, 1, self.slots[me].watch.hold().unwrap_or(0));
        let waits =
            |slot: &Slot| matches!(slot.state, State::Waiting { call, .. } if call.to == me);
        let more = self.slots.iter().any(waits);
        self.slots[me].watch.answered(token, more);
    }

    #[cfg(feature = "trace")]
    fn note(&mut self, me: usize, which: usize, time: u64) {
        const STEP: u64 = 1_000_000;
        if time > self.longest[me][which].saturating_add(STEP) {
            self.longest[me][which] = time;
            let name = ["turn", "hold"][which];
            let time = time / 1000;
            let _ = writeln!(
                Log(&mut self.hardware),
                "longest {name}: program={me} us={time}"
            );
        }
    }

    /// Only a program that could have answered is ever ended here, so no device
    /// request of its own is under way.
    fn end_stuck(&mut self) {
        for index in 0..PROGRAMS {
            let Slot { state, watch, .. } = self.slots[index];
            let Some(cause) = watch.overdue(limits(index)) else {
                continue;
            };
            if !could_answer(&state) {
                continue;
            }
            let _ = writeln!(
                Log(&mut self.hardware),
                "user stuck: program={index} cause={cause:?} pc={:#x}",
                self.slots[index].frame.pc
            );
            let code = match cause {
                Cause::Turn => ended::TURN,
                Cause::Hold => ended::HOLD,
            };
            self.end(index, ended::STUCK, code);
        }
    }

    // Devices

    fn operate(&mut self, me: usize, operation: Operation, address: u64) -> Result<Outcome, Error> {
        let (hardware, root) = (&self.hardware, self.slots[me].root);
        let mut fault = Ok(());
        self.devices.start(operation, &mut |offset, chunk| {
            // The whole buffer was checked and its owner cannot run meanwhile.
            fault = fault.and(copy_in(hardware, root, address + offset as u64, chunk));
        })?;
        debug_assert!(fault.is_ok());
        self.slots[me].state = State::Operating { operation, address };
        self.slots[me].deadline = self.deadline(OPERATION_TIMEOUT);
        Ok(Outcome::Blocked)
    }

    fn collect_events(&mut self) {
        let events = self.devices.poll();
        for (device, result) in [
            (Device::Block, events.block),
            (Device::Display, events.display),
        ] {
            if let Some(result) = result {
                self.complete(device, result);
            }
        }
        for (happened, right, bit) in port_and_input(&events) {
            if happened && let Some(owner) = owner(right) {
                self.notify(owner, bit);
            }
        }
    }

    fn complete(&mut self, device: Device, mut result: Result<(), Error>) {
        let waiting = (0..PROGRAMS).find_map(|index| match self.slots[index].state {
            State::Operating { operation, address } if operation.device() == device => {
                Some((index, operation, address))
            }
            _ => None,
        });
        let Some((index, operation, address)) = waiting else {
            return;
        };
        if let (Ok(()), Operation::Read { len, .. }) = (result, operation) {
            let mut chunk = [0; SECTOR];
            for offset in (0..len).step_by(SECTOR) {
                result = self
                    .devices
                    .read_data(offset, &mut chunk)
                    .and_then(|()| self.write_user(index, address + offset as u64, &chunk));
                if result.is_err() {
                    break;
                }
            }
        }
        self.finish(index, result.map(|()| 0));
    }

    fn check_transfer(&self, me: usize, x: &[u64; 31], write: bool) -> Result<(u64, usize), Error> {
        let (sector, address, len) = (x[0], x[1], x[2]);
        if len == 0 || !len.is_multiple_of(SECTOR as u64) {
            return Err(Error::BadArgument);
        }
        if len > MAX_TRANSFER {
            return Err(Error::TooLarge);
        }
        self.check(me, address, len, write)?;
        let sectors = self.devices.sectors().ok_or(Error::Unavailable)?;
        let end = sector.checked_add(len / SECTOR as u64);
        if end.is_none_or(|end| end > sectors) {
            return Err(Error::BadArgument);
        }
        Ok((sector, len as usize))
    }

    fn map_display(&mut self, me: usize, address: u64) -> Result<(), Error> {
        self.check(me, address, size_of::<DisplayInfo>() as u64, true)?;
        let screen = self.devices.display().ok_or(Error::Unavailable)?;
        if !self.slots[me].display_mapped {
            let before = self.frames.free_count();
            let attributes = paging::attributes(Kind::UserShared, Access::ReadWrite);
            let size = u64::from(screen.stride) * u64::from(screen.height);
            let mut result = Ok(());
            for offset in (0..size).step_by(FRAME as usize) {
                // Nothing of a previous owner's screen carries over.
                self.hardware.zero_frame(screen.address + offset);
                result = paging::map(
                    &mut self.hardware,
                    &mut self.frames,
                    self.slots[me].root,
                    DISPLAY_ADDRESS + offset,
                    screen.address + offset,
                    attributes,
                );
                if result.is_err() {
                    break;
                }
            }
            // Tables from a partial attempt still belong to the process.
            self.slots[me].charged += before - self.frames.free_count();
            result?;
            self.slots[me].display_mapped = true;
        }
        let mut bytes = [0; size_of::<DisplayInfo>()];
        bytes[..8].copy_from_slice(&DISPLAY_ADDRESS.to_le_bytes());
        bytes[8..12].copy_from_slice(&screen.width.to_le_bytes());
        bytes[12..16].copy_from_slice(&screen.height.to_le_bytes());
        bytes[16..20].copy_from_slice(&screen.stride.to_le_bytes());
        self.write_user(me, address, &bytes)
    }

    fn read_input(&mut self, me: usize, address: u64, max: u64) -> Result<Outcome, Error> {
        const SIZE: u64 = size_of::<littleos_abi::InputEvent>() as u64;
        let len = max.checked_mul(SIZE).ok_or(Error::BadPointer)?;
        self.check(me, address, len, true)?;
        if !self.devices.has_input() {
            return Err(Error::Unavailable);
        }
        let mut count = 0;
        while count < max {
            let event = match self.devices.input_read() {
                Ok(Some(event)) => event,
                Ok(None) => break,
                // Deliver what was already taken from the device first.
                Err(_) if count > 0 => break,
                Err(error) => return Err(error),
            };
            let mut bytes = [0; SIZE as usize];
            bytes[..2].copy_from_slice(&event.kind.to_le_bytes());
            bytes[2..4].copy_from_slice(&event.code.to_le_bytes());
            bytes[4..].copy_from_slice(&event.value.to_le_bytes());
            self.write_user(me, address + count * SIZE, &bytes)?;
            count += 1;
        }
        Ok(Outcome::Return(count))
    }

    fn read_port(&mut self, me: usize, address: u64, capacity: u64) -> Result<Outcome, Error> {
        let mut chunk = [0; 512];
        let mut total = 0;
        while total < capacity {
            let want = (capacity - total).min(chunk.len() as u64) as usize;
            let got = match self.devices.port_read(&mut chunk[..want]) {
                Ok(0) => break,
                Ok(got) => got,
                Err(_) if total > 0 => break,
                Err(error) => return Err(error),
            };
            self.write_user(me, address + total, &chunk[..got])?;
            total += got as u64;
        }
        Ok(Outcome::Return(total))
    }

    // User memory. `check` comes first so that failures have no partial effect.

    fn check(&self, who: usize, address: u64, len: u64, write: bool) -> Result<(), Error> {
        paging::check(&self.hardware, self.slots[who].root, address, len, write)
    }

    fn write_user(&mut self, who: usize, address: u64, data: &[u8]) -> Result<(), Error> {
        let root = self.slots[who].root;
        let mut done = 0;
        while done < data.len() {
            let (at, n) = piece(address + done as u64, data.len() - done);
            let to =
                paging::user_address(&self.hardware, root, at, true).ok_or(Error::BadPointer)?;
            self.hardware.write(to, &data[done..done + n]);
            done += n;
        }
        Ok(())
    }

    /// Feed a user buffer to `sink` until it accepts less than offered.
    fn each_chunk(
        &mut self,
        who: usize,
        address: u64,
        len: u64,
        mut sink: impl FnMut(&mut Self, u64, &[u8]) -> Result<usize, Error>,
    ) -> Result<u64, Error> {
        let mut chunk = [0; 512];
        let mut done = 0;
        while done < len {
            let want = (len - done).min(chunk.len() as u64) as usize;
            let root = self.slots[who].root;
            copy_in(&self.hardware, root, address + done, &mut chunk[..want])?;
            let taken = match sink(self, done, &chunk[..want]) {
                Ok(taken) => taken,
                Err(_) if done > 0 => break,
                Err(error) => return Err(error),
            };
            done += taken as u64;
            if taken < want {
                break;
            }
        }
        Ok(done)
    }

    fn copy_between(
        &mut self,
        from: usize,
        source: u64,
        to: usize,
        target: u64,
        len: u64,
    ) -> Result<(), Error> {
        let (from, to) = (self.slots[from].root, self.slots[to].root);
        let mut done = 0;
        while done < len {
            let (source_at, n) = piece(source + done, (len - done) as usize);
            let (target_at, n) = piece(target + done, n);
            let memory = &mut self.hardware;
            let a = paging::user_address(memory, from, source_at, false);
            let b = paging::user_address(memory, to, target_at, true);
            memory.copy(a.ok_or(Error::BadPointer)?, b.ok_or(Error::BadPointer)?, n);
            done += n as u64;
        }
        Ok(())
    }

    // Lifecycle

    fn spawn(&mut self, index: usize) -> Result<(), Error> {
        if self.slots[index].state != State::Free || self.slots[index].ended.is_some() {
            return Err(Error::Busy);
        }
        let image = elf::parse(self.images[index]).ok_or(Error::Unavailable)?;
        let before = self.frames.free_count();
        let root = paging::create_user(&mut self.hardware, &mut self.frames, self.root)
            .ok_or(Error::NoMemory)?;
        if let Err(error) = self.load(root, &image) {
            paging::destroy_user(&mut self.hardware, &mut self.frames, root);
            assert_eq!(self.frames.free_count(), before, "frames leaked");
            return Err(error);
        }
        let mut pending = 0;
        for (happened, right, bit) in port_and_input(&self.devices.waiting()) {
            if happened && owner(right) == Some(index) {
                pending |= bit;
            }
        }
        if index == INIT && self.slots.iter().any(|slot| slot.ended.is_some()) {
            pending |= notify::CHILD_EXITED;
        }
        self.slots[index] = Slot {
            state: State::Ready,
            frame: Frame {
                sp: STACK_TOP,
                pc: image.entry,
                ..Frame::default()
            },
            root,
            pending,
            charged: before - self.frames.free_count(),
            ..EMPTY
        };
        #[cfg(feature = "trace")]
        let _ = writeln!(Log(&mut self.hardware), "user start: program={index}");
        #[cfg(any(test, feature = "crash-test"))]
        if let Some(pc) = self.doomed[index].take() {
            self.slots[index].frame.pc = pc;
        }
        Ok(())
    }

    fn load(&mut self, root: u64, image: &elf::Image) -> Result<(), Error> {
        for segment in image.segments() {
            for offset in (0..segment.size).step_by(FRAME as usize) {
                let start = segment.data.len().min(offset as usize);
                let end = segment.data.len().min(start + FRAME as usize);
                self.add_page(
                    root,
                    segment.address + offset,
                    &segment.data[start..end],
                    segment.access,
                )?;
            }
        }
        for offset in (0..STACK_SIZE).step_by(FRAME as usize) {
            self.add_page(
                root,
                STACK_TOP - STACK_SIZE + offset,
                &[],
                Access::ReadWrite,
            )?;
        }
        #[cfg(feature = "crash-test")]
        self.add_page(root, LOOP_ADDRESS, &LOOP, Access::Execute)?;
        Ok(())
    }

    fn add_page(
        &mut self,
        root: u64,
        address: u64,
        data: &[u8],
        access: Access,
    ) -> Result<(), Error> {
        let frame = self.frames.alloc().ok_or(Error::NoMemory)?;
        self.hardware.zero_frame(frame);
        self.hardware.write(frame, data);
        if access == Access::Execute {
            self.hardware.sync_code(frame);
        }
        let attributes = paging::attributes(Kind::User, access);
        let memory = &mut self.hardware;
        let result = paging::map(memory, &mut self.frames, root, address, frame, attributes);
        if result.is_err() {
            self.frames.free(frame);
        }
        result
    }

    /// Tear down a process that waits for no device and tell everyone who depends on it.
    fn end(&mut self, me: usize, reason: u32, code: i64) {
        self.hardware.activate(self.root, 0);
        self.hardware.forget(asid(me));
        self.current = None;
        let Slot { root, charged, .. } = self.slots[me];
        let before = self.frames.free_count();
        paging::destroy_user(&mut self.hardware, &mut self.frames, root);
        assert_eq!(
            self.frames.free_count(),
            before + charged,
            "process frames leaked"
        );
        self.slots[me] = EMPTY;
        for index in 0..PROGRAMS {
            match self.slots[index].state {
                State::Sending(call) | State::Waiting { call, .. } if call.to == me => {
                    self.finish(index, Err(Error::PeerGone));
                }
                _ => {}
            }
        }
        if me == INIT {
            self.init_due = self.deadline(INIT_RESTART);
        } else {
            self.slots[me].ended = Some(ExitInfo {
                program: me as u32,
                reason,
                code,
            });
            self.notify(INIT, notify::CHILD_EXITED);
        }
    }
}

struct Log<'h, H>(&'h mut H);

impl<H: Hardware> Write for Log<'_, H> {
    fn write_str(&mut self, text: &str) -> core::fmt::Result {
        self.0.log(text.as_bytes());
        Ok(())
    }
}

fn limits(index: usize) -> Limits {
    let manifest = manifest(Program::ALL[index]);
    Limits {
        turn: manifest.turn_limit,
        hold: manifest.hold_limit,
    }
}

/// Not free, and not waiting for a device or another program.
fn could_answer(state: &State) -> bool {
    matches!(state, State::Ready | State::Receiving { .. })
}

/// Zero is the kernel's own.
fn asid(index: usize) -> u16 {
    index as u16 + 1
}

fn failure(error: Error) -> u64 {
    (-(error as i64)) as u64
}

fn syscall(number: u64) -> Option<Syscall> {
    use Syscall::*;
    const ALL: [Syscall; 21] = [
        Exit,
        Yield,
        Monotonic,
        WallClock,
        Log,
        Call,
        Receive,
        Reply,
        Notify,
        DisplayMap,
        DisplayFlush,
        InputRead,
        BlockSize,
        BlockRead,
        BlockWrite,
        BlockFlush,
        PortRead,
        PortWrite,
        Spawn,
        ReapChild,
        SetWallClock,
    ];
    ALL.into_iter().find(|call| *call as u64 == number)
}

type Right = fn(&Manifest) -> bool;

fn owner(right: Right) -> Option<usize> {
    (0..PROGRAMS).find(|&index| right(&manifest(Program::ALL[index])))
}

fn port_and_input(events: &crate::hardware::Events) -> [(bool, Right, u64); 4] {
    [
        (events.input, |m| m.input, notify::INPUT),
        (events.port_readable, |m| m.port, notify::PORT_READABLE),
        (events.port_writable, |m| m.port, notify::PORT_WRITABLE),
        (events.port_changed, |m| m.port, notify::PORT_CHANGED),
    ]
}

/// The part of a range that lies in one page.
fn piece(address: u64, len: usize) -> (u64, usize) {
    (address, len.min((FRAME - address % FRAME) as usize))
}

fn copy_in(memory: &impl Physical, root: u64, address: u64, out: &mut [u8]) -> Result<(), Error> {
    let mut done = 0;
    while done < out.len() {
        let (at, n) = piece(address + done as u64, out.len() - done);
        let from = paging::user_address(memory, root, at, false).ok_or(Error::BadPointer)?;
        memory.read(from, &mut out[done..done + n]);
        done += n;
    }
    Ok(())
}

#[cfg(test)]
mod tests;
