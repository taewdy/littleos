//! QEMU virt-11.1 with one CPU: PL011 UART0, GICv2, PL031 clock and
//! virtio-mmio slots. The generic loader meets the start-up conditions.

#[cfg(feature = "fault-devices")]
pub(crate) mod faults;
mod slots;

use crate::machine::Machine;
use crate::timer;
use core::ops::Range;
use core::ptr::read_volatile;
use littleos_kernel::devices::{Hub, SLOTS};
use littleos_kernel::fdt;
use littleos_kernel::frames::{FRAME, Frames};
use littleos_kernel::paging::USER_START;
use slots::{Shared, Slots};

pub(crate) const UART: usize = 0x0900_0000;
/// PL011 receive, shared peripheral 1.
#[cfg(any(feature = "crash-test", feature = "fault-devices"))]
pub(crate) const UART_INTERRUPT: u32 = 33;
pub(crate) const DISTRIBUTOR: usize = 0x0800_0000;
pub(crate) const CPU_INTERFACE: usize = 0x0801_0000;
const CLOCK: usize = 0x0901_0000;
const VIRTIO: usize = 0x0a00_0000;
const VIRTIO_STRIDE: usize = 0x200;
/// Interrupt of the first slot. Shared peripheral 16 is interrupt ID 48.
const VIRTIO_INTERRUPT: u32 = 48;
/// The first 2 MiB hold QEMU's device tree, then comes the kernel.
const RAM: u64 = 0x4000_0000;

pub(crate) const REGISTERS: [Range<u64>; 5] = [
    DISTRIBUTOR as u64..DISTRIBUTOR as u64 + 0x1000,
    CPU_INTERFACE as u64..CPU_INTERFACE as u64 + 0x2000,
    UART as u64..UART as u64 + 0x1000,
    CLOCK as u64..CLOCK as u64 + 0x1000,
    VIRTIO as u64..VIRTIO as u64 + (SLOTS * VIRTIO_STRIDE) as u64,
];

pub(crate) fn uart_clock() -> u32 {
    24_000_000
}

/// From the device tree QEMU leaves at the start of RAM.
pub(crate) fn ram_end() -> u64 {
    // SAFETY: The board has at least the 2 MiB below the kernel image, or the
    // loader could not have placed the kernel. Nothing writes there after reset.
    let area = unsafe { core::slice::from_raw_parts(RAM as *const u8, fdt::MAX_SIZE) };
    let bank = fdt::bank_containing(area, RAM).expect("no memory bank in the device tree");
    // The identity map must stay below the user half.
    let end = (bank.base + bank.size).min(USER_START);
    end - end % FRAME
}

pub(crate) fn stopped() -> ! {
    loop {
        timer::wait();
    }
}

/// From the PL031.
pub(crate) fn wall_clock() -> u64 {
    // SAFETY: The data register is readable at any time.
    u64::from(unsafe { read_volatile(CLOCK as *const u32) })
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
