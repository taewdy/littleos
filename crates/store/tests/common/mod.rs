//! Simulated disk, naive model and operation generator. All numbers are fictional:
//! ACMA and NANP ranges reserved for that purpose.
#![allow(dead_code)]
use littleos_abi::manifest::Program;
use littleos_proto::*;
use littleos_store::{Disk, DiskError, MAX_CALLS, Notice, OpenError, Service, Store};
use std::cell::RefCell;
use std::collections::BTreeMap;
use std::rc::Rc;

pub struct Rng(pub u64);
impl Rng {
    pub fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0.wrapping_mul(0x2545_F491_4F6C_DD1D) >> 16
    }
    pub fn below(&mut self, n: usize) -> usize {
        (self.next() % n as u64) as usize
    }
    pub fn pick<T: Clone>(&mut self, from: &[T]) -> T {
        from[self.below(from.len())].clone()
    }
}

pub type Sector = [u8; 512];
#[derive(Clone)]
pub enum Event {
    Write(usize, Box<Sector>),
    Flush,
    /// The caller of the store has its reply.
    Acked(usize),
}

#[derive(Default)]
pub struct Inner {
    /// What a read returns.
    pub visible: Vec<u8>,
    /// What survives if every unflushed write is lost.
    pub durable: Vec<u8>,
    pub pending: Vec<(usize, Sector)>,
    pub events: Option<Vec<Event>>,
    /// Requests seen, and which of them fail.
    pub count: u64,
    pub fail: std::ops::Range<u64>,
    /// A failing write still reaches the disk in part.
    pub partial: bool,
    pub written: u64,
}

/// A disk with a volatile write cache. Clones share it.
#[derive(Clone)]
pub struct Sim(pub Rc<RefCell<Inner>>);
impl std::fmt::Debug for Sim {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.write_str("Sim")
    }
}
impl Sim {
    pub fn new(sectors: usize) -> Sim {
        Sim::from(vec![0; sectors * 512])
    }
    pub fn from(image: Vec<u8>) -> Sim {
        let inner = Inner {
            durable: image.clone(),
            visible: image,
            ..Inner::default()
        };
        Sim(Rc::new(RefCell::new(inner)))
    }
    pub fn image(&self) -> Vec<u8> {
        self.0.borrow().visible.clone()
    }
    pub fn written(&self) -> u64 {
        self.0.borrow().written
    }
    /// Cuts power. Each unflushed sector write is kept, lost or torn independently.
    pub fn cut_power(&self, rng: &mut Rng) {
        let mut disk = self.0.borrow_mut();
        let pending = std::mem::take(&mut disk.pending);
        for (sector, data) in pending {
            let keep = [0, 512, rng.below(513)][rng.below(3)];
            disk.durable[sector * 512..][..keep].copy_from_slice(&data[..keep]);
        }
        disk.visible = disk.durable.clone();
        disk.fail = 0..0;
    }
    fn begin(&self) -> bool {
        let mut disk = self.0.borrow_mut();
        disk.count += 1;
        let at = disk.count - 1;
        disk.fail.contains(&at)
    }
}
impl Disk for Sim {
    fn sectors(&self) -> u64 {
        self.0.borrow().visible.len() as u64 / 512
    }
    fn read(&mut self, sector: u64, buffer: &mut [u8]) -> Result<(), DiskError> {
        assert!(!buffer.is_empty() && buffer.len().is_multiple_of(512) && buffer.len() <= 65536);
        if self.begin() {
            return Err(DiskError);
        }
        let disk = self.0.borrow();
        buffer.copy_from_slice(&disk.visible[sector as usize * 512..][..buffer.len()]);
        Ok(())
    }
    fn write(&mut self, sector: u64, data: &[u8]) -> Result<(), DiskError> {
        assert!(!data.is_empty() && data.len().is_multiple_of(512) && data.len() <= 65536);
        let failed = self.begin();
        let mut disk = self.0.borrow_mut();
        let mut sectors = data.len() / 512;
        if failed {
            sectors = if disk.partial { sectors.div_ceil(2) } else { 0 };
        }
        for (at, chunk) in data.chunks(512).take(sectors).enumerate() {
            let at = sector as usize + at;
            disk.visible[at * 512..][..512].copy_from_slice(chunk);
            let chunk: Sector = chunk.try_into().unwrap();
            disk.pending.push((at, chunk));
            disk.written += 1;
            if let Some(events) = &mut disk.events {
                events.push(Event::Write(at, Box::new(chunk)));
            }
        }
        if failed { Err(DiskError) } else { Ok(()) }
    }
    fn flush(&mut self) -> Result<(), DiskError> {
        if self.begin() {
            return Err(DiskError);
        }
        let mut disk = self.0.borrow_mut();
        for (sector, data) in std::mem::take(&mut disk.pending) {
            disk.durable[sector * 512..][..512].copy_from_slice(&data);
        }
        if let Some(events) = &mut disk.events {
            events.push(Event::Flush);
        }
        Ok(())
    }
}

