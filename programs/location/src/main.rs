//! Location service: shares the position by SMS with chosen contacts, and only
//! while the person has it turned on (LOC-001).
#![no_std]
#![no_main]
#![forbid(unsafe_code)]

extern crate alloc;

use alloc::collections::BTreeMap;
use alloc::vec;
use alloc::vec::Vec;
use littleos_telephony::Now;
use littleos_telephony::sharing::{Action, Sharer};
use rt::proto::{DataReply, Fault, LocationReply, LocationRequest, PhoneReply, Wire};
use rt::{Event, FOREVER, Program, Token, notify};

rt::program!(main, heap = 256 * 1024);

const CALL_LIMIT: u64 = rt::millis(5000);
/// The phone service saves an SMS before it answers.
const PHONE_LIMIT: u64 = rt::millis(10_000);

struct Service {
    sharer: Sharer,
    callers: BTreeMap<u64, Token>,
    calls: u64,
    buffer: Vec<u8>,
}

fn now() -> Now {
    Now {
        monotonic: rt::monotonic(),
        wall: rt::wall_clock().unwrap_or(rt::proto::UNKNOWN_TIME),
    }
}

fn main() -> ! {
    let mut service = Service {
        sharer: Sharer::new(now()),
        callers: BTreeMap::new(),
        calls: 0,
        buffer: vec![0; rt::MAX_MESSAGE],
    };
    loop {
        // A waiting `Revoke` must be seen before the next action is taken.
        while service.receive(0) {}
        if let Some(action) = service.sharer.next_action() {
            service.act(action);
            continue;
        }
        let timeout = service
            .sharer
            .next_deadline()
            .map_or(FOREVER, |at| at.saturating_sub(rt::monotonic()));
        service.receive(timeout);
        service.sharer.tick(now());
    }
}

impl Service {
    /// False if nothing came in time.
    fn receive(&mut self, timeout: u64) -> bool {
        match rt::receive(&mut self.buffer, timeout) {
            Ok(Event::Notified(bits)) => {
                if bits & (notify::CONTACTS_CHANGED | notify::SHARING_CHANGED) != 0 {
                    self.sharer.data_changed(now());
                }
                if bits & notify::CLOCK_CHANGED != 0 {
                    self.sharer.clock_changed(now());
                }
                if bits & notify::MESSAGES_CHANGED != 0 {
                    self.sharer.phone_changed(now());
                }
            }
            Ok(Event::Call { from, token, body }) => match LocationRequest::decode(body) {
                Ok(request) => {
                    self.calls += 1;
                    self.callers.insert(self.calls, token);
                    self.sharer.request(from, self.calls, request, now());
                }
                Err(fault) => drop(rt::respond(token, &LocationReply::Fault(fault))),
            },
            Err(_) => return false,
        }
        true
    }

    fn act(&mut self, action: Action) {
        match action {
            Action::Data(request) => {
                let reply = rt::request(Program::Data, &request, CALL_LIMIT)
                    .unwrap_or(DataReply::Fault(Fault::Unavailable));
                self.sharer.data_reply(reply, now());
            }
            Action::Phone(request) => {
                let reply = rt::request(Program::Phone, &request, PHONE_LIMIT)
                    .unwrap_or(PhoneReply::Fault(Fault::Unavailable));
                self.sharer.phone_reply(reply, now());
            }
            Action::Reply { token, reply } => {
                if let Some(caller) = self.callers.remove(&token) {
                    // The caller may have given up, which is its business.
                    let _ = rt::respond(caller, &reply);
                }
            }
            // A program that is restarting reads the state anew.
            Action::Notify { program, bits } => drop(rt::notify(program, bits)),
        }
    }
}
