//! SMS, MSG-001. Nothing received is acknowledged before it is durable, and
//! nothing is sent before it is stored as `Sending`.
use super::{Phone, Purpose, Session};
use crate::at::{Command, Outcome, SECOND, fields};
use crate::inbox::{Entry, Inbox, Record};
use crate::pdu::{self, Incoming, Submit};
use alloc::collections::VecDeque;
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;
use littleos_abi::manifest::Program;
use littleos_abi::notify;
use littleos_proto::{
    CallRecord, DataReply, DataRequest, Fault, Id, MAX_PAGE, Message, MessageState, PhoneReply,
    Time, check, number,
};

/// How long a message waits for a network before it fails.
const NETWORK_WAIT: u64 = 30 * SECOND;
const RETRY_AFTER: u64 = 5 * SECOND;
/// After a new session an identical message counts as a repetition this long.
const REDELIVERED_WITHIN: u64 = 60 * SECOND;
/// Two rounds of location messages.
const MAX_OUTCOMES: usize = 2 * crate::sharing::MAX_RECIPIENTS;
/// Between a refusal of the data service and trying again because it says that
/// something changed. That could be a consequence of the refusal.
const LEAST_PAUSE: u64 = SECOND / 4;
/// All of them fit the first page of `ListSending`.
const MAX_OUTBOX: usize = MAX_PAGE;
const MAX_TRACKED: usize = 64;
const MAX_WAITING: usize = 8;
const MAX_REMEMBERED: usize = 16;
const MAX_LATER: usize = 32;
/// 1 January 2020. An earlier wall clock has not been set.
const PLAUSIBLE: Time = 1_577_836_800;

#[derive(Default)]
pub(super) struct Messages {
    /// Data requests, one at a time and in order.
    tasks: VecDeque<Task>,
    asked: Option<Task>,
    /// Writes that failed and are repeated at `later_at`.
    later: Vec<Task>,
    later_at: Option<u64>,
    recover_at: Option<u64>,
    /// Delivery reports that could not be stored. Together with a failed
    /// `storing` they are tried again at `again_at`.
    unstored_reports: Vec<Task>,
    again_at: Option<u64>,
    refused_at: u64,
    /// Refusals in a row.
    refusals: u32,

    outbox: VecDeque<Outgoing>,
    /// Since when nothing can be sent.
    blocked_since: Option<u64>,
    tracked: VecDeque<Tracked>,
    late: Option<Late>,
    /// Of the SIM. For comparing numbers.
    home: Option<u16>,

    inbox: Inbox,
    waiting: VecDeque<Arrived>,
    storing: Option<Storing>,
    /// PDUs that were stored and may be delivered again. A whole message is
    /// forgotten when the modem confirms its acknowledgement.
    remembered: VecDeque<Stored>,
    /// The answer owed to the modem.
    owed: Option<Acknowledgement>,
    /// What became of the latest messages of the location service. None if nobody
    /// knows: the modem had it, and gave no result.
    outcomes: VecDeque<(Id, Option<MessageState>)>,
    /// The one in flight.
    acknowledging: Option<Acknowledgement>,
    /// Counts deliveries and sessions. An answer belongs to the latest delivery
    /// only: the modem starts no other before one is settled.
    delivery: u32,
    /// The PDU of the latest delivery.
    latest: String,
}

struct Acknowledgement {
    positive: bool,
    pdu: String,
    /// Once this is confirmed, the same PDU again is another message.
    is_final: bool,
}

struct Stored {
    pdu: String,
    is_part: bool,
    /// The modem delivers again soon after a new session or not at all.
    until: Option<u64>,
}

/// A part that was submitted and has no result yet, although the modem was
/// needed for something else or the time was up.
struct Late {
    id: Id,
    /// When the message counts as failed.
    fail_at: Option<u64>,
    /// The failed message, in case the result comes after all.
    failed: Option<Outgoing>,
}

#[derive(Clone)]
enum Task {
    /// Finds messages whose sending was interrupted.
    ListInterrupted,
    MarkInterrupted(Id),
    SaveOutgoing {
        token: u64,
        sender: Program,
        number: String,
        text: String,
        time: Time,
        cancelled: bool,
    },
    MarkRetried {
        token: u64,
        id: Id,
    },
    FindRetried {
        token: u64,
        id: Id,
    },
    /// The second field is set if a delivery report is acknowledged by this.
    SetState(Id, MessageState, Option<u32>),
    /// Writes the next changed record of `storing`.
    SaveIncoming(Message),
    SaveCall(CallRecord),
    SetHomeCountry(u16),
}

