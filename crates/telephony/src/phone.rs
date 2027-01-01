//! The phone service: calls, SMS and modem state.
//!
//! Drive it like this. After any input, take and carry out every action in
//! order, then wait until `next_deadline` and call `tick`. Look for new input
//! between any two actions, so that a slow data service cannot hold up a call.
//!
//! - `Action::Data` asks the data service. Give its answer to `data_reply`
//!   before anything else is sent there; only one is outstanding. If the call
//!   itself fails, answer `DataReply::Fault(Fault::Unavailable)`.
//! - `Action::Write` must be written in order. Report what the port has not
//!   taken yet with `unsent` before each `tick`. `Action::Discard` drops that,
//!   as does a disconnection, so no command goes out long after it was meant.
//! - `Action::Reply` answers the request that was given the same token.
mod calls;
mod messages;

use crate::Now;
use crate::at::{At, SECOND};
use crate::modem::{Ask, Modem, Report, Texts, Wish};
use alloc::collections::VecDeque;
use alloc::vec::Vec;
use calls::Calls;
use core::fmt;
use littleos_abi::manifest::Program;
use littleos_abi::notify;
use littleos_proto::{
    DataReply, DataRequest, Fault, Network, PhoneReply, PhoneRequest, Registration,
};
use messages::Messages;

/// Short, because the location service cannot take a `Revoke` while it waits.
const POSITION_LIMIT: u64 = 3 * SECOND;
const MAX_POSITIONS: usize = 4;
/// How long a call waits for an SMS that is being sent, and hanging up for the
/// answer to dialling or answering.
const GRACE: u64 = SECOND;

#[derive(Clone, PartialEq, Eq)]
pub enum Action {
    Write(Vec<u8>),
    /// Drop everything written that the port has not taken.
    Discard,
    Data(DataRequest),
    Reply {
        token: u64,
        reply: PhoneReply,
    },
    Notify {
        program: Program,
        bits: u64,
    },
}

/// Names the action only: numbers, texts and positions must not reach a log.
impl fmt::Debug for Action {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str(match self {
            Action::Write(_) => "Write",
            Action::Discard => "Discard",
            Action::Data(_) => "Data",
            Action::Reply { .. } => "Reply",
            Action::Notify { .. } => "Notify",
        })
    }
}

/// The rules for calls and texts, whatever modem carries them out.
pub struct Phone<M = At> {
    now: Now,
    actions: VecDeque<Action>,
    modem: M,
    network: Network,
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
            modem: At::default(),
            network: Network {
                registration: Registration::NoModem,
                bars: 0,
            },
            positions: VecDeque::new(),
            calls: Calls::default(),
            messages: Messages::default(),
        };
        phone.recover_messages();
        phone.settle();
        phone
    }

    /// How many written bytes the port has not taken yet.
    pub fn unsent(&mut self, count: usize) {
        self.modem.unsent(count);
    }
}

impl<M: Modem> Phone<M> {
    /// Everything else goes before a question to the data service, which may be
    /// slow. What must wait for its answer is not among the actions yet.
    pub fn next_action(&mut self) -> Option<Action> {
        let quick = |a: &Action| !matches!(a, Action::Data(_));
        let at = self.actions.iter().position(quick).unwrap_or(0);
        self.actions.remove(at)
    }

    /// A call is being set up, active or ending.
    pub fn in_call(&self) -> bool {
        !self.calls.is_over()
    }

    /// Tells whether the modem port is connected. Call once at the start and on
    /// every `PORT_CHANGED`. A disconnection that was missed still needs a
    /// `false` before the next `true`.
    pub fn link(&mut self, connected: bool, now: Now) {
        self.now = now;
        self.modem.link(connected, now.monotonic);
        if connected {
            self.take_reports();
        } else {
            self.lose_modem();
        }
        self.settle();
    }

    pub fn bytes(&mut self, mut bytes: &[u8], now: Now) {
        self.now = now;
        while self.modem.state().is_connected && !bytes.is_empty() {
            let taken = self.modem.input(bytes, now.monotonic);
            bytes = bytes.get(taken..).unwrap_or_default();
            self.take_reports();
            self.settle();
        }
    }

