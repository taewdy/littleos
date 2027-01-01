//! Crashes while it owes a reply, then tries the old token in its next life.
#![no_std]
#![no_main]

use rt::abi::Syscall;
use rt::{Event, FOREVER, Program};
use selftest::*;

rt::program!(main, heap = 4096);

fn main() -> i64 {
    let mut buffer = [0; 64];
    let mut old = [0; 8];
    let len = rt::call(Program::Data, &[LOAD], &mut old, FOREVER);
    // Wait for Ui to be blocked on us again before trying the old token.
    loop {
        let event = rt::receive(&mut buffer, FOREVER);
        let Ok(Event::Call { token, body, .. }) = event else {
            continue;
        };
        match body.first() {
            Some(&VERDICT) => {
                let verdict = match len {
                    Ok(8) => refused(Syscall::Reply, &[u64::from_le_bytes(old), 0, 0]),
                    _ => 0,
                };
                let _ = rt::reply(token, &verdict.to_le_bytes());
            }
            Some(&SET_CLOCK) => {
                let time = body[1..].try_into().map_or(0, u64::from_le_bytes);
                let got = refused(Syscall::SetWallClock, &[time]);
                let _ = rt::reply(token, &got.to_le_bytes());
            }
            Some(&TELL_CLOCK) => {
                let time = rt::wall_clock().unwrap_or(0);
                let _ = rt::reply(token, &time.to_le_bytes());
            }
            Some(&DEAF) => loop {
                let _ = rt::receive(&mut [], FOREVER);
            },
            Some(&CHAIN) => {
                for _ in 0..SLOW_CALLS {
                    expect!(rt::call(Program::Data, &[SLOW], &mut [], FOREVER), Ok(0));
                }
                let _ = rt::reply(token, &[]);
            }
            _ => {
                let mut note = [STORE; 9];
                note[1..].copy_from_slice(&token.number().to_le_bytes());
                let _ = rt::call(Program::Data, &note, &mut [], FOREVER);
                panic!("deliberate");
            }
        }
    }
}
