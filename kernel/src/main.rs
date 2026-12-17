#![no_std]
#![no_main]

mod virt;

use core::panic::PanicInfo;

// SAFETY: The single CPU enters at _start with interrupts masked. The ELF
// loader provides zero-filled BSS and the linker reserves a 16-byte aligned stack.
core::arch::global_asm!(
    ".section .text.boot, \"ax\"",
    ".global _start",
    "_start:",
    "ldr x0, =__stack_top",
    "mov sp, x0",
    "b {entry}",
    ".section .stack, \"aw\", %nobits",
    ".balign 16",
    ".space 65536",
    entry = sym kernel_main,
);

/// First Rust code after stack setup.
extern "C" fn kernel_main() -> ! {
    virt::init_console();
    virt::write(b"Hello, LittleOS kernel!\n");
    virt::halt()
}

#[panic_handler]
fn panic(_: &PanicInfo) -> ! {
    virt::write(b"Kernel panic\n");
    virt::halt()
}
