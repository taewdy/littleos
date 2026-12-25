//! Registers of the single-core QEMU virt-11.1 board: PL011 UART0, GICv2,
//! PL031 clock, virtio-mmio slots and the Arm generic timer.

use core::arch::asm;
use core::ops::Range;
use core::ptr::{read_volatile, write_volatile};
use littleos_kernel::devices::SLOTS;

const UART0: usize = 0x0900_0000;
const FLAGS: usize = UART0 + 0x18;

/// Enable transmit at 115200 baud, eight data bits, no parity, one stop bit.
pub(super) fn init_console() {
    const INTEGER_DIVISOR: usize = UART0 + 0x24;
    const FRACTIONAL_DIVISOR: usize = UART0 + 0x28;
    const LINE_CONTROL: usize = UART0 + 0x2c;
    const CONTROL: usize = UART0 + 0x30;
    const EIGHT_BITS: u32 = 0b11 << 5;
    const ENABLE_TX: u32 = 1 << 8;
    const ENABLE_UART: u32 = 1;

    // SAFETY: The generic loader starts with the UART disabled and idle.
    // These aligned registers are writable PL011 MMIO on the sole CPU.
    // 24 MHz / (16 * 115200) rounds to 13 + 1/64. Writing line control
    // latches both divisors before the transmitter is enabled.
    unsafe {
        write_volatile(INTEGER_DIVISOR as *mut u32, 13);
        write_volatile(FRACTIONAL_DIVISOR as *mut u32, 1);
        write_volatile(LINE_CONTROL as *mut u32, EIGHT_BITS);
        write_volatile(CONTROL as *mut u32, ENABLE_TX | ENABLE_UART);
    }
}

/// Send a byte sequence in order to UART0.
pub(super) fn write(message: &[u8]) {
    littleos_kernel::uart::transmit(message, read_flags, write_byte);
}

/// Write one byte after the caller has checked FIFO space.
fn write_byte(byte: u8) {
    // SAFETY: UART0 is the aligned PL011 data register on this board, outside
    // Rust memory. Only this CPU writes it, with interrupts masked.
    unsafe { write_volatile(UART0 as *mut u32, u32::from(byte)) };
}

/// Read the current PL011 status.
fn read_flags() -> u32 {
    // SAFETY: The aligned PL011 flags register permits 32-bit MMIO reads.
    unsafe { read_volatile(FLAGS as *const u32) }
}

const DISTRIBUTOR: usize = 0x0800_0000;
const CPU_INTERFACE: usize = 0x0801_0000;
const CLOCK: usize = 0x0901_0000;
pub(super) const VIRTIO: usize = 0x0a00_0000;
pub(super) const VIRTIO_STRIDE: usize = 0x200;
/// Interrupt of the first slot. Shared peripheral 16 is interrupt ID 48.
pub(super) const VIRTIO_INTERRUPT: u32 = 48;
/// EL1 virtual timer, private peripheral 11.
const TIMER_INTERRUPT: u32 = 27;

/// Everything the kernel maps as device memory, in whole pages.
pub(super) const REGISTERS: [Range<u64>; 5] = [
    DISTRIBUTOR as u64..DISTRIBUTOR as u64 + 0x1000,
    CPU_INTERFACE as u64..CPU_INTERFACE as u64 + 0x2000,
    UART0 as u64..UART0 as u64 + 0x1000,
    CLOCK as u64..CLOCK as u64 + 0x1000,
    VIRTIO as u64..VIRTIO as u64 + (SLOTS * VIRTIO_STRIDE) as u64,
];

fn gic_write(register: usize, value: u32) {
    // SAFETY: Callers pass aligned GICv2 registers of this board.
    unsafe { write_volatile(register as *mut u32, value) };
}

/// Let an interrupt reach this CPU, or stop it. Every one stays at reset
/// priority 0 and level-triggered.
pub(super) fn allow_interrupt(id: u32, allow: bool) {
    if id >= 32 {
        // SAFETY: GICD_ITARGETSR is byte accessible.
        unsafe { write_volatile((DISTRIBUTOR + 0x800 + id as usize) as *mut u8, 1) };
    }
    let bank = DISTRIBUTOR + if allow { 0x100 } else { 0x180 };
    gic_write(bank + id as usize / 32 * 4, 1 << (id % 32));
}

/// Start the interrupt controller with only the timer allowed.
pub(super) fn init_interrupts() {
    const PRIORITY_MASK: usize = CPU_INTERFACE + 4;
    allow_interrupt(TIMER_INTERRUPT, true);
    gic_write(DISTRIBUTOR, 1);
    gic_write(PRIORITY_MASK, 0xff);
    gic_write(CPU_INTERFACE, 1);
}

