//! Makes real devices misbehave on request from serial, to test recovery.
//! Never in the shipped image. All of it sits between the driver and the
//! registers of one virtio-mmio slot:
//!
//! | Byte | Effect |
//! | --- | --- |
//! | `g`, `b` | The next display or disk request is published with an impossible ring index. QEMU then asks for a reset. |
//! | `G`, `B` | Display or disk requests are never announced, so they never finish. |
//! | `K` | Disk interrupts are never acknowledged, so the line stays high. |
//! | `r` | Ends `G`, `B` and `K`. |
//!
//! With `fault-small-disk` the disk also claims a transfer limit too small for
//! the kernel, from boot.

use crate::virt;
use core::ptr::{read_volatile, write_volatile};
use core::sync::atomic::{AtomicU8, AtomicU32, Ordering::Relaxed};
use littleos_kernel::devices::SLOTS;

/// tools/build.py looks for this to tell the images apart.
static MARKER: [u8; 27] = *b"LITTLEOS DEVICE FAULT IMAGE";

const BLOCK: u32 = 2;
const GPU: u32 = 16;

static ORDERS: [AtomicU8; 128] = [const { AtomicU8::new(0) }; 128];
/// Address of the available ring of queue 0, by slot.
static RINGS: [AtomicU32; SLOTS] = [const { AtomicU32::new(0) }; SLOTS];

pub(super) fn enable() {
    core::hint::black_box(&MARKER);
    virt::enable_input();
}

pub(super) fn interrupt(number: u32) {
    if number != virt::UART_INTERRUPT {
        return;
    }
    while let Some(byte) = virt::read_byte() {
        if byte == b'r' {
            ORDERS.iter().for_each(|order| order.store(0, Relaxed));
        } else if let Some(order) = ORDERS.get(usize::from(byte)) {
            order.store(1, Relaxed);
        }
    }
}

fn ordered(byte: u8) -> bool {
    ORDERS[usize::from(byte)].load(Relaxed) != 0
}

/// What the driver reads from a register of device type `device`.
pub(super) fn read(device: u32, offset: usize, value: u32) -> u32 {
    const SIZE_MAX: u32 = 1 << 1;
    if !cfg!(feature = "fault-small-disk") || device != BLOCK {
        return value;
    }
    match offset {
        0x010 => value | SIZE_MAX,
        0x108 => 4096,
        _ => value,
    }
}

/// False if this write must not reach the device.
pub(super) fn write(slot: usize, device: u32, offset: usize, value: u32) -> bool {
    let (corrupt, swallow) = match device {
        GPU => (b'g', b'G'),
        BLOCK => (b'b', b'B'),
        _ => return true,
    };
    match offset {
        0x064 => device != BLOCK || !ordered(b'K'),
        0x090 => {
            // The display's second queue is unused, so this is always queue 0.
            RINGS[slot].store(value, Relaxed);
            true
        }
        0x050 => {
            if ORDERS[usize::from(corrupt)].swap(0, Relaxed) != 0 {
                let index = (RINGS[slot].load(Relaxed) as usize + 2) as *mut u16;
                // SAFETY: The driver just gave the device this ring address,
                // inside device memory that is only accessed as here.
                unsafe { write_volatile(index, read_volatile(index).wrapping_add(0x100)) };
            }
            !ordered(swallow)
        }
        _ => true,
    }
}