/// Everything a client can see.
#[derive(Clone, Debug, PartialEq)]
pub struct View {
    pub contacts: Vec<Contact>,
    pub threads: Vec<(Thread, Vec<Message>)>,
    pub sending: Vec<Id>,
    pub calls: Vec<CallRecord>,
    pub counts: (u32, u32),
    pub settings: Settings,
    pub sharing: Sharing,
    pub recovered: bool,
    pub home: Option<u16>,
}

/// One request on its own. A disk that has to be opened first takes no time.
pub fn answer<D: Disk + 'static, F: FnMut() -> Option<D>>(
    service: &mut Service<D, F, ()>,
    sender: Program,
    body: &[u8],
) -> (DataReply, Vec<Notice>) {
    let mut answers = service.request(0, sender, (), body);
    while service.is_opening() {
        assert!(answers.replies.is_empty());
        answers = service.step(0);
    }
    let [((), reply)] = <[_; 1]>::try_from(answers.replies).unwrap();
    (reply, answers.notices)
}

pub fn ask<D: Disk>(store: &mut Store<D>, request: DataRequest) -> DataReply {
    let sender = request.allowed()[0];
    let (reply, _) = store.handle(sender, request);
    // Every reply must also survive the trip to the client.
    let bytes = reply.encode().unwrap();
    assert_eq!(DataReply::decode(&bytes).as_ref(), Ok(&reply));
    reply
}

macro_rules! read_all {
    ($store:expr, $kind:ident, |$offset:ident| $request:expr) => {{
        let mut all = Vec::new();
        loop {
            let $offset = all.len() as u32;
            let DataReply::$kind { total, items } = ask($store, $request) else {
                panic!("wrong reply")
            };
            if items.is_empty() {
                assert_eq!(total as usize, all.len());
                break all;
            }
            all.extend(items);
        }
    }};
}

pub fn messages<D: Disk>(store: &mut Store<D>, number: &str) -> Vec<Message> {
    read_all!(store, Messages, |offset| DataRequest::ListMessages {
        number: number.into(),
        offset
    })
}
pub fn threads<D: Disk>(store: &mut Store<D>) -> Vec<Thread> {
    read_all!(store, Threads, |offset| DataRequest::ListThreads { offset })
}
pub fn contacts<D: Disk>(store: &mut Store<D>) -> Vec<Contact> {
    read_all!(store, Contacts, |offset| DataRequest::ListContacts {
        offset
    })
}
pub fn calls<D: Disk>(store: &mut Store<D>) -> Vec<CallRecord> {
    read_all!(store, Calls, |offset| DataRequest::ListCalls { offset })
}
pub fn sharing<D: Disk>(store: &mut Store<D>) -> Sharing {
    match ask(store, DataRequest::GetSharing) {
        DataReply::Sharing(sharing) => sharing,
        other => panic!("{other:?}"),
    }
}

/// Recovered, messages full, home country.
pub fn health<D: Disk>(store: &mut Store<D>) -> (bool, bool, Option<u16>) {
    match ask(store, DataRequest::GetHealth) {
        DataReply::Health {
            recovered,
            messages_full,
            home_country,
        } => (recovered, messages_full, home_country),
        other => panic!("{other:?}"),
    }
}

