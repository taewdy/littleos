//! Message layout: version, type, then the value. Integers are little-endian.
//! An enum is a tag byte and its fields in order. Text is UTF-8 behind a byte
//! length (u8 for names and numbers, u16 for message text). Lists have a u16
//! count. Flags are 0 or 1. Every value has exactly one encoding.
use crate::{
    CallKind, CallRecord, CallState, Contact, DataReply, DataRequest, EndReason, Fault, Fix,
    Language, LocationReply, LocationRequest, MAX_CONTACTS, MAX_NAME_CHARS, MAX_NUMBER_CHARS,
    MAX_PAGE, MAX_TEXT_CHARS, Message, MessageState, Network, PhoneReply, PhoneRequest,
    Registration, Settings, Sharing, Theme, Thread, VERSION, check,
};
use alloc::string::String;
use alloc::vec::Vec;
use littleos_abi::MAX_MESSAGE;

/// Collects little-endian fields. Remembers whether any exceeded its limit.
#[derive(Default)]
pub struct Writer {
    bytes: Vec<u8>,
    over: bool,
}

impl Writer {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with_capacity(bytes: usize) -> Self {
        Self {
            bytes: Vec::with_capacity(bytes),
            over: false,
        }
    }

    /// Bytes so far.
    pub fn len(&self) -> usize {
        self.bytes.len()
    }

    pub fn is_empty(&self) -> bool {
        self.bytes.is_empty()
    }

    pub fn raw(&mut self, bytes: &[u8]) {
        self.bytes.extend_from_slice(bytes);
    }

    /// Text with a one-byte length. `max_chars` is at most 63.
    pub fn short_text(&mut self, value: &str, max_chars: usize) {
        self.text(value, max_chars, true);
    }

    /// Text with a two-byte length. `max_chars` is at most 16383.
    pub fn long_text(&mut self, value: &str, max_chars: usize) {
        self.text(value, max_chars, false);
    }

    fn text(&mut self, value: &str, max_chars: usize, short: bool) {
        if !check::within(value, max_chars) {
            self.over = true;
            return;
        }
        let len = (value.len() as u16).to_le_bytes();
        self.raw(if short { &len[..1] } else { &len });
        self.raw(value.as_bytes());
    }

    /// `Invalid` if any field exceeded its limit.
    pub fn finish(self) -> Result<Vec<u8>, Fault> {
        if self.over {
            Err(Fault::Invalid)
        } else {
            Ok(self.bytes)
        }
    }
}

/// Takes fields from untrusted bytes. Fails with `Malformed`, never panics.
pub struct Reader<'a> {
    rest: &'a [u8],
}

impl<'a> Reader<'a> {
    pub fn new(bytes: &'a [u8]) -> Self {
        Self { rest: bytes }
    }

    pub fn is_empty(&self) -> bool {
        self.rest.is_empty()
    }

    pub fn raw(&mut self, len: usize) -> Result<&'a [u8], Fault> {
        let (taken, rest) = self.rest.split_at_checked(len).ok_or(Fault::Malformed)?;
        self.rest = rest;
        Ok(taken)
    }

    pub fn array<const N: usize>(&mut self) -> Result<[u8; N], Fault> {
        self.raw(N)?.try_into().map_err(|_| Fault::Malformed)
    }

    pub fn short_text(&mut self, max_chars: usize) -> Result<String, Fault> {
        let [len] = self.array()?;
        self.text(len as usize, max_chars)
    }

    pub fn long_text(&mut self, max_chars: usize) -> Result<String, Fault> {
        let len = u16::from_le_bytes(self.array()?);
        self.text(len as usize, max_chars)
    }

    /// Checks the limit and the input before it allocates.
    fn text(&mut self, len: usize, max_chars: usize) -> Result<String, Fault> {
        let value = core::str::from_utf8(self.raw(len)?).map_err(|_| Fault::Malformed)?;
        if !check::within(value, max_chars) {
            return Err(Fault::Malformed);
        }
        Ok(value.into())
    }
}

pub trait Field: Sized {
    fn put(&self, w: &mut Writer);
    fn take(r: &mut Reader) -> Result<Self, Fault>;
}

/// A value that can be sent on its own.
pub trait Wire: Field {
    /// Second byte. Stops one message type being read as another.
    const TYPE: u8;

    /// `Invalid` if a value exceeds its limit or the message exceeds `MAX_MESSAGE`.
    fn encode(&self) -> Result<Vec<u8>, Fault> {
        let mut w = Writer::new();
        w.raw(&[VERSION, Self::TYPE]);
        self.put(&mut w);
        w.finish().and_then(|bytes| {
            if bytes.len() <= MAX_MESSAGE {
                Ok(bytes)
            } else {
                Err(Fault::Invalid)
            }
        })
    }

    fn decode(bytes: &[u8]) -> Result<Self, Fault> {
        let mut r = Reader::new(bytes);
        if r.array()? != [VERSION, Self::TYPE] {
            return Err(Fault::Malformed);
        }
        let value = Self::take(&mut r)?;
        if r.is_empty() {
            Ok(value)
        } else {
            Err(Fault::Malformed)
        }
    }
}

