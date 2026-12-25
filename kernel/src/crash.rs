//! Crashes a service when its number arrives on serial. Never in the shipped image.

use crate::{System, virt};
use littleos_abi::manifest::Program;

/// tools/build.py looks for this to tell the images apart.
static MARKER: [u8; 25] = *b"LITTLEOS CRASH TEST IMAGE";

pub(super) fn enable() {
    core::hint::black_box(&MARKER);
    virt::enable_input();
}

pub(super) fn interrupt(system: &mut System, number: u32) {
    if number != virt::UART_INTERRUPT {
        return;
    }
    while let Some(byte) = virt::read_byte() {
        let program = match byte {
            b'1' => Program::Data,
            b'2' => Program::Phone,
            b'3' => Program::Location,
            b'4' => Program::Ui,
            _ => continue,
        };
        system.crash(program);
    }
}
