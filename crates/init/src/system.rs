//! Process and console operations for the single-process boot experiment.
use crate::BootSystem;
use std::io::{self, Write};

pub(super) struct Process;

impl BootSystem for Process {
    fn process_id(&self) -> u32 {
        std::process::id()
    }

    fn write_line(&mut self, line: &str) -> io::Result<()> {
        writeln!(io::stdout().lock(), "{line}")
    }

    fn idle(&mut self, _announcement: io::Result<()>) {
        // There is no fallback console yet. PID 1 must survive a failed write
        // and park again after spurious wakeups. No children need reaping.
        loop {
            std::thread::park();
        }
    }
}
