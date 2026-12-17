//! QEMU virt board operations.

/// Send a byte sequence in order to UART0.
pub(super) fn write(_message: &[u8]) {
    write_byte(b'H'); // STUB: emit all bytes.
}

/// Wait for space before writing one byte.
fn write_byte(_byte: u8) {
    let _ = tx_full(); // STUB: poll the FIFO and perform the MMIO write.
}

/// Check whether UART0's transmit FIFO is full.
fn tx_full() -> bool {
    false // STUB: read the flag register.
}

/// Stop executing useful work without returning to the loader.
pub(super) fn halt() -> ! {
    loop {
        core::hint::spin_loop(); // STUB: replace with WFI.
    }
}
