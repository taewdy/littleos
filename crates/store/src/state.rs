//! Everything stored, in memory.
use crate::journal::{Limits, OpenError};
use crate::record::{self, Record};
use alloc::string::String;
use alloc::vec::Vec;
use littleos_proto::{
    CallRecord, Contact, Fault, Id, Language, MAX_CONTACTS, Message, Reader, Settings, Sharing,
};

pub const MAX_MESSAGES: usize = 10_000;
pub const MAX_CALLS: usize = 500;

pub struct State {
    /// With their sort keys, in display order.
    contacts: Vec<(String, Contact)>,
    /// In ID order, which is the order they were first saved. So are calls.
    pub messages: Vec<Message>,
    pub calls: Vec<CallRecord>,
    pub settings: Settings,
    pub sharing: Sharing,
    pub next_id: Id,
    /// Snapshot size of contacts and messages, and of calls.
    pub content_bytes: usize,
    pub call_bytes: usize,
}

impl Default for State {
    /// What a new phone starts with.
    fn default() -> Self {
        Self {
            contacts: Vec::new(),
            // Taken once, so growth never needs a second large block of heap.
            messages: Vec::with_capacity(MAX_MESSAGES),
            calls: Vec::new(),
            settings: Settings {
                language: Language::English,
                large_text: false,
                dark: false,
                clock_24h: true,
                utc_offset_minutes: 0,
            },
            sharing: Sharing {
                enabled: false,
                recipients: Vec::new(),
                interval_minutes: 60,
                last_sent: None,
            },
            next_id: 1,
            content_bytes: 0,
            call_bytes: 0,
        }
    }
}

/// Replaces or inserts in ID order. Returns the replaced item.
fn put<T>(list: &mut Vec<T>, item: T, id: fn(&T) -> Id) -> Option<T> {
    match list.binary_search_by_key(&id(&item), id) {
        Ok(at) => Some(core::mem::replace(&mut list[at], item)),
        Err(at) => {
            list.insert(at, item);
            None
        }
    }
}

fn find<T>(list: &[T], wanted: Id, id: fn(&T) -> Id) -> Option<&T> {
    let at = list.binary_search_by_key(&wanted, id).ok()?;
    list.get(at)
}

impl State {
    pub fn contacts(&self) -> impl ExactSizeIterator<Item = &Contact> {
        self.contacts.iter().map(|(_, contact)| contact)
    }

    pub fn contact(&self, id: Id) -> Option<&Contact> {
        self.contacts().find(|c| c.id == id)
    }

    pub fn message(&self, id: Id) -> Option<&Message> {
        find(&self.messages, id, |m| m.id)
    }

    pub fn call(&self, id: Id) -> Option<&CallRecord> {
        find(&self.calls, id, |c| c.id)
    }

    fn remove_contact(&mut self, id: Id) {
        let at = self.contacts.iter().position(|(_, c)| c.id == id);
        if let Some(at) = at {
            let (_, old) = self.contacts.remove(at);
            self.content_bytes -= record::contact_size(&old);
        }
    }

    fn used(&mut self, id: Id) {
        self.next_id = self.next_id.max(id.saturating_add(1));
    }

    /// Total: a record about something absent does nothing.
    pub fn apply(&mut self, record: Record) {
        match record {
            Record::Contact(contact) => {
                self.used(contact.id);
                self.remove_contact(contact.id);
                self.content_bytes += record::contact_size(&contact);
                let key = contact.name.to_lowercase();
                let at = self
                    .contacts
                    .partition_point(|(k, c)| (k, c.id) < (&key, contact.id));
                self.contacts.insert(at, (key, contact));
            }
            Record::DeleteContact(id) => self.remove_contact(id),
            Record::Message(message) => {
                self.used(message.id);
                self.content_bytes += record::message_size(&message);
                if let Some(old) = put(&mut self.messages, message, |m| m.id) {
                    self.content_bytes -= record::message_size(&old);
                }
            }
            Record::MessageStates(state, ids) => {
                for id in ids {
                    if let Ok(at) = self.messages.binary_search_by_key(&id, |m| m.id) {
                        self.messages[at].state = state;
                    }
                }
            }
            Record::DeleteMessages(ids) => {
                let bytes = &mut self.content_bytes;
                self.messages.retain(|m| {
                    let keep = ids.binary_search(&m.id).is_err();
                    if !keep {
                        *bytes -= record::message_size(m);
                    }
                    keep
                });
            }
            Record::Call(call) => {
                self.used(call.id);
                self.call_bytes += record::call_size(&call);
                if let Some(old) = put(&mut self.calls, call, |c| c.id) {
                    self.call_bytes -= record::call_size(&old);
                }
            }
            Record::DeleteCalls(ids) => {
                let bytes = &mut self.call_bytes;
                self.calls.retain(|c| {
                    let keep = ids.binary_search(&c.id).is_err();
                    if !keep {
                        *bytes -= record::call_size(c);
                    }
                    keep
                });
            }
            Record::CallsSeen => self.calls.iter_mut().for_each(|c| c.unseen = false),
            Record::Settings(settings) => self.settings = settings,
            Record::Sharing(sharing) => self.sharing = sharing,
            Record::NextId(id) => self.next_id = self.next_id.max(id),
        }
    }

    /// Applies one frame read from disk. The limits bound memory for any disk.
    pub fn load(&mut self, body: &[u8], limits: Limits) -> Result<(), OpenError> {
        let mut r = Reader::new(body);
        while !r.is_empty() {
            self.apply(Record::decode(&mut r)?);
        }
        let fits = self.content_bytes <= limits.content
            && self.call_bytes <= limits.calls
            && self.contacts.len() <= MAX_CONTACTS
            && self.messages.len() <= MAX_MESSAGES
            && self.calls.len() <= MAX_CALLS;
        if fits {
            Ok(())
        } else {
            Err(OpenError::Corrupt)
        }
    }

    /// Records that rebuild this state from nothing, one at a time.
    pub fn snapshot(&self) -> impl Iterator<Item = Result<Vec<u8>, Fault>> {
        let fixed = [
            Record::NextId(self.next_id),
            Record::Settings(self.settings),
            Record::Sharing(self.sharing.clone()),
        ];
        let contacts = self.contacts().cloned().map(Record::Contact);
        let messages = self.messages.iter().cloned().map(Record::Message);
        let calls = self.calls.iter().cloned().map(Record::Call);
        let all = fixed.into_iter().chain(contacts).chain(messages);
        all.chain(calls).map(|record| record.encode())
    }
}
