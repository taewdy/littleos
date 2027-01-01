//! The data service: contacts, messages, call log, settings and sharing policy
//! (CON-001, MSG-001, PRI-001), kept in memory and in a crash-safe journal.
//!
//! Damage to the disk costs what was damaged, not the rest. The person is told and
//! location sharing is turned off, because its end may be what was lost.
//!
//! The disk layout is durable: see `docs/architecture/storage-format.md`.
//!
//! Limits. Contacts, messages and calls share about two thirds of one region,
//! at most 4 MiB. Within that: 500 contacts, 10,000 messages, 500 calls, and a
//! sixteenth reserved for the call log. A message or contact that does not fit
//! is refused with `Full` and nothing is removed to make room. A new call
//! removes the oldest calls. Reading, deleting, state changes, settings and
//! sharing always fit.
//!
//! Heap: under 7 MiB at every limit at once, measured by `tests/memory.rs`.
#![no_std]
#![forbid(unsafe_code)]

extern crate alloc;

mod journal;
mod order;
mod pace;
mod record;
mod service;
mod state;
mod threads;

pub use journal::{Disk, DiskError, MIN_SECTORS, OpenError};
pub use service::{Answers, Service};
pub use state::{MAX_CALLS, MAX_MESSAGES};

use alloc::vec;
use alloc::vec::Vec;
use core::cmp::Reverse;
use journal::Journal;
use littleos_abi::manifest::Program;
use littleos_abi::notify::{
    CALLS_CHANGED, CONTACTS_CHANGED, HEALTH_CHANGED, MESSAGES_CHANGED, SETTINGS_CHANGED,
    SHARING_CHANGED,
};
use littleos_proto::{
    CallRecord, Contact, DataReply, DataRequest, Fault, Id, MAX_CONTACTS, Message, MessageState,
    Settings, Sharing, Thread, Writer, check, number, page,
};
use pace::Sliced;
use record::{Record, Recovery};
use state::State;

/// A notification to send after the reply. Every program that may read the
/// changed data is told, including the one that changed it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Notice {
    pub to: Program,
    pub bits: u64,
}

pub struct Store<D: Disk> {
    journal: Journal<D>,
    state: State,
}

impl<D: Disk> core::fmt::Debug for Store<D> {
    /// Leaves out the contents, which are private.
    fn fmt(&self, f: &mut core::fmt::Formatter) -> core::fmt::Result {
        f.write_str("Store")
    }
}

/// The reply and the notification bits of what changed.
type Outcome = Result<(DataReply, u64), Fault>;

impl<D: Disk> Store<D> {
    /// Formats a blank disk and repairs a damaged one of ours. Never writes to any
    /// other disk.
    /// Takes as long as the disk is large: a service uses `opening`.
    pub fn open(disk: D) -> Result<Self, OpenError> {
        let mut opening = Self::opening(disk);
        loop {
            if let Some(result) = opening.step() {
                return result;
            }
        }
    }

    /// The same in slices of bounded work. Dropping it part way does no harm.
    fn opening<'a>(disk: D) -> Sliced<'a, Result<Self, OpenError>>
    where
        D: 'a,
    {
        Sliced::new(async {
            let mut state = State::default();
            let journal = Journal::open(disk, &mut state).await?;
            Ok(Self { journal, state })
        })
    }

    /// A change is durable before this returns. `Storage` means it was not made.
    pub fn handle(&mut self, sender: Program, request: DataRequest) -> (DataReply, Vec<Notice>) {
        if !request.permits(sender) {
            return (DataReply::Fault(Fault::Denied), Vec::new());
        }
        self.journal.settle();
        let full = self.messages_full();
        match self.run(request) {
            Ok((reply, mut changed)) => {
                if self.messages_full() != full {
                    changed |= HEALTH_CHANGED;
                }
                (reply, notices(changed))
            }
            Err(fault) => (DataReply::Fault(fault), Vec::new()),
        }
    }

    /// For when no request is waiting. Marks the newest change as durable, so that
    /// later damage to it is not taken for an interrupted write.
    pub fn idle(&mut self) {
        self.journal.mark();
    }

