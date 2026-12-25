ENTRY(_start)
SECTIONS {
    . = 0x40200000;
    .text : { KEEP(*(.text.boot)) *(.text .text.*) }
    .rodata : ALIGN(4096) { *(.rodata .rodata.*) }
    .data : ALIGN(4096) { *(.data .data.*) }
    .bss (NOLOAD) : ALIGN(4096) { *(.bss .bss.*) *(COMMON) }
    .stack (NOLOAD) : ALIGN(4096) { . += 0x40000; __stack_top = .; }
    /DISCARD/ : { *(.eh_frame .eh_frame.*) }
}
