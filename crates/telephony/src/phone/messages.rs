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
    Time, check,
};

/// How long a message waits for a network before it fails.
const NETWORK_WAIT: u64 = 30 * SECOND;
const RETRY_AFTER: u64 = 5 * SECOND;
/// Gives the modem time to notice that it was not acknowledged.
const REDELIVER_AFTER: u64 = 10 * SECOND;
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

    outbox: VecDeque<Outgoing>,
    /// Since when nothing can be sent.
    blocked_since: Option<u64>,
    tracked: VecDeque<Tracked>,

    inbox: Inbox,
    waiting: VecDeque<Arrived>,
    storing: Option<Storing>,
    /// PDUs stored lately, in case one is delivered again.
    remembered: VecDeque<String>,
    /// Positive or negative answers owed to the modem.
    owed: VecDeque<bool>,
    /// Counts connections. An answer is only valid on the one it arrived on.
    connection: u32,
}

#[derive(Clone)]
enum Task {
    /// Finds messages whose sending was interrupted.
    ListInterrupted,
    MarkInterrupted(Id),
    SaveOutgoing {
        token: u64,
        number: String,
        text: String,
        time: Time,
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
}

struct Outgoing {
    id: Id,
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
    connection: u32,
}

struct Storing {
    entry: Entry,
    index: usize,
    pdu: String,
    connection: u32,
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

    // Sending

