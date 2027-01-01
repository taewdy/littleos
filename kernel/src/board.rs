//! The board this kernel is built for: the only code that knows an address, an
//! interrupt number or how devices are found. A board supplies exactly the names
//! below. Everything else drives them through these.
//!
//! Every loader must see to it that `_start` is entered on one CPU at EL1, with
//! the MMU off and a device tree whose address is in `x0`. `entry.rs` checks what
//! it can.

#[cfg(feature = "pixel3a")]
mod pixel3a;
#[cfg(not(feature = "pixel3a"))]
mod virt;

#[cfg(feature = "pixel3a")]
use pixel3a as chosen;
#[cfg(not(feature = "pixel3a"))]
use virt as chosen;

#[cfg(all(
    feature = "pixel3a",
    any(feature = "crash-test", feature = "fault-devices")
))]
compile_error!("only virt has a serial port to take orders from");

#[cfg(any(feature = "crash-test", feature = "fault-devices"))]
pub(crate) use chosen::UART_INTERRUPT;
/// PL011 of the console: registers, input clock in hertz and, for test images
/// that take input, its interrupt.
#[cfg(not(feature = "pixel3a"))]
pub(crate) use chosen::{UART, uart_clock};

/// The picture the kernel's text goes on. Its memory must be in `RESERVED`.
#[cfg(feature = "screen")]
pub(crate) use chosen::SCREEN;

/// Start and size of memory that is never used, whatever the device tree says.
pub(crate) use chosen::RESERVED;

/// Look for a watchdog that already runs. Called early, with the MMU off.
/// Returns its limit in milliseconds. `tend` must be called again at the latest
/// at the time it returns.
pub(crate) use chosen::{find_watchdog, tend};

/// The interrupt controllers a device tree may name, and the size of the window
/// of all redistributors of a GICv3. Then the interrupt of the EL1 virtual timer.
pub(crate) use chosen::{CONTROLLERS, REDISTRIBUTORS, TIMER_INTERRUPT};

/// Everything the kernel maps as device memory, in whole pages, apart from the
/// interrupt controller.
pub(crate) use chosen::REGISTERS;

/// Where the device tree is, given what the loader passed.
pub(crate) use chosen::device_tree;

/// What to do for ever after the kernel has stopped, with every interrupt
/// source off.
pub(crate) use chosen::stopped;

/// Unix seconds, or `None` if nothing on the board knows the time.
pub(crate) use chosen::wall_clock;

/// The phone's devices: their type, how to find them once the interrupt
/// controller runs, and who serves an interrupt that is not the timer's.
pub(crate) use chosen::{Devices, discover, interrupt};

/// Devices that misbehave on request.
#[cfg(feature = "fault-devices")]
pub(crate) use chosen::faults;
