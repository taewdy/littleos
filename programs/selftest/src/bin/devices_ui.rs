//! Paints a pattern, then reports input events. Esc makes it crash and F12
//! makes it ignore input until Phone passes on the host's word to resume.
#![no_std]
#![no_main]

use rt::{Error, Event, FOREVER, InputEvent, notify};
use selftest::expect;

rt::program!(main, heap = 4096);

fn main() -> i64 {
    let Ok(mut screen) = rt::display() else {
        return 1;
    };
    let info = screen.info;
    expect!((info.width, info.height, info.stride), (480, 800, 1920));
    expect!(rt::display().is_err(), true);
    expect!(screen.pixels.iter().all(|p| *p == 0), true);
    for (i, pixel) in screen.pixels.iter_mut().enumerate() {
        let (x, y) = (i as u32 % 480, i as u32 / 480);
        *pixel = (x / 2) << 16 | (y / 4) << 8 | 0x55;
    }
    expect!(screen.flush(0, 0, 481, 1), Err(Error::BadArgument));
    expect!(screen.flush(0, 0, 480, 800), Ok(()));
    // Drawn but not presented outside the rectangle.
    screen.pixels.fill(0x00ff_ffff);
    expect!(screen.flush(100, 200, 50, 60), Ok(()));
    rt::log!("painted");
    let mut events = [InputEvent::default(); 5];
    loop {
        loop {
            let count = rt::input_read(&mut events).unwrap_or(0);
            let mut more = count == events.len();
            for event in &events[..count] {
                rt::log!("input {} {} {}", event.kind, event.code, event.value);
                if (event.kind, event.code, event.value) == (1, 88, 1) {
                    let resume = |event| matches!(event, Ok(Event::Notified(bits)) if bits & notify::CALLS_CHANGED != 0);
                    while !resume(rt::receive(&mut [], FOREVER)) {}
                    // Those notifications may have been about input.
                    more = true;
                }
                if (event.kind, event.code, event.value) == (1, 1, 1) {
                    panic!("deliberate");
                }
            }
            if !more {
                break;
            }
        }
        while rt::receive(&mut [], FOREVER) != Ok(Event::Notified(notify::INPUT)) {}
    }
}