pub fn view<D: Disk>(store: &mut Store<D>) -> View {
    let threads = threads(store);
    let threads = threads
        .into_iter()
        .map(|t| {
            let all = messages(store, &t.number);
            (t, all)
        })
        .collect();
    let DataReply::Messages { items: sending, .. } = ask(store, DataRequest::ListSending) else {
        panic!()
    };
    let DataReply::Counts { unread, missed } = ask(store, DataRequest::Counts) else {
        panic!()
    };
    let DataReply::Settings(settings) = ask(store, DataRequest::GetSettings) else {
        panic!()
    };
    let (recovered, _, home) = health(store);
    View {
        contacts: contacts(store),
        threads,
        sending: sending.iter().map(|m| m.id).collect(),
        calls: calls(store),
        counts: (unread, missed),
        settings,
        sharing: sharing(store),
        recovered,
        home,
    }
}

pub fn open(sim: &Sim) -> Result<Store<Sim>, OpenError> {
    Store::open(sim.clone())
}

/// A disk whose only change is this record, built without the code under test.
pub fn with_record(record: &[u8]) -> Sim {
    let sim = Sim::new(513);
    open(&sim).unwrap();
    let mut image = sim.image();
    let mut frame = b"\xFFLJ1\x02\0\0\0\x01\0\0\0\0\0\0\0\0\0\0\0".to_vec();
    frame.extend((record.len() as u32).to_le_bytes());
    let mut crc = !0_u32;
    for byte in frame.iter().chain(record) {
        crc ^= *byte as u32;
        for _ in 0..8 {
            crc = crc >> 1 ^ if crc & 1 == 1 { 0xEDB8_8320 } else { 0 };
        }
    }
    frame.extend((!crc).to_le_bytes());
    frame.extend(record);
    image[1024..][..frame.len()].copy_from_slice(&frame);
    Sim::from(image)
}

/// 1 January 2020. Any earlier time means that nobody knew it.
pub const KNOWN: Time = 1_577_836_800;
/// Times that count as unknown, up to the last second that does.
pub const UNKNOWN: [Time; 4] = [0, 1, 946_684_800, KNOWN - 1];

/// Where an item belongs in a list, which shows the highest first. Without a time
/// it counts as being as late as the latest item with a smaller ID. `all` is what
/// the list is about, as IDs and times.
pub fn place(all: &[(Id, Time)], id: Id, time: Time) -> (Time, Id) {
    if time >= KNOWN {
        return (time, id);
    }
    let earlier = all.iter().filter(|(other, t)| *other < id && *t >= KNOWN);
    (earlier.map(|(_, time)| *time).max().unwrap_or(0), id)
}

/// The intended behaviour with no storage, limits or cleverness.
#[derive(Clone, Debug, PartialEq)]
pub struct Model {
    pub contacts: Vec<Contact>,
    pub messages: Vec<Message>,
    pub calls: Vec<CallRecord>,
    pub settings: Settings,
    pub sharing: Sharing,
    pub next: Id,
    pub recovered: bool,
    pub home: Option<u16>,
    /// The call log gives up its oldest entries beyond this size.
    pub call_bytes: usize,
}
impl Default for Model {
    fn default() -> Self {
        Model {
            contacts: vec![],
            messages: vec![],
            calls: vec![],
            settings: Settings {
                language: Language::English,
                large_text: true,
                theme: Theme::Light,
                clock_24h: true,
                utc_offset_minutes: 0,
            },
            sharing: Sharing {
                enabled: false,
                recipients: vec![],
                interval_minutes: 60,
                last_tried: None,
                last_sent: None,
            },
            next: 1,
            recovered: false,
            home: None,
            call_bytes: usize::MAX,
        }
    }
}

pub fn received(state: MessageState) -> bool {
    matches!(
        state,
        MessageState::ReceivedRead | MessageState::ReceivedUnread
    )
}
/// Home countries to choose from. The last two are not country codes.
const HOMES: [u16; 8] = [61, 61, 82, 1, 39, 353, 0, 612];

