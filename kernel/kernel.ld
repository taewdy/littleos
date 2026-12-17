ENTRY(_start)
MEMORY {
    RAM (rwx) : ORIGIN = 0x40200000, LENGTH = 126M
}
SECTIONS {
    .text : { KEEP(*(.text.boot)) *(.text .text.*) } > RAM
    .rodata : ALIGN(4096) { *(.rodata .rodata.*) } > RAM
    .data : ALIGN(4096) { *(.data .data.*) } > RAM
    .bss (NOLOAD) : ALIGN(16) { *(.bss .bss.*) *(COMMON) } > RAM
    .stack (NOLOAD) : ALIGN(16) {
        . += 64K;
        __stack_top = .;
    } > RAM
}
