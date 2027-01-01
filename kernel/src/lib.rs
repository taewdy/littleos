//! Target-independent kernel logic, also compiled for host unit tests.
#![no_std]
#![forbid(unsafe_code)]

#[cfg(test)]
extern crate std;

pub mod absent;
pub mod clock;
pub mod devices;
pub mod elf;
pub mod fdt;
pub mod frames;
pub mod gicv3;
pub mod hardware;
pub mod input;
pub mod kernel;
pub mod memory;
pub mod paging;
pub mod phone;
pub mod restart;
pub mod screen;
pub mod uart;
pub mod watch;
pub mod watchdog;

#[cfg(test)]
mod fake;
/// The scripted virtio devices that also test the drivers themselves.
#[cfg(test)]
#[path = "../../crates/virtio/tests/fake/mod.rs"]
mod virtio_fake;