/// The number to call from abroad, if this is a national number at home.
fn abroad(number: &str, home: Option<u16>) -> String {
    let digits = !number.is_empty() && number.bytes().all(|b| b.is_ascii_digit());
    let national = match (home, number.strip_prefix('0')) {
        (Some(1), None) if number.len() == 10 => number,
        (Some(39), _) if number.len() >= 8 => number,
        (Some(61 | 82 | 353), Some(rest)) if rest.len() >= 8 => rest,
        _ => return number.into(),
    };
    if digits {
        format!("+{}{national}", home.unwrap())
    } else {
        number.into()
    }
}

impl Model {
    /// For the smallest disk. The share is worked out in storage-format.md.
    pub fn small() -> Model {
        Model {
            call_bytes: 3653,
            ..Model::default()
        }
    }
    fn thread(&self, number: &str) -> Vec<Id> {
        let key = abroad(number, self.home);
        let all = self.messages.iter();
        let ours = all.filter(|m| abroad(&m.number, self.home) == key);
        ours.map(|m| m.id).collect()
    }
    pub fn view(&self) -> View {
        let mut contacts = self.contacts.clone();
        contacts.sort_by_key(|c| (c.name.to_lowercase(), c.id));
        let mut calls = self.calls.clone();
        let times: Vec<_> = calls.iter().map(|c| (c.id, c.time)).collect();
        calls.sort_by_key(|c| std::cmp::Reverse(place(&times, c.id, c.time)));
        let times: Vec<_> = self.messages.iter().map(|m| (m.id, m.time)).collect();
        let unread = |all: &[Message]| {
            all.iter()
                .filter(|m| m.state == MessageState::ReceivedUnread)
                .count() as u32
        };
        let mut grouped: BTreeMap<String, Vec<Message>> = BTreeMap::new();
        for m in &self.messages {
            let key = abroad(&m.number, self.home);
            grouped.entry(key).or_default().push(m.clone());
        }
        let mut threads = vec![];
        for (key, mut all) in grouped {
            // Inside a conversation the others do not matter.
            let own: Vec<_> = all.iter().map(|m| (m.id, m.time)).collect();
            all.sort_by_key(|m| std::cmp::Reverse(place(&own, m.id, m.time)));
            // The international form if it was ever used, or else the latest.
            let known = all.iter().any(|m| m.number == key);
            let number = if known { key } else { all[0].number.clone() };
            let unread = unread(&all);
            threads.push((
                Thread {
                    number,
                    last: all[0].clone(),
                    unread,
                },
                all,
            ));
        }
        threads.sort_by_key(|(t, _)| std::cmp::Reverse(place(&times, t.last.id, t.last.time)));
        let sending = self
            .messages
            .iter()
            .filter(|m| m.state == MessageState::Sending);
        let sending = page(sending.cloned()).iter().map(|m| m.id).collect();
        let missed = self.calls.iter().filter(|c| c.unseen).count() as u32;
        View {
            contacts,
            threads,
            sending,
            calls,
            counts: (unread(&self.messages), missed),
            settings: self.settings,
            sharing: self.sharing.clone(),
            recovered: self.recovered,
            home: self.home,
        }
    }

    fn unshare(&mut self, id: Id) {
        self.sharing.recipients.retain(|r| *r != id);
        self.sharing.enabled &= !self.sharing.recipients.is_empty();
    }

