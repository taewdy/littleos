//! Where the kernel's text goes: the serial port, the screen, or both.

#[cfg(feature = "screen")]
use crate::picture;
#[cfg(not(feature = "pixel3a"))]
use crate::pl011;
use core::fmt::{Arguments, Write};

pub(crate) fn init() {
    #[cfg(not(feature = "pixel3a"))]
    pl011::init();
    #[cfg(feature = "screen")]
    picture::init();
}

/// Send a byte sequence in order.
pub(crate) fn write(message: &[u8]) {
    #[cfg(not(feature = "pixel3a"))]
    pl011::write(message);
    #[cfg(feature = "screen")]
    picture::write(message);
}

struct Console;

impl Write for Console {
    fn write_str(&mut self, text: &str) -> core::fmt::Result {
        write(text.as_bytes());
        Ok(())
    }
}

pub(crate) fn print(text: Arguments) {
    // It never fails.
    let _ = Console.write_fmt(text);
}

/// One line about the start, on boards that show it. What is printed must not
/// identify the phone.
#[cfg_attr(not(feature = "screen"), allow(unused_variables))]
pub(crate) fn report(text: Arguments) {
    #[cfg(feature = "screen")]
    print(format_args!("{text}\n"));
}
