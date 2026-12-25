//! The phone service: calls, SMS and modem state.
//!
//! Drive it like this. After any input, take and carry out every action in
//! order, then wait until `next_deadline` and call `tick`.
//!
//! - `Action::Data` asks the data service. Give its answer to `data_reply`
//!   before anything else is sent there; only one is outstanding. If the call
//!   itself fails, answer `DataReply::Fault(Fault::Unavailable)`.
//! - `Action::Write` must be written whole and in order. Drop what is left when
//!   the port disconnects.
//! - `Action::Reply` answers the request that was given the same token.
mod calls;
mod messages;

use crate::Now;
use crate::at::{Command, Engine, Event, Outcome, SECOND, fields};
use alloc::collections::VecDeque;
use alloc::string::String;
use alloc::vec::Vec;
use calls::Calls;
use core::fmt;
use littleos_abi::manifest::Program;
use littleos_abi::notify;
use littleos_proto::{
    DataReply, DataRequest, Fault, Fix, Network, PhoneReply, PhoneRequest, Registration,
};
use messages::Messages;

const PROBE_LIMIT: u64 = SECOND;
const PROBES_BEFORE_NO_MODEM: u32 = 5;
const SETTLE: u64 = SECOND / 5;
const RESTART_AFTER: u64 = 10 * SECOND;
const SIGNAL_EVERY: u64 = 10 * SECOND;
/// Repeats settings and queries whose loss would otherwise go unnoticed.
const REFRESH_EVERY: u64 = 60 * SECOND;
/// Short, because the location service cannot take a `Revoke` while it waits.
const POSITION_LIMIT: u64 = 3 * SECOND;
const MAX_POSITIONS: usize = 4;
const SMS_ROUTING: &str = "AT+CNMI=2,2,0,1,0";

#[derive(Clone, PartialEq, Eq)]
pub enum Action {
    Write(Vec<u8>),
    Data(DataRequest),
    Reply { token: u64, reply: PhoneReply },
    Notify { program: Program, bits: u64 },
}

