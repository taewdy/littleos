//! Checks the disk. The host fills sector n with the byte n * 7 beforehand and
//! reads the image afterwards. tests/kernel_boot.py has the other half.
#![no_std]
#![no_main]

extern crate alloc;

use alloc::vec;
use rt::{Error, FOREVER, SECTOR};
use selftest::expect;

rt::program!(main, heap = 512 * 1024);

const LARGEST: usize = 128;

fn main() -> i64 {
    expect!(rt::block_size(), Ok(2048));
    // An odd start, so that transfers cross pages in the middle of a sector.
    let mut space = vec![0; LARGEST * SECTOR + 9];
    let data = &mut space[9..];
    for (first, count) in [(0, 1), (1, 3), (500, LARGEST), (2047, 1)] {
        let part = &mut data[..count * SECTOR];
        part.fill(0xee);
        expect!(rt::block_read(first as u64, part), Ok(()));
        let right = part
            .chunks(SECTOR)
            .enumerate()
            .all(|(i, s)| s.iter().all(|b| *b == ((first + i) * 7) as u8));
        expect!(right, true);
    }
    expect!(
        rt::block_read(2048, &mut data[..512]),
        Err(Error::BadArgument)
    );
    expect!(
        rt::block_write(2047, &data[..1024]),
        Err(Error::BadArgument)
    );
    for (i, b) in data.iter_mut().enumerate() {
        *b = (i * 31 + i / SECTOR) as u8;
    }
    expect!(rt::block_write(1000, data), Ok(()));
    expect!(rt::block_flush(), Ok(()));
    let mut back = vec![0; LARGEST * SECTOR];
    expect!(rt::block_read(1000, &mut back), Ok(()));
    expect!(back == data, true);
    rt::log!("test block ok");
    loop {
        let _ = rt::receive(&mut [], FOREVER);
    }
}
