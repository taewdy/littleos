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

/// Between attempts to end a call that the modem still lists.
const HANG_UP_AGAIN: u64 = SECOND;
/// A loss of registration this soon after `NO CARRIER` explains it.
const LOSS_WINDOW: u64 = 2 * SECOND;
/// Repeated signs of a second call that could not be rejected are ignored.
const SAME_CALL: u64 = 10 * SECOND;
const MAX_TONES: usize = 32;

#[derive(Default)]
pub(super) struct Calls {
    phase: Phase,
    /// Changes whenever `phase` starts to describe another call or none.
    current: u32,
    /// Next `AT+CLCC`.
    pub(super) poll_at: Option<u64>,
    /// Consecutive lists without the call.
    absences: u32,
    /// What the modem did is unknown: ask for its calls before anything else.
    check: bool,
    second: Option<Second>,
    ignore_second_until: u64,
    /// An incoming call seen while `ATD` had no answer yet.
    collision: Option<String>,
    tones: VecDeque<u8>,
    loss_explains_end_until: u64,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Release {
    Owed,
    Sent,
    /// The modem answered and is asked whether the call is gone.
    Checking {
        refused: bool,
    },
    /// The call is still there.
    Again(u64),
}

/// What the modem must be told next.
pub(super) enum Step {
    List,
    HangUp,
    RejectSecond,
    Dial,
    Answer,
    Tone,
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
    /// The person ended it. The modem has not confirmed that.
    Ending {
        number: String,
        started: Time,
        kind: CallKind,
        /// Set if it was active.
        since: Option<u64>,
        reason: EndReason,
        release: Release,
    },
    Ended {
        number: String,
        reason: EndReason,
        seconds: u32,
    },
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Progress {
    /// Not sent. It waits for the modem until the person cancels.
    Waiting,
    Sent,
    /// Sent without an answer.
    Unsure,
    Accepted,
    Alerting,
}

#[derive(PartialEq, Eq)]
enum Request {
    None,
    Owed,
    Sent,
    /// Sent without an answer.
    Unsure,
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
            Phase::Ending { number, .. } => CallState::Ending {
                number: number.clone(),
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

    pub(super) fn is_over(&self) -> bool {
        matches!(self.phase, Phase::Idle | Phase::Ended { .. })
    }

    pub(super) fn next_step(&self) -> Option<Step> {
        if let Phase::Ending {
            release: Release::Owed,
            ..
        } = self.phase
        {
            return Some(Step::HangUp);
        }
        if self.check {
            return Some(Step::List);
        }
        // While our call ends the other may still become ours to offer.
        let ending = matches!(self.phase, Phase::Ending { .. });
        if !ending && self.second.as_ref().is_some_and(|s| !s.sent) {
            return Some(Step::RejectSecond);
        }
        match &self.phase {
            Phase::Outgoing {
                progress: Progress::Waiting,
                ..
            } => Some(Step::Dial),
            Phase::Incoming {
                answer: Request::Owed,
                ..
            } => Some(Step::Answer),
            _ => (!self.tones.is_empty()).then_some(Step::Tone),
        }
    }
}

fn answered_kind(incoming: bool) -> CallKind {
    if incoming {
        CallKind::Incoming
    } else {
        CallKind::Outgoing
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
        self.enter(Phase::Outgoing {
            number,
            started: self.now.wall,
            progress: Progress::Waiting,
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
        let (number, started, kind, since) = match &mut self.calls.phase {
            Phase::Idle | Phase::Ended { .. } => return Err(Fault::WrongState),
            Phase::Ending { release, .. } => {
                if let Release::Again(_) = release {
                    *release = Release::Owed;
                }
                return Ok(());
            }
            // The modem never heard of it.
            Phase::Outgoing {
                progress: Progress::Waiting,
                ..
            } => {
                self.end(EndReason::Local);
                // The person is free for somebody who called meanwhile.
                if let Some(caller) = self.calls.second.take_if(|s| !s.sent) {
                    self.offer(caller.number);
                }
                return Ok(());
            }
            Phase::Outgoing {
                number, started, ..
            } => (number, *started, CallKind::Outgoing, None),
            Phase::Incoming {
                number, started, ..
            } => (number, *started, CallKind::Rejected, None),
            Phase::Active {
                number,
                started,
                since,
                incoming,
            } => (number, *started, answered_kind(*incoming), Some(*since)),
        };
        let number = core::mem::take(number);
        let reason = match kind {
            CallKind::Rejected => EndReason::Rejected,
            _ => EndReason::Local,
        };
        self.enter(Phase::Ending {
            number,
            started,
            kind,
            since,
            reason,
            release: Release::Owed,
        });
        if matches!(self.doing, Some(Purpose::Dial(_) | Purpose::Answer(_))) {
            let limit = self.now.monotonic.saturating_add(super::GRACE);
            self.engine.hurry(limit);
        }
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
        calls.check = false;
        calls.collision = None;
        calls.tones.clear();
        self.calls_changed();
    }

    fn seconds_since(&self, since: u64) -> u32 {
        let seconds = self.now.monotonic.saturating_sub(since) / SECOND;
        u32::try_from(seconds).unwrap_or(u32::MAX)
    }

    /// A call that the person ended keeps the reason for that.
    fn end(&mut self, reason: EndReason) {
        let (number, started, kind, since, reason) = match core::mem::take(&mut self.calls.phase) {
            Phase::Outgoing {
                number, started, ..
            } => {
                // It was never up, so there was no connection to lose.
                let reason = match reason {
                    EndReason::NetworkLost => EndReason::Failed,
                    reason => reason,
                };
                (number, started, CallKind::Outgoing, None, reason)
            }
            Phase::Incoming {
                number, started, ..
            } => (number, started, CallKind::Missed, None, reason),
            Phase::Active {
                number,
                started,
                since,
                incoming,
            } => (
                number,
                started,
                answered_kind(incoming),
                Some(since),
                reason,
            ),
            Phase::Ending {
                number,
                started,
                kind,
                since,
                reason,
                ..
            } => (number, started, kind, since, reason),
            over => {
                self.calls.phase = over;
                return;
            }
        };
        let seconds = since.map_or(0, |since| self.seconds_since(since));
        self.log_call(number.clone(), kind, started, seconds);
        self.enter(Phase::Ended {
            number,
            reason,
            seconds,
        });
    }

    fn log_call(&mut self, mut number: String, kind: CallKind, time: Time, seconds: u32) {
        // Taken over after a restart, it may be unknown whom the person called.
        if kind == CallKind::Outgoing && check::number(&number).is_err() {
            number.clear();
        }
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
        if rejecting || matches!(self.calls.phase, Phase::Ending { .. }) {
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
                Progress::Sent => {
                    let number = self.calls.collision.get_or_insert_default();
                    if number.is_empty() {
                        *number = known;
                    }
                }
                _ => self.second_call(caller),
            },
            Phase::Active { .. } => self.second_call(caller),
            Phase::Ending { .. } => {}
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
                    progress: Progress::Waiting
                        | Progress::Unsure
                        | Progress::Accepted
                        | Progress::Alerting,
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
        if self.calls.second.is_some() {
            // Either call may be meant. The list will tell.
            self.calls.poll_at = Some(self.now.monotonic);
            return;
        }
        let reason = match &self.calls.phase {
            Phase::Outgoing { progress, .. } => match (progress, outcome) {
                (Progress::Waiting | Progress::Unsure | Progress::Sent, _) => return,
                (_, Outcome::Busy) => EndReason::Busy,
                (_, Outcome::NoAnswer) => EndReason::NoAnswer,
                (Progress::Alerting, Outcome::NoCarrier) => EndReason::Rejected,
                _ => EndReason::Failed,
            },
            Phase::Incoming { .. } | Phase::Active { .. } => EndReason::Remote,
            // Confirms it. The person's reason is kept.
            Phase::Ending { .. } => return self.end(EndReason::Local),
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
            && let Some(explained) = match reason {
                EndReason::Remote => Some(EndReason::NetworkLost),
                // Nobody declined it: it never got through.
                EndReason::Rejected => Some(EndReason::Failed),
                _ => None,
            }
        {
            *reason = explained;
            self.calls_changed();
        }
    }

    pub(super) fn calls_lost(&mut self) {
        self.log_second();
        self.calls.ignore_second_until = 0;
        self.calls.collision = None;
        if let Phase::Outgoing { progress, .. } = &mut self.calls.phase {
            match progress {
                Progress::Waiting => return,
                // The dialling goes on when the modem is back.
                Progress::Sent | Progress::Unsure => return self.dial_unsure(),
                _ => {}
            }
        }
        self.end(EndReason::NetworkLost);
    }

    fn dial_unsure(&mut self) {
        if let Phase::Outgoing { progress, .. } = &mut self.calls.phase {
            *progress = Progress::Unsure;
            self.calls.check = true;
        }
    }

    fn log_second(&mut self) {
        if let Some(second) = self.calls.second.take() {
            self.log_call(second.number, CallKind::Missed, second.since, 0);
        }
    }

    pub(super) fn tick_calls(&mut self) {
        if let Phase::Ending { release, .. } = &mut self.calls.phase
            && matches!(release, Release::Again(at) if *at <= self.now.monotonic)
        {
            *release = Release::Owed;
        }
    }

    pub(super) fn calls_deadline(&self) -> Option<u64> {
        match self.calls.phase {
            Phase::Ending {
                release: Release::Again(at),
                ..
            } => Some(at),
            _ => None,
        }
    }

    pub(super) fn next_call_command(&mut self) -> Option<(Purpose, Command)> {
        let slow = |text: String, seconds: u64| Command {
            limit: seconds * SECOND,
            ..Command::new(text)
        };
        let step = self.calls.next_step()?;
        let calls = &mut self.calls;
        match (step, &mut calls.phase) {
            (Step::List, _) => Some(self.list_calls()),
            (Step::HangUp, Phase::Ending { release, .. }) => {
                *release = Release::Sent;
                Some((Purpose::HangUp(calls.current), slow("AT+CHUP".into(), 10)))
            }
            (Step::RejectSecond, phase) => {
                calls.second.as_mut()?.sent = true;
                // Before our call exists the other one is not a waiting call.
                let text = match phase {
                    Phase::Outgoing {
                        progress: Progress::Waiting,
                        ..
                    } => "AT+CHUP",
                    _ => "AT+CHLD=0",
                };
                Some((Purpose::RejectSecond, slow(text.into(), 10)))
            }
            (
                Step::Dial,
                Phase::Outgoing {
                    number, progress, ..
                },
            ) => {
                *progress = Progress::Sent;
                let command = Command {
                    is_call: true,
                    ..slow(format!("ATD{number};"), 30)
                };
                Some((Purpose::Dial(calls.current), command))
            }
            (Step::Answer, Phase::Incoming { answer, .. }) => {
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
                self.calls_listed();
                if call == self.calls.current && outcome == Outcome::Ok {
                    self.calls.check = false;
                    self.compare(lines);
                } else if call == self.calls.current && matches!(outcome, Outcome::Refused(_)) {
                    self.calls.check = false;
                    self.no_list();
                }
                self.schedule_poll();
            }
            Purpose::Dial(call) if call == self.calls.current => self.dialled(outcome),
            Purpose::Answer(call) if call == self.calls.current => self.answered(outcome),
            Purpose::HangUp(call) if call == self.calls.current => {
                if let Phase::Ending { release, .. } = &mut self.calls.phase {
                    let unknown = matches!(outcome, Outcome::TimedOut | Outcome::Cancelled);
                    *release = if unknown {
                        Release::Owed
                    } else {
                        let refused = outcome != Outcome::Ok;
                        Release::Checking { refused }
                    };
                    self.calls.check = !unknown;
                }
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
        if outcome == Outcome::NoCarrier && self.calls.collision.is_some() {
            // This may also mean that the caller gave up.
            return self.dial_unsure();
        }
        let collision = self.calls.collision.take();
        match outcome {
            // It never reached the modem, or may not have.
            Outcome::Cancelled => {
                if let Phase::Outgoing { progress, .. } = &mut self.calls.phase {
                    *progress = Progress::Waiting;
                }
                if let Some(number) = collision {
                    self.second_call(Some(&number));
                }
                return;
            }
            Outcome::TimedOut => return self.dial_unsure(),
            _ => {}
        }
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
        match outcome {
            _ if collision.is_some() => self.end(EndReason::Failed),
            Outcome::Busy => self.end(EndReason::Busy),
            Outcome::NoAnswer => self.end(EndReason::NoAnswer),
            _ => self.end_by_network(EndReason::Failed),
        }
        // A caller who could not be rejected may be why. The list will tell.
        self.calls.check = self.now.monotonic < self.calls.ignore_second_until;
        if let Some(number) = collision {
            self.offer(number);
        }
    }

    fn answered(&mut self, outcome: Outcome) {
        match (outcome, &mut self.calls.phase) {
            (Outcome::Ok, _) => self.activate(),
            (Outcome::NoCarrier | Outcome::Busy | Outcome::NoAnswer, _) => {
                self.end_by_network(EndReason::Remote);
            }
            (Outcome::Cancelled, Phase::Incoming { answer, .. }) => *answer = Request::Owed,
            (Outcome::TimedOut, Phase::Incoming { answer, .. }) => {
                *answer = Request::Unsure;
                self.calls.check = true;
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
        let listed = lines.iter().filter_map(|l| Listed::parse(l));
        let (waiting, others): (Vec<_>, Vec<_>) = listed.partition(|c| c.status >= 4);
        let time = self.now.monotonic;
        let outgoing = match &mut self.calls.phase {
            Phase::Idle | Phase::Ended { .. } => return self.adopt(waiting, others),
            Phase::Ending {
                number,
                kind,
                since,
                release,
                ..
            } => {
                let was_incoming = *kind != CallKind::Outgoing;
                let mut all = waiting.iter().chain(&others);
                let still_there = all.any(|c| {
                    c.incoming == was_incoming
                        && (since.is_none() || c.status < 4)
                        && (c.number == *number || c.number.is_empty() || number.is_empty())
                });
                if still_there {
                    *release = Release::Again(time.saturating_add(HANG_UP_AGAIN));
                } else {
                    self.end(EndReason::Local);
                    self.adopt(waiting, others);
                }
                return;
            }
            Phase::Incoming { answer, .. } => {
                let unsure = *answer == Request::Unsure;
                if unsure {
                    *answer = if waiting.is_empty() {
                        Request::None
                    } else {
                        Request::Owed
                    };
                }
                if others.iter().any(|c| c.incoming) {
                    self.activate();
                } else if let Some(call) = waiting.first() {
                    self.calls.absences = 0;
                    self.ringing(Some(&call.number));
                } else if self.absent(EndReason::Remote) {
                    self.adopt(waiting, others);
                }
                return;
            }
            Phase::Outgoing { progress, .. } => {
                match progress {
                    Progress::Waiting | Progress::Sent => return,
                    Progress::Unsure if others.iter().any(|c| !c.incoming) => {
                        *progress = Progress::Accepted;
                    }
                    // The modem refused it because of the caller.
                    Progress::Unsure if self.calls.collision.is_some() && !waiting.is_empty() => {
                        self.end(EndReason::Failed);
                        return self.adopt(waiting, others);
                    }
                    // It did not go out.
                    Progress::Unsure => *progress = Progress::Waiting,
                    Progress::Accepted | Progress::Alerting => {}
                }
                true
            }
            Phase::Active { incoming, .. } => !*incoming,
        };
        let waits = |phase: &Phase| matches!(phase, Phase::Outgoing { progress, .. } if *progress == Progress::Waiting);
        match others.iter().find(|c| c.incoming != outgoing) {
            None if waits(&self.calls.phase) => {}
            None => {
                let failed = matches!(self.calls.phase, Phase::Outgoing { .. });
                let reason = if failed {
                    EndReason::Failed
                } else {
                    EndReason::Remote
                };
                if self.absent(reason) {
                    return self.adopt(waiting, others);
                }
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

    /// The modem cannot say which calls it has.
    fn no_list(&mut self) {
        let time = self.now.monotonic;
        match &mut self.calls.phase {
            Phase::Ending {
                release: Release::Checking { refused: false },
                ..
            } => self.end(EndReason::Local),
            Phase::Ending { release, .. } => {
                *release = Release::Again(time.saturating_add(HANG_UP_AGAIN));
            }
            Phase::Outgoing { progress, .. } if *progress == Progress::Unsure => {
                *progress = Progress::Waiting;
            }
            Phase::Incoming { answer, .. } if *answer == Request::Unsure => {
                *answer = Request::None;
            }
            _ => {}
        }
    }

    /// True if that ends the call. One list may be older than the call.
    fn absent(&mut self, reason: EndReason) -> bool {
        self.calls.absences += 1;
        let ended = self.calls.absences >= 2;
        if ended {
            self.end_by_network(reason);
        }
        ended
    }

    /// Takes over a call that the modem has and this service does not know,
    /// such as one that outlived a restart.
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
            self.calls.second.take_if(|s| !s.sent);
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
