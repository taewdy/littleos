//! The order in which a GICv3 is set up at EL1, for one CPU. Section numbers are
//! those of Arm IHI 0069G. The binary supplies the registers.
//!
//! The same writes serve both views of the registers: that of the non-secure
//! side, with firmware above us that owns the secure side, and that of a system
//! with one side only. Only group 1 is used.

use core::fmt;
use core::ops::Range;

/// Longest wait for one answer, in nanoseconds.
pub const PATIENCE: u64 = 100_000_000;

/// A register frame.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Frame {
    Distributor,
    /// The first 64 KiB of this CPU's redistributor.
    Redistributor,
    /// The second, for interrupts below 32.
    Private,
}

/// CPU interface registers, reached as system registers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum System {
    /// ICC_SRE_EL1
    Enable,
    /// ICC_IGRPEN1_EL1
    Group1,
    /// ICC_PMR_EL1
    PriorityMask,
    /// ICC_BPR1_EL1
    BinaryPoint,
    /// ICC_CTLR_EL1
    Control,
    /// ICC_AP1R0_EL1
    Active,
}

pub trait Registers {
    fn read(&self, frame: Frame, offset: usize) -> u32;
    fn write(&mut self, frame: Frame, offset: usize, value: u32);
    fn write_byte(&mut self, frame: Frame, offset: usize, value: u8);
    fn write_wide(&mut self, frame: Frame, offset: usize, value: u64);
    fn read_system(&self, register: System) -> u64;
    /// Takes effect before the next access of any kind.
    fn write_system(&mut self, register: System, value: u64);
    /// Nanoseconds since boot.
    fn now(&self) -> u64;
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Problem {
    /// No redistributor says that it belongs to this CPU.
    NoRedistributor,
    /// Whoever is above us keeps the system registers from us.
    NoSystemRegisters,
    /// Whoever is above us lets only more urgent interrupts through than we can
    /// make. This is the mask that stayed.
    Masked(u64),
    /// This frame did not answer in time.
    Silent(Frame),
}

impl fmt::Display for Problem {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        match self {
            Problem::NoRedistributor => f.write_str("no redistributor for this CPU"),
            Problem::NoSystemRegisters => f.write_str("no system registers"),
            Problem::Masked(mask) => write!(f, "the priority mask stays at {mask:#x}"),
            Problem::Silent(frame) => write!(f, "{frame:?} does not answer"),
        }
    }
}

/// Bytes of one CPU's redistributor: two frames of 64 KiB, or four if it also
/// serves virtual interrupts directly (section 12.10).
pub const REDISTRIBUTOR: u64 = 0x2_0000;

/// This CPU's redistributor in the window of all of them. `affinity` is from
/// MPIDR_EL1, `kind` reads GICR_TYPER of a frame at this address.
pub fn redistributor(
    window: Range<u64>,
    affinity: u64,
    mut kind: impl FnMut(u64) -> u64,
) -> Result<u64, Problem> {
    const VIRTUAL: u64 = 1 << 1;
    const LAST: u64 = 1 << 4;
    // MPIDR has the highest level apart from the others, GICR_TYPER does not.
    let wanted = affinity >> 8 & 0xff00_0000 | affinity & 0xff_ffff;
    let mut at = window.start;
    while window.end.saturating_sub(at) >= REDISTRIBUTOR {
        let found = kind(at);
        if found >> 32 == wanted {
            return Ok(at);
        }
        if found & LAST != 0 {
            break;
        }
        at += REDISTRIBUTOR << (found & VIRTUAL != 0) as u32;
    }
    Err(Problem::NoRedistributor)
}

const CONTROL: usize = 0;
/// GICD_CTLR: affinity routing, bit 4 in the non-secure view and with one side.
const ROUTING: u32 = 1 << 4;
/// GICD_CTLR: group 1 with affinity routing, in both views.
const GROUP1: u32 = 1 << 1;
const WAKER: usize = 0x14;
const GROUP: usize = 0x80;
const SET_ENABLE: usize = 0x100;
const CLEAR_ENABLE: usize = 0x180;
const CLEAR_PENDING: usize = 0x280;
const CLEAR_ACTIVE: usize = 0x380;
const PRIORITY: usize = 0x400;
const ROUTE: usize = 0x6000;
/// The same for all, so that none interrupts another.
const NORMAL: u8 = 0x80;

fn wait(
    io: &mut impl Registers,
    frame: Frame,
    mut done: impl FnMut(&mut dyn FnMut(Frame, usize) -> u32) -> bool,
) -> Result<(), Problem> {
    let until = io.now().saturating_add(PATIENCE);
    loop {
        // Time first: whoever was held up here still looks once more.
        let late = io.now() >= until;
        if done(&mut |frame, offset| io.read(frame, offset)) {
            return Ok(());
        }
        if late {
            return Err(Problem::Silent(frame));
        }
        core::hint::spin_loop();
    }
}

