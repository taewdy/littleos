//! The `first-light` build: 20 seconds after the greeting the timer's interrupt
//! restarts the machine, or 40 with `first-light-40`. A phone whose restart moves by
//! 20 seconds between the two ran this kernel, with a working timer and interrupt
//! controller, whatever its screen shows. No other build contains a firmware call
//! (tools/build.py checks).

use crate::console::print;
use crate::timer;
use core::arch::asm;
use core::sync::atomic::{AtomicU64, Ordering::Relaxed};
use littleos_kernel::restart::{Conduit, LIGHT_TIME, SYSTEM_RESET, is_due};

const NEVER: u64 = u64::MAX;
static DUE: AtomicU64 = AtomicU64::new(NEVER);
static CONDUIT: AtomicU64 = AtomicU64::new(0);

/// Called right after the greeting.
pub(crate) fn start(conduit: Option<Conduit>) {
    let Some(conduit) = conduit else {
        return print(format_args!("no restart: no PSCI in the device tree\n"));
    };
    CONDUIT.store((conduit == Conduit::Secure) as u64, Relaxed);
    DUE.store(timer::now().saturating_add(LIGHT_TIME), Relaxed);
    print(format_args!(
        "restart in {} s\n",
        LIGHT_TIME / 1_000_000_000
    ));
}

/// When the timer must interrupt for this.
pub(crate) fn due() -> Option<u64> {
    Some(DUE.load(Relaxed)).filter(|due| *due != NEVER)
}

/// An interrupt came. Restart if it is the timer's and the time is up.
pub(crate) fn interrupted(by_timer: bool) {
    if !is_due(by_timer, timer::now(), due()) {
        return;
    }
    // Once only, if it comes back.
    DUE.store(NEVER, Relaxed);
    print(format_args!("restarting\n"));
    let answer = reset(CONDUIT.load(Relaxed) != 0);
    print(format_args!("the restart failed: {answer}\n"));
}

fn reset(secure: bool) -> i64 {
    let answer: u64;
    // SAFETY: The device tree says that firmware takes standard calls this way.
    // SYSTEM_RESET has no arguments and touches no memory of ours. If it returns,
    // it may have changed any register that a C function may (SMC Calling
    // Convention, Arm DEN 0028).
    unsafe {
        if secure {
            asm!("dsb sy", "smc #0", inout("x0") SYSTEM_RESET => answer, clobber_abi("C"));
        } else {
            asm!("dsb sy", "hvc #0", inout("x0") SYSTEM_RESET => answer, clobber_abi("C"));
        }
    }
    // A 32-bit call answers with 32 bits.
    i64::from(answer as i32)
}