    fn run(&mut self, request: DataRequest) -> Outcome {
        let state = &self.state;
        let reply = match request {
            DataRequest::ListContacts { offset } => DataReply::Contacts {
                total: state.contacts().len() as u32,
                items: page(state.contacts().skip(offset as usize).cloned()),
            },
            DataRequest::GetContact { id } => {
                DataReply::Contact(state.contact(id).ok_or(Fault::NotFound)?.clone())
            }
            DataRequest::ListThreads { offset } => self.list_threads(offset),
            DataRequest::ListMessages { number, offset } => {
                let home = state.home_country;
                let mut all: Vec<_> = order::places(&state.messages)
                    .filter(|(_, m)| number::same(&m.number, &number, home))
                    .collect();
                all.sort_unstable_by_key(|(place, _)| Reverse(*place));
                DataReply::Messages {
                    total: all.len() as u32,
                    items: page(
                        all.into_iter()
                            .skip(offset as usize)
                            .map(|(_, m)| m.clone()),
                    ),
                }
            }
            DataRequest::ListSending => {
                let sending = || {
                    let all = state.messages.iter();
                    all.filter(|m| m.state == MessageState::Sending)
                };
                DataReply::Messages {
                    total: sending().count() as u32,
                    items: page(sending().cloned()),
                }
            }
            DataRequest::ListCalls { offset } => {
                let mut all: Vec<_> = order::places(&state.calls).collect();
                all.sort_unstable_by_key(|(place, _)| Reverse(*place));
                DataReply::Calls {
                    total: all.len() as u32,
                    items: page(
                        all.into_iter()
                            .skip(offset as usize)
                            .map(|(_, c)| c.clone()),
                    ),
                }
            }
            DataRequest::Counts => DataReply::Counts {
                unread: state.messages.iter().filter(|m| is_unread(m)).count() as u32,
                missed: state.calls.iter().filter(|c| c.unseen).count() as u32,
            },
            DataRequest::GetSettings => DataReply::Settings(state.settings),
            DataRequest::GetSharing => DataReply::Sharing(state.sharing.clone()),
            DataRequest::GetHealth => DataReply::Health {
                recovered: state.recovery.unseen,
                messages_full: self.messages_full(),
                home_country: state.home_country,
            },
            DataRequest::AcknowledgeRecovery => return self.acknowledge_recovery(),
            DataRequest::SetHomeCountry { code } => return self.set_home_country(code),
            DataRequest::SaveContact { contact } => return self.save_contact(contact),
            DataRequest::DeleteContact { id } => return self.delete_contact(id),
            DataRequest::SaveMessage { message } => return self.save_message(message),
            DataRequest::SetMessageState { id, state } => {
                return self.set_message_state(id, state);
            }
            DataRequest::MarkRead { number } => return self.mark_read(&number),
            DataRequest::DeleteThread { number } => return self.delete_thread(&number),
            DataRequest::SaveCall { call } => return self.save_call(call),
            DataRequest::MarkCallsSeen => return self.mark_calls_seen(),
            DataRequest::SetSettings { settings } => return self.set_settings(settings),
            DataRequest::SetSharing { sharing } => return self.set_sharing(sharing),
        };
        Ok((reply, 0))
    }

    /// Makes the records durable as one unit, then applies them. Replay uses the
    /// same `apply`, so memory equals what a restart would load.
    fn commit(&mut self, records: Vec<Record>) -> Result<(), Fault> {
        let mut body = Writer::new();
        records.iter().for_each(|record| record.put(&mut body));
        // Who receives the location must survive damage to the newest frame, which
        // otherwise looks like an interrupted write.
        let twice = records.iter().any(|r| matches!(r, Record::Sharing(_)));
        self.journal.append(&body.finish()?, twice, &self.state)?;
        for record in records {
            self.state.apply(record);
        }
        Ok(())
    }

    fn id_for(&self, id: Id) -> Result<Id, Fault> {
        match id {
            0 if self.state.next_id == Id::MAX => Err(Fault::Full),
            0 => Ok(self.state.next_id),
            id => Ok(id),
        }
    }

    /// Checks that a contact or message fits in place of `old` bytes.
    fn make_room(&self, new: usize, old: usize) -> Result<(), Fault> {
        let used = self.state.content_bytes - old + new;
        if new <= old || used <= self.journal.limits().content {
            Ok(())
        } else {
            Err(Fault::Full)
        }
    }

    /// Whether the longest message would be refused.
    fn messages_full(&self) -> bool {
        self.state.messages.len() >= MAX_MESSAGES
            || self.state.next_id == Id::MAX
            || self.make_room(record::MAX_MESSAGE, 0).is_err()
    }

    /// The sharing policy without this contact, if that is a change.
    fn unshared(&self, id: Id) -> Option<Record> {
        let old = &self.state.sharing;
        if !old.recipients.contains(&id) {
            return None;
        }
        let mut sharing = old.clone();
        sharing.recipients.retain(|r| *r != id);
        sharing.enabled &= !sharing.recipients.is_empty();
        Some(Record::Sharing(sharing))
    }