struct Outgoing {
    id: Id,
    sender: Program,
    /// No further part may go out.
    cancelled: bool,
    number: String,
    parts: Vec<Submit>,
    next: usize,
    queued_at: u64,
}

struct Tracked {
    id: Id,
    number: String,
    total: usize,
    /// Reference given by the modem, and whether that part was delivered.
    parts: Vec<(u8, bool)>,
}

struct Arrived {
    pdu: String,
    length: usize,
    delivery: u32,
}

struct Storing {
    /// Part of a longer message. Another one would have another reference, so
    /// the same part again is always a repetition.
    is_part: bool,
    entry: Entry,
    index: usize,
    pdu: String,
    delivery: u32,
    /// The data service refused. Nothing is given up: it is tried again.
    failed: bool,
}

/// Trying again later may help.
fn is_transient(fault: Fault) -> bool {
    matches!(fault, Fault::Storage | Fault::Unavailable | Fault::Full)
}

impl Phone {
    pub(super) fn recover_messages(&mut self) {
        self.messages.recover_at = None;
        self.messages.tasks.push_back(Task::ListInterrupted);
    }

    fn messages_changed(&mut self) {
        self.notify(Program::Ui, notify::MESSAGES_CHANGED);
    }

    pub(super) fn save_call(&mut self, call: CallRecord) {
        self.messages.tasks.push_back(Task::SaveCall(call));
    }

    pub(super) fn set_home_country(&mut self, code: u16) {
        if self.messages.home != Some(code) {
            self.messages.home = Some(code);
            self.messages.tasks.push_back(Task::SetHomeCountry(code));
        }
    }

    // Sending

    pub(super) fn send_sms(
        &mut self,
        sender: Program,
        token: u64,
        number: String,
        text: String,
    ) -> Result<(), Fault> {
        check::number(&number)?;
        check::text(&text)?;
        self.outbox_room()?;
        self.messages.tasks.push_back(Task::SaveOutgoing {
            token,
            sender,
            number,
            text,
            time: self.now.wall,
            cancelled: false,
        });
        Ok(())
    }

    /// Cancels what the location service queued, and returns how many messages
    /// can no longer be stopped. All others fail and are not sent again unless
    /// the person asks.
    pub(super) fn cancel_queued(&mut self) -> u32 {
        const SENDER: Program = Program::Location;
        let mut kept = VecDeque::new();
        for mut task in core::mem::take(&mut self.messages.tasks) {
            match &mut task {
                Task::SaveOutgoing { sender, token, .. } if *sender == SENDER => {
                    self.reply(*token, PhoneReply::Fault(Fault::WrongState));
                }
                _ => kept.push_back(task),
            }
        }
        self.messages.tasks = kept;
        if let Some(Task::SaveOutgoing {
            sender, cancelled, ..
        }) = &mut self.messages.asked
        {
            *cancelled = *sender == SENDER;
        }
        // One that was given up may still go out.
        let given_up = self.messages.late.as_ref().and_then(|l| l.failed.as_ref());
        let mut in_flight = u32::from(given_up.is_some_and(|o| o.sender == SENDER));
        let mut kept = VecDeque::new();
        for mut outgoing in core::mem::take(&mut self.messages.outbox) {
            if outgoing.sender != SENDER {
                kept.push_back(outgoing);
                continue;
            }
            let running = self.doing == Some(Purpose::SendPart(outgoing.id));
            let submitted = self.is_running(outgoing.id) && !(running && self.engine.cancel());
            in_flight += u32::from(submitted || outgoing.next > 0);
            if running || submitted {
                outgoing.cancelled = true;
                kept.push_back(outgoing);
            } else {
                self.set_state(outgoing.id, MessageState::Failed, None);
            }
        }
        self.messages.outbox = kept;
        in_flight
    }

    /// The modem has a part of it without a result.
    fn is_running(&self, id: Id) -> bool {
        self.doing == Some(Purpose::SendPart(id))
            || self.messages.late.as_ref().is_some_and(|l| l.id == id)
    }

