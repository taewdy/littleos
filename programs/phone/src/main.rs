//! Phone service: owns the modem port and runs the telephony logic (TEL-001,
//! MSG-001). See `docs/architecture/modem.md`.
#![no_std]
#![no_main]
#![forbid(unsafe_code)]

extern crate alloc;

use alloc::collections::{BTreeMap, VecDeque};
use alloc::vec;
use alloc::vec::Vec;
use littleos_telephony::Now;
use littleos_telephony::phone::{Action, Phone};
use rt::proto::{DataReply, Fault, PhoneReply, PhoneRequest, Wire};
use rt::{Error, Event, FOREVER, Program, Token, notify};

rt::program!(main, heap = 512 * 1024);

/// A question to the data service blocks this program, so while there is a call
/// it is cut short. What could not be stored is tried again later.
const DATA_LIMIT: u64 = rt::millis(5000);
const DATA_LIMIT_IN_CALL: u64 = rt::millis(2000);

struct Service {
    phone: Phone,
    /// Bytes the port had no room for yet. At most those of one command, as
    /// `Phone` discards what is left when the command runs out of time.
    unsent: VecDeque<u8>,
    callers: BTreeMap<u64, Token>,
    calls: u64,
    connected: bool,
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
        phone: Phone::new(now()),
        unsent: VecDeque::new(),
        callers: BTreeMap::new(),
        calls: 0,
        connected: false,
        buffer: vec![0; rt::MAX_MESSAGE],
    };
    // This only collects what the kernel already has for us, so that a later
    // PORT_CHANGED always means a new connection.
    service.receive(0);
    loop {
        // Requests and the modem are looked at before every single action, so
        // that Answer, HangUp and Dial wait for one question to the data
        // service at most.
        while service.receive(0) {}
        let more = service.read();
        service.write();
        service.phone.unsent(service.unsent.len());
        service.phone.tick(now());
        if let Some(action) = service.phone.next_action() {
            service.act(action);
        } else if !more {
            let timeout = service
                .phone
                .next_deadline()
                .map_or(FOREVER, |at| at.saturating_sub(rt::monotonic()));
            service.receive(timeout);
        }
    }
}

impl Service {
    /// False if nothing came in time.
    fn receive(&mut self, timeout: u64) -> bool {
        match rt::receive(&mut self.buffer, timeout) {
            Ok(Event::Notified(bits)) => {
                if bits & notify::PORT_CHANGED != 0 {
                    self.disconnect();
                }
                if bits & notify::HEALTH_CHANGED != 0 {
                    self.phone.data_recovered(now());
                }
            }
            Ok(Event::Call { from, token, body }) => match PhoneRequest::decode(body) {
                Ok(request) => {
                    self.calls += 1;
                    self.callers.insert(self.calls, token);
                    self.phone.request(from, self.calls, request, now());
                }
                Err(fault) => drop(rt::respond(token, &PhoneReply::Fault(fault))),
            },
            Err(_) => return false,
        }
        true
    }

    fn disconnect(&mut self) {
        self.unsent.clear();
        self.connected = false;
        self.phone.link(false, now());
    }

    /// Takes some of what the modem has sent, and notices whether it is there.
    /// True if there may be more.
    fn read(&mut self) -> bool {
        let mut bytes = [0; 512];
        match rt::port_read(&mut bytes) {
            Ok(count) => {
                if !self.connected {
                    self.connected = true;
                    self.phone.link(true, now());
                }
                self.phone.bytes(&bytes[..count], now());
                count > 0
            }
            Err(_) => {
                if self.connected {
                    self.disconnect();
                }
                false
            }
        }
    }

    fn act(&mut self, action: Action) {
        match action {
            Action::Write(bytes) => {
                self.unsent.extend(bytes);
                self.write();
            }
            Action::Discard => self.unsent.clear(),
            Action::Data(request) => {
                let limit = if self.phone.in_call() {
                    DATA_LIMIT_IN_CALL
                } else {
                    DATA_LIMIT
                };
                let reply = rt::request(Program::Data, &request, limit)
                    .unwrap_or(DataReply::Fault(Fault::Unavailable));
                self.phone.data_reply(reply, now());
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

    /// Sends what fits. PORT_WRITABLE brings us back for the rest.
    fn write(&mut self) {
        while !self.unsent.is_empty() {
            match rt::port_write(self.unsent.as_slices().0) {
                Ok(0) | Err(Error::TimedOut | Error::Busy) => return,
                Ok(count) => drop(self.unsent.drain(..count)),
                Err(_) => {
                    // Disconnected. `read` will see it too.
                    self.unsent.clear();
                    return;
                }
            }
        }
    }
}
