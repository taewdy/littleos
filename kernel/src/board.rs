//! The board this kernel is built for: the only code that knows an address, an
//! interrupt number or how devices are found. A board supplies exactly the names
//! below. Everything else drives them through these.
//!
//! It must see to it that `_start` is entered on one CPU at EL1, with interrupts
//! masked, the MMU off, zero-filled BSS and an idle UART.

mod virt;

#[cfg(any(feature = "crash-test", feature = "fault-devices"))]
pub(crate) use virt::UART_INTERRUPT;
/// PL011 of the console: registers, input clock in hertz and, for test images
/// that take input, its interrupt.
pub(crate) use virt::{UART, uart_clock};

/// GICv2 registers.
pub(crate) use virt::{CPU_INTERFACE, DISTRIBUTOR};

/// Everything the kernel maps as device memory, in whole pages.
pub(crate) use virt::REGISTERS;

/// End of the RAM that starts below the kernel image. Called with the MMU off.
pub(crate) use virt::ram_end;

/// What to do for ever after the kernel has stopped, with every interrupt
/// source off.
pub(crate) use virt::stopped;

/// Unix seconds.
pub(crate) use virt::wall_clock;

/// The phone's devices: their type, how to find them once the interrupt
/// controller runs, and who serves an interrupt that is not the timer's.
pub(crate) use virt::{Devices, discover, interrupt};

/// Devices that misbehave on request.
#[cfg(feature = "fault-devices")]
pub(crate) use virt::faults;
