//! Calls, TEL-001. At most one is offered to the person; a second incoming call
//! is rejected and logged as missed.
use super::{Phone, Purpose};
use crate::at::{Command, Outcome, SECOND, fields};
use crate::pdu::clean_sender;
use alloc::collections::VecDeque;
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;
use littleos_abi::manifest::Program;
use littleos_abi::notify;
use littleos_proto::{CallKind, CallRecord, CallState, EndReason, Fault, Time, check};

/// How long a dialled call may wait for the modem to be ready.
const DIAL_WAIT: u64 = 30 * SECOND;
/// How long a dialled call waits for an SMS that is being sent.
const SMS_GRACE: u64 = 5 * SECOND;
/// A loss of registration this soon after `NO CARRIER` explains it.
const LOSS_WINDOW: u64 = 2 * SECOND;
/// Repeated signs of a second call that could not be rejected are ignored.
const SAME_CALL: u64 = 10 * SECOND;
const MAX_TONES: usize = 32;
/// `+CME ERROR` for no network service, TS 27.007 clause 9.2.1.
const NO_SERVICE: u16 = 30;

#[derive(Default)]
pub(super) struct Calls {
    phase: Phase,
    /// Changes whenever `phase` starts to describe another call or none.
    current: u32,
    /// Next `AT+CLCC`.
    pub(super) poll_at: Option<u64>,
    /// Consecutive lists without the call.
    absences: u32,
    /// An `AT+CHUP` is owed or in flight. The modem may still report the old call.
    releasing: Release,
    second: Option<Second>,
    ignore_second_until: u64,
    /// An incoming call seen while `ATD` had no answer yet.
    collision: Option<String>,
    tones: VecDeque<u8>,
    loss_explains_end_until: u64,
}

#[derive(Default, PartialEq, Eq)]
enum Release {
    #[default]
    No,
    Owed,
    Sent,
}

struct Second {
    number: String,
    since: Time,
    sent: bool,
}

#[derive(Default)]
enum Phase {
    #[default]
    Idle,
    Outgoing {
        number: String,
        started: Time,
        progress: Progress,
    },
    Incoming {
        number: String,
        started: Time,
        answer: Request,
    },
    Active {
        number: String,
        started: Time,
        since: u64,
        incoming: bool,
    },
    Ended {
        number: String,
        reason: EndReason,
        seconds: u32,
    },
}

#[derive(PartialEq, Eq)]
enum Progress {
    /// Not sent. Holds when to give up.
    Waiting(u64),
    Sent,
    Accepted,
    Alerting,
}

#[derive(PartialEq, Eq)]
enum Request {
    None,
    Owed,
    Sent,
}

impl Calls {
    pub(super) fn state(&self) -> CallState {
        match &self.phase {
            Phase::Idle => CallState::Idle,
            Phase::Outgoing {
                number,
                progress: Progress::Alerting,
                ..
            } => CallState::Ringing {
                number: number.clone(),
            },
            Phase::Outgoing { number, .. } => CallState::Dialing {
                number: number.clone(),
            },
            Phase::Incoming { number, .. } => CallState::Incoming {
                number: number.clone(),
            },
            Phase::Active { number, since, .. } => CallState::Active {
                number: number.clone(),
                since: *since,
            },
            Phase::Ended {
                number,
                reason,
                seconds,
            } => CallState::Ended {
                number: number.clone(),
                reason: *reason,
                seconds: *seconds,
            },
        }
    }

    /// A call is being set up, so an SMS must not hold up its commands.
    pub(super) fn is_urgent(&self) -> bool {
        matches!(self.phase, Phase::Outgoing { .. } | Phase::Incoming { .. })
    }

    fn is_over(&self) -> bool {
        matches!(self.phase, Phase::Idle | Phase::Ended { .. })
    }
}

/// Whether the text can only ever dial a call. `check::number` already excludes
/// everything that could end or extend the command.
fn check_dial(number: &str) -> Result<(), Fault> {
    check::number(number)?;
    let service_code = number.starts_with(['*', '#']) && number.ends_with('#');
    if service_code || !number.bytes().any(|b| b.is_ascii_digit()) {
        return Err(Fault::Invalid);
    }
    Ok(())
}