    pub(super) fn send_sms(
        &mut self,
        token: u64,
        number: String,
        text: String,
    ) -> Result<(), Fault> {
        check::number(&number)?;
        check::text(&text)?;
        self.outbox_room()?;
        self.messages.tasks.push_back(Task::SaveOutgoing {
            token,
            number,
            text,
            time: self.now.wall,
        });
        Ok(())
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

    /// The message is being sent, or a change to its state is still to be stored.
    fn is_handling(&self, id: Id) -> bool {
        let m = &self.messages;
        m.outbox.iter().any(|o| o.id == id)
            || m.tasks.iter().chain(&m.asked).chain(&m.later).any(|t| {
                matches!(t, Task::SetState(i, ..) | Task::MarkRetried { id: i, .. }
                    | Task::FindRetried { id: i, .. } if *i == id)
            })
    }

    fn enqueue(&mut self, id: Id, number: String, text: &str) -> Result<(), Fault> {
        // The ID ties the parts together, so a retry can complete a message the
        // other phone has in part.
        let parts = pdu::submit(&number, text, id as u8)?;
        self.messages.outbox.push_back(Outgoing {
            id,
            number,
            parts,
            next: 0,
            queued_at: self.now.monotonic,
        });
        Ok(())
    }

    fn set_state(&mut self, id: Id, state: MessageState, report: Option<u32>) {
        let superseded = |t: &Task| matches!(t, Task::SetState(i, _, None) if *i == id);
        self.messages.later.retain(|t| !superseded(t));
        let task = Task::SetState(id, state, report);
        self.messages.tasks.push_back(task);
    }

    pub(super) fn next_acknowledgement(&mut self) -> Option<(Purpose, Command)> {
        let positive = self.messages.owed.pop_front()?;
        let text = if positive { "AT+CNMA=1" } else { "AT+CNMA=2" };
        Some((Purpose::Acknowledge, Command::new(text)))
    }

    pub(super) fn next_message_command(&mut self) -> Option<(Purpose, Command)> {
        if self.is_sms_blocked() || self.calls.is_urgent() {
            return None;
        }
        let outgoing = self.messages.outbox.front()?;
        let part = outgoing.parts.get(outgoing.next)?;
        let command = Command {
            payload: Some(part.hex.clone()),
            ..Command::query(format!("AT+CMGS={}", part.length), "+CMGS")
        };
        Some((Purpose::SendPart, command))
    }

    /// After a time-out the part may or may not have gone out. It is never sent
    /// again without the person asking.
    pub(super) fn part_done(&mut self, outcome: Outcome, lines: &[String]) {
        let m = &mut self.messages;
        let Some(outgoing) = m.outbox.front_mut() else {
            return;
        };
        let id = outgoing.id;
        if outcome != Outcome::Ok {
            m.outbox.pop_front();
            self.set_state(id, MessageState::Failed, None);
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
            m.outbox.pop_front();
            self.set_state(id, MessageState::Sent, None);
            if self.is_delivered(id) {
                self.set_state(id, MessageState::Delivered, None);
            }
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
        let oldest = self.messages.outbox.front()?.queued_at;
        Some(blocked.max(oldest).saturating_add(NETWORK_WAIT))
    }

    // Receiving

    pub(super) fn received(&mut self, pdu: &str, length: usize) {
        let m = &mut self.messages;
        // The modem sends one at a time. Any excess is not acknowledged and
        // so comes again.
        if m.waiting.len() < MAX_WAITING {
            m.waiting.push_back(Arrived {
                pdu: pdu.into(),
                length,
                connection: m.connection,
            });
        }
    }

    fn acknowledge(&mut self, positive: bool, connection: u32) {
        if connection == self.messages.connection && self.session != Session::Down {
            self.messages.owed.push_back(positive);
        }
    }

    pub(super) fn acknowledgements_lost(&mut self) {
        self.messages.owed.clear();
        self.messages.connection = self.messages.connection.wrapping_add(1);
    }

    fn take_arrived(&mut self) {
        while self.messages.storing.is_none() {
            let Some(arrived) = self.messages.waiting.pop_front() else {
                return;
            };
            let Arrived {
                pdu,
                length,
                connection,
            } = arrived;
            match pdu::decode(&pdu, length) {
                None => self.acknowledge(false, connection),
                Some(Incoming::Report(report)) => self.report(report, connection),
                Some(Incoming::Deliver(deliver)) => {
                    if self.messages.remembered.contains(&pdu) {
                        self.acknowledge(true, connection);
                        continue;
                    }
                    let time = self.arrival_time(deliver.time);
                    let now = self.now.monotonic;
                    match self.messages.inbox.offer(deliver, time, now) {
                        None => self.acknowledge(true, connection),
                        Some((entry, index)) => {
                            self.messages.storing = Some(Storing {
                                entry,
                                index,
                                pdu,
                                connection,
                            });
                            self.store_next();
                        }
                    }
                }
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
            m.remembered.push_back(done.pdu);
            m.inbox.stored(done.entry);
            self.acknowledge(true, done.connection);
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
            _ => {
                if let Some(failed) = self.messages.storing.take() {
                    self.messages.inbox.not_stored(failed.entry, failed.index);
                    self.expect_redelivery();
                }
            }
        }
    }

    fn expect_redelivery(&mut self) {
        self.routing_at = Some(self.now.monotonic.saturating_add(REDELIVER_AFTER));
    }

    fn report(&mut self, report: pdu::Report, connection: u32) {
        // References wrap at 256, so the newest message with this one is meant.
        let found = self.messages.tracked.iter_mut().rev().find_map(|t| {
            let part = t
                .parts
                .iter_mut()
                .rev()
                .find(|(r, _)| *r == report.reference)?;
            same_number(&t.number, &report.recipient).then_some((t.id, part))
        });
        let Some((id, part)) = found else {
            return self.acknowledge(true, connection);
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
            Some(state) if !sending => self.set_state(id, state, Some(connection)),
            _ => self.acknowledge(true, connection),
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
        let transient = matches!(
            fault,
            Some(Fault::Storage | Fault::Unavailable | Fault::Full)
        );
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
                number,
                text,
                ..
            } => {
                let outcome = match reply {
                    DataReply::Id(id) => self.enqueue(id, number, &text).map(|()| id),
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
                            Some(m) => self.enqueue(id, m.number, &m.text),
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
                    if let Some(connection) = report {
                        self.acknowledge(true, connection);
                    }
                    self.messages_changed();
                } else if report.is_some() {
                    // The report comes again and repeats this.
                    self.expect_redelivery();
                } else {
                    self.do_later(task);
                }
            }
            Task::SaveIncoming(message) => self.incoming_saved(message, reply),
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
            if let Some(outgoing) = self.messages.outbox.pop_front() {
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

    pub(super) fn messages_deadline(&self) -> Option<u64> {
        let m = &self.messages;
        [
            m.later_at,
            m.recover_at,
            m.inbox.deadline(),
            self.outbox_limit(),
        ]
        .into_iter()
        .flatten()
        .min()
    }
}

/// Networks may report a national number in international form or the reverse.
fn same_number(a: &str, b: &str) -> bool {
    const SIGNIFICANT: usize = 8;
    let tail = |s: &str| {
        s.len()
            .checked_sub(SIGNIFICANT)
            .and_then(|at| s.get(at..).map(String::from))
    };
    a == b || tail(a).is_some() && tail(a) == tail(b)
}
