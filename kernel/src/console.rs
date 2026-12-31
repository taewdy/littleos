//! The board's PL011 serial console.

use crate::board::{self, UART};
#[cfg(any(feature = "crash-test", feature = "fault-devices"))]
use crate::gic;
use crate::timer;
use core::ptr::{read_volatile, write_volatile};
use littleos_kernel::uart::{divisors, transmit};

const FLAGS: usize = UART + 0x18;

/// Enable transmit at 115200 baud, eight data bits, no parity, one stop bit.
pub(crate) fn init() {
    const INTEGER_DIVISOR: usize = UART + 0x24;
    const FRACTIONAL_DIVISOR: usize = UART + 0x28;
    const LINE_CONTROL: usize = UART + 0x2c;
    const CONTROL: usize = UART + 0x30;
    const EIGHT_BITS: u32 = 0b11 << 5;
    const ENABLE_TX: u32 = 1 << 8;
    const ENABLE_UART: u32 = 1;

    let (integer, fraction) = divisors(board::uart_clock()).expect("serial clock");
    // SAFETY: The board says the UART is idle. These aligned registers are
    // writable PL011 MMIO on the sole CPU. Writing line control latches both
    // divisors before the transmitter is enabled.
    unsafe {
        write_volatile(INTEGER_DIVISOR as *mut u32, integer);
        write_volatile(FRACTIONAL_DIVISOR as *mut u32, fraction);
        write_volatile(LINE_CONTROL as *mut u32, EIGHT_BITS);
        write_volatile(CONTROL as *mut u32, ENABLE_TX | ENABLE_UART);
    }
}

/// Send a byte sequence in order.
pub(crate) fn write(message: &[u8]) {
    transmit(message, read_flags, timer::now, write_byte);
}

/// Write one byte after the caller has checked FIFO space.
fn write_byte(byte: u8) {
    // SAFETY: This is the aligned PL011 data register, outside Rust memory.
    // Only this CPU writes it, with interrupts masked.
    unsafe { write_volatile(UART as *mut u32, u32::from(byte)) };
}

/// Read the current PL011 status.
fn read_flags() -> u32 {
    // SAFETY: The aligned PL011 flags register permits 32-bit MMIO reads.
    unsafe { read_volatile(FLAGS as *const u32) }
}

/// Accept serial input, one interrupt per byte.
#[cfg(any(feature = "crash-test", feature = "fault-devices"))]
pub(crate) fn enable_input() {
    const CONTROL: usize = UART + 0x30;
    const INTERRUPT_MASK: usize = UART + 0x38;
    // SAFETY: Aligned PL011 registers on the sole CPU. Adds receive enable to
    // the settings from `init`, then allows the receive interrupt.
    unsafe {
        write_volatile(CONTROL as *mut u32, 1 << 9 | 1 << 8 | 1);
        write_volatile(INTERRUPT_MASK as *mut u32, 1 << 4);
    }
    gic::allow(board::UART_INTERRUPT, true);
}

/// Next byte received, if any. Taking the last one ends the interrupt.
#[cfg(any(feature = "crash-test", feature = "fault-devices"))]
pub(crate) fn read_byte() -> Option<u8> {
    const RX_EMPTY: u32 = 1 << 4;
    // SAFETY: The data register is readable once the receiver is not empty.
    (read_flags() & RX_EMPTY == 0).then(|| unsafe { read_volatile(UART as *const u32) } as u8)
}
