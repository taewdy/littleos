//! Interface program: owns the screen and input, and carries requests between
//! `littleos_ui::App` and the services (UI-001). See
//! `docs/architecture/interface.md`.
#![no_std]
#![no_main]
#![forbid(unsafe_code)]

extern crate alloc;

use alloc::vec;
use alloc::vec::Vec;
use littleos_ui::{App, Outgoing, Reply, Request, Unreachable};
use rt::proto::Wire;
use rt::{Display, Event, FOREVER, InputEvent, Program};

// Glyph cache, lists of at most 500 contacts and the largest screens.
rt::program!(main, heap = 4 * 1024 * 1024);

/// No screen, so nothing to do. A crash loop would only waste power.
fn idle() -> ! {
    let mut buffer = [0; 64];
    loop {
        let _ = rt::receive(&mut buffer, FOREVER);
    }
}

fn main() -> ! {
    let Ok(display) = rt::display() else {
        idle();
    };
    let app = App::new(display.info.width, display.info.height);
    let mut phone = Phone { app, display };
    // Requests for all state are already waiting in a new `App`.
    let mut buffer = vec![0; rt::MAX_MESSAGE];
    loop {
        phone.work();
        let timeout = phone
            .app
            .deadline()
            .map_or(FOREVER, |at| at.saturating_sub(rt::monotonic()));
        phone.listen(&mut buffer, timeout);
    }
}

struct Phone {
    app: App,
    display: Display,
}

impl Phone {
    /// Waits for notifications. Input itself is read in `work`.
    fn listen(&mut self, buffer: &mut [u8], timeout: u64) {
        match rt::receive(buffer, timeout) {
            Ok(Event::Notified(bits)) => {
                self.tell_time();
                self.app.notified(bits);
            }
            // Nobody may call the interface, but never leave a caller waiting.
            Ok(Event::Call { token, .. }) => drop(rt::reply(token, &[])),
            Err(_) => {}
        }
    }

    fn tell_time(&mut self) {
        let wall = rt::wall_clock().unwrap_or(rt::proto::UNKNOWN_TIME);
        self.app.advance(rt::monotonic(), wall);
    }

    /// Handles input and carries requests, one at a time, until none is left.
    fn work(&mut self) {
        loop {
            self.tell_time();
            self.read_input();
            // Before the call, so that the screen says what it is waiting for.
            self.draw();
            let Some(request) = self.app.next_request() else {
                return;
            };
            let ticket = request.ticket;
            let reply = carry(&request);
            self.tell_time();
            self.app.reply(ticket, reply);
        }
    }

    /// Reads everything before handling any of it: a release that is waiting
    /// must be known before a key counts as held.
    fn read_input(&mut self) {
        let mut events = Vec::new();
        let mut some = [InputEvent::default(); 32];
        // Bounded, so that a stuck device cannot keep requests waiting.
        for _ in 0..16 {
            match rt::input_read(&mut some) {
                Ok(count) if count > 0 => events.extend_from_slice(&some[..count]),
                _ => break,
            }
        }
        self.app.input(&events);
    }

    fn draw(&mut self) {
        let stride = self.display.info.stride as usize / 4;
        for r in self.app.render(self.display.pixels, stride) {
            let [x, y, w, h] = [r.x, r.y, r.w, r.h].map(|v| v.max(0) as u32);
            if self.display.flush(x, y, w, h).is_err() {
                // Not shown, so draw it all again next time something changes.
                self.app.invalidate();
                return;
            }
        }
    }
}

/// Any failure to get an understandable answer is the same to the user.
fn ask<Q: Wire, R: Wire>(to: Program, request: &Q, timeout: u64) -> Result<R, Unreachable> {
    rt::request(to, request, timeout).map_err(|_| Unreachable)
}

fn carry(out: &Outgoing) -> Result<Reply, Unreachable> {
    match &out.request {
        Request::Data(r) => ask(Program::Data, r, out.timeout).map(Reply::Data),
        Request::Phone(r) => ask(Program::Phone, r, out.timeout).map(Reply::Phone),
        Request::Location(r) => ask(Program::Location, r, out.timeout).map(Reply::Location),
    }
}
