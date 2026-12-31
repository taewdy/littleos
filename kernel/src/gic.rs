//! The board's GICv2 interrupt controller.

use crate::board::{CPU_INTERFACE, DISTRIBUTOR};
use crate::timer;
use core::ptr::{read_volatile, write_volatile};

fn write(register: usize, value: u32) {
    // SAFETY: Callers pass aligned GICv2 registers.
    unsafe { write_volatile(register as *mut u32, value) };
}

/// Let an interrupt reach this CPU, or stop it. Every one stays at reset
/// priority 0 and level-triggered.
pub(crate) fn allow(id: u32, allow: bool) {
    if id >= 32 {
        // SAFETY: GICD_ITARGETSR is byte accessible.
        unsafe { write_volatile((DISTRIBUTOR + 0x800 + id as usize) as *mut u8, 1) };
    }
    let bank = DISTRIBUTOR + if allow { 0x100 } else { 0x180 };
    write(bank + id as usize / 32 * 4, 1 << (id % 32));
}

/// Start the interrupt controller with only the timer allowed.
pub(crate) fn init() {
    const PRIORITY_MASK: usize = CPU_INTERFACE + 4;
    allow(timer::INTERRUPT, true);
    write(DISTRIBUTOR, 1);
    write(PRIORITY_MASK, 0xff);
    write(CPU_INTERFACE, 1);
}

/// An acknowledged interrupt. Dropping it lets the next one in.
pub(crate) struct Interrupt(u32);

impl Interrupt {
    pub(crate) fn number(&self) -> u32 {
        self.0 & 0x3ff
    }
}

impl Drop for Interrupt {
    fn drop(&mut self) {
        write(CPU_INTERFACE + 0x10, self.0);
    }
}

pub(crate) fn next() -> Option<Interrupt> {
    // SAFETY: Reading GICC_IAR acknowledges the interrupt, ended on drop.
    let id = unsafe { read_volatile((CPU_INTERFACE + 0xc) as *const u32) };
    // 1020 and above mean nothing is pending.
    let interrupt = (id & 0x3ff < 1020).then_some(Interrupt(id))?;
    if interrupt.number() == timer::INTERRUPT {
        // Level triggered: quiet it before ending it.
        timer::set_alarm(None);
    }
    Some(interrupt)
}

/// Stop signalling interrupts to this CPU.
pub(crate) fn stop() {
    write(CPU_INTERFACE, 0);
}