impl Phone {
    /// Registration and SIM state are deliberately not considered: the modem
    /// decides, so no list of emergency numbers here can be incomplete.
    pub(super) fn dial(&mut self, number: String) -> Result<(), Fault> {
        check_dial(&number)?;
        if self.session == super::Session::Down {
            return Err(Fault::Unavailable);
        }
        if !self.calls.is_over() {
            return Err(Fault::WrongState);
        }
        let time = self.now.monotonic;
        if self.doing == Some(Purpose::SendPart) {
            self.engine.hurry(time.saturating_add(SMS_GRACE));
        }
        self.enter(Phase::Outgoing {
            number,
            started: self.now.wall,
            progress: Progress::Waiting(time.saturating_add(DIAL_WAIT)),
        });
        Ok(())
    }

    pub(super) fn answer(&mut self) -> Result<(), Fault> {
        match &mut self.calls.phase {
            Phase::Incoming { answer, .. } => {
                if *answer == Request::None {
                    *answer = Request::Owed;
                }
                Ok(())
            }
            _ => Err(Fault::WrongState),
        }
    }

    pub(super) fn hang_up(&mut self) -> Result<(), Fault> {
        let reason = match &self.calls.phase {
            Phase::Idle | Phase::Ended { .. } => return Err(Fault::WrongState),
            Phase::Incoming { .. } => EndReason::Rejected,
            Phase::Outgoing {
                progress: Progress::Waiting(_),
                ..
            } => {
                self.end(EndReason::Local);
                return Ok(());
            }
            _ => EndReason::Local,
        };
        self.calls.releasing = Release::Owed;
        self.end(reason);
        Ok(())
    }

    pub(super) fn dismiss_ended(&mut self) -> Result<(), Fault> {
        match self.calls.phase {
            Phase::Ended { .. } => {
                self.calls.phase = Phase::Idle;
                self.calls_changed();
                Ok(())
            }
            Phase::Idle => Ok(()),
            _ => Err(Fault::WrongState),
        }
    }

    pub(super) fn tone(&mut self, digit: u8) -> Result<(), Fault> {
        if !matches!(digit, b'0'..=b'9' | b'*' | b'#') {
            return Err(Fault::Invalid);
        }
        if !matches!(self.calls.phase, Phase::Active { .. }) {
            return Err(Fault::WrongState);
        }
        if self.calls.tones.len() == MAX_TONES {
            return Err(Fault::Full);
        }
        self.calls.tones.push_back(digit);
        Ok(())
    }

    fn calls_changed(&mut self) {
        self.notify(Program::Ui, notify::CALLS_CHANGED);
    }

    fn enter(&mut self, phase: Phase) {
        let poll = match &phase {
            Phase::Incoming { .. } => Some(SECOND),
            Phase::Active { .. } => Some(2 * SECOND),
            Phase::Outgoing { progress, .. } if *progress == Progress::Accepted => Some(SECOND / 2),
            _ => None,
        };
        let calls = &mut self.calls;
        calls.phase = phase;
        calls.current = calls.current.wrapping_add(1);
        calls.poll_at = poll.map(|after| self.now.monotonic.saturating_add(after));
        calls.absences = 0;
        calls.collision = None;
        calls.tones.clear();
        self.calls_changed();
    }

    fn end(&mut self, reason: EndReason) {
        let missed = match reason {
            EndReason::Rejected => CallKind::Rejected,
            _ => CallKind::Missed,
        };
        let (number, started, kind, seconds) = match core::mem::take(&mut self.calls.phase) {
            Phase::Outgoing {
                number, started, ..
            } => (number, started, CallKind::Outgoing, 0),
            Phase::Incoming {
                number, started, ..
            } => (number, started, missed, 0),
            Phase::Active {
                number,
                started,
                since,
                incoming,
            } => {
                let seconds = self.now.monotonic.saturating_sub(since) / SECOND;
                let kind = if incoming {
                    CallKind::Incoming
                } else {
                    CallKind::Outgoing
                };
                let seconds = u32::try_from(seconds).unwrap_or(u32::MAX);
                (number, started, kind, seconds)
            }
            over => {
                self.calls.phase = over;
                return;
            }
        };
        self.log_call(number.clone(), kind, started, seconds);
        self.enter(Phase::Ended {
            number,
            reason,
            seconds,
        });
    }

    fn log_call(&mut self, number: String, kind: CallKind, time: Time, seconds: u32) {
        self.save_call(CallRecord {
            id: 0,
            number,
            kind,
            time,
            seconds,
            unseen: kind == CallKind::Missed,
        });
    }