    pub(super) fn retry_sms(&mut self, token: u64, id: Id) -> Result<(), Fault> {
        if self.is_handling(id) {
            return Err(Fault::WrongState);
        }
        self.outbox_room()?;
        let task = Task::MarkRetried { token, id };
        self.messages.tasks.push_back(task);
        Ok(())
    }

    fn outbox_room(&self) -> Result<(), Fault> {
        let m = &self.messages;
        let coming = m.tasks.iter().chain(&m.asked).filter(|t| {
            matches!(
                t,
                Task::SaveOutgoing { .. } | Task::MarkRetried { .. } | Task::FindRetried { .. }
            )
        });
        if m.outbox.len() + coming.count() < MAX_OUTBOX {
            Ok(())
        } else {
            Err(Fault::Full)
        }
    }

    /// The person asked to send it again, but it is not in the outbox yet.
    fn is_handling_retry(&self, id: Id) -> bool {
        let m = &self.messages;
        m.tasks.iter().chain(&m.asked).any(|t| {
            matches!(t, Task::MarkRetried { id: i, .. }
                | Task::FindRetried { id: i, .. } if *i == id)
        })
    }

    /// The message is being sent, or a change to its state is still to be stored.
    fn is_handling(&self, id: Id) -> bool {
        self.messages.outbox.iter().any(|o| o.id == id)
            || self.state_changes().any(|t| {
                matches!(t, Task::SetState(i, ..) | Task::MarkRetried { id: i, .. }
                    | Task::FindRetried { id: i, .. } if *i == id)
            })
    }

    fn enqueue(
        &mut self,
        sender: Program,
        id: Id,
        number: String,
        text: &str,
    ) -> Result<(), Fault> {
        // The ID ties the parts together, so a retry can complete a message the
        // other phone has in part.
        let parts = pdu::submit(&number, text, id as u8)?;
        self.messages.outbox.push_back(Outgoing {
            id,
            sender,
            cancelled: false,
            number,
            parts,
            next: 0,
            queued_at: self.now.monotonic,
        });
        Ok(())
    }

    /// Only for messages of the location service in this run whose fate is known.
    pub(super) fn outcome(&self, id: Id) -> Option<MessageState> {
        let state = self.messages.outcomes.iter().find(|(i, _)| *i == id)?.1;
        // One that was given up may still turn out to be sent.
        let late = self.messages.late.as_ref();
        let is_open = late.is_some_and(|l| l.id == id && l.failed.is_some());
        if is_open {
            Some(MessageState::Sending)
        } else {
            state
        }
    }

    fn set_outcome(&mut self, id: Id, state: Option<MessageState>) {
        let mut outcomes = self.messages.outcomes.iter_mut();
        if let Some(outcome) = outcomes.find(|(i, _)| *i == id) {
            outcome.1 = state;
            self.notify(Program::Location, notify::MESSAGES_CHANGED);
        }
    }

    fn set_state(&mut self, id: Id, state: MessageState, report: Option<u32>) {
        self.set_outcome(id, Some(state));
        let superseded = |t: &Task| matches!(t, Task::SetState(i, _, None) if *i == id);
        self.messages.later.retain(|t| !superseded(t));
        let same = |t: &Task| matches!(t, Task::SetState(i, ..) if *i == id);
        self.messages.unstored_reports.retain(|t| !same(t));
        let task = Task::SetState(id, state, report);
        self.messages.tasks.push_back(task);
    }

    pub(super) fn next_acknowledgement(&mut self) -> Option<(Purpose, Command)> {
        let owed = self.messages.owed.take()?;
        let text = if owed.positive {
            "AT+CNMA=1"
        } else {
            "AT+CNMA=2"
        };
        self.messages.acknowledging = Some(owed);
        Some((Purpose::Acknowledge, Command::new(text)))
    }

    pub(super) fn acknowledged(&mut self, confirmed: bool) {
        if let Some(done) = self.messages.acknowledging.take()
            && confirmed
            && done.is_final
        {
            self.messages.remembered.retain(|s| s.pdu != done.pdu);
        }
    }

    pub(super) fn next_message_command(&mut self) -> Option<(Purpose, Command)> {
        // The result of an earlier part could be taken for that of this one.
        if self.is_sms_blocked() || self.in_call() || self.engine.overdue().is_some() {
            return None;
        }
        let outgoing = self.messages.outbox.front()?;
        let part = outgoing.parts.get(outgoing.next)?;
        let command = Command {
            payload: Some(part.hex.clone()),
            ..Command::query(format!("AT+CMGS={}", part.length), "+CMGS")
        };
        Some((Purpose::SendPart(outgoing.id), command))
    }

