//! Temporary fixtures for reviewing the init call sequence.
use crate::BootSystem;
use std::hash::{BuildHasher, RandomState};
use std::io;

/// Stand-in for the kernel-provided process and console.
pub(super) struct Process;

impl BootSystem for Process {
    fn process_id(&self) -> u32 {
        1 // STUB: read the actual process ID.
    }

    fn write_line(&mut self, _line: &str) -> io::Result<()> {
        // STUB: simulate a successful write or a disconnected console.
        if stub_failure() {
            Err(io::ErrorKind::BrokenPipe.into())
        } else {
            Ok(())
        }
    }

    fn idle(&mut self, _announcement: io::Result<()>) {
        // STUB: return immediately instead of parking PID 1 indefinitely.
    }
}

/// STUB: allow deterministic previews at rates 0 and 1 without a dependency.
fn stub_failure() -> bool {
    let rate = std::env::var("STUB_FAIL_RATE")
        .ok()
        .and_then(|value| value.parse::<f64>().ok())
        .unwrap_or(0.05);
    let sample = RandomState::new().hash_one(()) >> 11;
    (sample as f64) < rate * ((1_u64 << 53) as f64)
}
