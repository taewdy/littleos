//! Echoes the modem port with every bit inverted. Crashes when the link drops
//! after a long echo, to check that its successor can use the port. A lone `!`
//! also tells Ui to resume.
#![no_std]
#![no_main]

use rt::{Error, FOREVER, Program, notify};

rt::program!(main, heap = 4096);

fn main() -> i64 {
    let mut buffer = [0; 3000];
    let mut echoed = 0;
    let mut up = false;
    loop {
        match rt::port_read(&mut buffer) {
            Ok(0) => {}
            Ok(count) => {
                if !up {
                    rt::log!("port in use");
                    up = true;
                }
                if buffer[..count] == *b"!" {
                    let _ = rt::notify(Program::Ui, notify::CALLS_CHANGED);
                }
                buffer[..count].iter_mut().for_each(|b| *b = !*b);
                if send(&buffer[..count]) {
                    echoed += count;
                } else {
                    // What arrived before the link dropped must still be here.
                    let mut left = 0;
                    while let Ok(count) = rt::port_read(&mut buffer) {
                        left += count;
                    }
                    rt::log!("port ended, {left} left");
                    (up, echoed) = (false, 0);
                }
                continue;
            }
            Err(Error::Unavailable) if echoed > 100_000 => panic!("port down"),
            Err(_) if up => {
                rt::log!("port ended, 0 left");
                (up, echoed) = (false, 0);
            }
            Err(_) => {}
        }
        let _ = rt::receive(&mut [], FOREVER);
    }
}

/// False if the link went away first.
fn send(mut data: &[u8]) -> bool {
    while !data.is_empty() {
        match rt::port_write(data) {
            Ok(count) => {
                data = &data[count..];
                if !data.is_empty() {
                    // Full: sleep until the device has room again.
                    let _ = rt::receive(&mut [], FOREVER);
                }
            }
            Err(_) => return false,
        }
    }
    true
}