    /// `RING`, or `+CLIP` with a number that is empty if withheld.
    pub(super) fn ringing(&mut self, caller: Option<&str>) {
        // These still concern a call that is being released.
        let rejecting = self.calls.second.is_some() && self.calls.is_over();
        if self.calls.releasing != Release::No || rejecting {
            return;
        }
        let known = clean_sender(caller.unwrap_or(""));
        match &mut self.calls.phase {
            Phase::Incoming { number, .. } => {
                if number.is_empty() && !known.is_empty() {
                    *number = known;
                    self.calls_changed();
                }
            }
            Phase::Idle | Phase::Ended { .. } => self.offer(known),
            Phase::Outgoing { progress, .. } => match progress {
                // The modem would refuse to dial now.
                Progress::Waiting(_) => {
                    self.end(EndReason::Failed);
                    self.offer(known);
                }
                Progress::Sent => {
                    let number = self.calls.collision.get_or_insert_default();
                    if number.is_empty() {
                        *number = known;
                    }
                }
                _ => self.second_call(caller),
            },
            Phase::Active { .. } => self.second_call(caller),
        }
    }

    fn offer(&mut self, number: String) {
        self.enter(Phase::Incoming {
            number,
            started: self.now.wall,
            answer: Request::None,
        });
    }

    /// `caller` is None if only a `RING` has been seen.
    pub(super) fn second_call(&mut self, caller: Option<&str>) {
        if !matches!(
            self.calls.phase,
            Phase::Active { .. }
                | Phase::Outgoing {
                    progress: Progress::Accepted | Progress::Alerting,
                    ..
                }
        ) {
            return self.ringing(caller);
        }
        let number = clean_sender(caller.unwrap_or(""));
        let time = self.now.monotonic;
        if let Some(second) = &mut self.calls.second {
            if second.number.is_empty() {
                second.number = number;
            }
            return;
        }
        if time < self.calls.ignore_second_until {
            self.calls.ignore_second_until = time.saturating_add(SAME_CALL);
            return;
        }
        self.calls.second = Some(Second {
            number,
            since: self.now.wall,
            sent: false,
        });
    }

    /// `NO CARRIER`, `BUSY` or `NO ANSWER` outside a call command.
    pub(super) fn call_ended(&mut self, outcome: Outcome) {
        if self.calls.releasing != Release::No {
            return;
        }
        if self.calls.second.is_some() {
            // Either call may be meant. The list will tell.
            self.calls.poll_at = Some(self.now.monotonic);
            return;
        }
        let reason = match &self.calls.phase {
            Phase::Outgoing { progress, .. } => match (progress, outcome) {
                (Progress::Waiting(_) | Progress::Sent, _) => return,
                (_, Outcome::Busy) => EndReason::Busy,
                (_, Outcome::NoAnswer) => EndReason::NoAnswer,
                (Progress::Alerting, Outcome::NoCarrier) => EndReason::Rejected,
                _ => EndReason::Failed,
            },
            Phase::Incoming { .. } | Phase::Active { .. } => EndReason::Remote,
            _ => return,
        };
        self.end_by_network(reason);
    }

    fn end_by_network(&mut self, reason: EndReason) {
        let explained = matches!(reason, EndReason::Busy | EndReason::NoAnswer);
        let reason = match reason {
            _ if explained || self.is_registered() => reason,
            _ => EndReason::NetworkLost,
        };
        self.end(reason);
        self.calls.loss_explains_end_until = match reason {
            _ if explained => 0,
            _ => self.now.monotonic.saturating_add(LOSS_WINDOW),
        };
    }

    /// Registration was lost. A call goes on until the modem says it ended.
    pub(super) fn network_lost(&mut self) {
        if self.now.monotonic < self.calls.loss_explains_end_until
            && let Phase::Ended { reason, .. } = &mut self.calls.phase
            && matches!(
                reason,
                EndReason::Remote | EndReason::Rejected | EndReason::Failed
            )
        {
            *reason = EndReason::NetworkLost;
            self.calls_changed();
        }
    }

    pub(super) fn calls_lost(&mut self) {
        self.calls.releasing = Release::No;
        self.log_second();
        self.calls.ignore_second_until = 0;
        self.end(EndReason::NetworkLost);
    }

    fn log_second(&mut self) {
        if let Some(second) = self.calls.second.take() {
            self.log_call(second.number, CallKind::Missed, second.since, 0);
        }
    }

