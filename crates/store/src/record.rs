//! Journal records. These bytes are durable and deliberately separate from the
//! message codec, which may change with its version. Do not renumber anything.
use crate::journal::OpenError;
use alloc::vec::Vec;
use littleos_proto::{
    CallKind, CallRecord, Contact, Fault, Id, Language, MAX_CONTACTS, MAX_NAME_CHARS,
    MAX_NUMBER_CHARS, MAX_TEXT_CHARS, Message, MessageState, Reader, Settings, Sharing, Theme,
    Time, Writer,
};

/// Creates or replaces, unless named otherwise.
#[derive(Debug)]
pub enum Record {
    Contact(Contact),
    DeleteContact(Id),
    Message(Message),
    /// IDs ascend here and in both list deletions.
    MessageStates(MessageState, Vec<Id>),
    DeleteMessages(Vec<Id>),
    Call(CallRecord),
    DeleteCalls(Vec<Id>),
    CallsSeen,
    Settings(Settings),
    Sharing(Sharing),
    /// Every lower ID has been used, even if nothing has it now.
    NextId(Id),
    /// Damage was found and repaired.
    Recovery(Recovery),
    HomeCountry(u16),
}

#[derive(Clone, Copy, Debug, Default)]
pub struct Recovery {
    /// Nobody has acknowledged it.
    pub unseen: bool,
    /// Generation of the damaged region, which is kept until its space is
    /// needed. 0 if there is none.
    pub damaged: u64,
}

pub const MAX_MESSAGE: usize = 17 + MAX_NUMBER_CHARS * 4 + MAX_TEXT_CHARS * 4;

/// Largest contact, message or call record.
pub const MAX_ITEM: usize = 18 + MAX_NUMBER_CHARS * 4 + MAX_TEXT_CHARS * 4;

/// The rest of a snapshot at its largest: next ID, settings, sharing, recovery
/// and home country.
pub const MAX_FIXED: usize = 5 + 7 + 24 + MAX_CONTACTS * 4 + 10 + 3;

pub fn contact_size(contact: &Contact) -> usize {
    7 + contact.name.len() + contact.number.len()
}
pub fn message_size(message: &Message) -> usize {
    17 + message.number.len() + message.text.len()
}
pub fn call_size(call: &CallRecord) -> usize {
    20 + call.number.len()
}

const STATES: [MessageState; 6] = [
    MessageState::ReceivedUnread,
    MessageState::ReceivedRead,
    MessageState::Sending,
    MessageState::Sent,
    MessageState::Delivered,
    MessageState::Failed,
];
const KINDS: [CallKind; 4] = [
    CallKind::Outgoing,
    CallKind::Incoming,
    CallKind::Missed,
    CallKind::Rejected,
];
/// The first two were once a dark flag.
const THEMES: [Theme; 3] = [Theme::Light, Theme::Dark, Theme::Terminal];
const LANGUAGES: [Language; 2] = [Language::English, Language::Korean];

fn code<T: PartialEq>(table: &[T], value: &T) -> u8 {
    table.iter().position(|v| v == value).unwrap_or(0xFF) as u8
}

fn put_contact(w: &mut Writer, contact: &Contact) {
    w.raw(&[1]);
    w.raw(&contact.id.to_le_bytes());
    w.short_text(&contact.name, MAX_NAME_CHARS);
    w.short_text(&contact.number, MAX_NUMBER_CHARS);
}

fn put_message(w: &mut Writer, message: &Message) {
    w.raw(&[3]);
    w.raw(&message.id.to_le_bytes());
    w.short_text(&message.number, MAX_NUMBER_CHARS);
    w.raw(&message.time.to_le_bytes());
    w.raw(&[code(&STATES, &message.state)]);
    w.long_text(&message.text, MAX_TEXT_CHARS);
}

fn put_call(w: &mut Writer, call: &CallRecord) {
    w.raw(&[6]);
    w.raw(&call.id.to_le_bytes());
    w.short_text(&call.number, MAX_NUMBER_CHARS);
    w.raw(&[code(&KINDS, &call.kind)]);
    w.raw(&call.time.to_le_bytes());
    w.raw(&call.seconds.to_le_bytes());
    w.raw(&[call.unseen as u8]);
}

