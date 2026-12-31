//! Crashes or hangs a service when its number arrives on serial. Never in the
//! shipped image.
//!
//! | Service | Crash | Loop for ever |
//! | --- | --- | --- |
//! | data | `1` | `5` |
//! | phone | `2` | `6` |
//! | location | `3` | `7` |
//! | ui | `4` | `8` |

use crate::{System, console};
use littleos_abi::manifest::Program;

/// tools/build.py looks for this to tell the images apart.
static MARKER: [u8; 25] = *b"LITTLEOS CRASH TEST IMAGE";

pub(super) fn enable() {
    core::hint::black_box(&MARKER);
    console::enable_input();
}

pub(super) fn byte(system: &mut System, byte: u8) {
    let program = match byte {
        b'1' | b'5' => Program::Data,
        b'2' | b'6' => Program::Phone,
        b'3' | b'7' => Program::Location,
        b'4' | b'8' => Program::Ui,
        _ => return,
    };
    if byte < b'5' {
        system.crash(program);
    } else {
        system.hang(program);
    }
}
