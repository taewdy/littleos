//! Entry and panic.

use core::panic::PanicInfo;

// SAFETY: The kernel starts the program here with the stack pointer set to the
// 16-byte aligned top of its stack and all other registers zero, which ends
// the frame-pointer chain. `littleos_main` never returns.
core::arch::global_asm!(
    ".section .text.start, \"ax\"",
    ".global _start",
    "_start:",
    "bl littleos_main",
    "brk #1",
);

#[panic_handler]
fn panic(info: &PanicInfo) -> ! {
    match info.location() {
        Some(at) => crate::log!("panic at {}:{}: {}", at.file(), at.line(), info.message()),
        None => crate::log!("panic: {}", info.message()),
    }
    crate::exit(crate::PANICKED)
}
