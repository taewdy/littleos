//! Entry points, exception vectors and address translation setup.
//! System register fields are from Arm ARM DDI 0487, section D24.2.

use crate::board;
use crate::machine::Machine;
use core::arch::asm;
use core::ops::Range;
use littleos_abi::Error;
use littleos_kernel::frames::{FRAME, Frames};
use littleos_kernel::kernel::Trap;
use littleos_kernel::memory::Map;
use littleos_kernel::paging::{self, Access, Kind, attributes};

/// Where `kernel.ld` links the kernel.
const LINKED_AT: u64 = 0x4020_0000;
const _: () = assert!(LINKED_AT & 0xffff == 0 && LINKED_AT >> 32 == 0);

// SAFETY: The single CPU enters at _start, and this stops at once if the MMU is
// on or the file is not at a multiple of 4 KiB. Until Rust can run, a fault goes to
// `early_vectors`, which need no stack and no corrected address. `adr` and `adrp` find every
// address relative to the code. Memory after the file is ours up to
// __image_end, which is in the header. It may be behind stale cache lines, so
// they are dropped before the first store. BSS is then cleared, and each entry
// of the relocation table, all of type R_AARCH64_RELATIVE (tools/build.py
// checks), is applied before any Rust code runs. The linker reserves 16-byte
// aligned stacks. The vector table has 16 entries of 128 bytes and is 2 KiB
// aligned. Traps from EL0 always find SP_EL1 at __stack_top, because kernel code
// returns to EL0 only through `restore`. The frame layout matches
// `kernel::Frame`. Fatal vectors discard the interrupted context, switch to
// their own stack and never return.
core::arch::global_asm!(
    r#"
    .section .text.boot, "ax"
    .global _start
_start:
    msr daifset, #15
    // The boot protocol does not say which stack pointer is selected.
    msr spsel, #1
    // Set once something was shown, see `early`.
    mov x21, xzr
    // Kept from here on: the device tree and the exception level.
    mov x19, x0
    mrs x20, currentel
    ubfx x20, x20, #2, #2
    cmp x20, #1
    // Nothing is shown if the MMU is on: where a store would go is up to the
    // loader's tables. A start at EL2 is refused later, with a text.
    mrs x1, sctlr_el1
    b.eq 1f
    cmp x20, #2
    b.ne 2f
    mrs x1, sctlr_el2
1:
    tbnz x1, #0, dead
2:
    adr x1, _start
    sub x1, x1, #2048
    tst x1, #4095
    b.ne early
    adrp x1, early_vectors
    add x1, x1, :lo12:early_vectors
    msr vbar_el1, x1
    isb
    mrs x3, ctr_el0
    ubfx x3, x3, #16, #4
    mov x4, #4
    lsl x4, x4, x3
    adrp x1, __file_end
    adrp x2, __image_end
2:
    dc ivac, x1
    add x1, x1, x4
    cmp x1, x2
    b.lo 2b
    dsb sy

    adrp x1, __file_end
    adrp x2, __bss_end
    add x2, x2, :lo12:__bss_end
    b 4f
3:
    stp xzr, xzr, [x1], #16
4:
    cmp x1, x2
    b.lo 3b

    adrp x1, __rela_start
    add x1, x1, :lo12:__rela_start
    adrp x2, __rela_end
    add x2, x2, :lo12:__rela_end
    adrp x3, __text_start
    movz x4, #{linked_high}, lsl #16
    sub x3, x3, x4
    b 6f
5:
    ldp x5, x6, [x1], #16
    ldr x7, [x1], #8
    add x7, x7, x3
    str x7, [x5, x3]
6:
    cmp x1, x2
    b.lo 5b

    adrp x1, __stack_top
    add x1, x1, :lo12:__stack_top
    mov sp, x1
    adrp x1, vectors
    add x1, x1, :lo12:vectors
    msr vbar_el1, x1
    isb
    mov x0, x19
    mov x1, x20
    bl {main}
    sub sp, sp, #288
    mov x0, sp
    bl {first}
restore:
    ldp x9, x10, [sp, #248]
    ldp x11, x12, [sp, #264]
    msr sp_el0, x9
    msr elr_el1, x10
    msr spsr_el1, x11
    msr tpidr_el0, x12
    ldp x0, x1, [sp, #0]
    ldp x2, x3, [sp, #16]
    ldp x4, x5, [sp, #32]
    ldp x6, x7, [sp, #48]
    ldp x8, x9, [sp, #64]
    ldp x10, x11, [sp, #80]
    ldp x12, x13, [sp, #96]
    ldp x14, x15, [sp, #112]
    ldp x16, x17, [sp, #128]
    ldp x18, x19, [sp, #144]
    ldp x20, x21, [sp, #160]
    ldp x22, x23, [sp, #176]
    ldp x24, x25, [sp, #192]
    ldp x26, x27, [sp, #208]
    ldp x28, x29, [sp, #224]
    ldr x30, [sp, #240]
    add sp, sp, #288
    eret
    dsb nsh
    isb

save:
    stp x2, x3, [sp, #16]
    stp x4, x5, [sp, #32]
    stp x6, x7, [sp, #48]
    stp x8, x9, [sp, #64]
    stp x10, x11, [sp, #80]
    stp x12, x13, [sp, #96]
    stp x14, x15, [sp, #112]
    stp x16, x17, [sp, #128]
    stp x18, x19, [sp, #144]
    stp x20, x21, [sp, #160]
    stp x22, x23, [sp, #176]
    stp x24, x25, [sp, #192]
    stp x26, x27, [sp, #208]
    stp x28, x29, [sp, #224]
    str x30, [sp, #240]
    mrs x9, sp_el0
    mrs x10, elr_el1
    mrs x11, spsr_el1
    mrs x12, tpidr_el0
    stp x9, x10, [sp, #248]
    stp x11, x12, [sp, #264]
    mov x0, sp
    bl {trap}
    b restore

die:
    adrp x1, __fault_stack_top
    add x1, x1, :lo12:__fault_stack_top
    mov sp, x1
    mrs x1, esr_el1
    mrs x2, elr_el1
    mrs x3, far_el1
    b {fatal}

    // Something is wrong before Rust can run and say so. The MMU is off.
early:
    cbnz x21, dead
    mov x21, #1
    bl {early_sign}
    // Nothing here can be trusted to run, not even to say so.
dead:
    wfi
    b dead

    .macro fatal_vector number
    .balign 128
    mov x0, #\number
    b die
    .endm
    .macro early_vector
    .balign 128
    b early
    .endm
    .macro user_vector interrupt
    .balign 128
    sub sp, sp, #288
    stp x0, x1, [sp]
    mov x1, #\interrupt
    b save
    .endm

    .balign 2048
vectors:
    fatal_vector 0
    fatal_vector 1
    fatal_vector 2
    fatal_vector 3
    fatal_vector 4
    fatal_vector 5
    fatal_vector 6
    fatal_vector 7
    user_vector 0
    user_vector 1
    fatal_vector 10
    fatal_vector 11
    fatal_vector 12
    fatal_vector 13
    fatal_vector 14
    fatal_vector 15
    .balign 2048
early_vectors:
    .rept 16
    early_vector
    .endr
    .balign 128

    .section .stack, "aw", %nobits
    .balign 16
    .space 65536
    "#,
    linked_high = const LINKED_AT >> 16,
    main = sym crate::kernel_main,
    first = sym crate::first,
    trap = sym crate::user_trap,
    fatal = sym crate::fatal,
    early_sign = sym early_sign,
);

/// Without a picture there is nowhere to show anything.
#[cfg(not(feature = "screen"))]
#[unsafe(naked)]
extern "C" fn early_sign() {
    core::arch::naked_asm!("ret")
}

/// A white band across the top of the picture. As in `picture::init`, lines the
/// bootloader left in a cache go out first, or they could cover it later.
///
/// Only registers: there is no stack yet.
#[cfg(feature = "screen")]
#[unsafe(naked)]
extern "C" fn early_sign() {
    const START: u64 = board::SCREEN.address;
    const SIZE: u64 = board::SCREEN.stride as u64 * 64;
    const _: () = assert!(START & 0xffff == 0 && START >> 32 == 0 && SIZE >> 32 == 0);
    core::arch::naked_asm!(
        "movz x1, #{start}, lsl #16",
        "movz x2, #{low}",
        "movk x2, #{high}, lsl #16",
        "add x2, x1, x2",
        "mov x3, x1",
        "2: dc civac, x3",
        "add x3, x3, #16",
        "cmp x3, x2",
        "b.lo 2b",
        "dsb sy",
        "mov w4, #-1",
        "3: str w4, [x1], #4",
        "cmp x1, x2",
        "b.lo 3b",
        "dsb sy",
        "ret",
        start = const START >> 16,
        low = const SIZE & 0xffff,
        high = const SIZE >> 16,
    )
}

unsafe extern "C" {
    static __text_start: u8;
    static __text_end: u8;
    static __data_start: u8;
    static __stack_guard: u8;
    static __image_end: u8;
}

/// The kernel from its first instruction to the end of its stacks.
pub(super) fn image() -> Range<u64> {
    &raw const __text_start as u64..&raw const __image_end as u64
}

/// Identity mappings for the kernel image, usable RAM, the board's picture and
/// device registers.
/// Nothing else is mapped, so the holes in RAM cannot even be read ahead of time.
pub(super) fn map_kernel(
    memory: &mut Machine,
    tables: &mut Frames,
    map: &Map,
    controller: &[Range<u64>],
) -> Result<u64, Error> {
    let root = paging::create(memory, tables).ok_or(Error::NoMemory)?;
    let text = &raw const __text_start as u64..&raw const __text_end as u64;
    let data = &raw const __data_start as u64;
    let guard = &raw const __stack_guard as u64;
    for page in image().step_by(FRAME as usize) {
        let access = if text.contains(&page) {
            Access::Execute
        } else if page < data {
            Access::ReadOnly
        } else {
            Access::ReadWrite
        };
        if page != guard {
            let bits = attributes(Kind::KernelMemory, access);
            paging::map(memory, tables, root, page, page, bits)?;
        }
    }
    let bits = attributes(Kind::KernelMemory, Access::ReadWrite);
    for range in map.usable() {
        paging::map_range(memory, tables, root, range, bits)?;
    }
    #[cfg(feature = "screen")]
    {
        let picture = board::SCREEN.bytes();
        let whole = picture.start..picture.end.next_multiple_of(FRAME);
        let bits = attributes(Kind::KernelUncached, Access::ReadWrite);
        paging::map_range(memory, tables, root, whole, bits)?;
    }
    let bits = attributes(Kind::Device, Access::ReadWrite);
    for range in board::REGISTERS.iter().chain(controller) {
        paging::map_range(memory, tables, root, range.clone(), bits)?;
    }
    Ok(root)
}

/// Take system errors, which are masked from the start, in kernel code too.
/// Every entry from EL0 masks them again until the return.
pub(super) fn allow_system_errors() {
    // SAFETY: The vectors, their stack and the console are ready for one.
    unsafe { asm!("dsb sy", "msr daifclr, #4", "isb", options(nostack)) };
}

/// Give `each` one address in every cache line of a range, between barriers.
fn lines(range: Range<u64>, each: impl Fn(u64)) {
    let sizes: u64;
    // SAFETY: Reads a constant register.
    unsafe { asm!("mrs {}, ctr_el0", out(reg) sizes, options(nomem, nostack)) };
    let line = 4_u64 << (sizes >> 16 & 0xf);
    crate::machine::barrier();
    (range.start - range.start % line..range.end)
        .step_by(line as usize)
        .for_each(each);
    crate::machine::barrier();
}

/// Forget what the caches hold of this range. Only while the MMU is off: then
/// everything this kernel stored went to memory, past the caches. A copy in a
/// cache is from the loader, and could hide or even overwrite it.
pub(super) fn discard(range: Range<u64>) {
    // SAFETY: The callers pass whole frames that only this kernel uses.
    lines(range, |at| unsafe {
        asm!("dc ivac, {}", in(reg) at, options(nostack, preserves_flags));
    });
}

/// Write to memory what a loader may have left in the caches, and drop it there.
/// Afterwards loads and stores past the caches see and change the only copy.
pub(super) fn write_back(range: Range<u64>) {
    // SAFETY: Changes no value that a program could read.
    lines(range, |at| unsafe {
        asm!("dc civac, {}", in(reg) at, options(nostack, preserves_flags));
    });
}

/// Turn on translation, caches and the restrictions on EL0. Everything stored so
/// far must have been given to [`discard`].
pub(super) fn enable_mmu(root: u64) {
    // 39-bit lower range with 4 KiB pages, write-back inner shareable walks.
    // The upper range is disabled.
    const TCR: u64 = 25 | 1 << 8 | 1 << 10 | 3 << 12 | 25 << 16 | 1 << 23 | 2 << 30;
    // Bits that read as one on ARMv8.0.
    const RESERVED: u64 = 1 << 11 | 1 << 20 | 1 << 22 | 1 << 23 | 1 << 28 | 1 << 29;
    // MMU, data cache, stack alignment checks, instruction cache, EL0 use of
    // DC ZVA, CTR_EL0, WFI and WFE, and write-implies-never-execute.
    const CONTROL: u64 = RESERVED
        | 1 << 0
        | 1 << 2
        | 1 << 3
        | 1 << 4
        | 1 << 12
        | 1 << 14
        | 1 << 15
        | 1 << 16
        | 1 << 18
        | 1 << 19;
    // SAFETY: `root` identity-maps the running code, stack, data and UART, so
    // execution continues at the same addresses. Floating point stays trapped
    // at both levels: no code here uses it. EL0 gets no counter, performance
    // monitor or debug access.
    unsafe {
        asm!(
            "mrs {range}, id_aa64mmfr0_el1",
            "and {range}, {range}, #0xf",
            "cmp {range}, #5",
            "csel {range}, {range}, {five}, ls",
            "orr {tcr}, {tcr}, {range}, lsl #32",
            "msr mair_el1, {mair}",
            "msr tcr_el1, {tcr}",
            "msr ttbr0_el1, {root}",
            "msr cpacr_el1, xzr",
            "msr cntkctl_el1, xzr",
            "msr pmuserenr_el0, xzr",
            "msr mdscr_el1, xzr",
            "msr tpidrro_el0, xzr",
            "dsb sy",
            "isb",
            "tlbi vmalle1",
            "ic iallu",
            "dsb sy",
            "isb",
            "msr sctlr_el1, {control}",
            "isb",
            range = out(reg) _,
            five = in(reg) 5_u64,
            tcr = inout(reg) TCR => _,
            mair = in(reg) paging::MEMORY_TYPES,
            root = in(reg) root,
            control = in(reg) CONTROL,
            options(nostack),
        );
    }
}

/// What a synchronous exception from EL0 means.
pub(super) fn classify() -> Trap {
    let (syndrome, address): (u64, u64);
    // SAFETY: Reads two registers the exception just set.
    unsafe {
        asm!("mrs {}, esr_el1", "mrs {}, far_el1", out(reg) syndrome, out(reg) address,
            options(nomem, nostack, preserves_flags));
    }
    const SVC64: u64 = 0x15;
    // Only `svc #0` is defined.
    if syndrome >> 26 & 0x3f == SVC64 && syndrome & 0xffff == 0 {
        Trap::SystemCall
    } else {
        Trap::Fault { syndrome, address }
    }
}

/// Break the kernel on purpose.
#[cfg(feature = "probe-stack")]
pub(super) fn probe() {
    #[allow(unconditional_recursion)]
    fn deeper(n: u64) -> u64 {
        let pad = core::hint::black_box([n; 64]);
        deeper(n + 1) + pad[5]
    }
    core::hint::black_box(deeper(0));
}

/// Break the kernel on purpose.
#[cfg(all(feature = "probe-text", not(feature = "probe-stack")))]
pub(super) fn probe() {
    // SAFETY: Not safe at all. The write must fault, which is the test.
    unsafe { core::ptr::write_volatile((&raw const __text_start).cast_mut(), 0) };
}

/// Fault once more while stopping. Nothing is mapped at address 0.
#[cfg(feature = "probe-halt")]
pub(super) fn fault() {
    // SAFETY: Not safe at all. The read must fault, which is the test.
    unsafe { asm!("ldr xzr, [{}]", in(reg) 0_u64) };
}