    /// Without a result the part may or may not have gone out. It is never sent
    /// again without the person asking.
    pub(super) fn part_done(&mut self, id: Id, outcome: Outcome, lines: &[String]) {
        let m = &mut self.messages;
        let Some(at) = m.outbox.iter().position(|o| o.id == id) else {
            return;
        };
        let outgoing = &mut m.outbox[at];
        if outcome == Outcome::Cancelled && !outgoing.cancelled {
            return;
        }
        if outcome != Outcome::Ok {
            m.outbox.remove(at);
            self.set_state(id, MessageState::Failed, None);
            if outcome == Outcome::TimedOut {
                self.set_outcome(id, None);
            }
            return;
        }
        if outgoing.next == 0 {
            m.tracked.retain(|t| t.id != id);
            if m.tracked.len() == MAX_TRACKED {
                m.tracked.pop_front();
            }
            m.tracked.push_back(Tracked {
                id,
                number: outgoing.number.clone(),
                total: outgoing.parts.len(),
                parts: Vec::new(),
            });
        }
        let reference = lines.first().and_then(|l| fields(l).first()?.parse().ok());
        if let Some(reference) = reference
            && let Some(tracked) = m.tracked.iter_mut().find(|t| t.id == id)
        {
            tracked.parts.push((reference, false));
        }
        outgoing.next += 1;
        if outgoing.next == outgoing.parts.len() {
            m.outbox.remove(at);
            self.set_state(id, MessageState::Sent, None);
            if self.is_delivered(id) {
                self.set_state(id, MessageState::Delivered, None);
            }
        } else if outgoing.cancelled {
            m.outbox.remove(at);
            self.set_state(id, MessageState::Failed, None);
        }
    }

    /// The part was given up. It fails at `limit`.
    pub(super) fn await_late_result(&mut self, id: Id, limit: u64) {
        self.messages.late = Some(Late {
            id,
            fail_at: Some(limit),
            failed: None,
        });
    }

    pub(super) fn late_result(&mut self, outcome: Outcome, lines: &[String]) {
        let Some(late) = self.messages.late.take() else {
            return;
        };
        if let Some(failed) = late.failed {
            // Shown as failed meanwhile. If it was the last part, the message
            // went out after all, and a retry that has not started is needless.
            let last = failed.next + 1 == failed.parts.len();
            let outbox = &mut self.messages.outbox;
            let retried = outbox.iter().position(|o| o.id == late.id);
            let elsewhere = retried.is_none() && self.is_handling_retry(late.id);
            if outcome != Outcome::Ok || !last || elsewhere {
                let went_out = outcome == Outcome::Ok && last;
                let state = if went_out {
                    MessageState::Sent
                } else {
                    MessageState::Failed
                };
                self.set_outcome(late.id, Some(state));
                return;
            }
            if let Some(at) = retried {
                self.messages.outbox.remove(at);
            }
            self.messages.outbox.push_front(failed);
        }
        self.part_done(late.id, outcome, lines);
    }

    /// The connection is gone, and any late result with it.
    pub(super) fn late_result_lost(&mut self) {
        if let Some(late) = self.messages.late.take() {
            if late.fail_at.is_some() {
                self.part_done(late.id, Outcome::TimedOut, &[]);
            } else {
                self.set_outcome(late.id, None);
            }
        }
    }

    pub(super) fn tick_overdue(&mut self) {
        let time = self.now.monotonic;
        if let Some(late) = &mut self.messages.late
            && late.fail_at.take_if(|at| time >= *at).is_some()
        {
            let id = late.id;
            let outbox = &mut self.messages.outbox;
            if let Some(at) = outbox.iter().position(|o| o.id == id) {
                late.failed = outbox.remove(at);
                self.set_state(id, MessageState::Failed, None);
            }
        }
        if self.engine.expire_overdue(time) {
            self.late_result_lost();
        }
    }

    fn is_delivered(&self, id: Id) -> bool {
        let tracked = self.messages.tracked.iter().find(|t| t.id == id);
        tracked.is_some_and(|t| t.parts.len() == t.total && t.parts.iter().all(|(_, d)| *d))
    }

    fn is_sms_blocked(&self) -> bool {
        self.session != Session::Ready || !self.sms_ready || !self.is_registered()
    }

