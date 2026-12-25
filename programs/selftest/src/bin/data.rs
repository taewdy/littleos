//! Keeps what the short-lived programs need to remember.
#![no_std]
#![no_main]

use rt::{Event, FOREVER, Program, notify};
use selftest::*;

rt::program!(main, heap = 4096);

fn main() -> i64 {
    let mut buffer = [0; rt::MAX_MESSAGE];
    let mut next = 0_u32;
    let mut stored: Option<[u8; 8]> = None;
    loop {
        let event = rt::receive(&mut buffer, FOREVER);
        let Ok(Event::Call { from, token, body }) = event else {
            rt::log!("test data-server FAILED {event:?}");
            return 1;
        };
        let result = match (body.first(), from) {
            (Some(&NEXT), Program::Ui) => {
                next += 1;
                if [UI_CASES.len() + CHURN, SECOND_RUNAWAY + 1].contains(&(next as usize)) {
                    let _ = rt::notify(Program::Location, SPIN);
                }
                rt::reply(token, &(next - 1).to_le_bytes())
            }
            (Some(&STORE), Program::Phone) => {
                stored = body[1..].try_into().ok();
                rt::reply(token, &[])
            }
            (Some(&LOAD), Program::Phone) => match stored.take() {
                Some(bytes) => rt::reply(token, &bytes),
                None => rt::reply(token, &[]),
            },
            (Some(&POKE), Program::Ui) => {
                // Two notifications while Ui waits here must merge.
                let a = rt::notify(Program::Ui, notify::CALLS_CHANGED);
                let b = rt::notify(Program::Ui, notify::NETWORK_CHANGED);
                rt::reply(token, &[(a.is_ok() && b.is_ok()) as u8])
            }
            (Some(&SLOW), Program::Phone) => {
                let _ = rt::receive(&mut [], SLOW_ANSWER);
                rt::reply(token, &[])
            }
            _ => rt::reply(token, body),
        };
        // Callers testing timeouts and sizes make some replies fail.
        let _ = result;
    }
}
