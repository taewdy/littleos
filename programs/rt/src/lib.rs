//! Runtime for LittleOS programs: entry point, heap, panic handling and safe
//! system calls.
//!
//! ```ignore
//! #![no_std]
//! #![no_main]
//! rt::program!(main, heap = 1024 * 1024);
//! fn main() -> i64 { rt::log!("started"); 0 }
//! ```
//!
//! `main` may also return `!`. Its result is the exit code. A panic exits with
//! [`PANICKED`]. Statics, heap and the 256 KiB stack are all allocated when the
//! program starts, so ask for the heap you need, not more.
//!
//! See `littleos_abi` for what each call does.
#![no_std]

extern crate alloc;

pub mod heap;
#[cfg(target_os = "none")]
mod start;
mod system;
mod typed;

pub use littleos_abi::manifest::Program;
pub use littleos_abi::{
    self as abi, DisplayInfo, Error, ExitInfo, FOREVER, InputEvent, MAX_MESSAGE, SECTOR, notify,
};
pub use littleos_proto as proto;
pub use system::*;
pub use typed::{Failure, request, respond};

/// Exit code after a panic.
pub const PANICKED: i64 = 101;

/// Nanoseconds, for timeouts.
pub const fn millis(n: u64) -> u64 {
    n.saturating_mul(1_000_000)
}

/// Declares the program's entry function and heap size in bytes.
#[macro_export]
macro_rules! program {
    ($main:path, heap = $bytes:expr) => {
        #[unsafe(no_mangle)]
        extern "C" fn littleos_main() -> ! {
            static HEAP: $crate::heap::Space<{ $bytes }> = $crate::heap::Space::new();
            $crate::heap::GLOBAL.supply(&HEAP);
            // `main` may return `!`.
            #[allow(unreachable_code)]
            $crate::exit($main())
        }
    };
}

/// Writes one line of debug text. Trace kernels print it, others discard it.
/// Never pass personal data.
#[macro_export]
macro_rules! log {
    ($($part:tt)*) => {
        $crate::log_line(core::format_args!($($part)*))
    };
}
