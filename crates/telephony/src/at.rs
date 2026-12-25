//! AT command engine: bounded line parsing and one command in flight.
//! Tolerates any chunking, garbage, echo and interleaved unsolicited lines.
use alloc::string::String;
use alloc::vec::Vec;

const MAX_LINE: usize = 512;
const MAX_LINES: usize = 16;
const CTRL_Z: u8 = 0x1A;
pub const SECOND: u64 = 1_000_000_000;
const ESCAPE: u8 = 0x1B;
/// Limit for the answer that follows a payload.
const PAYLOAD_LIMIT: u64 = 60 * SECOND;
/// After that, an answer that is still late is recognised for this long.
const LATE_LIMIT: u64 = 120 * SECOND;
/// How long the modem may take to answer a command that a surplus prompt may
/// have swallowed.
const SURPLUS_LIMIT: u64 = SECOND;
/// Prefix for an information line that is nothing but digits.
pub const DIGITS: &str = "digits";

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
    /// Given up before the modem had all of it, so nothing was done.
    Cancelled,
}

#[derive(Clone, PartialEq, Eq)]
pub enum Event {
    /// Bytes to send now.
    Write(Vec<u8>),
    /// The command in flight ended. Lines have their prefix removed.
    Done(Outcome, Vec<String>),
    /// As `Done`, for a payload that was given up while its answer was open.
    Late(Outcome, Vec<String>),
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
    /// An SMS that was given up although its prompt or answer may still come.
    /// Until then another SMS could be taken for it, so none may start.
    overdue: Option<Flight>,
    /// The next plain result belongs to a prompt that was not wanted.
    refusing_prompt: bool,
}

struct Flight {
    command: Command,
    lines: Vec<String>,
    deadline: u64,
    /// Limit for the answer, once the payload was handed over.
    submitted: Option<u64>,
    cancelled: bool,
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
        self.refusing_prompt = false;
        let mut bytes = command.text.clone().into_bytes();
        bytes.push(b'\r');
        self.flight = Some(Flight {
            deadline: now.saturating_add(command.limit),
            command,
            lines: Vec::new(),
            submitted: None,
            cancelled: false,
        });
        bytes
    }

    /// Shortens the wait for the command in flight.
    pub fn hurry(&mut self, deadline: u64) {
        if let Some(flight) = &mut self.flight {
            flight.deadline = flight.deadline.min(deadline);
        }
    }

    /// Gives up the command in flight if its payload has not been sent. The
    /// prompt will be refused. False if it is too late or there is no payload.
    pub fn cancel(&mut self) -> bool {
        let Some(flight) = &mut self.flight else {
            return false;
        };
        flight.cancelled |= flight.command.payload.take().is_some();
        flight.cancelled
    }

    /// The payload was handed over and has no answer yet. Holds its limit.
    pub fn submitted(&self) -> Option<u64> {
        let flight = self.flight.as_ref().filter(|f| !f.cancelled)?;
        flight.submitted
    }

    /// When the SMS that was given up is forgotten.
    pub fn overdue(&self) -> Option<u64> {
        self.overdue.as_ref().map(|f| f.deadline)
    }

    pub fn is_due(&self, now: u64) -> bool {
        self.deadline().is_some_and(|at| now >= at)
    }

    /// Ends the command in flight without an answer. `unsent` tells that the
    /// modem did not get all of it and never will.
    pub fn give_up(&mut self, now: u64, unsent: bool) -> Outcome {
        let Some(mut flight) = self.flight.take() else {
            return Outcome::TimedOut;
        };
        if unsent {
            return Outcome::Cancelled;
        }
        let outcome = if flight.cancelled {
            Outcome::Cancelled
        } else {
            Outcome::TimedOut
        };
        let awaits_prompt = flight.submitted.is_none()
            && (flight.cancelled || flight.command.payload.take().is_some());
        flight.cancelled |= awaits_prompt;
        if awaits_prompt || flight.submitted.is_some() && !flight.cancelled {
            flight.deadline = now.saturating_add(LATE_LIMIT);
            self.overdue = Some(flight);
        }
        outcome
    }

    /// True once, when the SMS that was given up is forgotten.
    pub fn expire_overdue(&mut self, now: u64) -> bool {
        self.overdue.take_if(|f| now >= f.deadline).is_some()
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
        let surplus = self.overdue.take_if(|f| f.cancelled).is_some();
        if !surplus && let Some(flight) = &mut self.flight {
            if let Some(payload) = flight.command.payload.take() {
                let mut bytes = payload.into_bytes();
                bytes.push(CTRL_Z);
                let limit = now.saturating_add(PAYLOAD_LIMIT);
                flight.deadline = limit;
                flight.submitted = Some(limit);
                return events.push(Event::Write(bytes));
            }
            if flight.cancelled {
                // Any answer to the escape will do.
                flight.command.needs_line = false;
                flight.submitted = Some(flight.deadline);
                return events.push(Event::Write([ESCAPE].into()));
            }
        }
        events.push(Event::Write([ESCAPE].into()));
        if self.flight.is_some() {
            // The modem was in the prompt when it got this command, or it has
            // answered already. Find out soon.
            self.refusing_prompt = true;
            self.hurry(now.saturating_add(SURPLUS_LIMIT));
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
        let idle = self.flight.is_none();
        let late = self.overdue.take_if(|f| match name {
            "+CMS ERROR" => true,
            "ERROR" => idle,
            "OK" => !f.lines.is_empty(),
            _ => false,
        });
        if let Some(late) = late {
            return events.push(if late.cancelled {
                Event::Stray
            } else {
                Event::Late(outcome, late.lines)
            });
        }
        if !about_call && core::mem::take(&mut self.refusing_prompt) {
            return events.push(Event::Stray);
        }
        let answers = |f: &mut Flight| match outcome {
            Outcome::Ok => !(f.command.needs_line && f.lines.is_empty()),
            _ => f.command.is_call || !about_call,
        };
        events.push(match self.flight.take_if(answers) {
            Some(flight) if flight.cancelled => Event::Done(Outcome::Cancelled, flight.lines),
            Some(flight) => Event::Done(outcome, flight.lines),
            None if about_call => Event::CallEnded(outcome),
            None => Event::Stray,
        });
    }

    fn information(&mut self, name: &str, rest: &str, events: &mut Vec<Event>) {
        if let Some(flight) = &mut self.flight
            && flight.command.prefix == DIGITS
            && name.len() <= 15
            && name.bytes().all(|b| b.is_ascii_digit())
        {
            return flight.lines.push(name.into());
        }
        if name == "+CMGS"
            && let Some(overdue) = self.overdue.as_mut().filter(|f| !f.cancelled)
        {
            overdue.lines.clear();
            return overdue.lines.push(rest.into());
        }
        let fields = fields(rest);
        let field = |i: usize| fields.get(i).copied().unwrap_or("");
        let is_registration_event = name == "+CREG" && fields.len() == 1;
        if !is_registration_event
            && let Some(flight) = &mut self.flight
            && flight.command.prefix == name
            // Before its payload was handed over it has no answer.
            && flight.command.payload.is_none()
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
