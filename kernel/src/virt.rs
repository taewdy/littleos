//! Single-core QEMU virt-11.1 with the MMU off and PL011 UART0 at reset.

use core::ptr::{read_volatile, write_volatile};

const UART0: usize = 0x0900_0000;
const FLAGS: usize = UART0 + 0x18;
const TX_FULL: u32 = 1 << 5;

/// Enable transmit at 115200 baud, eight data bits, no parity, one stop bit.
pub(super) fn init_console() {
    const INTEGER_DIVISOR: usize = UART0 + 0x24;
    const FRACTIONAL_DIVISOR: usize = UART0 + 0x28;
    const LINE_CONTROL: usize = UART0 + 0x2c;
    const CONTROL: usize = UART0 + 0x30;
    const EIGHT_BITS: u32 = 0b11 << 5;
    const ENABLE_TX: u32 = 1 << 8;
    const ENABLE_UART: u32 = 1;

    // SAFETY: The generic loader starts with the UART disabled and idle.
    // These aligned registers are writable PL011 MMIO on the sole CPU.
    // 24 MHz / (16 * 115200) rounds to 13 + 1/64. Writing line control
    // latches both divisors before the transmitter is enabled.
    unsafe {
        write_volatile(INTEGER_DIVISOR as *mut u32, 13);
        write_volatile(FRACTIONAL_DIVISOR as *mut u32, 1);
        write_volatile(LINE_CONTROL as *mut u32, EIGHT_BITS);
        write_volatile(CONTROL as *mut u32, ENABLE_TX | ENABLE_UART);
    }
}

/// Send a byte sequence in order to UART0.
pub(super) fn write(message: &[u8]) {
    for &byte in message {
        write_byte(byte);
    }
}

/// Wait for space before writing one byte.
fn write_byte(byte: u8) {
    while tx_full() {
        core::hint::spin_loop();
    }
    // SAFETY: UART0 is the aligned PL011 data register on this board, outside
    // Rust memory. Only this CPU writes it, with interrupts masked.
    unsafe { write_volatile(UART0 as *mut u32, u32::from(byte)) };
}

/// Check whether UART0's transmit FIFO is full.
fn tx_full() -> bool {
    // SAFETY: The aligned PL011 flags register permits 32-bit MMIO reads.
    let flags = unsafe { read_volatile(FLAGS as *const u32) };
    flags & TX_FULL != 0
}

/// Wait for interrupts, returning to sleep on any spurious wakeup.
pub(super) fn halt() -> ! {
    loop {
        // SAFETY: This kernel runs privileged on ARM64. WFI does not touch
        // memory, the stack or condition flags and may resume at any time.
        unsafe { core::arch::asm!("wfi", options(nomem, nostack, preserves_flags)) };
    }
}