    pub fn request(&mut self, sender: Program, token: u64, request: PhoneRequest, now: Now) {
        self.now = now;
        let outcome = if request.permits(sender) {
            self.on_request(sender, token, request)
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

    /// Call when the data service signals `HEALTH_CHANGED`. It may be ready now
    /// for what it refused. After a recovery it may again hold messages as
    /// `Sending` that were finished long ago.
    pub fn data_recovered(&mut self, now: Now) {
        self.now = now;
        self.recover_messages();
        self.save_again_soon();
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
        self.modem.tick(time);
        self.take_reports();
        self.tick_late();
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
        // Another wish waits for the modem anyway.
        let poll = self.calls.poll_at.filter(|_| self.modem.state().is_free);
        [
            position,
            self.modem.next_deadline(self.owes_acknowledgement()),
            poll,
            self.calls_deadline(),
            self.messages_deadline(),
            self.late_deadline(),
        ]
        .into_iter()
        .flatten()
        .min()
    }

    fn on_request(
        &mut self,
        sender: Program,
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
                self.send_sms(sender, token, number, text)?;
                return Ok(None);
            }
            PhoneRequest::RetrySms { id } => {
                self.retry_sms(token, id)?;
                return Ok(None);
            }
            PhoneRequest::CancelQueued => {
                let in_flight = self.cancel_queued();
                return Ok(Some(PhoneReply::Cancelled { in_flight }));
            }
            PhoneRequest::SendOutcome { id } => {
                let state = self.outcome(id).ok_or(Fault::NotFound)?;
                return Ok(Some(PhoneReply::Outcome { state }));
            }
            PhoneRequest::Position => {
                if !self.modem.state().is_connected {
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

    /// Calls go before SMS.
    fn make_way(&mut self) {
        if self.in_call() && self.modem.state().sending.is_some() {
            let limit = self.now.monotonic.saturating_add(GRACE);
            let urgent = self.calls.next_step().is_some();
            self.modem.withdraw_part(urgent.then_some(limit));
        }
    }

    /// Starts whatever can start now and reports what changed.
    fn settle(&mut self) {
        self.start_data();
        self.update_network();
        self.make_way();
        let time = self.now.monotonic;
        let mut declined = None;
        loop {
            let unanswered = self.owes_acknowledgement();
            let ask = self.modem.next_ask(declined.take(), unanswered, time);
            self.take_reports();
            let Some(ask) = ask else {
                break;
            };
            match self.wish(ask) {
                Some(wish) => self.modem.start(wish, time),
                None => declined = Some(ask),
            }
            self.take_reports();
        }
        self.update_blocked();
    }

    fn wish(&mut self, ask: Ask) -> Option<Wish> {
        match ask {
            Ask::Call => return self.next_call_wish(),
            Ask::CallList => return Some(self.list_calls()),
            Ask::Other => {}
        }
        if let Some(wish) = self.next_acknowledgement() {
            return Some(wish);
        }
        let time = self.now.monotonic;
        if self.calls.poll_at.is_some_and(|at| time >= at) {
            return Some(self.list_calls());
        }
        if !self.positions.is_empty() {
            return Some(Wish::Position);
        }
        self.next_part()
    }

    /// It has already forgotten everything.
    fn lose_modem(&mut self) {
        while !self.positions.is_empty() {
            self.answer_position(PhoneReply::Fault(Fault::Unavailable));
        }
        self.take_reports();
        self.late_result_lost();
        self.calls_lost();
        self.acknowledged(false);
        self.acknowledgements_lost();
    }

    fn take_reports(&mut self) {
        while let Some(report) = self.modem.next_report() {
            self.on_report(report);
        }
    }

    fn on_report(&mut self, report: Report) {
        match report {
            Report::Write(bytes) => self.actions.push_back(Action::Write(bytes)),
            Report::Discard => self.actions.push_back(Action::Discard),
            Report::SessionOver => self.acknowledgements_lost(),
            Report::SessionReady => self.redelivery_begins(),
            Report::NotRegistered => self.network_lost(),
            Report::HomeCountry(code) => self.set_home_country(code),
            Report::Ringing(number) => self.ringing(number.as_deref()),
            Report::Waiting(number) => self.second_call(Some(&number)),
            Report::CallEnded(outcome) => self.call_ended(outcome),
            Report::Text(pdu, length) => self.received(&pdu, length),
            Report::Calls(call, outcome, calls) => self.calls_listed(call, outcome, calls),
            Report::Dialled(call, outcome) => self.dialled(call, outcome),
            Report::Answered(call, outcome) => self.answered(call, outcome),
            Report::HungUp(call, outcome) => self.hung_up(call, outcome),
            Report::SecondRejected(outcome) => self.second_rejected(outcome),
            Report::Acknowledged(confirmed) => self.acknowledged(confirmed),
            Report::Part(id, outcome, reference) => self.part_done(id, outcome, reference),
            Report::PartPending(id, limit) => self.await_late_result(id, limit),
            Report::LatePart(outcome, reference) => self.late_result(outcome, reference),
            Report::LatePartLost => {
                self.tick_late();
                self.late_result_lost();
            }
            Report::Position(position) => {
                let reply = match position {
                    Ok(fix) => PhoneReply::Position(fix),
                    Err(fault) => PhoneReply::Fault(fault),
                };
                while !self.positions.is_empty() {
                    self.answer_position(reply.clone());
                }
            }
        }
    }

    fn update_network(&mut self) {
        let network = self.modem.state().network;
        if network != self.network {
            self.network = network;
            self.notify(Program::Ui, notify::NETWORK_CHANGED);
            self.notify(Program::Location, notify::NETWORK_CHANGED);
        }
    }
}
