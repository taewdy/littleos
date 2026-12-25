//! Starts the services and restarts any that end, for as long as the phone runs.
#![no_std]
#![no_main]
#![forbid(unsafe_code)]

use rt::{Error, FOREVER, Program};
use supervisor::Service;

rt::program!(main, heap = 4096);

fn main() -> i64 {
    const SERVICES: [Program; 4] = [
        Program::Data,
        Program::Phone,
        Program::Location,
        Program::Ui,
    ];
    let mut states = [Service::new(); SERVICES.len()];
    loop {
        while let Ok(Some(info)) = rt::reap_child() {
            rt::log!("init: {info:?}");
            if let Some(i) = SERVICES.iter().position(|p| *p as u32 == info.program) {
                states[i].ended(rt::monotonic());
            }
        }
        for (program, state) in SERVICES.into_iter().zip(&mut states) {
            if state.due().is_none_or(|at| at > rt::monotonic()) {
                continue;
            }
            match rt::spawn(program) {
                // Busy: it survived a restart of init itself.
                Ok(()) | Err(Error::Busy) => state.started(rt::monotonic()),
                Err(_) => state.ended(rt::monotonic()),
            }
        }
        // Sleep until the next restart is due or a child ends.
        let next = states.iter().filter_map(Service::due).min();
        let timeout = next.map_or(FOREVER, |at| at.saturating_sub(rt::monotonic()));
        let _ = rt::receive(&mut [], timeout);
    }
}
