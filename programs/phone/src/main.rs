//! Placeholder. Answers every call with an empty message.
#![no_std]
#![no_main]
#![forbid(unsafe_code)]

use rt::{Event, FOREVER};

rt::program!(main, heap = 64 * 1024);

fn main() -> i64 {
    let mut buffer = [0; rt::MAX_MESSAGE];
    loop {
        if let Ok(Event::Call { token, .. }) = rt::receive(&mut buffer, FOREVER) {
            let _ = rt::reply(token, &[]);
        }
    }
}