    pub(super) fn tick_calls(&mut self) {
        if let Phase::Outgoing {
            progress: Progress::Waiting(limit),
            ..
        } = self.calls.phase
            && limit <= self.now.monotonic
        {
            self.end(EndReason::Failed);
        }
    }

    pub(super) fn calls_deadline(&self) -> Option<u64> {
        match self.calls.phase {
            Phase::Outgoing {
                progress: Progress::Waiting(limit),
                ..
            } => Some(limit),
            _ => None,
        }
    }

    pub(super) fn next_call_command(&mut self) -> Option<(Purpose, Command)> {
        let calls = &mut self.calls;
        let slow = |text: String, seconds: u64| Command {
            limit: seconds * SECOND,
            ..Command::new(text)
        };
        if calls.releasing == Release::Owed {
            calls.releasing = Release::Sent;
            return Some((Purpose::HangUp, slow("AT+CHUP".into(), 10)));
        }
        if let Some(second) = &mut calls.second
            && !second.sent
        {
            second.sent = true;
            return Some((Purpose::RejectSecond, slow("AT+CHLD=0".into(), 10)));
        }
        match &mut calls.phase {
            Phase::Outgoing {
                number, progress, ..
            } if matches!(progress, Progress::Waiting(_)) => {
                *progress = Progress::Sent;
                let command = Command {
                    is_call: true,
                    ..slow(format!("ATD{number};"), 30)
                };
                Some((Purpose::Dial(calls.current), command))
            }
            Phase::Incoming { answer, .. } if *answer == Request::Owed => {
                *answer = Request::Sent;
                let command = Command {
                    is_call: true,
                    ..slow("ATA".into(), 20)
                };
                Some((Purpose::Answer(calls.current), command))
            }
            _ => {
                let digit = char::from(calls.tones.pop_front()?);
                Some((Purpose::Tone, Command::new(format!("AT+VTS={digit}"))))
            }
        }
    }

    pub(super) fn list_calls(&mut self) -> (Purpose, Command) {
        self.calls.poll_at = None;
        let command = Command {
            prefix: "+CLCC",
            ..Command::new("AT+CLCC")
        };
        (Purpose::ListCalls(self.calls.current), command)
    }

    pub(super) fn call_command_done(
        &mut self,
        purpose: Purpose,
        outcome: Outcome,
        lines: &[String],
    ) {
        match purpose {
            Purpose::ListCalls(call) => {
                self.next_step();
                if call == self.calls.current && outcome == Outcome::Ok {
                    self.compare(lines);
                }
                self.schedule_poll();
            }
            Purpose::Dial(call) if call == self.calls.current => self.dialled(outcome),
            Purpose::Answer(call) if call == self.calls.current => self.answered(outcome),
            Purpose::HangUp => {
                // After a time-out the call may still be up: ask again.
                self.calls.releasing = match outcome {
                    Outcome::TimedOut => Release::Owed,
                    _ => Release::No,
                };
            }
            Purpose::RejectSecond => {
                if outcome != Outcome::Ok {
                    self.calls.ignore_second_until = self.now.monotonic.saturating_add(SAME_CALL);
                }
                self.log_second();
            }
            _ => {}
        }
    }

    fn schedule_poll(&mut self) {
        let after = match &self.calls.phase {
            Phase::Outgoing {
                progress: Progress::Accepted | Progress::Alerting,
                ..
            } => SECOND / 2,
            Phase::Incoming { .. } => SECOND,
            Phase::Active { .. } => 2 * SECOND,
            _ => return,
        };
        self.calls.poll_at = Some(self.now.monotonic.saturating_add(after));
    }

    fn dialled(&mut self, outcome: Outcome) {
        let collision = self.calls.collision.take();
        if outcome == Outcome::Ok {
            if let Phase::Outgoing { progress, .. } = &mut self.calls.phase {
                *progress = Progress::Accepted;
            }
            self.schedule_poll();
            if let Some(number) = collision {
                self.second_call(Some(&number));
            }
            return;
        }
        if outcome == Outcome::TimedOut {
            self.calls.releasing = Release::Owed;
        }
        match outcome {
            _ if collision.is_some() => self.end(EndReason::Failed),
            Outcome::Busy => self.end(EndReason::Busy),
            Outcome::NoAnswer => self.end(EndReason::NoAnswer),
            Outcome::Refused(Some(NO_SERVICE)) => self.end(EndReason::NetworkLost),
            _ => self.end_by_network(EndReason::Failed),
        }
        if let Some(number) = collision
            && outcome != Outcome::TimedOut
        {
            self.offer(number);
        }
    }