/// Until earlier writes that turn something off are seen everywhere.
fn settle(io: &mut impl Registers, frame: Frame) -> Result<(), Problem> {
    let (home, pending) = match frame {
        Frame::Distributor => (Frame::Distributor, 1 << 31),
        // GICR_CTLR.RWP, for both frames.
        _ => (Frame::Redistributor, 1 << 3),
    };
    wait(io, home, |read| read(home, CONTROL) & pending == 0)
}

/// Let an interrupt reach this CPU, or stop it.
pub fn allow(io: &mut impl Registers, affinity: u64, id: u32, allow: bool) -> Result<(), Problem> {
    let shared = id >= 32;
    let frame = if shared {
        Frame::Distributor
    } else {
        Frame::Private
    };
    let (bank, bit) = (id as usize / 32 * 4, 1 << (id % 32));
    if !allow {
        io.write(frame, CLEAR_ENABLE + bank, bit);
        return settle(io, frame);
    }
    io.write_byte(frame, PRIORITY + id as usize, NORMAL);
    if shared {
        io.write_wide(frame, ROUTE + id as usize * 8, affinity & 0xff_00ff_ffff);
    }
    io.write(frame, SET_ENABLE + bank, bit);
    Ok(())
}

/// Forget what a bootloader allowed or left unfinished, and give every interrupt
/// to group 1. Where firmware owns an interrupt or the groups, that is ignored.
fn clear(io: &mut impl Registers, frame: Frame, bank: usize) {
    for register in [CLEAR_ENABLE, CLEAR_PENDING, CLEAR_ACTIVE, GROUP] {
        io.write(frame, register + bank * 4, u32::MAX);
    }
}

/// Set everything up with only the timer allowed.
pub fn init(io: &mut impl Registers, affinity: u64, timer: u32) -> Result<(), Problem> {
    // Also turns off bypassing, where that is for us to say (section 3.2).
    const ENABLED: u64 = 1;
    let before = io.read_system(System::Enable);
    if before & 7 != 7 {
        io.write_system(System::Enable, before | 7);
    }
    if io.read_system(System::Enable) & ENABLED == 0 {
        return Err(Problem::NoSystemRegisters);
    }
    io.write_system(System::Group1, 0);

    // Routing may only change while the groups are off (section 2.3.3).
    let routing = io.read(Frame::Distributor, CONTROL) & ROUTING;
    io.write(Frame::Distributor, CONTROL, routing);
    settle(io, Frame::Distributor)?;
    io.write(Frame::Distributor, CONTROL, ROUTING);
    settle(io, Frame::Distributor)?;
    let banks = io.read(Frame::Distributor, 4) as usize % 32 + 1;
    // Bank 0 is in the redistributor. 1020 and above are no interrupts.
    for bank in 1..banks.min(32) {
        clear(io, Frame::Distributor, bank);
    }
    settle(io, Frame::Distributor)?;

    // Firmware has done this on a phone, where the register reads as zero to us
    // and ignores writes (GICR_WAKER).
    const SLEEP: u32 = 1 << 1;
    const ASLEEP: u32 = 1 << 2;
    let waker = io.read(Frame::Redistributor, WAKER);
    if waker & SLEEP != 0 {
        // Waking it before it is asleep is not allowed.
        wait(io, Frame::Redistributor, |read| {
            read(Frame::Redistributor, WAKER) & ASLEEP != 0
        })?;
        io.write(Frame::Redistributor, WAKER, waker & !SLEEP);
    }
    wait(io, Frame::Redistributor, |read| {
        read(Frame::Redistributor, WAKER) & ASLEEP == 0
    })?;
    clear(io, Frame::Private, 0);
    settle(io, Frame::Private)?;

    // Nothing is being served. Ending an interrupt also deactivates it.
    const SPLIT_END: u64 = 1 << 1;
    io.write_system(System::Active, 0);
    let control = io.read_system(System::Control);
    io.write_system(System::Control, control & !SPLIT_END);
    io.write_system(System::BinaryPoint, 0);
    io.write_system(System::PriorityMask, 0xff);
    // If the secure side left it below 0x80, we read 0 and cannot change it
    // (ICC_PMR_EL1). Only priorities below the mask are signalled.
    let mask = io.read_system(System::PriorityMask);
    if mask <= u64::from(NORMAL) {
        return Err(Problem::Masked(mask));
    }
    allow(io, affinity, timer, true)?;
    io.write(Frame::Distributor, CONTROL, ROUTING | GROUP1);
    io.write_system(System::Group1, 1);
    Ok(())
}

/// The interrupt this acknowledged, unless the number means that there is none.
pub fn acknowledged(id: u64) -> Option<u32> {
    let id = id as u32 & 0xff_ffff;
    (!(1020..1024).contains(&id)).then_some(id)
}

#[cfg(test)]
mod tests;
