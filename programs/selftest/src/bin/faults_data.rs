//! Reads the disk ten times a second and reports each result, how long it took
//! and how long this program was kept from running since the one before.
#![no_std]
#![no_main]

use rt::SECTOR;

rt::program!(main, heap = 4096);

const PAUSE: u64 = 100_000_000;

fn main() -> i64 {
    let mut sector = [0; SECTOR];
    let mut last = rt::monotonic();
    loop {
        let _ = rt::receive(&mut [], PAUSE);
        let start = rt::monotonic();
        let result = rt::block_read(3, &mut sector);
        let end = rt::monotonic();
        // The host fills sector n with n * 7.
        let intact = result.is_err() || sector.iter().all(|b| *b == 21);
        rt::log!(
            "disk {result:?} {intact} took {} late {}",
            (end - start) / 1_000_000,
            (start - last).saturating_sub(PAUSE) / 1_000_000,
        );
        last = end;
    }
}
