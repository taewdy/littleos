//! Answers too late for any caller, until told to loop forever.
#![no_std]
#![no_main]

use rt::{Event, FOREVER, millis};
use selftest::SPIN;

rt::program!(main, heap = 4096);

fn main() -> i64 {
    // No room for a message, so calls with a body fail and empty ones arrive.
    let mut held = None;
    loop {
        let wait = if held.is_some() {
            millis(1000)
        } else {
            FOREVER
        };
        match rt::receive(&mut [], wait) {
            Ok(Event::Notified(bits)) if bits & SPIN != 0 => break,
            Ok(Event::Call { token, .. }) => held = Some(token),
            // The caller has given up by now. Trying shows that we still work.
            Err(_) => {
                if let Some(token) = held.take() {
                    let _ = rt::reply(token, &[]);
                }
            }
            _ => {}
        }
    }
    loop {
        core::hint::spin_loop();
    }
}