    fn answered(&mut self, outcome: Outcome) {
        match (outcome, &mut self.calls.phase) {
            (Outcome::Ok, _) => self.activate(),
            (Outcome::NoCarrier | Outcome::Busy | Outcome::NoAnswer, _) => {
                self.end_by_network(EndReason::Remote);
            }
            // It may still be ringing, so the person can try again.
            (_, Phase::Incoming { answer, .. }) => *answer = Request::None,
            _ => {}
        }
    }

    fn activate(&mut self) {
        let (number, started, incoming) = match &self.calls.phase {
            Phase::Outgoing {
                number, started, ..
            } => (number, *started, false),
            Phase::Incoming {
                number, started, ..
            } => (number, *started, true),
            _ => return,
        };
        self.enter(Phase::Active {
            number: number.clone(),
            started,
            since: self.now.monotonic,
            incoming,
        });
    }

    /// Brings our view in line with the modem's list of calls.
    fn compare(&mut self, lines: &[String]) {
        if self.calls.releasing != Release::No {
            return;
        }
        let listed = lines.iter().filter_map(|l| Listed::parse(l));
        let (waiting, others): (Vec<_>, Vec<_>) = listed.partition(|c| c.status >= 4);
        let outgoing = match &self.calls.phase {
            Phase::Idle | Phase::Ended { .. } => return self.adopt(waiting, others),
            Phase::Incoming { .. } => {
                if others.iter().any(|c| c.incoming) {
                    self.activate();
                } else if let Some(call) = waiting.first() {
                    self.calls.absences = 0;
                    self.ringing(Some(&call.number));
                } else {
                    self.absent(EndReason::Remote);
                }
                return;
            }
            Phase::Outgoing { progress, .. } => {
                if !matches!(progress, Progress::Accepted | Progress::Alerting) {
                    return;
                }
                true
            }
            Phase::Active { incoming, .. } => !incoming,
        };
        match others.iter().find(|c| c.incoming != outgoing) {
            None => {
                let failed = matches!(self.calls.phase, Phase::Outgoing { .. });
                self.absent(if failed {
                    EndReason::Failed
                } else {
                    EndReason::Remote
                });
            }
            Some(call) => {
                self.calls.absences = 0;
                if let Phase::Outgoing { progress, .. } = &mut self.calls.phase {
                    if call.status <= 1 {
                        self.activate();
                    } else if call.status == 3 && *progress != Progress::Alerting {
                        *progress = Progress::Alerting;
                        self.calls_changed();
                    }
                }
            }
        }
        if let Some(call) = waiting.first() {
            self.second_call(Some(&call.number));
        }
    }

    fn absent(&mut self, reason: EndReason) {
        self.calls.absences += 1;
        if self.calls.absences >= 2 {
            self.end_by_network(reason);
        }
    }

    /// Takes over a call that outlived a restart of this service.
    fn adopt(&mut self, waiting: Vec<Listed>, others: Vec<Listed>) {
        let started = self.now.wall;
        if let Some(Listed {
            number,
            incoming,
            status,
        }) = others.into_iter().next()
        {
            self.enter(if status <= 1 {
                Phase::Active {
                    number,
                    started,
                    since: self.now.monotonic,
                    incoming,
                }
            } else {
                let progress = Progress::Accepted;
                Phase::Outgoing {
                    number,
                    started,
                    progress,
                }
            });
        } else if let Some(call) = waiting.into_iter().next() {
            self.offer(call.number);
        }
    }
}

/// One voice call in `+CLCC`.
struct Listed {
    incoming: bool,
    /// 0 active, 1 held, 2 dialling, 3 alerting, 4 incoming, 5 waiting.
    status: u8,
    number: String,
}

impl Listed {
    fn parse(line: &str) -> Option<Self> {
        let fields = fields(line);
        let [_, direction, status, mode, _, ..] = fields.as_slice() else {
            return None;
        };
        let status = status.parse().ok().filter(|s| *s <= 5)?;
        (*mode == "0").then(|| Listed {
            incoming: *direction == "1",
            status,
            number: clean_sender(fields.get(5).unwrap_or(&"")),
        })
    }
}
