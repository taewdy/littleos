//! QEMU `virt` hardware: identity map, GICv2, virtual timer, PL011 and the
//! driver traits. One CPU, interrupts masked throughout; `wfi` still wakes.

use core::arch::{asm, global_asm};
use core::cell::UnsafeCell;
use core::fmt;
use littleos_virtio::{Barrier, Dma, Mmio, OutOfBounds, Wait};

const GICD: usize = 0x0800_0000;
const GICC: usize = 0x0801_0000;
const UART: usize = 0x0900_0000;
const VIRTIO: usize = 0x0a00_0000;
const FIRST_SPI: u32 = 32 + 16;
const TIMER: u32 = 27;

global_asm!(
    ".section .text.boot, \"ax\"",
    ".global _start",
    "_start:",
    "ldr x0, =__stack_top",
    "mov sp, x0",
    "ldr x0, =vectors",
    "msr vbar_el1, x0",
    "isb",
    "b {entry}",
    ".balign 2048",
    "vectors:",
    ".rept 16",
    "b {fault}",
    ".balign 128",
    ".endr",
    entry = sym crate::main,
    fault = sym fault,
);

extern "C" fn fault() -> ! {
    let (esr, elr, far): (u64, u64, u64);
    // SAFETY: Reads exception registers, which has no side effects.
    unsafe {
        asm!("mrs {}, esr_el1", "mrs {}, elr_el1", "mrs {}, far_el1", out(reg) esr, out(reg) elr, out(reg) far)
    };
    panic!("exception esr={esr:#x} elr={elr:#x} far={far:#x}")
}

/// Page-aligned static memory handed to devices.
#[repr(C, align(4096))]
pub struct Region<const N: usize>(UnsafeCell<[u8; N]>);

// SAFETY: There is one CPU and no interrupt handler, and all access goes
// through raw pointers with volatile operations.
unsafe impl<const N: usize> Sync for Region<N> {}

impl<const N: usize> Region<N> {
    pub const fn new() -> Self {
        Region(UnsafeCell::new([0; N]))
    }
    pub fn address(&self) -> u64 {
        self.0.get() as u64
    }
    pub fn memory(&self) -> Memory {
        Memory {
            base: self.0.get().cast(),
            len: N,
        }
    }
}

pub struct Memory {
    base: *mut u8,
    len: usize,
}

impl Memory {
    fn check(&self, offset: usize, len: usize) -> Result<*mut u8, OutOfBounds> {
        match offset.checked_add(len) {
            // SAFETY: The result is inside the static region `base` covers.
            Some(end) if end <= self.len => Ok(unsafe { self.base.add(offset) }),
            _ => Err(OutOfBounds),
        }
    }
}

impl Dma for Memory {
    fn physical_address(&self) -> u64 {
        self.base as u64 // identity mapped
    }
    fn size(&self) -> usize {
        self.len
    }
    fn read(&self, offset: usize, bytes: &mut [u8]) -> Result<(), OutOfBounds> {
        let from = self.check(offset, bytes.len())?;
        let mut i = 0;
        while i < bytes.len() {
            // SAFETY: `check` covered every byte; the 8-byte form is used only
            // when aligned and whole.
            unsafe {
                if from.add(i).cast::<u64>().is_aligned() && bytes.len() - i >= 8 {
                    let word = from.add(i).cast::<u64>().read_volatile();
                    bytes[i..i + 8].copy_from_slice(&word.to_le_bytes());
                    i += 8;
                } else {
                    bytes[i] = from.add(i).read_volatile();
                    i += 1;
                }
            }
        }
        Ok(())
    }
    fn write(&mut self, offset: usize, bytes: &[u8]) -> Result<(), OutOfBounds> {
        let to = self.check(offset, bytes.len())?;
        let mut i = 0;
        while i < bytes.len() {
            // SAFETY: As in `read`.
            unsafe {
                if to.add(i).cast::<u64>().is_aligned() && bytes.len() - i >= 8 {
                    let word = u64::from_le_bytes(bytes[i..i + 8].try_into().unwrap());
                    to.add(i).cast::<u64>().write_volatile(word);
                    i += 8;
                } else {
                    to.add(i).write_volatile(bytes[i]);
                    i += 1;
                }
            }
        }
        Ok(())
    }
    fn read16(&self, offset: usize) -> Result<u16, OutOfBounds> {
        let from = self.check(offset, 2)?.cast::<u16>();
        assert!(from.is_aligned());
        // SAFETY: In bounds and aligned.
        Ok(unsafe { from.read_volatile() })
    }
    fn write16(&mut self, offset: usize, value: u16) -> Result<(), OutOfBounds> {
        let to = self.check(offset, 2)?.cast::<u16>();
        assert!(to.is_aligned());
        // SAFETY: In bounds and aligned.
        unsafe { to.write_volatile(value) };
        Ok(())
    }
}

