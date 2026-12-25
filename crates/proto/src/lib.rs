//! Messages between services. Callers in brackets are the only permitted senders.
//! The receiving service enforces them using the kernel-supplied sender.
#![no_std]
#![forbid(unsafe_code)]

extern crate alloc;

use alloc::string::String;
use alloc::vec::Vec;

/// First byte of every message. A receiver refuses other versions.
pub const VERSION: u8 = 1;

pub const MAX_NAME_CHARS: usize = 40;
/// Digits with an optional leading `+`, plus `*` and `#`.
pub const MAX_NUMBER_CHARS: usize = 20;
pub const MAX_TEXT_CHARS: usize = 600;
pub const MAX_CONTACTS: usize = 500;
/// Largest page returned by a list request.
pub const MAX_PAGE: usize = 16;

pub type Id = u32;
/// Unix seconds, UTC.
pub type Time = u64;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fault {
    Malformed,
    Denied,
    NotFound,
    Invalid,
    Full,
    Storage,
    NoNetwork,
    /// Not possible in the current call or modem state.
    WrongState,
    Unavailable,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Contact {
    pub id: Id,
    pub name: String,
    pub number: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MessageState {
    ReceivedUnread,
    ReceivedRead,
    /// Saved, not yet accepted by the network.
    Sending,
    Sent,
    Delivered,
    Failed,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Message {
    pub id: Id,
    pub number: String,
    pub text: String,
    pub time: Time,
    pub state: MessageState,
}

/// One conversation per number, newest first.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Thread {
    pub number: String,
    pub last: Message,
    pub unread: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CallKind {
    Outgoing,
    Incoming,
    Missed,
    Rejected,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CallRecord {
    pub id: Id,
    pub number: String,
    pub kind: CallKind,
    pub time: Time,
    pub seconds: u32,
    /// Missed and not yet looked at.
    pub unseen: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Language {
    English,
    Korean,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Settings {
    pub language: Language,
    pub large_text: bool,
    pub dark: bool,
    pub clock_24h: bool,
    /// Offset from UTC in minutes, -720..=840.
    pub utc_offset_minutes: i16,
}

/// Off by default. Nothing is sent unless `enabled` and a recipient is listed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Sharing {
    pub enabled: bool,
    /// Contact IDs. Deleting a contact also removes it here.
    pub recipients: Vec<Id>,
    /// 15..=1440.
    pub interval_minutes: u16,
    pub last_sent: Option<Time>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DataRequest {
    /// [ui, phone, location] Sorted by name. `after` is an offset.
    ListContacts { offset: u32 },
    /// [ui, phone, location]
    GetContact { id: Id },
    /// [ui] id 0 creates. Replies `Id`.
    SaveContact { contact: Contact },
    /// [ui]
    DeleteContact { id: Id },
    /// [ui]
    ListThreads { offset: u32 },
    /// [ui] Newest first.
    ListMessages { number: String, offset: u32 },
    /// [phone] id 0 creates. Durable before the reply. Replies `Id`.
    SaveMessage { message: Message },
    /// [phone]
    SetMessageState { id: Id, state: MessageState },
    /// [phone] Messages left in `Sending`, for recovery after a restart.
    ListSending,
    /// [ui] Marks everything from this number read.
    MarkRead { number: String },
    /// [ui]
    DeleteThread { number: String },
    /// [ui] Newest first.
    ListCalls { offset: u32 },
    /// [phone] id 0 creates.
    SaveCall { call: CallRecord },
    /// [ui]
    MarkCallsSeen,
    /// [ui]
    Counts,
    /// [ui, phone, location]
    GetSettings,
    /// [ui]
    SetSettings { settings: Settings },
    /// [ui, location]
    GetSharing,
    /// [location]
    SetSharing { sharing: Sharing },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DataReply {
    Done,
    Id(Id),
    Contact(Contact),
    /// `total` counts all entries, not just this page.
    Contacts {
        total: u32,
        items: Vec<Contact>,
    },
    Threads {
        total: u32,
        items: Vec<Thread>,
    },
    Messages {
        total: u32,
        items: Vec<Message>,
    },
    Calls {
        total: u32,
        items: Vec<CallRecord>,
    },
    Counts {
        unread: u32,
        missed: u32,
    },
    Settings(Settings),
    Sharing(Sharing),
    Fault(Fault),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EndReason {
    Local,
    Remote,
    Busy,
    NoAnswer,
    NetworkLost,
    Rejected,
    Failed,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CallState {
    Idle,
    Dialing {
        number: String,
    },
    Ringing {
        number: String,
    },
    /// `number` is empty if withheld. `since` is monotonic nanoseconds.
    Incoming {
        number: String,
    },
    Active {
        number: String,
        since: u64,
    },
    /// Shown until dismissed or the next call.
    Ended {
        number: String,
        reason: EndReason,
        seconds: u32,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Registration {
    NoModem,
    NoSim,
    Searching,
    Denied,
    Home,
    Roaming,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Network {
    pub registration: Registration,
    /// 0..=4.
    pub bars: u8,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Fix {
    /// Degrees times 1e6.
    pub latitude_e6: i32,
    pub longitude_e6: i32,
    pub accuracy_m: u32,
    pub time: Time,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PhoneRequest {
    /// [ui, location]
    Status,
    /// [ui]
    Dial { number: String },
    /// [ui]
    Answer,
    /// [ui] Rejects an incoming call, ends any other.
    HangUp,
    /// [ui]
    DismissEnded,
    /// [ui] One of `0-9*#` during an active call.
    Tone { digit: u8 },
    /// [ui, location] Saves first, then sends. Replies `Queued`.
    SendSms { number: String, text: String },
    /// [ui] Retries a message in `Failed`.
    RetrySms { id: Id },
    /// [location] `NotFound` without a fix.
    Position,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PhoneReply {
    Done,
    Status { call: CallState, network: Network },
    Queued(Id),
    Position(Fix),
    Fault(Fault),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LocationRequest {
    /// [ui]
    Status,
    /// [ui] Enabling with no recipients is `Invalid`.
    Configure {
        enabled: bool,
        recipients: Vec<Id>,
        interval_minutes: u16,
    },
    /// [ui] Turns sharing off and clears every recipient. Works without a network.
    Revoke,
    /// [ui] Sends once now to the listed recipients. Requires sharing on.
    ShareNow,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LocationReply {
    Done,
    Status {
        sharing: Sharing,
        last_fault: Option<Fault>,
    },
    Fault(Fault),
}
