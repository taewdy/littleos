//! Shows a pattern again ten times a second and reports each result, how long
//! it took and how long this program was kept from running.
#![no_std]
#![no_main]

rt::program!(main, heap = 4096);

const PAUSE: u64 = 100_000_000;

fn main() -> i64 {
    let Ok(mut screen) = rt::display() else {
        return 1;
    };
    for (i, pixel) in screen.pixels.iter_mut().enumerate() {
        let (x, y) = (i as u32 % 480, i as u32 / 480);
        *pixel = (x / 2) << 16 | (y / 4) << 8 | 0x55;
    }
    let mut last = rt::monotonic();
    loop {
        let _ = rt::receive(&mut [], PAUSE);
        let start = rt::monotonic();
        let result = screen.flush(0, 0, 480, 800);
        let end = rt::monotonic();
        rt::log!(
            "screen {result:?} true took {} late {}",
            (end - start) / 1_000_000,
            (start - last).saturating_sub(PAUSE) / 1_000_000,
        );
        last = end;
    }
}
