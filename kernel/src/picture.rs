//! The kernel's text on the picture that the bootloader left on the screen.

use crate::board::SCREEN;
use crate::entry;
use crate::machine::barrier;
use core::ptr::write_volatile;
use core::sync::atomic::{AtomicBool, AtomicUsize, Ordering::Relaxed};
use littleos_kernel::fdt;
use littleos_kernel::screen::Cursor;

/// Plain loads and stores only: before the MMU is on, others need not work.
static SHOWN: AtomicBool = AtomicBool::new(false);
static COLUMN: AtomicUsize = AtomicUsize::new(0);
static LINE: AtomicUsize = AtomicUsize::new(0);

/// Store one pixel.
fn put(address: u64, colour: u32) {
    // SAFETY: `Screen` only gives addresses of visible pixels, all aligned. That
    // memory is reserved on every board with a screen and never a Rust object.
    // The MMU is off, or `map_kernel` has mapped it writable and uncached.
    unsafe { write_volatile(address as *mut u32, colour) };
}

/// Make the picture ours. Called with the MMU off.
pub(crate) fn init() {
    // The bootloader drew through its cache. A line it left there would be
    // written over our text at some later time, so all of them go out now. From
    // here on nobody maps this memory cached.
    entry::write_back(SCREEN.bytes());
    SCREEN.clear(&mut put);
    SHOWN.store(true, Relaxed);
}

pub(crate) fn write(message: &[u8]) {
    if !SHOWN.load(Relaxed) {
        return;
    }
    let mut cursor = Cursor {
        column: COLUMN.load(Relaxed),
        line: LINE.load(Relaxed),
    };
    cursor.write(&SCREEN, message, &mut put);
    COLUMN.store(cursor.column, Relaxed);
    LINE.store(cursor.line, Relaxed);
    // Text before a hang must be seen.
    barrier();
}

/// Stop drawing if the device tree describes a picture that is not ours.
pub(crate) fn check(described: Option<fdt::Picture>) {
    let ours = fdt::Picture {
        width: SCREEN.width as u32,
        height: SCREEN.height as u32,
        stride: SCREEN.stride as u32,
        words: true,
    };
    if described.is_some_and(|picture| picture != ours) {
        write(b"the device tree describes another picture\n");
        SHOWN.store(false, Relaxed);
    }
}
