//! The Arm generic timer, and sleeping until an interrupt.

use core::arch::asm;

/// EL1 virtual timer, private peripheral 11.
pub(crate) const INTERRUPT: u32 = 27;

/// Ticks per second of the generic timer.
fn frequency() -> u128 {
    let hertz: u64;
    // SAFETY: Reads a constant register.
    unsafe { asm!("mrs {}, cntfrq_el0", out(reg) hertz, options(nomem, nostack)) };
    u128::from(hertz.max(1))
}

const NANOSECONDS: u128 = 1_000_000_000;

pub(crate) fn now() -> u64 {
    let ticks: u64;
    // SAFETY: Reads the counter. The barrier stops it being read early.
    unsafe { asm!("isb", "mrs {}, cntvct_el0", out(reg) ticks, options(nomem, nostack)) };
    (u128::from(ticks) * NANOSECONDS / frequency()) as u64
}

/// Interrupt at this time since boot, or not at all.
pub(crate) fn set_alarm(at: Option<u64>) {
    let (ticks, enable) = match at {
        // Rounded up, so the time has come when the interrupt arrives.
        Some(at) => {
            let ticks = (u128::from(at) * frequency()).div_ceil(NANOSECONDS);
            (u64::try_from(ticks).unwrap_or(u64::MAX), 1_u64)
        }
        None => (0, 0),
    };
    // SAFETY: The kernel is the only user of the EL1 virtual timer.
    unsafe {
        asm!("msr cntv_cval_el0, {}", "msr cntv_ctl_el0, {}", "isb",
            in(reg) ticks, in(reg) enable, options(nomem, nostack));
    }
}

/// Sleep until the interrupt controller signals an interrupt, which ends the
/// sleep although the CPU masks it. Never call this while holding an
/// [`Interrupt`](crate::gic::Interrupt): all have the same priority, so until it is ended no other one
/// is signalled, not even the timer, and the sleep would never end.
pub(crate) fn wait() {
    // SAFETY: This kernel runs privileged on ARM64. WFI only pauses the CPU and
    // does not touch memory, the stack or condition flags. It may also return
    // early, which every caller allows for. The barrier lets earlier memory
    // and device writes finish first.
    unsafe { asm!("dsb sy", "wfi", options(nostack, preserves_flags)) };
}
