//! Deaf until told to loop forever.
#![no_std]
#![no_main]

use rt::{Event, FOREVER};
use selftest::SPIN;

rt::program!(main, heap = 4096);

fn main() -> i64 {
    // No room for a message, so calls with a body fail and empty ones arrive
    // but are never answered.
    loop {
        match rt::receive(&mut [], FOREVER) {
            Ok(Event::Notified(bits)) if bits & SPIN != 0 => break,
            _ => {}
        }
    }
    loop {
        core::hint::spin_loop();
    }
}