fn peek(address: usize) -> u32 {
    // SAFETY: Only called with device registers of this board. `asm`
    // guarantees one 32-bit access.
    unsafe {
        let value: u32;
        asm!("ldr {:w}, [{}]", out(reg) value, in(reg) address, options(nostack));
        value
    }
}

fn poke(address: usize, value: u32) {
    // SAFETY: As in `peek`.
    unsafe { asm!("str {:w}, [{}]", in(reg) value, in(reg) address, options(nostack)) }
}

/// Registers of virtio-mmio transport `0..32`.
pub struct Registers(pub u32);

impl Registers {
    fn at(&self, offset: usize) -> usize {
        assert!(self.0 < 32 && offset < 0x200);
        VIRTIO + self.0 as usize * 0x200 + offset
    }
}

impl Mmio for Registers {
    fn read32(&self, offset: usize) -> u32 {
        peek(self.at(offset))
    }
    fn write32(&mut self, offset: usize, value: u32) {
        poke(self.at(offset), value)
    }
    fn read16(&self, offset: usize) -> u16 {
        let mut value = 0u32;
        // SAFETY: `at` keeps the address inside one transport.
        unsafe {
            asm!("ldrh {:w}, [{}]", inout(reg) value, in(reg) self.at(offset), options(nostack))
        };
        value as u16
    }
    fn read8(&self, offset: usize) -> u8 {
        let mut value = 0u32;
        // SAFETY: As in `read16`.
        unsafe {
            asm!("ldrb {:w}, [{}]", inout(reg) value, in(reg) self.at(offset), options(nostack))
        };
        value as u8
    }
    fn write8(&mut self, offset: usize, value: u8) {
        // SAFETY: As in `read16`.
        unsafe {
            asm!("strb {:w}, [{}]", in(reg) value as u32, in(reg) self.at(offset), options(nostack))
        };
    }
}

pub struct Fence;

impl Barrier for Fence {
    fn release(&self) {
        // SAFETY: Barriers only constrain ordering.
        unsafe { asm!("dmb oshst", options(nostack)) }
    }
    fn acquire(&self) {
        // SAFETY: As above.
        unsafe { asm!("dmb oshld", options(nostack)) }
    }
    fn full(&self) {
        // SAFETY: As above.
        unsafe { asm!("dsb osh", options(nostack)) }
    }
}

static TABLE: Region<4096> = Region::new();

/// Turns on caches with an identity map: 0..1 GiB device, 1..2 GiB memory.
pub fn enable_mmu() {
    let entries = [0x0060_0000_0000_0401u64, 0x4000_0000 | 0x705];
    let mut table = TABLE.memory();
    for (index, entry) in entries.iter().enumerate() {
        table.write(index * 8, &entry.to_le_bytes()).unwrap();
    }
    // SAFETY: The map covers all code, data and devices at their current
    // addresses, so execution continues unchanged when translation starts.
    unsafe {
        asm!(
            "msr mair_el1, {mair}", "msr tcr_el1, {tcr}", "msr ttbr0_el1, {table}",
            "dsb sy", "tlbi vmalle1", "dsb sy", "isb",
            "mrs {s}, sctlr_el1", "orr {s}, {s}, #1", "orr {s}, {s}, #4", "orr {s}, {s}, #0x1000",
            "msr sctlr_el1, {s}", "isb",
            mair = in(reg) 0xff00u64,
            tcr = in(reg) 25u64 | 1 << 8 | 1 << 10 | 3 << 12 | 1 << 23 | 1 << 32,
            table = in(reg) TABLE.address(),
            s = out(reg) _,
        );
    }
}