    fn outbox_limit(&self) -> Option<u64> {
        let blocked = self.messages.blocked_since?;
        let oldest = self.messages.outbox.get(self.oldest_waiting()?)?.queued_at;
        Some(blocked.max(oldest).saturating_add(NETWORK_WAIT))
    }

    /// Only the result can end a message the modem is working on.
    fn oldest_waiting(&self) -> Option<usize> {
        let outbox = &self.messages.outbox;
        outbox.iter().position(|o| !self.is_running(o.id))
    }

    // Receiving

    pub(super) fn received(&mut self, pdu: &str, length: usize) {
        let crossed = |a: &Acknowledgement| a.pdu == pdu;
        if self.messages.acknowledging.as_ref().is_some_and(crossed) {
            // Sent again before the modem saw the acknowledgement, which
            // settles it. A second one would be taken for the next message.
            return;
        }
        self.acknowledgements_lost();
        let m = &mut self.messages;
        m.latest = pdu.into();
        // Not stored yet, so the modem gave up and delivers it again.
        if let Some(storing) = m.storing.as_mut().filter(|s| s.pdu == pdu) {
            storing.delivery = m.delivery;
            return;
        }
        if let Some(waiting) = m.waiting.iter_mut().find(|a| a.pdu == pdu) {
            waiting.delivery = m.delivery;
            return;
        }
        // The modem sends one at a time. Any excess is not acknowledged and
        // so comes again.
        if m.waiting.len() < MAX_WAITING {
            m.waiting.push_back(Arrived {
                pdu: pdu.into(),
                length,
                delivery: m.delivery,
            });
        }
    }

    /// `is_final` as in `Acknowledgement`.
    fn acknowledge(&mut self, positive: bool, delivery: u32, is_final: bool) {
        if delivery == self.messages.delivery && self.session != Session::Down {
            self.messages.owed = Some(Acknowledgement {
                positive,
                pdu: self.messages.latest.clone(),
                is_final,
            });
        }
    }

    /// The modem waits for an answer to the latest delivery, and will get one.
    pub(super) fn owes_acknowledgement(&self) -> bool {
        let m = &self.messages;
        let latest = |delivery: u32| delivery == m.delivery;
        m.owed.is_some()
            || m.acknowledging.is_some()
            || m.storing.as_ref().is_some_and(|s| latest(s.delivery))
            || m.waiting.iter().any(|a| latest(a.delivery))
            || self
                .state_changes()
                .any(|t| matches!(t, Task::SetState(_, _, Some(d)) if latest(*d)))
    }

    /// Everything still to be written, whether or not it failed before.
    fn state_changes(&self) -> impl Iterator<Item = &Task> {
        let m = &self.messages;
        let waiting = m.later.iter().chain(&m.unstored_reports);
        m.tasks.iter().chain(&m.asked).chain(waiting)
    }

    pub(super) fn acknowledgements_lost(&mut self) {
        self.messages.owed = None;
        self.messages.delivery = self.messages.delivery.wrapping_add(1);
    }

    fn take_arrived(&mut self) {
        while self.messages.storing.is_none() {
            let Some(arrived) = self.messages.waiting.pop_front() else {
                return;
            };
            let Arrived {
                pdu,
                length,
                delivery,
            } = arrived;
            match pdu::decode(&pdu, length) {
                None => self.acknowledge(false, delivery, false),
                Some(Incoming::Report(report)) => self.report(report, delivery),
                Some(Incoming::Deliver(deliver)) => {
                    let is_part = deliver.concat.is_some();
                    if self.is_stored(&pdu) {
                        self.acknowledge(true, delivery, !is_part);
                        continue;
                    }
                    let time = self.arrival_time(deliver.time);
                    let now = self.now.monotonic;
                    match self.messages.inbox.offer(deliver, time, now) {
                        None => self.acknowledge(true, delivery, false),
                        Some((entry, index)) => {
                            self.messages.storing = Some(Storing {
                                is_part,
                                entry,
                                index,
                                pdu,
                                delivery,
                                failed: false,
                            });
                            self.store_next();
                        }
                    }
                }
            }
        }
    }

    fn is_stored(&self, pdu: &str) -> bool {
        let time = self.now.monotonic;
        let known = |s: &Stored| s.pdu == pdu && s.until.is_none_or(|at| time < at);
        self.messages.remembered.iter().any(known)
    }

