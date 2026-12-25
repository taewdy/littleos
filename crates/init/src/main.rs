//! POC-001 early userspace entry point.
#![forbid(unsafe_code)]

mod system;

use std::io;
use std::process::ExitCode;

/// Operations needed before any child processes exist.
trait BootSystem {
    /// Read the process ID in the current PID namespace.
    fn process_id(&self) -> u32;

    /// Write one complete line to the inherited console.
    fn write_line(&mut self, line: &str) -> io::Result<()>;

    /// Keep PID 1 alive even if the console was unavailable.
    fn idle(&mut self, announcement: io::Result<()>);
}

/// Wire the boot sequence to the process environment.
fn main() -> ExitCode {
    run(&mut system::Process)
}

/// Announce startup only as PID 1. Other processes should return failure.
fn run(system: &mut impl BootSystem) -> ExitCode {
    if system.process_id() != 1 {
        return ExitCode::FAILURE;
    }
    let announcement = system.write_line("Hello, LittleOS");
    system.idle(announcement);
    ExitCode::SUCCESS
}

#[cfg(test)]
mod tests;
