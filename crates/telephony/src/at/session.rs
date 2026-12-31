//! A session with an AT modem: finding it, the start sequence, the routine
//! questions, and one command at a time.
use super::{Command, DIGITS, Engine, Event, SECOND, fields};
use crate::country;
use crate::modem::{Ask, Call, CallKey, Modem, Outcome, Report, Stage, State, Texts, Wish};
use crate::pdu::clean_sender;
use alloc::collections::VecDeque;
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;
use littleos_proto::{Fault, Fix, Id, Network, Registration};

const PROBE_LIMIT: u64 = SECOND;
const PROBES_BEFORE_NO_MODEM: u32 = 5;
const SETTLE: u64 = SECOND / 5;
const RESTART_AFTER: u64 = 10 * SECOND;
const SIGNAL_EVERY: u64 = 10 * SECOND;
/// Repeats a query whose loss would otherwise go unnoticed.
const REFRESH_EVERY: u64 = 60 * SECOND;
/// Turns the delivery of SMS on again, in case the modem gave up waiting for an
/// acknowledgement that nobody here knows of.
const ROUTE_EVERY: u64 = 10 * SECOND;
/// If the modem says that it gave up, this long after the last time.
const ROUTE_AGAIN: u64 = 2 * SECOND;
const SMS_ROUTING: &str = "AT+CNMI=2,2,0,1,0";

#[derive(Clone, Copy, PartialEq, Eq)]
enum Session {
    Down,
    Probing { next: u64 },
    Settling { until: u64 },
    Starting(usize),
    Ready,
}