    /// Applies a permitted change. Reads are compared through `view`.
    pub fn apply(&mut self, request: &DataRequest) -> DataReply {
        match self.change(request) {
            Ok(reply) => reply,
            Err(fault) => DataReply::Fault(fault),
        }
    }
    fn change(&mut self, request: &DataRequest) -> Result<DataReply, Fault> {
        fn put<T: Clone>(
            list: &mut Vec<T>,
            next: &mut Id,
            mut item: T,
            id: fn(&mut T) -> &mut Id,
        ) -> Result<DataReply, Fault> {
            let wanted = *id(&mut item);
            if wanted == 0 {
                *id(&mut item) = *next;
                *next += 1;
                list.push(item);
                return Ok(DataReply::Id(*next - 1));
            }
            for old in list {
                if *id(old) == wanted {
                    *old = item;
                    return Ok(DataReply::Id(wanted));
                }
            }
            Err(Fault::NotFound)
        }
        match request.clone() {
            DataRequest::SaveContact { contact } => {
                check::name(&contact.name)?;
                check::number(&contact.number)?;
                let moved = |c: &Contact| c.id == contact.id && c.number != contact.number;
                if self.contacts.iter().any(moved) {
                    self.unshare(contact.id);
                }
                return put(&mut self.contacts, &mut self.next, contact, |c| &mut c.id);
            }
            DataRequest::DeleteContact { id } => {
                let at = self
                    .contacts
                    .iter()
                    .position(|c| c.id == id)
                    .ok_or(Fault::NotFound)?;
                self.contacts.remove(at);
                self.unshare(id);
            }
            DataRequest::SaveMessage { message } => {
                if received(message.state) {
                    check::sender(&message.number)?;
                    check::received_text(&message.text)?;
                } else {
                    check::number(&message.number)?;
                    check::text(&message.text)?;
                }
                return put(&mut self.messages, &mut self.next, message, |m| &mut m.id);
            }
            DataRequest::SetMessageState { id, state } => {
                let m = self
                    .messages
                    .iter_mut()
                    .find(|m| m.id == id)
                    .ok_or(Fault::NotFound)?;
                let retry = state == MessageState::Sending && m.state != MessageState::Failed;
                if retry || received(m.state) != received(state) {
                    return Err(Fault::WrongState);
                }
                m.state = state;
            }
            DataRequest::MarkRead { number } => {
                let ids = self.thread(&number);
                for m in &mut self.messages {
                    if ids.contains(&m.id) && m.state == MessageState::ReceivedUnread {
                        m.state = MessageState::ReceivedRead;
                    }
                }
            }
            DataRequest::DeleteThread { number } => {
                let ids = self.thread(&number);
                if ids.is_empty() {
                    return Err(Fault::NotFound);
                }
                self.messages.retain(|m| !ids.contains(&m.id));
            }
            DataRequest::SaveCall { call } => {
                if call.kind == CallKind::Outgoing && !call.number.is_empty() {
                    check::number(&call.number)?;
                } else {
                    check::sender(&call.number)?;
                }
                if call.unseen && call.kind != CallKind::Missed {
                    return Err(Fault::Invalid);
                }
                let reply = put(&mut self.calls, &mut self.next, call, |c| &mut c.id);
                let saved = match reply {
                    Ok(DataReply::Id(id)) => id,
                    other => return other,
                };
                let size = |calls: &[CallRecord]| -> usize {
                    calls.iter().map(|c| 20 + c.number.len()).sum()
                };
                while self.calls.len() > MAX_CALLS || size(&self.calls) > self.call_bytes {
                    let oldest = self.calls.iter().position(|c| c.id != saved).unwrap();
                    self.calls.remove(oldest);
                }
                return reply;
            }
            DataRequest::AcknowledgeRecovery => self.recovered = false,
            DataRequest::SetHomeCountry { code } => {
                if !HOMES[..HOMES.len() - 2].contains(&code) {
                    return Err(Fault::Invalid);
                }
                self.home = Some(code);
            }
            DataRequest::MarkCallsSeen => self.calls.iter_mut().for_each(|c| c.unseen = false),
            DataRequest::SetSettings { settings } => {
                check::settings(&settings)?;
                self.settings = settings;
            }
            DataRequest::SetSharing { mut sharing } => {
                check::sharing(&sharing)?;
                sharing
                    .recipients
                    .retain(|r| self.contacts.iter().any(|c| c.id == *r));
                sharing.enabled &= !sharing.recipients.is_empty();
                self.sharing = sharing;
            }
            read => panic!("not a change: {read:?}"),
        }
        Ok(DataReply::Done)
    }
}

pub const NUMBERS: [&str; 14] = [
    "+61491570006",
    "0491570006",
    "+82491570006",
    "+61491570110",
    "0491570110",
    "491570110",
    "+12025550123",
    "2025550123",
    "+390655501234",
    "0655501234",
    "+35320915550",
    "000",
    "LittleBank",
    "",
];

