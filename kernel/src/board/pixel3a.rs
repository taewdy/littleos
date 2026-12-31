//! Google Pixel 3a (`sargo`, SDM670). **This has never run on a phone.** Facts and
//! their sources are in docs/architecture/pixel-kernel.md.

use crate::machine::Machine;
use crate::timer;
use core::ops::Range;
use core::ptr::{read_volatile, write_volatile};
use core::sync::atomic::{AtomicU64, Ordering::Relaxed};
use littleos_kernel::absent::Absent;
use littleos_kernel::fdt::{Controller, Version};
use littleos_kernel::frames::Frames;
use littleos_kernel::phone::{FIRMWARE, PICTURE};
use littleos_kernel::watchdog::{READING_TIME, Registers, Watchdog};

pub(crate) use littleos_kernel::phone::SCREEN;

pub(crate) const CONTROLLERS: [Controller; 1] = [Controller {
    version: Version::V3,
    bases: [0x17a0_0000, 0x17a6_0000],
}];
/// Eight CPUs.
pub(crate) const REDISTRIBUTORS: u64 = 0x10_0000;
/// Private peripheral 3, the third of the timers in the device tree.
pub(crate) const TIMER_INTERRUPT: u32 = 19;

const WATCHDOG: usize = 0x1798_0000;

const WATCHDOG_PAGE: Range<u64> = WATCHDOG as u64..WATCHDOG as u64 + 0x1000;
pub(crate) const REGISTERS: [Range<u64>; 1] = [WATCHDOG_PAGE];

pub(crate) const RESERVED: [(u64, u64); 4] = [FIRMWARE[0], FIRMWARE[1], FIRMWARE[2], PICTURE];

/// Without one from the bootloader we know nothing about the RAM.
pub(crate) fn device_tree(passed: u64) -> Option<u64> {
    (passed != 0).then_some(passed)
}

/// There is no driver for the clock yet.
pub(crate) fn wall_clock() -> Option<u64> {
    None
}

pub(crate) type Devices = Absent;

pub(crate) fn discover(_: &mut Machine, _: &mut Frames) -> Devices {
    Absent
}

pub(crate) fn interrupt(_: &mut Devices, _: u32) {}

struct Dog;

// SAFETY for both: aligned registers of the watchdog, which Google's kernel for
// this phone also drives from EL1. The MMU is off, or they are mapped.
impl Registers for Dog {
    fn read(&self, offset: usize) -> u32 {
        // SAFETY: See above.
        unsafe { read_volatile((WATCHDOG + offset) as *const u32) }
    }
    fn write(&mut self, offset: usize, value: u32) {
        // SAFETY: See above.
        unsafe { write_volatile((WATCHDOG + offset) as *mut u32, value) };
    }
}

static PAUSE: AtomicU64 = AtomicU64::new(0);
static DUE: AtomicU64 = AtomicU64::new(0);

/// Look at the watchdog. Returns its limit in milliseconds if it runs.
pub(crate) fn find_watchdog() -> Option<u64> {
    let found = Watchdog::find(&mut Dog, timer::now());
    PAUSE.store(found.pause, Relaxed);
    DUE.store(found.due, Relaxed);
    (found.pause != 0).then_some(found.limit / 1_000_000)
}

pub(crate) fn tend() -> Option<u64> {
    let mut dog = Watchdog {
        limit: 0,
        pause: PAUSE.load(Relaxed),
        due: DUE.load(Relaxed),
    };
    let next = dog.tend(&mut Dog, timer::now());
    DUE.store(dog.due, Relaxed);
    next
}

/// Leave time to read the screen. Then a running watchdog restarts the phone.
/// Without one it stays like this until somebody holds the power key.
pub(crate) fn stopped() -> ! {
    let until = timer::now().saturating_add(READING_TIME);
    while timer::now() < until && tend().is_some() {
        core::hint::spin_loop();
    }
    loop {
        timer::wait();
    }
}
