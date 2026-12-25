//! AT command engine: bounded line parsing and one command in flight.
//! Tolerates any chunking, garbage, echo and interleaved unsolicited lines.
use alloc::string::String;
use alloc::vec::Vec;

const MAX_LINE: usize = 512;
const MAX_LINES: usize = 16;
const CTRL_Z: u8 = 0x1A;
pub const SECOND: u64 = 1_000_000_000;
/// Limit for the answer that follows a payload.
const PAYLOAD_LIMIT: u64 = 60 * SECOND;

pub struct Command {
    pub text: String,
    /// Prefix of its information lines, such as `+CSQ`. Empty if none.
    pub prefix: &'static str,
    /// An `OK` without such a line is a late answer to something else.
    pub needs_line: bool,
    /// `NO CARRIER`, `BUSY`, `NO ANSWER` and `NO DIALTONE` answer this command.
    pub is_call: bool,
    /// Sent after the `> ` prompt, followed by Ctrl-Z.
    pub payload: Option<String>,
    pub limit: u64,
}

impl Command {
    pub fn new(text: impl Into<String>) -> Self {
        Command {
            text: text.into(),
            prefix: "",
            needs_line: false,
            is_call: false,
            payload: None,
            limit: 5 * SECOND,
        }
    }

    /// Expects at least one information line.
    pub fn query(text: impl Into<String>, prefix: &'static str) -> Self {
        Command {
            prefix,
            needs_line: true,
            ..Self::new(text)
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    Ok,
    NoCarrier,
    Busy,
    NoAnswer,
    /// With the `+CME ERROR` or `+CMS ERROR` number if there was one.
    Refused(Option<u16>),
    /// Unknown result: the modem may or may not have acted.
    TimedOut,
}

#[derive(Clone, PartialEq, Eq)]
pub enum Event {
    /// Bytes to send now.
    Write(Vec<u8>),
    /// The command in flight ended. Lines have their prefix removed.
    Done(Outcome, Vec<String>),
    Ring,
    /// Caller of the ringing call, empty if withheld.
    Caller(String),
    /// A second call is waiting.
    Waiting(String),
    CallEnded(Outcome),
    Registration(u8),
    SimReady,
    /// PDU and its announced length. An empty PDU means it was lost.
    Message(String, usize),
    /// An answer nobody was waiting for.
    Stray,
}

#[derive(Default)]
pub struct Engine {
    line: Vec<u8>,
    discarding: bool,
    /// Announced length, once a `+CMT` or `+CDS` header has been seen.
    header: Option<usize>,
    flight: Option<Flight>,
}

struct Flight {
    command: Command,
    lines: Vec<String>,
    deadline: u64,
}

impl Engine {
    pub fn is_idle(&self) -> bool {
        self.flight.is_none()
    }

    pub fn deadline(&self) -> Option<u64> {
        self.flight.as_ref().map(|f| f.deadline)
    }

    /// Returns the bytes to send. Any command in flight is forgotten.
    pub fn start(&mut self, command: Command, now: u64) -> Vec<u8> {
        let mut bytes = command.text.clone().into_bytes();
        bytes.push(b'\r');
        self.flight = Some(Flight {
            deadline: now.saturating_add(command.limit),
            command,
            lines: Vec::new(),
        });
        bytes
    }

    /// Shortens the wait for the command in flight.
    pub fn hurry(&mut self, deadline: u64) {
        if let Some(flight) = &mut self.flight {
            flight.deadline = flight.deadline.min(deadline);
        }
    }

    /// True once, when the command in flight has run out of time.
    pub fn expire(&mut self, now: u64) -> bool {
        self.flight.take_if(|f| now >= f.deadline).is_some()
    }

    pub fn feed(&mut self, byte: u8, now: u64, events: &mut Vec<Event>) {
        match byte {
            b'\r' | b'\n' => {
                let line = core::mem::take(&mut self.line);
                if core::mem::take(&mut self.discarding) {
                    return;
                }
                if let Ok(line) = String::from_utf8(line)
                    && !line.is_empty()
                {
                    self.take_line(&line, events);
                }
            }
            0x20..=0x7E if self.line.len() < MAX_LINE => {
                self.line.push(byte);
                if self.line == b"> " {
                    self.line.clear();
                    self.discarding = false;
                    self.prompt(now, events);
                }
            }
            _ => self.discarding = true,
        }
    }

    fn prompt(&mut self, now: u64, events: &mut Vec<Event>) {
        if let Some(flight) = &mut self.flight
            && let Some(payload) = flight.command.payload.take()
        {
            let mut bytes = payload.into_bytes();
            bytes.push(CTRL_Z);
            flight.deadline = now.saturating_add(PAYLOAD_LIMIT);
            events.push(Event::Write(bytes));
        }
    }

    fn take_line(&mut self, line: &str, events: &mut Vec<Event>) {
        if let Some(length) = self.header.take() {
            if line.bytes().all(|b| b.is_ascii_hexdigit()) {
                return events.push(Event::Message(line.into(), length));
            }
            events.push(Event::Message(String::new(), length));
        }
        if line.starts_with("AT") {
            return;
        }
        let (name, rest) = match line.split_once(':') {
            Some((name, rest)) => (name, rest.trim_start()),
            None => (line, ""),
        };
        let code = || rest.trim().parse().ok();
        let outcome = match name {
            "OK" => Outcome::Ok,
            "ERROR" => Outcome::Refused(None),
            "+CME ERROR" | "+CMS ERROR" => Outcome::Refused(code()),
            "NO CARRIER" => Outcome::NoCarrier,
            "BUSY" => Outcome::Busy,
            "NO ANSWER" => Outcome::NoAnswer,
            "NO DIALTONE" => Outcome::Refused(None),
            _ => return self.information(name, rest, events),
        };
        let about_call = matches!(name, "NO CARRIER" | "BUSY" | "NO ANSWER" | "NO DIALTONE");
        let answers = |f: &mut Flight| match outcome {
            Outcome::Ok => !(f.command.needs_line && f.lines.is_empty()),
            _ => f.command.is_call || !about_call,
        };
        events.push(match self.flight.take_if(answers) {
            Some(flight) => Event::Done(outcome, flight.lines),
            None if about_call => Event::CallEnded(outcome),
            None => Event::Stray,
        });
    }

    fn information(&mut self, name: &str, rest: &str, events: &mut Vec<Event>) {
        let fields = fields(rest);
        let field = |i: usize| fields.get(i).copied().unwrap_or("");
        let is_registration_event = name == "+CREG" && fields.len() == 1;
        if !is_registration_event
            && let Some(flight) = &mut self.flight
            && flight.command.prefix == name
        {
            if flight.lines.len() < MAX_LINES {
                flight.lines.push(rest.into());
            }
            return;
        }
        events.push(match name {
            "RING" => Event::Ring,
            "+CLIP" => Event::Caller(field(0).into()),
            "+CCWA" => Event::Waiting(field(0).into()),
            "+CMT" | "+CDS" => {
                // A length that cannot be read never matches the PDU.
                let length = fields.last().and_then(|f| f.parse().ok());
                self.header = Some(length.unwrap_or(usize::MAX));
                return;
            }
            "+CREG" if is_registration_event => match field(0).parse() {
                Ok(status) => Event::Registration(status),
                Err(_) => return,
            },
            "+CPIN" if rest == "READY" => Event::SimReady,
            _ => Event::Stray,
        });
    }

    /// Forgets everything, for a modem that went away.
    pub fn reset(&mut self) {
        *self = Self::default();
    }
}

/// Splits on commas outside quotes and removes the quotes.
pub fn fields(text: &str) -> Vec<&str> {
    let mut quoted = false;
    text.split(|c| {
        quoted ^= c == '"';
        c == ',' && !quoted
    })
    .map(|f| f.trim().trim_matches('"'))
    .collect()
}
