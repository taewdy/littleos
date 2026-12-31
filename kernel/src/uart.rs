//! PL011 transmit sequencing and speed. The binary supplies register access.

const BAUD: u32 = 115_200;

/// Integer and fractional divisor for 115200 baud, rounded to the nearest, or
/// nothing if this input clock cannot give it.
pub fn divisors(clock: u32) -> Option<(u32, u32)> {
    let sixty_fourths = (u64::from(clock) * 4 + u64::from(BAUD / 2)) / u64::from(BAUD);
    let (integer, fraction) = (sixty_fourths / 64, sixty_fourths % 64);
    (1..=0xffff)
        .contains(&integer)
        .then_some((integer as u32, fraction as u32))
}

/// How long one byte may wait for space, in nanoseconds. A working UART sends
/// a byte in 0.09 ms.
pub const PATIENCE: u64 = 100_000_000;

/// Send each byte in order as soon as there is space. Drops the rest once there
/// is none for too long: a UART without a clock must not stop the kernel.
pub fn transmit(
    message: &[u8],
    mut flags: impl FnMut() -> u32,
    mut now: impl FnMut() -> u64,
    mut send: impl FnMut(u8),
) {
    const TX_FULL: u32 = 1 << 5;
    for &byte in message {
        if flags() & TX_FULL != 0 {
            let until = now().saturating_add(PATIENCE);
            loop {
                // Time first: whoever was held up here still looks once more.
                let late = now() >= until;
                if flags() & TX_FULL == 0 {
                    break;
                }
                if late {
                    return;
                }
                core::hint::spin_loop();
            }
        }
        send(byte);
    }
}

#[cfg(test)]
mod tests {
    use super::{PATIENCE, divisors, transmit};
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
                    || 0,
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
            || panic!("unexpected look at the clock"),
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
            || 0,
            |byte| {
                assert_eq!(writes.next(), Some(byte));
            },
        );
        assert_eq!(states.next(), None);
        assert_eq!(writes.next(), None);
    }

    /// A UART that stops in the middle costs one wait, not one for each byte.
    #[test]
    fn gives_up_on_a_uart_that_never_has_space() {
        let time = Cell::new(5);
        let mut sent = std::vec::Vec::new();
        let left = Cell::new(3);
        transmit(
            b"abcdef",
            || if left.get() == 0 { 0x20 } else { 0 },
            || {
                time.set(time.get() + 1_000_000);
                time.get()
            },
            |byte| {
                left.set(left.get() - 1);
                sent.push(byte);
            },
        );
        assert_eq!(sent, b"abc");
        let waited = time.get() - 5;
        assert!(
            (PATIENCE..PATIENCE + 3_000_000).contains(&waited),
            "{waited}"
        );
    }

    /// A computer that is held up for long must not lose text that would fit.
    #[test]
    fn looks_once_more_after_a_long_interruption() {
        let time = Cell::new(0);
        let mut looks = 0;
        let mut sent = 0;
        transmit(
            b"x",
            || {
                let full = time.get() == 0;
                looks += 1;
                // Held up right after seeing that it is still full.
                if looks == 2 {
                    time.set(10 * PATIENCE);
                }
                if full { 0x20 } else { 0 }
            },
            || time.get(),
            |_| sent += 1,
        );
        assert_eq!(sent, 1);
    }

    /// From Arm DDI 0183, section 3.3.6: 16 * baud * (integer + fraction / 64)
    /// is the clock. 24 MHz is QEMU virt, 48 MHz the Pi firmware's default,
    /// 3 MHz what QEMU's Pi reports.
    #[test]
    fn divisors_for_the_clocks_of_known_boards() {
        assert_eq!(divisors(24_000_000), Some((13, 1)));
        assert_eq!(divisors(48_000_000), Some((26, 3)));
        assert_eq!(divisors(3_000_000), Some((1, 40)));
    }

    #[test]
    fn divisors_are_the_nearest_or_refused() {
        for clock in (0..200_000_000_u32).step_by(997).chain([u32::MAX]) {
            let Some((integer, fraction)) = divisors(clock) else {
                // Below one or above 65535 the hardware cannot divide.
                assert!(!(1_843_200..=u32::MAX).contains(&clock), "{clock}");
                continue;
            };
            assert!((1..=0xffff).contains(&integer) && fraction < 64);
            let error = i64::from(integer * 64 + fraction) * 115_200 - i64::from(clock) * 4;
            assert!(error.abs() * 2 <= 115_200, "{clock}");
        }
    }
}