fn id(rng: &mut Rng, known: Vec<Id>) -> Id {
    if known.is_empty() || rng.below(12) == 0 {
        1 + rng.below(400) as Id
    } else {
        rng.pick(&known)
    }
}

/// A random change. `long` is the most characters in a message.
pub fn change(rng: &mut Rng, model: &Model, long: usize) -> DataRequest {
    use MessageState::*;
    let number = rng.pick(&NUMBERS).to_string();
    // Often unknown, and rarely in the order of saving.
    let time = match rng.below(50) {
        n if n < 10 => UNKNOWN[n % 4],
        n => KNOWN + n as Time,
    };
    let contact_ids = || model.contacts.iter().map(|c| c.id).collect::<Vec<_>>();
    match rng.below(100) {
        0..=11 => {
            let names = [
                "Sam", "sam", "민지", "가람", "Zoë", "élodie", "Al", " ", "al",
            ];
            let edit = rng.below(3) == 0;
            let contact = Contact {
                id: if edit { id(rng, contact_ids()) } else { 0 },
                name: rng.pick(&names).into(),
                number,
            };
            DataRequest::SaveContact { contact }
        }
        12..=17 => DataRequest::DeleteContact {
            id: id(rng, contact_ids()),
        },
        18..=52 => {
            let text = rng.pick(&["a", "글", "😀"]).repeat(rng.below(long + 1));
            let state = rng.pick(&[ReceivedUnread, ReceivedUnread, Sending, Sent, Failed]);
            let known = model.messages.iter().map(|m| m.id).collect();
            let id = if rng.below(5) == 0 { id(rng, known) } else { 0 };
            DataRequest::SaveMessage {
                message: Message {
                    id,
                    number,
                    text,
                    time,
                    state,
                },
            }
        }
        53..=64 => {
            let known = model.messages.iter().map(|m| m.id).collect();
            let all = [
                ReceivedUnread,
                ReceivedRead,
                Sending,
                Sent,
                Delivered,
                Failed,
            ];
            DataRequest::SetMessageState {
                id: id(rng, known),
                state: rng.pick(&all),
            }
        }
        65..=70 => DataRequest::MarkRead { number },
        71..=77 => DataRequest::DeleteThread { number },
        78..=86 => {
            use CallKind::*;
            let kind = rng.pick(&[Outgoing, Incoming, Missed, Missed, Rejected]);
            let known = model.calls.iter().map(|c| c.id).collect();
            let id = if rng.below(4) == 0 { id(rng, known) } else { 0 };
            let unseen = kind == Missed && rng.below(4) > 0 || rng.below(20) == 0;
            let call = CallRecord {
                id,
                number,
                kind,
                time,
                seconds: 5,
                unseen,
            };
            DataRequest::SaveCall { call }
        }
        87..=89 => DataRequest::MarkCallsSeen,
        90 => DataRequest::SetHomeCountry {
            code: rng.pick(&HOMES),
        },
        91 => DataRequest::AcknowledgeRecovery,
        92..=93 => DataRequest::SetSettings {
            settings: Settings {
                language: rng.pick(&[Language::English, Language::Korean]),
                large_text: rng.below(2) == 0,
                theme: rng.pick(&[Theme::Light, Theme::Dark, Theme::Terminal]),
                clock_24h: rng.below(2) == 0,
                utc_offset_minutes: rng.pick(&[-721, -720, 600, 840]),
            },
        },
        _ => {
            let mut recipients = vec![];
            for _ in 0..rng.below(4) {
                recipients.push(id(rng, contact_ids()));
            }
            DataRequest::SetSharing {
                sharing: Sharing {
                    enabled: rng.below(3) > 0,
                    recipients,
                    interval_minutes: rng.pick(&[14, 15, 60]),
                    last_tried: rng.pick(&[None, Some(time)]),
                    last_sent: rng.pick(&[None, Some(time + 1)]),
                },
            }
        }
    }
}