/// Version, type, tag, total and count of a list reply.
const PAGE_HEADER: usize = 2 + 1 + 4 + 2;

/// Takes items while they fit in one list reply. The first always fits.
pub fn page<T: Field>(items: impl IntoIterator<Item = T>) -> Vec<T> {
    let mut taken = Vec::new();
    let mut size = PAGE_HEADER;
    for item in items.into_iter().take(MAX_PAGE) {
        let mut w = Writer::new();
        item.put(&mut w);
        size += w.bytes.len();
        if size > MAX_MESSAGE {
            break;
        }
        taken.push(item);
    }
    taken
}

/// How one field is written. Text needs a limit, everything else is `Plain`.
trait Codec<T> {
    fn put(value: &T, w: &mut Writer);
    fn take(r: &mut Reader) -> Result<T, Fault>;
}

struct Plain;
impl<T: Field> Codec<T> for Plain {
    fn put(value: &T, w: &mut Writer) {
        value.put(w);
    }
    fn take(r: &mut Reader) -> Result<T, Fault> {
        T::take(r)
    }
}

struct Short<const MAX: usize>;
impl<const MAX: usize> Codec<String> for Short<MAX> {
    fn put(value: &String, w: &mut Writer) {
        w.short_text(value, MAX);
    }
    fn take(r: &mut Reader) -> Result<String, Fault> {
        r.short_text(MAX)
    }
}
type Name = Short<MAX_NAME_CHARS>;
type Number = Short<MAX_NUMBER_CHARS>;

struct Text;
impl Codec<String> for Text {
    fn put(value: &String, w: &mut Writer) {
        w.long_text(value, MAX_TEXT_CHARS);
    }
    fn take(r: &mut Reader) -> Result<String, Fault> {
        r.long_text(MAX_TEXT_CHARS)
    }
}

struct List<const MAX: usize>;
impl<T: Field, const MAX: usize> Codec<Vec<T>> for List<MAX> {
    fn put(value: &Vec<T>, w: &mut Writer) {
        if value.len() > MAX {
            w.over = true;
            return;
        }
        (value.len() as u16).put(w);
        for item in value {
            item.put(w);
        }
    }
    fn take(r: &mut Reader) -> Result<Vec<T>, Fault> {
        let count = u16::take(r)? as usize;
        if count > MAX {
            return Err(Fault::Malformed);
        }
        // Grows only as items are actually read.
        let mut items = Vec::new();
        for _ in 0..count {
            items.push(T::take(r)?);
        }
        Ok(items)
    }
}
type Page = List<MAX_PAGE>;
type Recipients = List<MAX_CONTACTS>;

macro_rules! integers {
    ($($type:ty),*) => {$(
        impl Field for $type {
            fn put(&self, w: &mut Writer) {
                w.raw(&self.to_le_bytes());
            }
            fn take(r: &mut Reader) -> Result<Self, Fault> {
                r.array().map(Self::from_le_bytes)
            }
        }
    )*};
}
integers!(u8, u16, u32, u64, i16, i32);

impl Field for bool {
    fn put(&self, w: &mut Writer) {
        (*self as u8).put(w);
    }
    fn take(r: &mut Reader) -> Result<Self, Fault> {
        match u8::take(r)? {
            0 => Ok(false),
            1 => Ok(true),
            _ => Err(Fault::Malformed),
        }
    }
}

impl<T: Field> Field for Option<T> {
    fn put(&self, w: &mut Writer) {
        self.is_some().put(w);
        if let Some(value) = self {
            value.put(w);
        }
    }
    fn take(r: &mut Reader) -> Result<Self, Fault> {
        bool::take(r)?.then(|| T::take(r)).transpose()
    }
}

macro_rules! structs {
    ($($type:ident { $($field:ident: $codec:ty),* })*) => {$(
        impl Field for $type {
            fn put(&self, w: &mut Writer) {
                $(<$codec as Codec<_>>::put(&self.$field, w);)*
            }
            fn take(r: &mut Reader) -> Result<Self, Fault> {
                Ok(Self { $($field: <$codec as Codec<_>>::take(r)?),* })
            }
        }
    )*};
}

macro_rules! enums {
    ($($type:ident {
        $($tag:literal $variant:ident
            $({ $($field:ident: $codec:ty),* })?
            $(( $value:ident: $inner:ty ))?
        ),* $(,)?
    })*) => {$(
        impl Field for $type {
            fn put(&self, w: &mut Writer) {
                match self {
                    $(Self::$variant $({ $($field),* })? $(($value))? => {
                        w.raw(&[$tag]);
                        $($(<$codec as Codec<_>>::put($field, w);)*)?
                        $(<$inner as Codec<_>>::put($value, w);)?
                    })*
                }
            }
            fn take(r: &mut Reader) -> Result<Self, Fault> {
                Ok(match u8::take(r)? {
                    $($tag => {
                        $($(let $field = <$codec as Codec<_>>::take(r)?;)*)?
                        $(let $value = <$inner as Codec<_>>::take(r)?;)?
                        Self::$variant $({ $($field),* })? $(($value))?
                    })*
                    _ => return Err(Fault::Malformed),
                })
            }
        }
    )*};
}

