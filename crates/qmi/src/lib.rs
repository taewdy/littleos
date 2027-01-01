//! Reads what the Pixel 3a modem sends, for TEL-001 and MSG-001: QRTR
//! packets, the QMI messages in them, and the fields of the messages that the
//! phone needs. The layouts and limits are in `docs/architecture/modem-qmi.md`.
//!
//! The modem is not trusted. Nothing here allocates: results borrow from the
//! frame or have a fixed size. A message with any part that makes no sense is
//! refused whole. Nothing here writes a message. Numbers and texts must not reach a log, so types that hold them
//! have no `Debug`.
#![no_std]
#![forbid(unsafe_code)]

pub mod nas;
pub mod qmi;
pub mod qrtr;
mod reader;
pub mod uim;
pub mod voice;
pub mod wms;

/// Why something was refused. Safe to log.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    /// Over a limit of ours.
    TooLong,
    TooMany,
    /// A length does not match what is there.
    Length,
    /// A version, type or value that has no meaning here.
    Unknown,
    /// Something appears twice that may appear once.
    Repeated,
    /// A field without which the message says nothing.
    Missing,
    /// The modem could not do it, with its error number.
    Refused(u16),
}