    /// What the modem still has from an earlier session comes now.
    pub(super) fn redelivery_begins(&mut self) {
        let until = self.now.monotonic.saturating_add(REDELIVERED_WITHIN);
        for stored in &mut self.messages.remembered {
            if !stored.is_part {
                stored.until = Some(until);
            }
        }
    }

    /// The service centre's time, but never in our future, so that a
    /// conversation keeps its order.
    fn arrival_time(&self, stamped: Option<Time>) -> Time {
        match stamped {
            Some(time) if self.now.wall < PLAUSIBLE => time,
            Some(time) => time.min(self.now.wall),
            None => self.now.wall,
        }
    }

    /// Queues the next record that differs from what is stored, or finishes.
    fn store_next(&mut self) {
        let Some(storing) = &mut self.messages.storing else {
            return;
        };
        let entry = &mut storing.entry;
        for (i, piece) in entry.pieces().into_iter().enumerate() {
            if i == entry.records.len() {
                entry.records.push(Record::default());
            }
            let record = &entry.records[i];
            if record.id == 0 || record.text != piece {
                let message = Message {
                    id: record.id,
                    number: entry.sender.clone(),
                    text: piece,
                    time: entry.time,
                    state: MessageState::ReceivedUnread,
                };
                self.messages.tasks.push_back(Task::SaveIncoming(message));
                return;
            }
        }
        if let Some(done) = self.messages.storing.take() {
            let m = &mut self.messages;
            if m.remembered.len() == MAX_REMEMBERED {
                m.remembered.pop_front();
            }
            m.remembered.push_back(Stored {
                pdu: done.pdu,
                is_part: done.is_part,
                until: None,
            });
            m.inbox.stored(done.entry);
            m.refusals = 0;
            self.acknowledge(true, done.delivery, !done.is_part);
            self.messages_changed();
        }
    }

    fn incoming_saved(&mut self, saved: Message, reply: DataReply) {
        let Some(storing) = &mut self.messages.storing else {
            return;
        };
        let records = &mut storing.entry.records;
        let Some(record) = records
            .iter_mut()
            .find(|r| r.id == saved.id && (saved.id != 0 || r.text.is_empty()))
        else {
            return;
        };
        match reply {
            DataReply::Id(id) if id != 0 => {
                // A growing message keeps its ID.
                *record = Record {
                    id,
                    text: saved.text,
                };
                self.store_next();
            }
            // The person deleted it meanwhile. Store it anew.
            DataReply::Fault(Fault::NotFound) if saved.id != 0 => {
                *record = Record::default();
                self.store_next();
            }
            DataReply::Fault(fault) if !is_transient(fault) => {
                // It is not acknowledged, so the modem keeps it.
                if let Some(refused) = self.messages.storing.take() {
                    self.messages.inbox.not_stored(refused.entry, refused.index);
                }
            }
            _ => {
                storing.failed = true;
                self.save_again_later();
            }
        }
    }

    /// The modem may still wait for an acknowledgement, so this begins soon.
    fn save_again_later(&mut self) {
        let m = &mut self.messages;
        let after = (SECOND << m.refusals.min(8)).min(RETRY_AFTER);
        m.refusals = m.refusals.saturating_add(1);
        m.refused_at = self.now.monotonic;
        m.again_at = Some(self.now.monotonic.saturating_add(after));
    }

    /// The data service has something to tell. It may be ready now.
    pub(super) fn save_again_soon(&mut self) {
        let m = &mut self.messages;
        if let Some(at) = &mut m.again_at {
            *at = m.refused_at.saturating_add(LEAST_PAUSE);
        }
        self.save_again();
    }

    fn save_again(&mut self) {
        let m = &mut self.messages;
        let time = self.now.monotonic;
        if m.again_at.take_if(|at| time >= *at).is_none() {
            return;
        }
        m.tasks.extend(m.unstored_reports.drain(..));
        if let Some(storing) = m.storing.as_mut().filter(|s| s.failed) {
            storing.failed = false;
            self.store_next();
        }
    }

