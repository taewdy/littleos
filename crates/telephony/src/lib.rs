//! Modem, SMS, call and location-sharing logic for TEL-001, MSG-001 and
//! LOC-001. No I/O: callers feed bytes, replies and time in, and carry out the
//! actions that come out. The modem dialogue is in `docs/architecture/modem.md`.
#![no_std]
#![forbid(unsafe_code)]

extern crate alloc;

pub mod at;
mod country;
mod date;
pub mod gsm7;
mod inbox;
pub mod modem;
pub mod pdu;
pub mod phone;
pub mod sharing;

use littleos_proto::Time;

/// The current time on both clocks.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Now {
    /// Nanoseconds since boot.
    pub monotonic: u64,
    pub wall: Time,
}