fn now() -> u64 {
    let value;
    // SAFETY: Reads the counter.
    unsafe { asm!("isb", "mrs {}, cntvct_el0", out(reg) value) };
    value
}

fn frequency() -> u64 {
    let value;
    // SAFETY: Reads the counter frequency.
    unsafe { asm!("mrs {}, cntfrq_el0", out(reg) value) };
    value
}

/// Interrupts taken from the controller but not yet handled, by transport.
pub struct Interrupts {
    pending: u32,
    pub taken: u64,
}

impl Interrupts {
    pub fn start() -> Self {
        poke(GICD, 0);
        for irq in (FIRST_SPI..FIRST_SPI + 32).chain([TIMER]) {
            let (word, bit) = ((irq / 32) as usize, irq % 32);
            poke(GICD + 0x100 + 4 * word, 1 << bit);
            let shift = 8 * (irq % 4);
            let at = 4 * (irq / 4) as usize;
            if irq >= 32 {
                poke(
                    GICD + 0x800 + at,
                    peek(GICD + 0x800 + at) & !(0xff << shift) | 1 << shift,
                );
                // Edge triggered, as QEMU's device tree describes them.
                let config = GICD + 0xc00 + 4 * (irq / 16) as usize;
                poke(config, peek(config) | 2 << (2 * (irq % 16)));
            }
        }
        poke(GICD, 1);
        poke(GICC + 4, 0xff);
        poke(GICC, 1);
        Interrupts {
            pending: 0,
            taken: 0,
        }
    }

    /// Sleeps until some transport interrupts, or `seconds` pass.
    pub fn next(&mut self, seconds: u64) -> Option<u32> {
        if self.pending != 0 {
            let slot = self.pending.trailing_zeros();
            self.pending &= self.pending - 1;
            return Some(slot);
        }
        let deadline = now() + seconds * frequency();
        loop {
            // SAFETY: Programs this CPU's virtual timer and sleeps. Interrupts
            // are masked, so waking never enters a handler.
            unsafe {
                asm!("msr cntv_cval_el0, {}", "msr cntv_ctl_el0, {}", "isb", "dsb sy", "wfi",
                    in(reg) deadline, in(reg) 1u64);
            }
            let irq = peek(GICC + 0xc);
            if irq & 0x3ff < 1020 {
                poke(GICC + 0x10, irq);
            }
            match irq & 0x3ff {
                irq @ FIRST_SPI..80 => {
                    self.taken += 1;
                    return Some(irq - FIRST_SPI);
                }
                _ if now() >= deadline => return None,
                _ => {}
            }
        }
    }

    pub fn wait_for(&mut self, slot: u32) -> SlotWait<'_> {
        SlotWait {
            interrupts: self,
            slot,
        }
    }
}

/// Waits for one transport's interrupt and keeps the others for later.
pub struct SlotWait<'a> {
    interrupts: &'a mut Interrupts,
    slot: u32,
}

impl Wait for SlotWait<'_> {
    fn wait(&mut self) -> bool {
        let mut others = 0;
        let found = loop {
            match self.interrupts.next(5) {
                Some(slot) if slot == self.slot => break true,
                Some(slot) => others |= 1 << slot,
                None => break false,
            }
        };
        self.interrupts.pending |= others;
        found
    }
}

pub struct Uart;

impl fmt::Write for Uart {
    fn write_str(&mut self, text: &str) -> fmt::Result {
        for byte in text.bytes() {
            while peek(UART + 0x18) & 0x20 != 0 {}
            poke(UART, byte.into());
        }
        Ok(())
    }
}

pub fn start_uart() {
    poke(UART + 0x30, 0);
    poke(UART + 0x2c, 0x70);
    poke(UART + 0x30, 0x101);
}

#[macro_export]
macro_rules! say {
    ($($arg:tt)*) => {{
        use core::fmt::Write;
        let _ = writeln!($crate::platform::Uart, $($arg)*);
    }};
}

pub fn halt() -> ! {
    loop {
        // SAFETY: Sleeps.
        unsafe { asm!("wfi") }
    }
}
