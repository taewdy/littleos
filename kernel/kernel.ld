ENTRY(_start)
MEMORY {
    RAM (rwx) : ORIGIN = 0x40200000, LENGTH = 126M
}
SECTIONS {
    .text : { KEEP(*(.text.boot)) *(.text .text.*) } > RAM
    .rodata : ALIGN(4096) { *(.rodata .rodata.*) } > RAM
    .eh_frame : { *(.eh_frame .eh_frame.*) } > RAM
    .data : ALIGN(4096) { *(.data .data.*) } > RAM
    .bss (NOLOAD) : ALIGN(16) { *(.bss .bss.*) *(COMMON) } > RAM
    .stack (NOLOAD) : ALIGN(4096) {
        KEEP(*(.stack))
        __stack_top = .;
    } > RAM
    ASSERT(SIZEOF(.stack) == 64K, "expected one 64 KiB stack")
    ASSERT((__stack_top & 15) == 0, "stack must be aligned")
}
