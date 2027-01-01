//! Raw memory, translation registers and clocks behind `Hardware`.

use crate::{board, console, timer};
use core::arch::asm;
use littleos_kernel::frames::FRAME;
use littleos_kernel::hardware::{Hardware, Physical};

/// Lets every earlier load, store and cache operation finish.
pub(super) fn barrier() {
    // SAFETY: A barrier only orders accesses.
    unsafe { asm!("dsb sy", options(nostack, preserves_flags)) };
}

pub(super) struct Machine(());

impl Machine {
    /// Call once, at boot.
    pub(super) fn new() -> Self {
        Machine(())
    }
}

// Physical memory is identity mapped, or the MMU is off. `Physical` callers pass
// only frames from the allocator, or the framebuffer. Rust never holds references
// into those, so these copies cannot alias one.
impl Physical for Machine {
    fn read(&self, address: u64, out: &mut [u8]) {
        // SAFETY: See above. `out` is a separate live buffer.
        unsafe {
            core::ptr::copy_nonoverlapping(address as *const u8, out.as_mut_ptr(), out.len())
        };
    }
    fn write(&mut self, address: u64, data: &[u8]) {
        // SAFETY: See above. `data` is a separate live buffer.
        unsafe { core::ptr::copy_nonoverlapping(data.as_ptr(), address as *mut u8, data.len()) };
    }
    fn copy(&mut self, from: u64, to: u64, len: usize) {
        // SAFETY: See above. `copy` allows overlap.
        unsafe { core::ptr::copy(from as *const u8, to as *mut u8, len) };
    }
    fn zero_frame(&mut self, address: u64) {
        // SAFETY: See above. A frame is 4 KiB.
        unsafe { core::ptr::write_bytes(address as *mut u8, 0, FRAME as usize) };
    }
    fn sync_code(&mut self, address: u64) {
        // SAFETY: Cleans a mapped frame to the point of unification by the line
        // size the CPU reports, then drops all cached instructions.
        unsafe {
            let sizes: u64;
            asm!("mrs {}, ctr_el0", out(reg) sizes, options(nomem, nostack));
            let line = 4_usize << (sizes >> 16 & 0xf);
            for at in (address..address + FRAME).step_by(line) {
                asm!("dc cvau, {}", in(reg) at, options(nostack));
            }
            asm!("dsb ish", "ic iallu", "dsb ish", "isb", options(nostack));
        }
    }
}

impl Hardware for Machine {
    fn now(&self) -> u64 {
        timer::now()
    }
    fn wall_clock(&self) -> Option<u64> {
        board::wall_clock()
    }
    fn log(&mut self, text: &[u8]) {
        if cfg!(feature = "trace") {
            console::write(text);
        }
    }
    fn activate(&mut self, root: u64, asid: u16) {
        // SAFETY: Every root the kernel passes shares its own mappings. The
        // first barrier makes new table entries visible to the walker.
        unsafe {
            asm!("dsb ishst", "msr ttbr0_el1, {}", "isb",
                in(reg) root | u64::from(asid) << 48, options(nostack));
        }
    }
    fn forget(&mut self, asid: u16) {
        // SAFETY: Only discards cached translations.
        unsafe {
            asm!("dsb ishst", "tlbi aside1, {}", "dsb ish", "isb",
                in(reg) u64::from(asid) << 48, options(nostack));
        }
    }
}
