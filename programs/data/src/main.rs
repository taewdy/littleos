//! Data service: the only program that touches the disk. Keeps contacts,
//! messages, the call log, settings and the sharing policy (CON-001, MSG-001,
//! PRI-001). The logic is in `littleos_store`.
#![no_std]
#![no_main]
#![forbid(unsafe_code)]

extern crate alloc;

use alloc::vec;
use littleos_store::{Disk, DiskError, Service};
use rt::{Event, FOREVER};

// The store needs under 8 MiB at every limit at once. The rest allows for
// fragmentation.
rt::program!(main, heap = 10 * 1024 * 1024);

struct Block {
    sectors: u64,
}

impl Block {
    /// `None` while the machine has no usable disk.
    fn find() -> Option<Self> {
        let sectors = rt::block_size().ok()?;
        Some(Self { sectors })
    }
}

impl Disk for Block {
    fn sectors(&self) -> u64 {
        self.sectors
    }

    fn read(&mut self, sector: u64, buffer: &mut [u8]) -> Result<(), DiskError> {
        rt::block_read(sector, buffer).map_err(|_| DiskError)
    }

    fn write(&mut self, sector: u64, data: &[u8]) -> Result<(), DiskError> {
        rt::block_write(sector, data).map_err(|_| DiskError)
    }

    fn flush(&mut self) -> Result<(), DiskError> {
        rt::block_flush().map_err(|_| DiskError)
    }
}

fn main() -> ! {
    let mut service = Service::new(Block::find);
    let mut buffer = vec![0; rt::MAX_MESSAGE];
    let mut idle = true;
    loop {
        // Nobody notifies this service. After a request it looks for another, and
        // finishes its work on the disk if there is none. That is before it sleeps,
        // so it never has to wake for it.
        let timeout = if idle { FOREVER } else { 0 };
        let Ok(Event::Call { from, token, body }) = rt::receive(&mut buffer, timeout) else {
            if !idle {
                service.idle();
                idle = true;
            }
            continue;
        };
        idle = false;
        let (reply, notices) = service.answer(from, body);
        // The caller may have given up, and a program that is restarting reads
        // everything anew, so neither failure matters here.
        let _ = rt::respond(token, &reply);
        for notice in notices {
            let _ = rt::notify(notice.to, notice.bits);
        }
    }
}