    /// Changes a contact and, in the same frame, perhaps the sharing policy.
    fn commit_contact(&mut self, contact: Record, sharing: Option<Record>) -> Result<u64, Fault> {
        let changed = match sharing {
            Some(_) => CONTACTS_CHANGED | SHARING_CHANGED,
            None => CONTACTS_CHANGED,
        };
        self.commit([contact].into_iter().chain(sharing).collect())?;
        Ok(changed)
    }

    fn save_contact(&mut self, mut contact: Contact) -> Outcome {
        check::name(&contact.name)?;
        check::number(&contact.number)?;
        let old = self.state.contact(contact.id);
        match old {
            None if contact.id != 0 => return Err(Fault::NotFound),
            None if self.state.contacts().len() >= MAX_CONTACTS => return Err(Fault::Full),
            Some(old) if *old == contact => return Ok((DataReply::Id(contact.id), 0)),
            _ => {}
        }
        self.make_room(
            record::contact_size(&contact),
            old.map_or(0, record::contact_size),
        )?;
        // The new number may be somebody else's, who was never agreed to.
        let moved = old.is_some_and(|old| old.number != contact.number);
        let sharing = moved.then(|| self.unshared(contact.id)).flatten();
        contact.id = self.id_for(contact.id)?;
        let reply = DataReply::Id(contact.id);
        let changed = self.commit_contact(Record::Contact(contact), sharing)?;
        Ok((reply, changed))
    }

    fn delete_contact(&mut self, id: Id) -> Outcome {
        self.state.contact(id).ok_or(Fault::NotFound)?;
        let changed = self.commit_contact(Record::DeleteContact(id), self.unshared(id))?;
        Ok((DataReply::Done, changed))
    }

    fn save_message(&mut self, mut message: Message) -> Outcome {
        if is_received(message.state) {
            check::sender(&message.number)?;
            check::received_text(&message.text)?;
        } else {
            check::number(&message.number)?;
            check::text(&message.text)?;
        }
        let old = self.state.message(message.id);
        match old {
            None if message.id != 0 => return Err(Fault::NotFound),
            None if self.state.messages.len() >= MAX_MESSAGES => return Err(Fault::Full),
            Some(old) if *old == message => return Ok((DataReply::Id(message.id), 0)),
            _ => {}
        }
        self.make_room(
            record::message_size(&message),
            old.map_or(0, record::message_size),
        )?;
        message.id = self.id_for(message.id)?;
        let reply = DataReply::Id(message.id);
        self.commit(vec![Record::Message(message)])?;
        Ok((reply, MESSAGES_CHANGED))
    }

    fn set_message_state(&mut self, id: Id, new: MessageState) -> Outcome {
        let old = self.state.message(id).ok_or(Fault::NotFound)?.state;
        let early_retry = new == MessageState::Sending && old != MessageState::Failed;
        if early_retry || is_received(old) != is_received(new) {
            return Err(Fault::WrongState);
        }
        if old == new {
            return Ok((DataReply::Done, 0));
        }
        self.commit(vec![Record::MessageStates(new, vec![id])])?;
        Ok((DataReply::Done, MESSAGES_CHANGED))
    }

    fn list_threads(&self, offset: u32) -> DataReply {
        let mut threads = threads::threads(&self.state.messages, self.state.home_country);
        threads.sort_unstable_by_key(|t| Reverse(t.place));
        DataReply::Threads {
            total: threads.len() as u32,
            items: page(threads.iter().skip(offset as usize).map(|t| Thread {
                number: t.number.into(),
                last: t.last.clone(),
                unread: t.unread,
            })),
        }
    }

    /// Everything in the same thread as `number`, in ID order.
    fn thread(&self, number: &str) -> Vec<&Message> {
        threads::thread(&self.state.messages, number, self.state.home_country)
    }

    fn mark_read(&mut self, number: &str) -> Outcome {
        let thread = self.thread(number).into_iter();
        let ids: Vec<Id> = thread.filter(|m| is_unread(m)).map(|m| m.id).collect();
        if ids.is_empty() {
            return Ok((DataReply::Done, 0));
        }
        self.commit(vec![Record::MessageStates(MessageState::ReceivedRead, ids)])?;
        Ok((DataReply::Done, MESSAGES_CHANGED))
    }

