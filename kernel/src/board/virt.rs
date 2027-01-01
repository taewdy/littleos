//! QEMU virt-11.1 with one CPU: PL011 UART0, GICv2 or GICv3, PL031 clock and
//! virtio-mmio slots. The generic loader meets the start-up conditions.

#[cfg(feature = "fault-devices")]
pub(crate) mod faults;
mod slots;

use crate::machine::Machine;
use crate::timer;
use core::ops::Range;
use core::ptr::read_volatile;
use littleos_kernel::devices::{Hub, SLOTS};
use littleos_kernel::fdt::{Controller, Version};
use littleos_kernel::frames::Frames;
use slots::{Shared, Slots};

pub(crate) const UART: usize = 0x0900_0000;
/// PL011 receive, shared peripheral 1.
#[cfg(any(feature = "crash-test", feature = "fault-devices"))]
pub(crate) const UART_INTERRUPT: u32 = 33;
/// QEMU has one or the other (`gic-version`).
pub(crate) const CONTROLLERS: [Controller; 2] = [
    Controller {
        version: Version::V2,
        bases: [0x0800_0000, 0x0801_0000],
    },
    Controller {
        version: Version::V3,
        bases: [0x0800_0000, 0x080a_0000],
    },
];
pub(crate) const REDISTRIBUTORS: u64 = 0x00f6_0000;
/// Private peripheral 11.
pub(crate) const TIMER_INTERRUPT: u32 = 27;
const CLOCK: usize = 0x0901_0000;
const VIRTIO: usize = 0x0a00_0000;
const VIRTIO_STRIDE: usize = 0x200;
/// Interrupt of the first slot. Shared peripheral 16 is interrupt ID 48.
const VIRTIO_INTERRUPT: u32 = 48;
const RAM: u64 = 0x4000_0000;

pub(crate) const REGISTERS: [Range<u64>; 3] = [
    UART as u64..UART as u64 + 0x1000,
    CLOCK as u64..CLOCK as u64 + 0x1000,
    VIRTIO as u64..VIRTIO as u64 + (SLOTS * VIRTIO_STRIDE) as u64,
];

pub(crate) fn uart_clock() -> u32 {
    24_000_000
}

/// The ELF start passes nothing, and QEMU leaves its device tree at the start of
/// RAM.
pub(crate) fn device_tree(passed: u64) -> Option<u64> {
    Some(if passed == 0 { RAM } else { passed })
}

/// With the feature `screen`, the Pixel 3a's picture at its real address, for the
/// test that starts this board with that phone's memory layout.
#[cfg(feature = "screen")]
pub(crate) use littleos_kernel::phone::SCREEN;
#[cfg(feature = "screen")]
pub(crate) const RESERVED: [(u64, u64); 1] = [littleos_kernel::phone::PICTURE];
#[cfg(not(feature = "screen"))]
pub(crate) const RESERVED: [(u64, u64); 0] = [];

/// There is no watchdog.
pub(crate) fn find_watchdog() -> Option<u64> {
    None
}

pub(crate) fn tend() -> Option<u64> {
    None
}

pub(crate) fn stopped() -> ! {
    loop {
        timer::wait();
    }
}

/// From the PL031. With the feature `screen` there is none, as on the Pixel.
pub(crate) fn wall_clock() -> Option<u64> {
    if cfg!(feature = "screen") {
        return None;
    }
    // SAFETY: The data register is readable at any time.
    Some(u64::from(unsafe { read_volatile(CLOCK as *const u32) }))
}

pub(crate) type Devices = Hub<Slots>;

pub(crate) fn discover(machine: &mut Machine, frames: &mut Frames) -> Devices {
    Hub::discover(Slots, |size| Shared::new(machine, frames, size))
}

/// Serve an interrupt if it comes from a virtio slot.
pub(crate) fn interrupt(devices: &mut Devices, number: u32) {
    if let Some(slot) = number.checked_sub(VIRTIO_INTERRUPT)
        && (slot as usize) < SLOTS
    {
        devices.interrupt(slot as usize);
    }
}