/// Names the action only: numbers, texts and positions must not reach a log.
impl fmt::Debug for Action {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str(match self {
            Action::Write(_) => "Write",
            Action::Data(_) => "Data",
            Action::Reply { .. } => "Reply",
            Action::Notify { .. } => "Notify",
        })
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Session {
    Down,
    Probing { next: u64 },
    Settling { until: u64 },
    Starting(usize),
    Ready,
}

/// What the command in flight is for. `u32` is the call it concerns.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Purpose {
    Probe,
    Start(Step),
    Signal,
    Registration,
    Routing,
    ListCalls(u32),
    Dial(u32),
    Answer(u32),
    HangUp,
    RejectSecond,
    Tone,
    Acknowledge,
    SendPart,
    Position,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Step {
    Optional(&'static str),
    Sim,
    /// SMS cannot work without it.
    Sms(&'static str),
    Registration,
    Calls,
}

const STEPS: [Step; 11] = [
    Step::Optional("ATE0"),
    Step::Optional("AT+CMEE=1"),
    Step::Sim,
    Step::Sms("AT+CMGF=0"),
    Step::Sms("AT+CSMS=1"),
    Step::Sms(SMS_ROUTING),
    Step::Optional("AT+CLIP=1"),
    Step::Optional("AT+CCWA=1"),
    Step::Optional("AT+CREG=1"),
    Step::Registration,
    Step::Calls,
];

pub struct Phone {
    now: Now,
    actions: VecDeque<Action>,
    engine: Engine,
    session: Session,
    doing: Option<Purpose>,
    unanswered_probes: u32,
    /// False until a probe is answered.
    modem: bool,
    sim: bool,
    /// The SMS part of the start sequence succeeded.
    sms_ready: bool,
    /// Last `+CREG` status.
    status: Option<u8>,
    rssi: Option<u8>,
    network: Network,
    restart_at: Option<u64>,
    signal_at: u64,
    refresh_at: u64,
    registration_due: bool,
    routing_at: Option<u64>,
    /// Reply token and time limit.
    positions: VecDeque<(u64, u64)>,
    calls: Calls,
    messages: Messages,
}

impl Phone {
    pub fn new(now: Now) -> Self {
        let mut phone = Phone {
            now,
            actions: VecDeque::new(),
            engine: Engine::default(),
            session: Session::Down,
            doing: None,
            unanswered_probes: 0,
            modem: false,
            sim: true,
            sms_ready: false,
            status: None,
            rssi: None,
            network: Network {
                registration: Registration::NoModem,
                bars: 0,
            },
            restart_at: None,
            signal_at: 0,
            refresh_at: 0,
            registration_due: false,
            routing_at: None,
            positions: VecDeque::new(),
            calls: Calls::default(),
            messages: Messages::default(),
        };
        phone.recover_messages();
        phone.settle();
        phone
    }

    pub fn next_action(&mut self) -> Option<Action> {
        self.actions.pop_front()
    }

    /// Tells whether the modem port is connected. Call once at the start and on
    /// every `PORT_CHANGED`. A disconnection that was missed still needs a
    /// `false` before the next `true`.
    pub fn link(&mut self, connected: bool, now: Now) {
        self.now = now;
        if !connected {
            self.lose_modem();
        } else if self.session == Session::Down {
            self.probe();
        }
        self.settle();
    }

    pub fn bytes(&mut self, bytes: &[u8], now: Now) {
        self.now = now;
        if self.session == Session::Down {
            return;
        }
        let mut events = Vec::new();
        for byte in bytes {
            self.engine.feed(*byte, now.monotonic, &mut events);
            for event in events.drain(..) {
                self.on_event(event);
                self.settle();
            }
        }
    }

    pub fn request(&mut self, sender: Program, token: u64, request: PhoneRequest, now: Now) {
        self.now = now;
        let outcome = if request.permits(sender) {
            self.on_request(token, request)
        } else {
            Err(Fault::Denied)
        };
        match outcome {
            Ok(Some(reply)) => self.reply(token, reply),
            Ok(None) => {}
            Err(fault) => self.reply(token, PhoneReply::Fault(fault)),
        }
        self.settle();
    }

    pub fn data_reply(&mut self, reply: DataReply, now: Now) {
        self.now = now;
        self.on_data(reply);
        self.settle();
    }

    pub fn tick(&mut self, now: Now) {
        self.now = now;
        let time = now.monotonic;
        if self.engine.expire(time)
            && let Some(purpose) = self.doing.take()
        {
            self.on_done(purpose, Outcome::TimedOut, Vec::new());
            self.probe();
        }
        while self
            .positions
            .front()
            .is_some_and(|(_, limit)| *limit <= time)
        {
            self.answer_position(PhoneReply::Fault(Fault::Unavailable));
        }
        self.tick_calls();
        self.tick_messages();
        self.settle();
    }

    /// When `tick` must next be called, in monotonic nanoseconds.
    pub fn next_deadline(&self) -> Option<u64> {
        let position = self.positions.front().map(|(_, limit)| *limit);
        // Work that waits for the command in flight starts when that ends.
        let modem = if self.engine.is_idle() {
            match self.session {
                Session::Down | Session::Starting(_) => None,
                Session::Probing { next } => Some(next),
                Session::Settling { until } => Some(until),
                Session::Ready => [
                    self.restart_at,
                    self.routing_at,
                    Some(self.signal_at),
                    Some(self.refresh_at),
                    self.calls.poll_at,
                ]
                .into_iter()
                .flatten()
                .min(),
            }
        } else {
            self.engine.deadline()
        };
        [
            position,
            modem,
            self.calls_deadline(),
            self.messages_deadline(),
        ]
        .into_iter()
        .flatten()
        .min()
    }

    fn on_request(
        &mut self,
        token: u64,
        request: PhoneRequest,
    ) -> Result<Option<PhoneReply>, Fault> {
        match request {
            PhoneRequest::Status => {
                return Ok(Some(PhoneReply::Status {
                    call: self.calls.state(),
                    network: self.network,
                }));
            }
            PhoneRequest::Dial { number } => self.dial(number)?,
            PhoneRequest::Answer => self.answer()?,
            PhoneRequest::HangUp => self.hang_up()?,
            PhoneRequest::DismissEnded => self.dismiss_ended()?,
            PhoneRequest::Tone { digit } => self.tone(digit)?,
            PhoneRequest::SendSms { number, text } => {
                self.send_sms(token, number, text)?;
                return Ok(None);
            }
            PhoneRequest::RetrySms { id } => {
                self.retry_sms(token, id)?;
                return Ok(None);
            }
            // Until the queue can be cancelled.
            PhoneRequest::CancelQueued => return Err(Fault::Unavailable),
            PhoneRequest::Position => {
                if self.session == Session::Down {
                    return Err(Fault::Unavailable);
                }
                if self.positions.len() == MAX_POSITIONS {
                    return Err(Fault::Full);
                }
                let limit = self.now.monotonic.saturating_add(POSITION_LIMIT);
                self.positions.push_back((token, limit));
                return Ok(None);
            }
        }
        Ok(Some(PhoneReply::Done))
    }

    fn reply(&mut self, token: u64, reply: PhoneReply) {
        self.actions.push_back(Action::Reply { token, reply });
    }

    fn notify(&mut self, program: Program, bits: u64) {
        let same = |a: &Action| matches!(a, Action::Notify { program: p, bits: b } if *p == program && *b == bits);
        if !self.actions.iter().any(same) {
            self.actions.push_back(Action::Notify { program, bits });
        }
    }

    fn answer_position(&mut self, reply: PhoneReply) {
        if let Some((token, _)) = self.positions.pop_front() {
            self.reply(token, reply);
        }
    }

    /// Starts whatever can start now and reports what changed.
    fn settle(&mut self) {
        self.start_data();
        self.update_network();
        while self.engine.is_idle() {
            let Some((purpose, command)) = self.next_command() else {
                break;
            };
            let bytes = self.engine.start(command, self.now.monotonic);
            self.doing = Some(purpose);
            self.actions.push_back(Action::Write(bytes));
        }
        self.update_blocked();
    }

    fn probe(&mut self) {
        self.session = Session::Probing {
            next: self.now.monotonic,
        };
    }

    fn lose_modem(&mut self) {
        self.session = Session::Down;
        self.engine.reset();
        self.modem = false;
        self.unanswered_probes = 0;
        self.sms_ready = false;
        self.sim = true;
        self.status = None;
        self.rssi = None;
        self.registration_due = false;
        while !self.positions.is_empty() {
            self.answer_position(PhoneReply::Fault(Fault::Unavailable));
        }
        if self.doing.take() == Some(Purpose::SendPart) {
            self.part_done(Outcome::TimedOut, &[]);
        }
        self.calls_lost();
        self.acknowledgements_lost();
    }

    /// Changes session state on the way when nothing needs sending for it.
    fn next_command(&mut self) -> Option<(Purpose, Command)> {
        let time = self.now.monotonic;
        match self.session {
            Session::Down => return None,
            Session::Probing { next } => {
                // The escape abandons a PDU a previous session left half entered.
                let mut probe = Command::query("\u{1B}AT+CSQ", "+CSQ");
                probe.limit = PROBE_LIMIT;
                return (time >= next).then_some((Purpose::Probe, probe));
            }
            Session::Settling { until } if time < until => return None,
            Session::Settling { .. } => {
                self.session = Session::Starting(0);
                self.sms_ready = true;
            }
            Session::Starting(_) | Session::Ready => {}
        }
        // Calls come first, even before the start sequence has finished.
        if let Some(command) = self.next_call_command() {
            return Some(command);
        }
        if self.session == Session::Ready && self.restart_at.take_if(|at| time >= *at).is_some() {
            self.session = Session::Starting(0);
            self.sms_ready = true;
        }
        if let Session::Starting(at) = self.session {
            let Some(step) = STEPS.get(at) else {
                self.start_finished();
                return self.next_command();
            };
            let command = match step {
                Step::Optional(text) | Step::Sms(text) => Command::new(*text),
                Step::Sim => Command::query("AT+CPIN?", "+CPIN"),
                Step::Registration => Command::query("AT+CREG?", "+CREG"),
                Step::Calls => return Some(self.list_calls()),
            };
            return Some((Purpose::Start(*step), command));
        }
        if let Some(command) = self.next_acknowledgement() {
            return Some(command);
        }
        if self.calls.poll_at.is_some_and(|at| time >= at) {
            return Some(self.list_calls());
        }
        if !self.positions.is_empty() {
            return Some((Purpose::Position, Command::query("AT+LGNSS?", "+LGNSS")));
        }
        if let Some(command) = self.next_message_command() {
            return Some(command);
        }
        if time >= self.refresh_at {
            self.refresh_at = time.saturating_add(REFRESH_EVERY);
            self.registration_due = true;
            self.routing_at.get_or_insert(time);
        }
        if self.routing_at.take_if(|at| time >= *at).is_some() {
            return Some((Purpose::Routing, Command::new(SMS_ROUTING)));
        }
        if core::mem::take(&mut self.registration_due) {
            return Some((Purpose::Registration, Command::query("AT+CREG?", "+CREG")));
        }
        if time >= self.signal_at {
            self.signal_at = time.saturating_add(SIGNAL_EVERY);
            return Some((Purpose::Signal, Command::query("AT+CSQ", "+CSQ")));
        }
        None
    }

    fn start_finished(&mut self) {
        let time = self.now.monotonic;
        self.session = Session::Ready;
        self.refresh_at = time.saturating_add(REFRESH_EVERY);
        self.signal_at = time;
        self.routing_at = None;
        let incomplete = !self.sim || !self.sms_ready;
        self.restart_at = incomplete.then(|| time.saturating_add(RESTART_AFTER));
    }

    fn on_event(&mut self, event: Event) {
        match event {
            Event::Write(bytes) => self.actions.push_back(Action::Write(bytes)),
            Event::Done(outcome, lines) => {
                if let Some(purpose) = self.doing.take() {
                    self.on_done(purpose, outcome, lines);
                }
            }
            Event::Stray => {
                if let Session::Settling { until } = &mut self.session {
                    *until = self.now.monotonic.saturating_add(SETTLE);
                }
            }
            Event::Registration(status) => {
                self.set_status(status);
                self.signal_at = self.now.monotonic;
            }
            Event::SimReady => {
                if !self.sim {
                    self.restart_at = Some(self.now.monotonic);
                }
            }
            Event::Ring => self.ringing(None),
            Event::Caller(number) => self.ringing(Some(&number)),
            Event::Waiting(number) => self.second_call(Some(&number)),
            Event::CallEnded(outcome) => self.call_ended(outcome),
            Event::Message(pdu, length) => self.received(&pdu, length),
        }
    }

    /// A time-out is followed by a new start sequence.
    fn on_done(&mut self, purpose: Purpose, outcome: Outcome, lines: Vec<String>) {
        let ok = outcome == Outcome::Ok;
        let line = lines.first().map_or("", |l| l.as_str());
        match purpose {
            Purpose::Probe if ok => {
                self.modem = true;
                self.unanswered_probes = 0;
                self.set_signal(line);
                self.session = Session::Settling {
                    until: self.now.monotonic.saturating_add(SETTLE),
                };
            }
            Purpose::Probe => {
                self.unanswered_probes = self.unanswered_probes.saturating_add(1);
                if self.unanswered_probes >= PROBES_BEFORE_NO_MODEM {
                    self.modem = false;
                }
                self.session = Session::Probing {
                    next: self.now.monotonic.saturating_add(PROBE_LIMIT),
                };
            }
            Purpose::Start(step) => {
                match step {
                    Step::Sim => self.sim = ok && line == "READY",
                    Step::Sms(_) => self.sms_ready &= ok,
                    Step::Registration if ok => self.set_status_from(line),
                    _ => {}
                }
                self.next_step();
            }
            Purpose::Registration if ok => self.set_status_from(line),
            Purpose::Signal if ok => self.set_signal(line),
            Purpose::Registration | Purpose::Signal | Purpose::Routing => {}
            Purpose::Position => {
                let reply = match parse_position(line) {
                    _ if !ok => PhoneReply::Fault(Fault::Unavailable),
                    Some(Some(fix)) => PhoneReply::Position(fix),
                    Some(None) => PhoneReply::Fault(Fault::NotFound),
                    None => PhoneReply::Fault(Fault::Unavailable),
                };
                while !self.positions.is_empty() {
                    self.answer_position(reply.clone());
                }
            }
            Purpose::SendPart => self.part_done(outcome, &lines),
            // Refused only if nothing was waiting, which needs no action.
            Purpose::Acknowledge => {}
            Purpose::ListCalls(_)
            | Purpose::Dial(_)
            | Purpose::Answer(_)
            | Purpose::HangUp
            | Purpose::RejectSecond
            | Purpose::Tone => self.call_command_done(purpose, outcome, &lines),
        }
    }

    fn next_step(&mut self) {
        if let Session::Starting(at) = &mut self.session {
            *at += 1;
        }
    }

    fn set_status_from(&mut self, line: &str) {
        if let Some(Ok(status)) = fields(line).get(1).map(|f| f.parse()) {
            self.set_status(status);
        }
    }

    fn set_status(&mut self, status: u8) {
        self.status = Some(status);
        if !self.is_registered() {
            self.network_lost();
        }
    }

    fn set_signal(&mut self, line: &str) {
        self.rssi = fields(line).first().and_then(|f| f.parse().ok());
    }

    /// 6 and 7 are registration for SMS only. A call is then refused by the modem.
    fn is_registered(&self) -> bool {
        matches!(self.status, Some(1 | 5 | 6 | 7 | 9 | 10))
    }

    fn update_network(&mut self) {
        let registration = match self.status {
            _ if !self.modem => Registration::NoModem,
            _ if !self.sim => Registration::NoSim,
            Some(1 | 6 | 9) => Registration::Home,
            Some(5 | 7 | 10) => Registration::Roaming,
            Some(3 | 8) => Registration::Denied,
            _ => Registration::Searching,
        };
        let connected = matches!(registration, Registration::Home | Registration::Roaming);
        let bars = match self.rssi {
            _ if !connected => 0,
            Some(2..=6) => 1,
            Some(7..=12) => 2,
            Some(13..=18) => 3,
            Some(19..=31) => 4,
            _ => 0,
        };
        let network = Network { registration, bars };
        if network != self.network {
            self.network = network;
            self.notify(Program::Ui, notify::NETWORK_CHANGED);
            self.notify(Program::Location, notify::NETWORK_CHANGED);
        }
    }
}

/// `Some(None)` is a modem without a fix, `None` a line that makes no sense.
fn parse_position(line: &str) -> Option<Option<Fix>> {
    match fields(line).as_slice() {
        ["0", ..] => Some(None),
        ["1", latitude, longitude, accuracy, time] => Some(Some(Fix {
            latitude_e6: degrees(latitude, 90)?,
            longitude_e6: degrees(longitude, 180)?,
            accuracy_m: accuracy.parse().ok()?,
            time: time.parse().ok()?,
        })),
        _ => None,
    }
}

fn degrees(text: &str, limit: i32) -> Option<i32> {
    let (negative, digits) = match text.strip_prefix('-') {
        Some(rest) => (true, rest),
        None => (false, text),
    };
    let (whole, part) = digits.split_once('.')?;
    let all_digits = |s: &str| s.bytes().all(|b| b.is_ascii_digit());
    if !(1..=3).contains(&whole.len()) || part.len() != 6 || !all_digits(whole) || !all_digits(part)
    {
        return None;
    }
    let value = whole.parse::<i32>().ok()? * 1_000_000 + part.parse::<i32>().ok()?;
    (value <= limit * 1_000_000).then_some(if negative { -value } else { value })
}
