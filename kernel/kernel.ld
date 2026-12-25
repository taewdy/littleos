ENTRY(_start)
MEMORY {
    /* The first 2 MiB of RAM hold QEMU's device tree. */
    RAM (rwx) : ORIGIN = 0x40200000, LENGTH = 62M
}
SECTIONS {
    .text : {
        __text_start = .;
        KEEP(*(.text.boot))
        *(.text .text.*)
        . = ALIGN(4096);
        __text_end = .;
    } > RAM
    .rodata : ALIGN(4096) { *(.rodata .rodata.*) } > RAM
    .eh_frame : { *(.eh_frame .eh_frame.*) } > RAM
    .data : ALIGN(4096) { __data_start = .; *(.data .data.* .got .got.*) } > RAM
    .bss (NOLOAD) : ALIGN(16) { *(.bss .bss.*) *(COMMON) } > RAM
    .stack (NOLOAD) : ALIGN(4096) {
        /* For faults the main stack cannot be trusted with. */
        . += 8K;
        __fault_stack_top = .;
        /* Left unmapped, so an overflow of the main stack faults. */
        __stack_guard = .;
        . += 4K;
        KEEP(*(.stack))
        __stack_top = .;
    } > RAM
    __image_end = .;
    ASSERT(SIZEOF(.stack) == 76K, "expected a 64 KiB stack, a guard page and a fault stack")
    ASSERT((__image_end & 4095) == 0, "image must end on a page")
}