/// One record of a snapshot. Borrowed, because copying thousands of items on a
/// fragmented heap is slow.
pub enum Entry<'a> {
    Contact(&'a Contact),
    Message(&'a Message),
    Call(&'a CallRecord),
    /// Anything there is one of.
    Fixed(Record),
}

impl Entry<'_> {
    /// Exact, or for `Fixed` at least enough.
    pub fn size(&self) -> usize {
        match self {
            Self::Contact(contact) => contact_size(contact),
            Self::Message(message) => message_size(message),
            Self::Call(call) => call_size(call),
            Self::Fixed(_) => MAX_FIXED,
        }
    }

    pub fn put(&self, w: &mut Writer) {
        match self {
            Self::Contact(contact) => put_contact(w, contact),
            Self::Message(message) => put_message(w, message),
            Self::Call(call) => put_call(w, call),
            Self::Fixed(record) => record.put(w),
        }
    }
}

impl Record {
    /// The highest ID mentioned, or 0. For the next ID, the one before it.
    pub fn highest_id(&self) -> Id {
        match self {
            Self::Contact(contact) => contact.id,
            Self::Message(message) => message.id,
            Self::Call(call) => call.id,
            Self::DeleteContact(id) => *id,
            Self::MessageStates(_, ids) | Self::DeleteMessages(ids) | Self::DeleteCalls(ids) => {
                ids.last().copied().unwrap_or(0)
            }
            Self::Sharing(sharing) => sharing.recipients.iter().copied().max().unwrap_or(0),
            Self::NextId(id) => id.saturating_sub(1),
            Self::CallsSeen | Self::Settings(_) | Self::Recovery(_) | Self::HomeCountry(_) => 0,
        }
    }

    pub fn put(&self, w: &mut Writer) {
        match self {
            Self::Contact(contact) => put_contact(w, contact),
            Self::Message(message) => put_message(w, message),
            Self::Call(call) => put_call(w, call),
            Self::DeleteContact(id) => {
                w.raw(&[2]);
                w.raw(&id.to_le_bytes());
            }
            Self::MessageStates(state, ids) => {
                w.raw(&[4, code(&STATES, state)]);
                put_ids(w, ids);
            }
            Self::DeleteMessages(ids) => {
                w.raw(&[5]);
                put_ids(w, ids);
            }
            Self::DeleteCalls(ids) => {
                w.raw(&[7]);
                put_ids(w, ids);
            }
            Self::CallsSeen => w.raw(&[8]),
            Self::Settings(settings) => {
                w.raw(&[
                    9,
                    code(&LANGUAGES, &settings.language),
                    settings.large_text as u8,
                    code(&THEMES, &settings.theme),
                    settings.clock_24h as u8,
                ]);
                w.raw(&settings.utc_offset_minutes.to_le_bytes());
            }
            Self::Sharing(sharing) => {
                w.raw(&[14, sharing.enabled as u8]);
                w.raw(&sharing.interval_minutes.to_le_bytes());
                put_time(w, sharing.last_tried);
                put_time(w, sharing.last_sent);
                put_ids(w, &sharing.recipients);
            }
            Self::NextId(id) => {
                w.raw(&[11]);
                w.raw(&id.to_le_bytes());
            }
            Self::Recovery(recovery) => {
                w.raw(&[12, recovery.unseen as u8]);
                w.raw(&recovery.damaged.to_le_bytes());
            }
            Self::HomeCountry(code) => {
                w.raw(&[13]);
                w.raw(&code.to_le_bytes());
            }
        }
    }

    /// Checks structure only. The rules in `proto::check` may tighten later and
    /// must not make an existing disk unreadable.
    pub fn decode(r: &mut Reader) -> Result<Self, OpenError> {
        Self::take(r).map_err(|_| OpenError::Corrupt)
    }

    fn take(r: &mut Reader) -> Result<Self, Fault> {
        Ok(match byte(r)? {
            1 => Self::Contact(Contact {
                id: id(r)?,
                name: r.short_text(MAX_NAME_CHARS)?,
                number: r.short_text(MAX_NUMBER_CHARS)?,
            }),
            2 => Self::DeleteContact(id(r)?),
            3 => {
                let id = id(r)?;
                let number = r.short_text(MAX_NUMBER_CHARS)?;
                let time = u64::from_le_bytes(r.array()?);
                let state = pick(&STATES, byte(r)?)?;
                let text = r.long_text(MAX_TEXT_CHARS)?;
                Self::Message(Message {
                    id,
                    number,
                    text,
                    time,
                    state,
                })
            }
            4 => Self::MessageStates(pick(&STATES, byte(r)?)?, ascending(r)?),
            5 => Self::DeleteMessages(ascending(r)?),
            6 => Self::Call(CallRecord {
                id: id(r)?,
                number: r.short_text(MAX_NUMBER_CHARS)?,
                kind: pick(&KINDS, byte(r)?)?,
                time: u64::from_le_bytes(r.array()?),
                seconds: u32::from_le_bytes(r.array()?),
                unseen: flag(r)?,
            }),
            7 => Self::DeleteCalls(ascending(r)?),
            8 => Self::CallsSeen,
            9 => Self::Settings(Settings {
                language: pick(&LANGUAGES, byte(r)?)?,
                large_text: flag(r)?,
                theme: pick(&THEMES, byte(r)?)?,
                clock_24h: flag(r)?,
                utc_offset_minutes: i16::from_le_bytes(r.array()?),
            }),
            tag @ (10 | 14) => {
                let enabled = flag(r)?;
                let interval_minutes = u16::from_le_bytes(r.array()?);
                let last_tried = time(r)?;
                // 10 is the old form. Its one time was written before sending.
                let last_sent = if tag == 14 { time(r)? } else { None };
                let recipients = ids(r)?;
                if recipients.len() > MAX_CONTACTS {
                    return Err(Fault::Malformed);
                }
                Self::Sharing(Sharing {
                    enabled,
                    recipients,
                    interval_minutes,
                    last_tried,
                    last_sent,
                })
            }
            11 => Self::NextId(id(r)?),
            12 => Self::Recovery(Recovery {
                unseen: flag(r)?,
                damaged: u64::from_le_bytes(r.array()?),
            }),
            13 => match u16::from_le_bytes(r.array()?) {
                0 => return Err(Fault::Malformed),
                code => Self::HomeCountry(code),
            },
            _ => return Err(Fault::Malformed),
        })
    }
}

fn put_time(w: &mut Writer, time: Option<Time>) {
    w.raw(&[time.is_some() as u8]);
    w.raw(&time.unwrap_or(0).to_le_bytes());
}

fn put_ids(w: &mut Writer, ids: &[Id]) {
    w.raw(&(ids.len() as u16).to_le_bytes());
    for id in ids {
        w.raw(&id.to_le_bytes());
    }
}

fn byte(r: &mut Reader) -> Result<u8, Fault> {
    r.array().map(|[byte]| byte)
}

fn flag(r: &mut Reader) -> Result<bool, Fault> {
    pick(&[false, true], byte(r)?)
}

fn time(r: &mut Reader) -> Result<Option<Time>, Fault> {
    let known = flag(r)?;
    let time = u64::from_le_bytes(r.array()?);
    Ok(known.then_some(time))
}

fn pick<T: Copy>(table: &[T], code: u8) -> Result<T, Fault> {
    table.get(code as usize).copied().ok_or(Fault::Malformed)
}

/// Zero means "create" in a request, so nothing stored has it.
fn id(r: &mut Reader) -> Result<Id, Fault> {
    match Id::from_le_bytes(r.array()?) {
        0 => Err(Fault::Malformed),
        id => Ok(id),
    }
}

fn ids(r: &mut Reader) -> Result<Vec<Id>, Fault> {
    let count = u16::from_le_bytes(r.array()?) as usize;
    let bytes = r.raw(count * 4)?;
    let ids = bytes.chunks_exact(4);
    Ok(ids
        .map(|b| Id::from_le_bytes([b[0], b[1], b[2], b[3]]))
        .collect())
}

fn ascending(r: &mut Reader) -> Result<Vec<Id>, Fault> {
    let ids = ids(r)?;
    if ids.is_sorted() {
        Ok(ids)
    } else {
        Err(Fault::Malformed)
    }
}