/// What the command in flight is for.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Purpose {
    Probe,
    Start(Step),
    Signal,
    Registration,
    Routing,
    ListCalls(CallKey),
    Dial(CallKey),
    Answer(CallKey),
    HangUp(CallKey),
    RejectSecond,
    Tone,
    Acknowledge,
    /// Holds the message.
    SendPart(Id),
    Position,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Step {
    Optional(&'static str),
    Sim,
    Country,
    /// SMS cannot work without it.
    Sms(&'static str),
    Registration,
    Calls,
}

const STEPS: [Step; 12] = [
    Step::Optional("ATE0"),
    Step::Optional("AT+CMEE=1"),
    Step::Sim,
    Step::Country,
    Step::Sms("AT+CMGF=0"),
    Step::Sms("AT+CSMS=1"),
    Step::Sms(SMS_ROUTING),
    Step::Optional("AT+CLIP=1"),
    Step::Optional("AT+CCWA=1"),
    Step::Optional("AT+CREG=1"),
    Step::Registration,
    Step::Calls,
];

pub struct At {
    reports: VecDeque<Report>,
    engine: Engine,
    session: Session,
    doing: Option<Purpose>,
    /// Bytes written for the command in flight, and how many of all bytes the
    /// port has not taken.
    written: usize,
    unsent: usize,
    /// How much of a discarded command the modem may have in its line.
    leftover: usize,
    unanswered_probes: u32,
    /// False until a probe is answered.
    modem: bool,
    sim: bool,
    /// The SMS part of the start sequence succeeded.
    sms_ready: bool,
    /// Last `+CREG` status.
    status: Option<u8>,
    rssi: Option<u8>,
    restart_at: Option<u64>,
    signal_at: u64,
    refresh_at: u64,
    registration_due: bool,
    routing_at: u64,
    routed_at: u64,
}

impl Default for At {
    fn default() -> Self {
        At {
            reports: VecDeque::new(),
            engine: Engine::default(),
            session: Session::Down,
            doing: None,
            written: 0,
            unsent: 0,
            leftover: 0,
            unanswered_probes: 0,
            modem: false,
            sim: true,
            sms_ready: false,
            status: None,
            rssi: None,
            restart_at: None,
            signal_at: 0,
            refresh_at: 0,
            registration_due: false,
            routing_at: 0,
            routed_at: 0,
        }
    }
}

impl Modem for At {
    fn link(&mut self, connected: bool, now: u64) {
        if !connected {
            self.lose();
        } else if self.session == Session::Down {
            self.probe(now);
        }
    }

    fn input(&mut self, bytes: &[u8], now: u64) -> usize {
        let mut events = Vec::new();
        for (i, byte) in bytes.iter().enumerate() {
            self.engine.feed(*byte, now, &mut events);
            if events.is_empty() {
                continue;
            }
            // One line can cause two events. Nothing may start before the
            // second is dealt with, or its purpose would be lost.
            for event in events {
                self.on_event(event, now);
            }
            return i + 1;
        }
        bytes.len()
    }

    fn tick(&mut self, now: u64) {
        if self.engine.is_due(now) {
            self.give_up(now);
        }
        if self.engine.expire_overdue(now) {
            self.reports.push_back(Report::LatePartLost);
        }
    }

    fn next_deadline(&self, unanswered: bool) -> Option<u64> {
        // Work that waits for the command in flight starts when that ends.
        let modem = if self.engine.is_idle() {
            match self.session {
                Session::Down | Session::Starting(_) => None,
                Session::Probing { next } => Some(next),
                Session::Settling { until } => Some(until),
                Session::Ready => [
                    self.restart_at,
                    (!unanswered).then_some(self.routing_at),
                    Some(self.signal_at),
                    Some(self.refresh_at),
                ]
                .into_iter()
                .flatten()
                .min(),
            }
        } else {
            self.engine.deadline()
        };
        [modem, self.engine.overdue()].into_iter().flatten().min()
    }

    /// Changes session state on the way when nothing needs sending for it.
    fn next_ask(&mut self, declined: Option<Ask>, unanswered: bool, now: u64) -> Option<Ask> {
        if !self.engine.is_idle() {
            return None;
        }
        match self.session {
            Session::Down => return None,
            Session::Probing { next } => {
                if now >= next {
                    // Backspaces erase what is left of a discarded command. The
                    // escape abandons a PDU that was left half entered.
                    let mut text = "\u{8}".repeat(self.leftover);
                    text.push_str("\u{1B}AT+CSQ");
                    let mut probe = Command::query(text, "+CSQ");
                    probe.limit = PROBE_LIMIT;
                    self.send(Purpose::Probe, probe, now);
                }
                return None;
            }
            Session::Settling { until } if now < until => return None,
            Session::Settling { .. } => {
                self.session = Session::Starting(0);
                self.sms_ready = true;
            }
            Session::Starting(_) | Session::Ready => {}
        }
        match declined {
            // Calls come first, even before the start sequence has finished.
            None => Some(Ask::Call),
            Some(Ask::Call | Ask::CallList) => {
                let due = self.session == Session::Ready
                    && self.restart_at.take_if(|at| now >= *at).is_some();
                if due {
                    self.session = Session::Starting(0);
                    self.sms_ready = true;
                }
                match self.session {
                    Session::Starting(at) => self.next_step(at, now),
                    _ => Some(Ask::Other),
                }
            }
            Some(Ask::Other) => {
                self.routine(unanswered, now);
                None
            }
        }
    }

    fn start(&mut self, wish: Wish, now: u64) {
        let slow = |text: String, seconds: u64| Command {
            limit: seconds * SECOND,
            ..Command::new(text)
        };
        let (purpose, command) = match wish {
            Wish::ListCalls(call) => {
                let command = Command {
                    prefix: "+CLCC",
                    ..Command::new("AT+CLCC")
                };
                (Purpose::ListCalls(call), command)
            }
            Wish::Dial(call, number) => {
                let command = Command {
                    is_call: true,
                    ..slow(format!("ATD{number};"), 30)
                };
                (Purpose::Dial(call), command)
            }
            Wish::Answer(call) => {
                let command = Command {
                    is_call: true,
                    ..slow("ATA".into(), 20)
                };
                (Purpose::Answer(call), command)
            }
            Wish::HangUp(call) => (Purpose::HangUp(call), slow("AT+CHUP".into(), 10)),
            Wish::RejectSecond { waiting } => {
                let text = if waiting { "AT+CHLD=0" } else { "AT+CHUP" };
                (Purpose::RejectSecond, slow(text.into(), 10))
            }
            Wish::Tone(digit) => {
                let digit = char::from(digit);
                (Purpose::Tone, Command::new(format!("AT+VTS={digit}")))
            }
            Wish::Acknowledge { stored } => {
                let text = if stored { "AT+CNMA=1" } else { "AT+CNMA=2" };
                (Purpose::Acknowledge, Command::new(text))
            }
            Wish::SendPart(id, part) => {
                let command = Command {
                    payload: Some(part.hex),
                    ..Command::query(format!("AT+CMGS={}", part.length), "+CMGS")
                };
                (Purpose::SendPart(id), command)
            }
            Wish::Position => (Purpose::Position, Command::query("AT+LGNSS?", "+LGNSS")),
        };
        self.send(purpose, command, now);
    }

    fn next_report(&mut self) -> Option<Report> {
        self.reports.pop_front()
    }

    fn state(&self) -> State {
        let texts = if self.session != Session::Ready || !self.sms_ready || !self.is_registered() {
            Texts::Unavailable
        } else if self.engine.overdue().is_some() {
            Texts::Unsettled
        } else {
            Texts::Ready
        };
        State {
            is_connected: self.session != Session::Down,
            network: self.network(),
            is_registered: self.is_registered(),
            texts,
            sending: match self.doing {
                Some(Purpose::SendPart(id)) => Some(id),
                _ => None,
            },
            is_free: self.session == Session::Ready && self.engine.is_idle(),
        }
    }

    fn withdraw_part(&mut self, limit: Option<u64>) -> bool {
        if !matches!(self.doing, Some(Purpose::SendPart(_))) {
            return false;
        }
        let withdrawn = self.engine.cancel();
        if let Some(limit) = limit {
            self.engine.hurry(limit);
        }
        withdrawn
    }

    fn hurry_call(&mut self, limit: u64) {
        if matches!(self.doing, Some(Purpose::Dial(_) | Purpose::Answer(_))) {
            self.engine.hurry(limit);
        }
    }
}

impl At {
    /// How many written bytes the port has not taken yet.
    pub(crate) fn unsent(&mut self, count: usize) {
        self.unsent = count;
    }

    fn write(&mut self, bytes: Vec<u8>) {
        self.written = self.written.saturating_add(bytes.len());
        self.reports.push_back(Report::Write(bytes));
    }

    fn send(&mut self, purpose: Purpose, command: Command, now: u64) {
        let bytes = self.engine.start(command, now);
        self.doing = Some(purpose);
        self.written = 0;
        self.write(bytes);
    }

    /// The command in flight ran out of time.
    fn give_up(&mut self, now: u64) {
        let Some(purpose) = self.doing.take() else {
            return;
        };
        let stalled = self.unsent > 0;
        let submitted = self.engine.submitted().filter(|_| !stalled);
        let outcome = self.engine.give_up(now, stalled);
        if stalled {
            self.discard();
        }
        match (purpose, submitted) {
            // A call goes first. The answer may still come.
            (Purpose::SendPart(id), Some(limit)) => {
                self.reports.push_back(Report::PartPending(id, limit));
                if limit > now {
                    return;
                }
            }
            (Purpose::SendPart(id), _) => {
                self.reports.push_back(Report::Part(id, outcome, None));
                if outcome == Outcome::Cancelled && !stalled {
                    return;
                }
            }
            _ => self.on_done(purpose, outcome, &[], now),
        }
        self.probe(now);
    }

    /// Takes back what the port did not take. The next probe erases the rest.
    fn discard(&mut self) {
        let taken = self.written.saturating_sub(self.unsent);
        self.leftover = self.leftover.abs_diff(taken);
        self.unsent = 0;
        self.reports.push_back(Report::Discard);
    }

    /// Starts a new session with the modem. An answer owed from this one could
    /// acknowledge a message that is not stored.
    fn probe(&mut self, now: u64) {
        if !matches!(self.session, Session::Probing { .. }) {
            self.reports.push_back(Report::SessionOver);
        }
        self.session = Session::Probing { next: now };
    }

    fn lose(&mut self) {
        self.session = Session::Down;
        let submitted = self.engine.submitted().is_some() && self.unsent == 0;
        self.engine.reset();
        (self.unsent, self.leftover) = (0, 0);
        self.modem = false;
        self.unanswered_probes = 0;
        self.sms_ready = false;
        self.sim = true;
        self.status = None;
        self.rssi = None;
        self.registration_due = false;
        if let Some(Purpose::SendPart(id)) = self.doing.take() {
            let outcome = if submitted {
                Outcome::TimedOut
            } else {
                Outcome::Cancelled
            };
            self.reports.push_back(Report::Part(id, outcome, None));
        }
    }

    /// Goes on with the start sequence.
    fn next_step(&mut self, at: usize, now: u64) -> Option<Ask> {
        let Some(step) = STEPS.get(at) else {
            self.start_finished(now);
            return Some(Ask::Call);
        };
        let command = match step {
            Step::Optional(text) | Step::Sms(text) => Command::new(*text),
            Step::Sim => Command::query("AT+CPIN?", "+CPIN"),
            Step::Country => Command::query("AT+CIMI", DIGITS),
            Step::Registration => Command::query("AT+CREG?", "+CREG"),
            Step::Calls => return Some(Ask::CallList),
        };
        self.send(Purpose::Start(*step), command, now);
        None
    }

    fn start_finished(&mut self, now: u64) {
        self.session = Session::Ready;
        self.reports.push_back(Report::SessionReady);
        self.refresh_at = now.saturating_add(REFRESH_EVERY);
        self.signal_at = now;
        self.routed_at = now;
        self.routing_at = now.saturating_add(ROUTE_EVERY);
        let incomplete = !self.sim || !self.sms_ready;
        self.restart_at = incomplete.then(|| now.saturating_add(RESTART_AFTER));
    }

    /// What is asked regularly.
    fn routine(&mut self, unanswered: bool, now: u64) {
        if now >= self.refresh_at {
            self.refresh_at = now.saturating_add(REFRESH_EVERY);
            self.registration_due = true;
        }
        let (purpose, command) = if core::mem::take(&mut self.registration_due) {
            (Purpose::Registration, Command::query("AT+CREG?", "+CREG"))
        } else if now >= self.signal_at {
            self.signal_at = now.saturating_add(SIGNAL_EVERY);
            (Purpose::Signal, Command::query("AT+CSQ", "+CSQ"))
        } else if now >= self.routing_at && !unanswered {
            // While the modem waits, this would do nothing, and what it delivers
            // next could cross the acknowledgement.
            self.routed_at = now;
            self.routing_at = now.saturating_add(ROUTE_EVERY);
            (Purpose::Routing, Command::new(SMS_ROUTING))
        } else {
            return;
        };
        self.send(purpose, command, now);
    }

    fn on_event(&mut self, event: Event, now: u64) {
        let report = match event {
            Event::Write(bytes) => return self.write(bytes),
            Event::Late(outcome, lines) => Report::LatePart(outcome, reference(&lines)),
            Event::Done(outcome, lines) => {
                if let Some(purpose) = self.doing.take() {
                    self.on_done(purpose, outcome, &lines, now);
                }
                return;
            }
            Event::Stray => {
                if let Session::Settling { until } = &mut self.session {
                    *until = now.saturating_add(SETTLE);
                }
                return;
            }
            Event::Registration(status) => {
                self.set_status(status);
                self.signal_at = now;
                return;
            }
            Event::SimReady => {
                if !self.sim {
                    self.restart_at = Some(now);
                }
                return;
            }
            Event::Ring => Report::Ringing(None),
            Event::Caller(number) => Report::Ringing(Some(number)),
            Event::Waiting(number) => Report::Waiting(number),
            Event::CallEnded(outcome) => Report::CallEnded(outcome),
            Event::Message(pdu, length) => Report::Text(pdu, length),
        };
        self.reports.push_back(report);
    }

    /// A time-out is followed by a new start sequence.
    fn on_done(&mut self, purpose: Purpose, outcome: Outcome, lines: &[String], now: u64) {
        let ok = outcome == Outcome::Ok;
        let line = lines.first().map_or("", |l| l.as_str());
        let report = match purpose {
            Purpose::Probe if ok => {
                self.modem = true;
                self.leftover = 0;
                self.unanswered_probes = 0;
                self.set_signal(line);
                self.session = Session::Settling {
                    until: now.saturating_add(SETTLE),
                };
                return;
            }
            Purpose::Probe => {
                self.unanswered_probes = self.unanswered_probes.saturating_add(1);
                if self.unanswered_probes >= PROBES_BEFORE_NO_MODEM {
                    self.modem = false;
                }
                self.session = Session::Probing {
                    next: now.saturating_add(PROBE_LIMIT),
                };
                return;
            }
            Purpose::Start(step) => {
                match step {
                    Step::Sim => self.sim = ok && line == "READY",
                    Step::Sms(_) => self.sms_ready &= ok,
                    Step::Country if ok => {
                        if let Some(code) = country::calling_code(line) {
                            self.reports.push_back(Report::HomeCountry(code));
                        }
                    }
                    Step::Registration if ok => self.set_status_from(line),
                    _ => {}
                }
                return self.step_done();
            }
            Purpose::Registration if ok => return self.set_status_from(line),
            Purpose::Signal if ok => return self.set_signal(line),
            Purpose::Registration | Purpose::Signal | Purpose::Routing | Purpose::Tone => return,
            Purpose::Position => Report::Position(match parse_position(line) {
                _ if !ok => Err(Fault::Unavailable),
                Some(Some(fix)) => Ok(fix),
                Some(None) => Err(Fault::NotFound),
                None => Err(Fault::Unavailable),
            }),
            Purpose::SendPart(id) => Report::Part(id, outcome, reference(lines)),
            Purpose::Acknowledge => {
                if matches!(outcome, Outcome::Refused(_)) {
                    // It gave up, and delivers nothing until told to.
                    let again = self.routed_at.saturating_add(ROUTE_AGAIN);
                    self.routing_at = self.routing_at.min(again);
                }
                Report::Acknowledged(ok)
            }
            Purpose::ListCalls(call) => {
                // The calls were listed, for whatever reason.
                if let Session::Starting(at) = self.session
                    && STEPS.get(at) == Some(&Step::Calls)
                {
                    self.step_done();
                }
                let calls = lines.iter().filter_map(|l| parse_call(l)).collect();
                Report::Calls(call, outcome, calls)
            }
            Purpose::Dial(call) => Report::Dialled(call, outcome),
            Purpose::Answer(call) => Report::Answered(call, outcome),
            Purpose::HangUp(call) => Report::HungUp(call, outcome),
            Purpose::RejectSecond => Report::SecondRejected(outcome),
        };
        self.reports.push_back(report);
    }

    fn step_done(&mut self) {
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
            self.reports.push_back(Report::NotRegistered);
        }
    }

    fn set_signal(&mut self, line: &str) {
        self.rssi = fields(line).first().and_then(|f| f.parse().ok());
    }

    /// 6 and 7 are registration for SMS only. A call is then refused by the modem.
    fn is_registered(&self) -> bool {
        matches!(self.status, Some(1 | 5 | 6 | 7 | 9 | 10))
    }

    fn network(&self) -> Network {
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
        Network { registration, bars }
    }
}

/// From `+CMGS`.
fn reference(lines: &[String]) -> Option<u8> {
    fields(lines.first()?).first()?.parse().ok()
}

/// One voice call in `+CLCC`.
fn parse_call(line: &str) -> Option<Call> {
    let fields = fields(line);
    let [_, direction, status, mode, _, ..] = fields.as_slice() else {
        return None;
    };
    let stage = match status.parse::<u8>().ok()? {
        0 => Stage::Active,
        1 => Stage::Held,
        2 => Stage::Dialling,
        3 => Stage::Alerting,
        4 => Stage::Incoming,
        5 => Stage::Waiting,
        _ => return None,
    };
    (*mode == "0").then(|| Call {
        incoming: *direction == "1",
        stage,
        number: clean_sender(fields.get(5).unwrap_or(&"")),
    })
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
