//! PL011 transmit sequencing. The board supplies register access.

/// Poll for space before transmitting each byte in order.
pub fn transmit(message: &[u8], mut flags: impl FnMut() -> u32, mut send: impl FnMut(u8)) {
    const TX_FULL: u32 = 1 << 5;
    for &byte in message {
        while flags() & TX_FULL != 0 {
            core::hint::spin_loop();
        }
        send(byte);
    }
}

#[cfg(test)]
mod tests {
    use super::transmit;
    use core::cell::Cell;

    #[test]
    fn every_byte_and_initial_flag_combination() {
        for flags in 0..512_u32 {
            for byte in 0..=u8::MAX {
                // Bit 5 is TXFF. A full FIFO becomes ready on the second poll.
                let expected_reads = if flags & 0x20 == 0 { 1 } else { 2 };
                let reads = Cell::new(0);
                let mut sent = None;
                transmit(
                    &[byte],
                    || {
                        let n = reads.get();
                        assert!(n < expected_reads, "extra poll for flags {flags:#x}");
                        reads.set(n + 1);
                        if n == 0 { flags } else { 0 }
                    },
                    |value| {
                        assert_eq!(reads.get(), expected_reads, "flags {flags:#x}");
                        assert_eq!(sent.replace(value), None, "duplicate write");
                    },
                );
                assert_eq!(sent, Some(byte), "flags {flags:#x}, byte {byte}");
            }
        }
    }

    #[test]
    fn empty_message_does_not_access_registers() {
        transmit(
            &[],
            || panic!("unexpected read"),
            |_| panic!("unexpected write"),
        );
    }

    #[test]
    fn waits_for_space_again_before_each_byte() {
        let mut states = [0x20, 0x20, 0, 0x20, 0, 0].into_iter();
        let mut writes = [0, 255, 0].into_iter();
        transmit(
            &[0, 255, 0],
            || states.next().expect("extra poll"),
            |byte| {
                assert_eq!(writes.next(), Some(byte));
            },
        );
        assert_eq!(states.next(), None);
        assert_eq!(writes.next(), None);
    }
}
