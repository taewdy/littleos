//! Phone service: owns the modem port and runs the telephony logic (TEL-001,
//! MSG-001). See `docs/architecture/modem.md`.
#![no_std]
#![no_main]
#![forbid(unsafe_code)]

extern crate alloc;

use alloc::collections::{BTreeMap, VecDeque};
use alloc::vec;
use littleos_telephony::Now;
use littleos_telephony::phone::{Action, Phone};
use rt::proto::{DataReply, Fault, PhoneReply, PhoneRequest, Wire};
use rt::{Error, Event, FOREVER, Program, Token, notify};

rt::program!(main, heap = 512 * 1024);

const DATA_LIMIT: u64 = rt::millis(5000);

struct Service {
    phone: Phone,
    /// Bytes the port had no room for yet.
    unsent: VecDeque<u8>,
    callers: BTreeMap<u64, Token>,
    calls: u64,
    connected: bool,
}

fn now() -> Now {
    Now {
        monotonic: rt::monotonic(),
        wall: rt::wall_clock(),
    }
}

fn main() -> ! {
    let mut service = Service {
        phone: Phone::new(now()),
        unsent: VecDeque::new(),
        callers: BTreeMap::new(),
        calls: 0,
        connected: false,
    };
    let mut buffer = vec![0; rt::MAX_MESSAGE];
    // The first wait only collects what the kernel already has for us, so that
    // a later PORT_CHANGED always means a new connection.
    let mut timeout = 0;
    loop {
        match rt::receive(&mut buffer, timeout) {
            Ok(Event::Notified(bits)) => {
                if bits & notify::PORT_CHANGED != 0 {
                    service.disconnect();
                }
            }
            Ok(Event::Call { from, token, body }) => service.serve(from, token, body),
            Err(_) => {}
        }
        service.read();
        service.phone.tick(now());
        service.act();
        timeout = service
            .phone
            .next_deadline()
            .map_or(FOREVER, |at| at.saturating_sub(rt::monotonic()));
    }
}

impl Service {
    fn disconnect(&mut self) {
        self.unsent.clear();
        self.connected = false;
        self.phone.link(false, now());
        self.act();
    }

    fn serve(&mut self, from: Program, token: Token, body: &[u8]) {
        match PhoneRequest::decode(body) {
            Ok(request) => {
                self.calls += 1;
                self.callers.insert(self.calls, token);
                self.phone.request(from, self.calls, request, now());
            }
            Err(fault) => drop(rt::respond(token, &PhoneReply::Fault(fault))),
        }
    }

    /// Takes everything the modem has sent and notices whether it is there.
    fn read(&mut self) {
        let mut bytes = [0; 512];
        loop {
            match rt::port_read(&mut bytes) {
                Ok(count) => {
                    if !self.connected {
                        self.connected = true;
                        self.phone.link(true, now());
                    }
                    self.phone.bytes(&bytes[..count], now());
                    self.act();
                    if count == 0 {
                        return;
                    }
                }
                Err(_) => {
                    if self.connected {
                        self.disconnect();
                    }
                    return;
                }
            }
        }
    }

    fn act(&mut self) {
        while let Some(action) = self.phone.next_action() {
            match action {
                Action::Write(bytes) => {
                    self.unsent.extend(bytes);
                    self.write();
                }
                Action::Data(request) => {
                    let reply = rt::request(Program::Data, &request, DATA_LIMIT)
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
        self.write();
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