/// An acknowledged interrupt. Dropping it lets the next one in.
pub(super) struct Interrupt(u32);

impl Interrupt {
    pub(super) fn number(&self) -> u32 {
        self.0 & 0x3ff
    }
}

impl Drop for Interrupt {
    fn drop(&mut self) {
        gic_write(CPU_INTERFACE + 0x10, self.0);
    }
}

pub(super) fn next_interrupt() -> Option<Interrupt> {
    // SAFETY: Reading GICC_IAR acknowledges the interrupt, ended on drop.
    let id = unsafe { read_volatile((CPU_INTERFACE + 0xc) as *const u32) };
    // 1020 and above mean nothing is pending.
    let interrupt = (id & 0x3ff < 1020).then_some(Interrupt(id))?;
    if interrupt.number() == TIMER_INTERRUPT {
        // Level triggered: quiet it before ending it.
        set_alarm(None);
    }
    Some(interrupt)
}

/// PL011 receive, shared peripheral 1.
#[cfg(any(feature = "crash-test", feature = "fault-devices"))]
pub(super) const UART_INTERRUPT: u32 = 33;

/// Accept serial input, one interrupt per byte.
#[cfg(any(feature = "crash-test", feature = "fault-devices"))]
pub(super) fn enable_input() {
    const CONTROL: usize = UART0 + 0x30;
    const INTERRUPT_MASK: usize = UART0 + 0x38;
    // SAFETY: Aligned PL011 registers on the sole CPU. Adds receive enable to
    // the settings from `init_console`, then allows the receive interrupt.
    unsafe {
        write_volatile(CONTROL as *mut u32, 1 << 9 | 1 << 8 | 1);
        write_volatile(INTERRUPT_MASK as *mut u32, 1 << 4);
    }
    allow_interrupt(UART_INTERRUPT, true);
}

/// Next byte received, if any. Taking the last one ends the interrupt.
#[cfg(any(feature = "crash-test", feature = "fault-devices"))]
pub(super) fn read_byte() -> Option<u8> {
    const RX_EMPTY: u32 = 1 << 4;
    // SAFETY: The data register is readable once the receiver is not empty.
    (read_flags() & RX_EMPTY == 0).then(|| unsafe { read_volatile(UART0 as *const u32) } as u8)
}

/// Ticks per second of the generic timer.
fn frequency() -> u128 {
    let hertz: u64;
    // SAFETY: Reads a constant register.
    unsafe { asm!("mrs {}, cntfrq_el0", out(reg) hertz, options(nomem, nostack)) };
    u128::from(hertz.max(1))
}

const NANOSECONDS: u128 = 1_000_000_000;

pub(super) fn now() -> u64 {
    let ticks: u64;
    // SAFETY: Reads the counter. The barrier stops it being read early.
    unsafe { asm!("isb", "mrs {}, cntvct_el0", out(reg) ticks, options(nomem, nostack)) };
    (u128::from(ticks) * NANOSECONDS / frequency()) as u64
}

/// Interrupt at this time since boot, or not at all.
pub(super) fn set_alarm(at: Option<u64>) {
    let (ticks, enable) = match at {
        // Rounded up, so the time has come when the interrupt arrives.
        Some(at) => {
            let ticks = (u128::from(at) * frequency()).div_ceil(NANOSECONDS);
            (u64::try_from(ticks).unwrap_or(u64::MAX), 1_u64)
        }
        None => (0, 0),
    };
    // SAFETY: The kernel is the only user of the EL1 virtual timer.
    unsafe {
        asm!("msr cntv_cval_el0, {}", "msr cntv_ctl_el0, {}", "isb",
            in(reg) ticks, in(reg) enable, options(nomem, nostack));
    }
}

/// Unix seconds from the PL031.
pub(super) fn wall_clock() -> u64 {
    // SAFETY: The data register is readable at any time.
    u64::from(unsafe { read_volatile(CLOCK as *const u32) })
}

/// Sleep until the interrupt controller signals an interrupt, which ends the
/// sleep although the CPU masks it. Never call this while holding an
/// [`Interrupt`]: all have the same priority, so until it is ended no other one
/// is signalled, not even the timer, and the sleep would never end.
pub(super) fn wait() {
    // SAFETY: This kernel runs privileged on ARM64. WFI only pauses the CPU and
    // does not touch memory, the stack or condition flags. It may also return
    // early, which every caller allows for. The barrier lets earlier memory
    // and device writes finish first.
    unsafe { asm!("dsb sy", "wfi", options(nostack, preserves_flags)) };
}

/// Stop for good. No interrupt source is left to end the sleep.
pub(super) fn halt() -> ! {
    set_alarm(None);
    gic_write(CPU_INTERFACE, 0);
    loop {
        wait();
    }
}
