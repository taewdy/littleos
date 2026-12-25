//! Everything stored, in memory.
use crate::journal::{Limits, OpenError};
use crate::pace::Pace;
use crate::record::{self, Entry, Record, Recovery};
use alloc::string::String;
use alloc::vec::Vec;
use littleos_proto::{
    CallRecord, Contact, Id, Language, MAX_CONTACTS, Message, Reader, Settings, Sharing, Theme,
};

pub const MAX_MESSAGES: usize = 10_000;
pub const MAX_CALLS: usize = 500;

/// Lost changes may have used IDs that nothing on the disk mentions any more. Each
/// took a sector, and the disk's two regions have 32,768.
const ID_JUMP: Id = 1 << 20;

pub struct State {
    /// With their sort keys, in display order.
    contacts: Vec<(String, Contact)>,
    /// In ID order, which is the order they were first saved. So are calls.
    pub messages: Vec<Message>,
    pub calls: Vec<CallRecord>,
    pub settings: Settings,
    pub sharing: Sharing,
    pub next_id: Id,
    pub recovery: Recovery,
    pub home_country: Option<u16>,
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
                large_text: true,
                theme: Theme::Light,
                clock_24h: true,
                utc_offset_minutes: 0,
            },
            sharing: Sharing {
                enabled: false,
                recipients: Vec::new(),
                interval_minutes: 60,
                last_tried: None,
                last_sent: None,
            },
            next_id: 1,
            recovery: Recovery::default(),
            home_country: None,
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

    /// Total: a record about something absent does nothing.
    pub fn apply(&mut self, record: Record) {
        self.next_id = self.next_id.max(record.highest_id().saturating_add(1));
        match record {
            Record::Contact(contact) => {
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
            Record::NextId(_) => {}
            Record::Recovery(recovery) => self.recovery = recovery,
            Record::HomeCountry(code) => self.home_country = Some(code),
        }
    }

    /// Applies one frame read from disk. The limits bound memory for any disk.
    pub async fn load(
        &mut self,
        body: &[u8],
        limits: Limits,
        pace: &mut Pace,
    ) -> Result<(), OpenError> {
        self.replay(body, pace).await?;
        if self.contacts_fit() && self.messages_fit(limits) && self.calls_fit(limits) {
            Ok(())
        } else {
            Err(OpenError::Corrupt)
        }
    }

    async fn replay(&mut self, body: &[u8], pace: &mut Pace) -> Result<(), OpenError> {
        let mut r = Reader::new(body);
        while !r.is_empty() {
            let record = Record::decode(&mut r)?;
            let work = self.work(&record);
            self.apply(record);
            pace.spend(work).await;
        }
        Ok(())
    }

    /// What applying a record costs beyond its own size, which was counted when it
    /// was read. Deleting looks at every item, and inserting moves later ones.
    fn work(&self, record: &Record) -> usize {
        const LOOK: usize = 16;
        const MOVE: usize = 8;
        match record {
            Record::Contact(_) | Record::DeleteContact(_) => self.contacts.len() * LOOK,
            Record::DeleteMessages(_) => self.messages.len() * LOOK,
            Record::DeleteCalls(_) | Record::CallsSeen => self.calls.len() * LOOK,
            Record::Message(m) if self.messages.last().is_some_and(|l| l.id > m.id) => {
                self.messages.len() * MOVE
            }
            _ => 0,
        }
    }

    fn contacts_fit(&self) -> bool {
        self.contacts.len() <= MAX_CONTACTS
    }

    fn messages_fit(&self, limits: Limits) -> bool {
        self.content_bytes <= limits.content && self.messages.len() <= MAX_MESSAGES
    }

    fn calls_fit(&self, limits: Limits) -> bool {
        self.call_bytes <= limits.calls && self.calls.len() <= MAX_CALLS
    }

    /// Like `load` when other frames are missing. If those held deletions, there
    /// can be too much, and the items saved first give way.
    pub async fn salvage(
        &mut self,
        body: &[u8],
        limits: Limits,
        pace: &mut Pace,
    ) -> Result<(), OpenError> {
        self.replay(body, pace).await?;
        while !self.contacts_fit() {
            let oldest = self.contacts().map(|c| c.id).min().unwrap_or(0);
            self.remove_contact(oldest);
        }
        // Counted first and removed together: each removal moves all the others.
        let (mut gone, mut count) = (0, self.messages.len());
        while (self.content_bytes > limits.content || count > MAX_MESSAGES) && count > 0 {
            self.content_bytes -= record::message_size(&self.messages[gone]);
            (gone, count) = (gone + 1, count - 1);
        }
        self.messages.drain(..gone);
        let (mut gone, mut count) = (0, self.calls.len());
        while (self.call_bytes > limits.calls || count > MAX_CALLS) && count > 0 {
            self.call_bytes -= record::call_size(&self.calls[gone]);
            (gone, count) = (gone + 1, count - 1);
        }
        self.calls.drain(..gone);
        Ok(())
    }

    /// After `salvage` of everything readable. The lost change may have ended
    /// sharing or removed somebody from it, so nobody may go on receiving, and
    /// the old list is not offered again.
    pub fn recovered(&mut self, damaged: u64) {
        self.sharing.enabled = false;
        self.sharing.recipients.clear();
        self.next_id = self.next_id.saturating_add(ID_JUMP);
        self.recovery = Recovery {
            unseen: true,
            damaged,
        };
    }

    /// Records that rebuild this state from nothing, one at a time.
    pub fn snapshot(&self) -> impl Iterator<Item = Entry<'_>> {
        let fixed = [
            Record::NextId(self.next_id),
            Record::Settings(self.settings),
            Record::Sharing(self.sharing.clone()),
        ];
        // Left out while unused, so that older builds can read the disk.
        let recovery = Some(self.recovery)
            .filter(|r| r.unseen || r.damaged != 0)
            .map(Record::Recovery);
        let rare = [recovery, self.home_country.map(Record::HomeCountry)];
        let contacts = self.contacts().map(Entry::Contact);
        let messages = self.messages.iter().map(Entry::Message);
        let calls = self.calls.iter().map(Entry::Call);
        let fixed = fixed.into_iter().chain(rare.into_iter().flatten());
        let all = fixed.map(Entry::Fixed).chain(contacts);
        all.chain(messages).chain(calls)
    }
}