    fn report(&mut self, report: pdu::Report, delivery: u32) {
        let home = self.messages.home;
        // References wrap at 256, so the newest message with this one is meant.
        let found = self.messages.tracked.iter_mut().rev().find_map(|t| {
            let part = t
                .parts
                .iter_mut()
                .rev()
                .find(|(r, _)| *r == report.reference)?;
            number::same(&t.number, &report.recipient, home).then_some((t.id, part))
        });
        let Some((id, part)) = found else {
            return self.acknowledge(true, delivery, false);
        };
        let state = match report.outcome {
            pdu::Outcome::Pending => None,
            pdu::Outcome::Failed => Some(MessageState::Failed),
            pdu::Outcome::Delivered => {
                part.1 = true;
                self.is_delivered(id).then_some(MessageState::Delivered)
            }
        };
        // While parts are still going out, only the whole result counts.
        let sending = self.messages.outbox.iter().any(|o| o.id == id);
        match state {
            Some(state) if !sending => self.set_state(id, state, Some(delivery)),
            _ => self.acknowledge(true, delivery, false),
        }
    }

    // Data service

    pub(super) fn start_data(&mut self) {
        self.take_arrived();
        if self.messages.asked.is_some() {
            return;
        }
        let Some(task) = self.messages.tasks.pop_front() else {
            return;
        };
        let request = match task.clone() {
            Task::ListInterrupted | Task::FindRetried { .. } => DataRequest::ListSending,
            Task::MarkInterrupted(id) => DataRequest::SetMessageState {
                id,
                state: MessageState::Failed,
            },
            Task::MarkRetried { id, .. } => DataRequest::SetMessageState {
                id,
                state: MessageState::Sending,
            },
            Task::SetState(id, state, _) => DataRequest::SetMessageState { id, state },
            Task::SaveOutgoing {
                number, text, time, ..
            } => DataRequest::SaveMessage {
                message: Message {
                    id: 0,
                    number,
                    text,
                    time,
                    state: MessageState::Sending,
                },
            },
            Task::SaveIncoming(message) => DataRequest::SaveMessage { message },
            Task::SaveCall(call) => DataRequest::SaveCall { call },
            Task::SetHomeCountry(code) => DataRequest::SetHomeCountry { code },
        };
        self.messages.asked = Some(task);
        self.actions.push_back(super::Action::Data(request));
    }

    pub(super) fn on_data(&mut self, reply: DataReply) {
        let Some(task) = self.messages.asked.take() else {
            return;
        };
        let fault = match reply {
            DataReply::Fault(fault) => Some(fault),
            _ => None,
        };
        let transient = fault.is_some_and(is_transient);
        match task {
            Task::ListInterrupted => self.interrupted(reply),
            Task::MarkInterrupted(_) => match fault {
                None | Some(Fault::NotFound) => self.messages_changed(),
                Some(_) => {
                    // Start over later rather than fail on each of them.
                    self.messages
                        .tasks
                        .retain(|t| !matches!(t, Task::MarkInterrupted(_) | Task::ListInterrupted));
                    self.recover_later();
                }
            },
            Task::SaveOutgoing {
                token,
                sender,
                number,
                text,
                cancelled,
                ..
            } => {
                let outcome = match reply {
                    DataReply::Id(id) if cancelled => {
                        self.set_state(id, MessageState::Failed, None);
                        Err(Fault::WrongState)
                    }
                    DataReply::Id(id) => {
                        if sender == Program::Location {
                            let outcomes = &mut self.messages.outcomes;
                            if outcomes.len() == MAX_OUTCOMES {
                                outcomes.pop_front();
                            }
                            outcomes.push_back((id, Some(MessageState::Sending)));
                        }
                        self.enqueue(sender, id, number, &text).map(|()| id)
                    }
                    DataReply::Fault(fault) => {
                        // It may have been stored although the answer was lost.
                        self.recover_later();
                        Err(fault)
                    }
                    _ => Err(Fault::Unavailable),
                };
                self.queued(token, outcome);
            }
            Task::MarkRetried { token, id } => match fault {
                None => {
                    let find = Task::FindRetried { token, id };
                    self.messages.tasks.push_front(find);
                }
                Some(fault) => {
                    if transient {
                        self.recover_later();
                    }
                    self.queued(token, Err(fault));
                }
            },
            Task::FindRetried { token, id } => {
                let outcome = match reply {
                    DataReply::Messages { total, items } => {
                        let hidden = total as usize > items.len();
                        match items.into_iter().find(|m| m.id == id) {
                            Some(m) => self.enqueue(Program::Ui, id, m.number, &m.text),
                            None if hidden => Err(Fault::Full),
                            None => Err(Fault::NotFound),
                        }
                    }
                    DataReply::Fault(fault) => Err(fault),
                    _ => Err(Fault::Unavailable),
                };
                if outcome.is_err() {
                    self.set_state(id, MessageState::Failed, None);
                }
                self.queued(token, outcome.map(|()| id));
            }
            Task::SetState(_, _, report) => {
                if !transient {
                    if let Some(delivery) = report {
                        self.messages.refusals = 0;
                        self.acknowledge(true, delivery, false);
                    }
                    self.messages_changed();
                } else if report.is_some() {
                    let m = &mut self.messages;
                    if m.unstored_reports.len() == MAX_LATER {
                        m.unstored_reports.remove(0);
                    }
                    m.unstored_reports.push(task);
                    self.save_again_later();
                } else {
                    self.do_later(task);
                }
            }
            Task::SaveIncoming(message) => self.incoming_saved(message, reply),
            Task::SetHomeCountry(_) if transient => self.do_later(task),
            Task::SetHomeCountry(_) => {}
            Task::SaveCall(_) => {
                if transient {
                    self.do_later(task);
                } else {
                    self.notify(Program::Ui, notify::CALLS_CHANGED);
                }
            }
        }
    }