macro_rules! wire {
    ($($code:literal $type:ident),* $(,)?) => {
        $(impl Wire for $type { const TYPE: u8 = $code; })*
    };
}

wire! {
    1 DataRequest, 2 DataReply, 3 PhoneRequest, 4 PhoneReply, 5 LocationRequest, 6 LocationReply,
    7 Contact, 8 Message, 9 Thread, 10 CallRecord, 11 Settings, 12 Sharing,
}

structs! {
    Contact { id: Plain, name: Name, number: Number }
    Message { id: Plain, number: Number, text: Text, time: Plain, state: Plain }
    Thread { number: Number, last: Plain, unread: Plain }
    CallRecord {
        id: Plain, number: Number, kind: Plain, time: Plain, seconds: Plain, unseen: Plain
    }
    Settings {
        language: Plain, large_text: Plain, theme: Plain, clock_24h: Plain,
        utc_offset_minutes: Plain
    }
    Sharing { enabled: Plain, recipients: Recipients, interval_minutes: Plain, last_tried: Plain, last_sent: Plain }
    Network { registration: Plain, bars: Plain }
    Fix { latitude_e6: Plain, longitude_e6: Plain, accuracy_m: Plain, time: Plain }
}

enums! {
    Fault {
        0 Malformed, 1 Denied, 2 NotFound, 3 Invalid, 4 Full, 5 Storage, 6 NoNetwork,
        7 WrongState, 8 Unavailable,
    }
    MessageState {
        0 ReceivedUnread, 1 ReceivedRead, 2 Sending, 3 Sent, 4 Delivered, 5 Failed,
    }
    CallKind { 0 Outgoing, 1 Incoming, 2 Missed, 3 Rejected }
    Language { 0 English, 1 Korean }
    Theme { 0 Light, 1 Dark, 2 Terminal }
    EndReason {
        0 Local, 1 Remote, 2 Busy, 3 NoAnswer, 4 NetworkLost, 5 Rejected, 6 Failed,
    }
    Registration { 0 NoModem, 1 NoSim, 2 Searching, 3 Denied, 4 Home, 5 Roaming }
    CallState {
        0 Idle,
        1 Dialing { number: Number },
        2 Ringing { number: Number },
        3 Incoming { number: Number },
        4 Active { number: Number, since: Plain },
        5 Ended { number: Number, reason: Plain, seconds: Plain },
        6 Ending { number: Number },
    }
    DataRequest {
        0 ListContacts { offset: Plain },
        1 GetContact { id: Plain },
        2 SaveContact { contact: Plain },
        3 DeleteContact { id: Plain },
        4 ListThreads { offset: Plain },
        5 ListMessages { number: Number, offset: Plain },
        6 SaveMessage { message: Plain },
        7 SetMessageState { id: Plain, state: Plain },
        8 ListSending,
        9 MarkRead { number: Number },
        10 DeleteThread { number: Number },
        11 ListCalls { offset: Plain },
        12 SaveCall { call: Plain },
        13 MarkCallsSeen,
        14 Counts,
        15 GetSettings,
        16 SetSettings { settings: Plain },
        17 GetSharing,
        18 SetSharing { sharing: Plain },
        19 GetHealth,
        20 AcknowledgeRecovery,
        21 SetHomeCountry { code: Plain },
    }
    DataReply {
        0 Done,
        1 Id(id: Plain),
        2 Contact(contact: Plain),
        3 Contacts { total: Plain, items: Page },
        4 Threads { total: Plain, items: Page },
        5 Messages { total: Plain, items: Page },
        6 Calls { total: Plain, items: Page },
        7 Counts { unread: Plain, missed: Plain },
        8 Settings(settings: Plain),
        9 Sharing(sharing: Plain),
        10 Fault(fault: Plain),
        11 Health { recovered: Plain, messages_full: Plain, home_country: Plain },
    }
    PhoneRequest {
        0 Status,
        1 Dial { number: Number },
        2 Answer,
        3 HangUp,
        4 DismissEnded,
        5 Tone { digit: Plain },
        6 SendSms { number: Number, text: Text },
        7 RetrySms { id: Plain },
        8 Position,
        9 CancelQueued,
        10 SendOutcome { id: Plain },
    }
    PhoneReply {
        0 Done,
        1 Status { call: Plain, network: Plain },
        2 Queued(id: Plain),
        3 Position(fix: Plain),
        4 Fault(fault: Plain),
        5 Cancelled { in_flight: Plain },
        6 Outcome { state: Plain },
    }
    LocationRequest {
        0 Status,
        1 Configure { enabled: Plain, recipients: Recipients, interval_minutes: Plain },
        2 Revoke,
        3 ShareNow,
    }
    LocationReply {
        0 Done,
        1 Status { sharing: Plain, last_fault: Plain },
        2 Fault(fault: Plain),
    }
}
