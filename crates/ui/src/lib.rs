//! The whole LittleOS phone interface as one state machine.
//!
//! [`App`] is fed input, time, notifications and service replies. It gives
//! back requests to carry to services, the next moment it needs waking, and
//! pixels. It never waits for anything itself, so a dead service can only ever
//! leave part of a screen saying so. See `docs/architecture/interface.md`.
#![no_std]
#![forbid(unsafe_code)]

extern crate alloc;

mod app;
mod canvas;
mod editor;
mod font;
mod geom;
mod hangul;
mod icon;
mod link;
mod number;
mod raster;
mod scene;
mod screens;
mod strings;
mod theme;
mod time;

pub use app::{App, Description};
pub use geom::Rect;
pub use link::{Outgoing, Reply, Request, Unreachable};

/// Evdev codes the interface understands beyond letters and digits.
pub mod keys {
    pub const BACK: u16 = 1;
    pub const DELETE: u16 = 14;
    pub const SELECT: u16 = 28;
    pub const STAR: u16 = 55;
    pub const CALL: u16 = 59;
    pub const END: u16 = 60;
    pub const LEFT_SOFT: u16 = 61;
    pub const RIGHT_SOFT: u16 = 62;
    pub const HASH: u16 = 63;
    pub const UP: u16 = 103;
    pub const LEFT: u16 = 105;
    pub const RIGHT: u16 = 106;
    pub const DOWN: u16 = 108;
    pub const TOUCH: u16 = 0x110;

    /// Digit keys: 2..=10 are 1 to 9 and 11 is 0.
    pub fn digit(code: u16) -> Option<u8> {
        match code {
            2..=10 => Some(code as u8 - 1),
            11 => Some(0),
            _ => None,
        }
    }
}