    fn queued(&mut self, token: u64, outcome: Result<Id, Fault>) {
        let reply = match outcome {
            Ok(id) => {
                self.messages_changed();
                PhoneReply::Queued(id)
            }
            Err(fault) => PhoneReply::Fault(fault),
        };
        self.reply(token, reply);
    }

    fn do_later(&mut self, task: Task) {
        let m = &mut self.messages;
        // A newer state for the same message makes this one obsolete.
        if let Task::SetState(id, ..) = &task
            && m.tasks
                .iter()
                .any(|t| matches!(t, Task::SetState(i, ..) if i == id))
        {
            return;
        }
        if m.later.len() == MAX_LATER {
            m.later.remove(0);
        }
        m.later.push(task);
        let at = self.now.monotonic.saturating_add(RETRY_AFTER);
        m.later_at.get_or_insert(at);
    }

    fn recover_later(&mut self) {
        let at = self.now.monotonic.saturating_add(RETRY_AFTER);
        self.messages.recover_at = Some(at);
    }

    /// Messages in `Sending` that nobody is sending were interrupted. Whether
    /// they went out is unknown, so the person decides.
    fn interrupted(&mut self, reply: DataReply) {
        let DataReply::Messages { total, items } = reply else {
            return self.recover_later();
        };
        let hidden = total as usize > items.len();
        let lost: Vec<Id> = items
            .iter()
            .map(|m| m.id)
            .filter(|id| !self.is_handling(*id))
            .collect();
        if hidden {
            if lost.is_empty() {
                self.recover_later();
            } else {
                self.messages.tasks.push_front(Task::ListInterrupted);
            }
        }
        for id in lost.into_iter().rev() {
            self.messages.tasks.push_front(Task::MarkInterrupted(id));
        }
    }

    pub(super) fn tick_messages(&mut self) {
        let time = self.now.monotonic;
        self.messages.inbox.expire(time);
        while self.outbox_limit().is_some_and(|at| time >= at) {
            let expired = self.oldest_waiting();
            if let Some(outgoing) = expired.and_then(|at| self.messages.outbox.remove(at)) {
                self.set_state(outgoing.id, MessageState::Failed, None);
            }
        }
        let m = &mut self.messages;
        if m.later_at.take_if(|at| time >= *at).is_some() {
            m.tasks.extend(m.later.drain(..));
        }
        if m.recover_at.is_some_and(|at| time >= at) {
            self.recover_messages();
        }
        self.save_again();
    }

    pub(super) fn update_blocked(&mut self) {
        let blocked = self.is_sms_blocked();
        let since = &mut self.messages.blocked_since;
        if blocked {
            since.get_or_insert(self.now.monotonic);
        } else {
            *since = None;
        }
    }

    pub(super) fn late_deadline(&self) -> Option<u64> {
        self.messages.late.as_ref()?.fail_at
    }

    pub(super) fn messages_deadline(&self) -> Option<u64> {
        let m = &self.messages;
        [
            m.later_at,
            m.recover_at,
            m.again_at,
            m.inbox.deadline(),
            self.outbox_limit(),
        ]
        .into_iter()
        .flatten()
        .min()
    }
}