    fn delete_thread(&mut self, number: &str) -> Outcome {
        let ids: Vec<Id> = self.thread(number).iter().map(|m| m.id).collect();
        if ids.is_empty() {
            return Err(Fault::NotFound);
        }
        self.commit(vec![Record::DeleteMessages(ids)])?;
        Ok((DataReply::Done, MESSAGES_CHANGED))
    }

    fn save_call(&mut self, mut call: CallRecord) -> Outcome {
        check::call(&call)?;
        let old = self.state.call(call.id);
        match old {
            None if call.id != 0 => return Err(Fault::NotFound),
            Some(old) if *old == call => return Ok((DataReply::Id(call.id), 0)),
            _ => {}
        }
        // Oldest first means first saved, because the clock may have been wrong.
        let mut count = self.state.calls.len() + old.is_none() as usize;
        let mut bytes =
            self.state.call_bytes + record::call_size(&call) - old.map_or(0, record::call_size);
        let mut pruned = Vec::new();
        for oldest in self.state.calls.iter().filter(|c| c.id != call.id) {
            if count <= MAX_CALLS && bytes <= self.journal.limits().calls {
                break;
            }
            pruned.push(oldest.id);
            count -= 1;
            bytes -= record::call_size(oldest);
        }
        call.id = self.id_for(call.id)?;
        let reply = DataReply::Id(call.id);
        let mut records = Vec::new();
        if !pruned.is_empty() {
            records.push(Record::DeleteCalls(pruned));
        }
        records.push(Record::Call(call));
        self.commit(records)?;
        Ok((reply, CALLS_CHANGED))
    }

    fn mark_calls_seen(&mut self) -> Outcome {
        if !self.state.calls.iter().any(|c| c.unseen) {
            return Ok((DataReply::Done, 0));
        }
        self.commit(vec![Record::CallsSeen])?;
        Ok((DataReply::Done, CALLS_CHANGED))
    }

    fn set_settings(&mut self, settings: Settings) -> Outcome {
        check::settings(&settings)?;
        if self.state.settings == settings {
            return Ok((DataReply::Done, 0));
        }
        self.commit(vec![Record::Settings(settings)])?;
        Ok((DataReply::Done, SETTINGS_CHANGED))
    }

    fn set_sharing(&mut self, mut sharing: Sharing) -> Outcome {
        check::sharing(&sharing)?;
        // The caller's list may predate a deletion.
        sharing
            .recipients
            .retain(|id| self.state.contact(*id).is_some());
        sharing.enabled &= !sharing.recipients.is_empty();
        if self.state.sharing == sharing {
            return Ok((DataReply::Done, 0));
        }
        self.commit(vec![Record::Sharing(sharing)])?;
        Ok((DataReply::Done, SHARING_CHANGED))
    }

    fn acknowledge_recovery(&mut self) -> Outcome {
        if !self.state.recovery.unseen {
            return Ok((DataReply::Done, 0));
        }
        self.commit(vec![Record::Recovery(Recovery {
            unseen: false,
            ..self.state.recovery
        })])?;
        Ok((DataReply::Done, HEALTH_CHANGED))
    }

    fn set_home_country(&mut self, code: u16) -> Outcome {
        if !number::is_country_code(code) {
            return Err(Fault::Invalid);
        }
        if self.state.home_country == Some(code) {
            return Ok((DataReply::Done, 0));
        }
        self.commit(vec![Record::HomeCountry(code)])?;
        // Conversations are grouped by it.
        Ok((DataReply::Done, HEALTH_CHANGED | MESSAGES_CHANGED))
    }
}

fn is_received(state: MessageState) -> bool {
    matches!(
        state,
        MessageState::ReceivedUnread | MessageState::ReceivedRead
    )
}

fn is_unread(message: &Message) -> bool {
    message.state == MessageState::ReceivedUnread
}

/// For clients that could not read anything until now.
fn all_notices() -> Vec<Notice> {
    notices(u64::MAX)
}

fn notices(changed: u64) -> Vec<Notice> {
    let everyone = CONTACTS_CHANGED | SETTINGS_CHANGED;
    [
        (Program::Phone, everyone | HEALTH_CHANGED),
        (Program::Location, everyone | SHARING_CHANGED),
        (
            Program::Ui,
            everyone | SHARING_CHANGED | MESSAGES_CHANGED | CALLS_CHANGED | HEALTH_CHANGED,
        ),
    ]
    .into_iter()
    .map(|(to, reads)| Notice {
        to,
        bits: changed & reads,
    })
    .filter(|notice| notice.bits != 0)
    .collect()
}
