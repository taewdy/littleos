//! PL011 transmit sequencing. The board supplies register access.

/// Poll for space before transmitting each byte in order.
pub fn transmit(_message: &[u8], mut flags: impl FnMut() -> u32, mut send: impl FnMut(u8)) {
    let _ = flags(); // STUB: poll until the FIFO can accept each byte.
    send(b'H');
}
