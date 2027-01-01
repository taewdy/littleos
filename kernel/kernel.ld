ENTRY(_start)
MEMORY {
    /* Where the ELF goes on QEMU virt, above the device tree in the first 2 MiB
       of RAM. The code corrects its addresses if it is loaded elsewhere. */
    RAM (rwx) : ORIGIN = 0x40200000, LENGTH = 62M
}
SECTIONS {
    .text : {
        __text_start = .;
        /* Header of an arm64 Image: Linux, Documentation/arch/arm64/booting.rst. */
        LONG(0x14000200)                    /* branch to _start */
        LONG(0)
        QUAD(0x80000)                       /* offset from a 2 MiB boundary */
        QUAD(__image_end - __text_start)    /* memory it needs */
        QUAD(0xa)                           /* little endian, 4 KiB pages, anywhere */
        QUAD(0) QUAD(0) QUAD(0)
        LONG(0x644d5241)                    /* "ARM\x64" */
        LONG(0)
        KEEP(*(.text.boot))
        *(.text .text.*)
        . = ALIGN(4096);
        __text_end = .;
    } > RAM
    .rodata : ALIGN(4096) { *(.rodata .rodata.*) } > RAM
    .eh_frame : { *(.eh_frame .eh_frame.*) } > RAM
    .dynamic : { *(.dynamic) } > RAM
    .rela.dyn : ALIGN(8) {
        __rela_start = .;
        *(.rela .rela.*)
        __rela_end = .;
    } > RAM
    .data : ALIGN(4096) { __data_start = .; *(.data .data.* .got .got.*) } > RAM
    /* What follows is not in the file. No cache line may hold both. */
    .bss (NOLOAD) : ALIGN(4096) {
        __file_end = .;
        *(.bss .bss.*) *(COMMON)
        . = ALIGN(16);
        __bss_end = .;
    } > RAM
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
    ASSERT(_start == __text_start + 2048, "the header branches elsewhere")
    ASSERT(__text_start == 0x40200000, "entry.rs knows this address")
    ASSERT((__image_end & 4095) == 0, "image must end on a page")
}
