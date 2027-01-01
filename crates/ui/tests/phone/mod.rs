//! A stand-in for the three services and a hand to work the phone with. Shared
//! by the tests and the `shots` example. Holds no logic of the interface.
#![allow(dead_code)]

use std::collections::VecDeque;

use littleos_abi::{InputEvent, notify};
use littleos_proto::number::same;
use littleos_proto::*;
use littleos_ui::{App, Description, Rect, Reply, Request, Unreachable, keys};

pub const WIDTH: usize = 480;
pub const HEIGHT: usize = 800;
pub const MS: u64 = 1_000_000;
pub const SECOND: u64 = 1_000 * MS;
/// 2026-12-25 09:41 UTC.
pub const NOW: u64 = 1_798_191_660;

pub const MINA: &str = "01055501234";
pub const DAD: &str = "01055505678";
pub const SHOP: &str = "LittleBank";

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Down {
    pub data: bool,
    pub phone: bool,
    pub location: bool,
}

thread_local! {
    /// What new phones start with, so that one test can repeat others.
    pub static THEME: std::cell::Cell<Theme> = const { std::cell::Cell::new(Theme::Light) };
}

/// Services as the interface sees them.
pub struct Services {
    pub settings: Settings,
    pub contacts: Vec<Contact>,
    pub messages: Vec<Message>,
    pub calls: Vec<CallRecord>,
    pub sharing: Sharing,
    pub call: CallState,
    pub network: Network,
    pub down: Down,
    pub recovered: bool,
    pub messages_full: bool,
    /// How many more hang-ups the phone service does not survive.
    pub dies_on_hang_up: u32,
    /// A restarted phone service has not asked the modem for its calls yet.
    pub knows_calls: bool,
    /// What went wrong with the last scheduled location.
    pub location_fault: Option<Fault>,
    /// What a newly started sharing says about its first round.
    pub last_tried: Option<Time>,
    pub home_country: Option<u16>,
    /// The modem does not confirm that a call has ended.
    pub slow_to_end: bool,
    /// Fault for the next requests that change something.
    pub refuse: Option<Fault>,
    /// Everything asked for, in order.
    pub log: Vec<Request>,
    pub notes: u64,
    next: Id,
}

pub fn contact(id: Id, name: &str, number: &str) -> Contact {
    Contact {
        id,
        name: name.into(),
        number: number.into(),
    }
}

impl Services {
    pub fn empty() -> Self {
        Self {
            settings: Settings {
                language: Language::English,
                large_text: true,
                theme: THEME.get(),
                clock_24h: true,
                utc_offset_minutes: 0,
            },
            contacts: Vec::new(),
            messages: Vec::new(),
            calls: Vec::new(),
            sharing: Sharing {
                enabled: false,
                recipients: Vec::new(),
                interval_minutes: 60,
                last_tried: None,
                last_sent: None,
            },
            call: CallState::Idle,
            network: Network {
                registration: Registration::Home,
                bars: 3,
            },
            down: Down::default(),
            recovered: false,
            messages_full: false,
            dies_on_hang_up: 0,
            knows_calls: true,
            location_fault: None,
            last_tried: None,
            home_country: None,
            slow_to_end: false,
            refuse: None,
            log: Vec::new(),
            notes: 0,
            next: 1000,
        }
    }

    /// Fictional people and an ordinary day.
    pub fn lived_in() -> Self {
        let mut s = Self::empty();
        s.contacts = vec![
            contact(1, "Dad", DAD),
            contact(2, "Grandma Rose", "07700900123"),
            contact(3, "Mina Park", MINA),
            contact(4, "Swimming club office", "0491570156"),
            contact(5, "김민준", "01055509999"),
            contact(6, "할머니", "01055507777"),
        ];
        let mut id = 0;
        let mut add = |number: &str, text: &str, ago: u64, state| {
            id += 1;
            s.messages.push(Message {
                id,
                number: number.into(),
                text: text.into(),
                time: NOW - ago * 60,
                state,
            });
        };
        use MessageState::*;
        add(
            MINA,
            "Are you coming to the park later?",
            1500,
            ReceivedRead,
        );
        add(MINA, "Yes! After lunch", 1490, Delivered);
        add(
            MINA,
            "Bring the blue ball, please. The other one has a hole in it.",
            62,
            ReceivedRead,
        );
        add(MINA, "OK, see you at 2", 58, Sent);
        add(MINA, "Can Jun come as well?", 57, Failed);
        add(
            "01055509999",
            "내일 학교 끝나고 같이 도서관에 갈래?",
            30,
            ReceivedUnread,
        );
        add("01055509999", "책 반납해야 해", 29, ReceivedUnread);
        add(DAD, "Home by five. Love you", 200, ReceivedRead);
        add(
            SHOP,
            "Your pocket money of 5.00 has arrived.",
            3000,
            ReceivedRead,
        );
        let mut call = |id, number: &str, kind, ago: u64, seconds, unseen| {
            s.calls.push(CallRecord {
                id,
                number: number.into(),
                kind,
                time: NOW - ago * 60,
                seconds,
                unseen,
            });
        };
        call(1, DAD, CallKind::Missed, 15, 0, true);
        call(2, MINA, CallKind::Outgoing, 90, 245, false);
        call(3, "", CallKind::Missed, 400, 0, false);
        call(4, "07700900123", CallKind::Incoming, 1600, 1260, false);
        call(5, "01055500000", CallKind::Rejected, 5000, 0, false);
        s
    }

    fn sorted_threads(&self) -> Vec<Thread> {
        let mut out: Vec<Thread> = Vec::new();
        for m in self.newest() {
            let unread = u32::from(m.state == MessageState::ReceivedUnread);
            match out
                .iter_mut()
                .find(|t| same(&t.number, &m.number, self.home_country))
            {
                Some(t) => t.unread += unread,
                None => out.push(Thread {
                    number: m.number.clone(),
                    last: m.clone(),
                    unread,
                }),
            }
        }
        out
    }

    fn newest(&self) -> Vec<Message> {
        let mut all = self.messages.clone();
        all.sort_by_key(|m| std::cmp::Reverse((m.time, m.id)));
        all
    }

    pub fn new_id(&mut self) -> Id {
        self.next += 1;
        self.next
    }

    pub fn receive(&mut self, number: &str, text: &str, time: Time) {
        let id = self.new_id();
        self.messages.push(Message {
            id,
            number: number.into(),
            text: text.into(),
            time,
            state: MessageState::ReceivedUnread,
        });
        self.notes |= notify::MESSAGES_CHANGED;
    }

    pub fn set_call(&mut self, call: CallState) {
        self.call = call;
        self.notes |= notify::CALLS_CHANGED;
    }

    pub fn asked(&self, test: impl Fn(&Request) -> bool) -> usize {
        self.log.iter().filter(|r| test(r)).count()
    }

    pub fn answer(&mut self, request: &Request, now: u64) -> Result<Reply, Unreachable> {
        self.log.push(request.clone());
        // Everything must be something the real protocol can carry.
        match request {
            Request::Data(r) => {
                assert!(r.encode().is_ok(), "{r:?}");
                if self.down.data {
                    return Err(Unreachable);
                }
                Ok(Reply::Data(self.data(r)))
            }
            Request::Phone(r) => {
                assert!(r.encode().is_ok(), "{r:?}");
                if *r == PhoneRequest::HangUp && !self.down.phone && self.dies_on_hang_up > 0 {
                    self.dies_on_hang_up -= 1;
                    self.down.phone = true;
                }
                if self.down.phone {
                    return Err(Unreachable);
                }
                Ok(Reply::Phone(self.phone(r, now)))
            }
            Request::Location(r) => {
                assert!(r.encode().is_ok(), "{r:?}");
                if self.down.location {
                    return Err(Unreachable);
                }
                Ok(Reply::Location(self.location(r)))
            }
        }
    }

    fn data(&mut self, request: &DataRequest) -> DataReply {
        fn page<T: Clone>(all: &[T], offset: u32) -> (u32, Vec<T>) {
            let items = all.iter().skip(offset as usize).take(MAX_PAGE).cloned();
            (all.len() as u32, items.collect())
        }
        let changes = matches!(
            request,
            DataRequest::SaveContact { .. }
                | DataRequest::DeleteContact { .. }
                | DataRequest::DeleteThread { .. }
                | DataRequest::SetSettings { .. }
        );
        if let (true, Some(fault)) = (changes, self.refuse) {
            return DataReply::Fault(fault);
        }
        match request {
            DataRequest::ListContacts { offset } => {
                let (total, items) = page(&self.contacts, *offset);
                DataReply::Contacts { total, items }
            }
            DataRequest::GetContact { id } => match self.contacts.iter().find(|c| c.id == *id) {
                Some(c) => DataReply::Contact(c.clone()),
                None => DataReply::Fault(Fault::NotFound),
            },
            DataRequest::SaveContact { contact } => {
                let mut contact = contact.clone();
                if contact.id == 0 {
                    contact.id = self.new_id();
                }
                let id = contact.id;
                // Consent was given for the old number.
                if self
                    .contacts
                    .iter()
                    .any(|c| c.id == id && c.number != contact.number)
                {
                    self.sharing.recipients.retain(|r| *r != id);
                    self.sharing.enabled &= !self.sharing.recipients.is_empty();
                    self.notes |= notify::SHARING_CHANGED;
                }
                self.contacts.retain(|c| c.id != id);
                self.contacts.push(contact);
                self.contacts.sort_by(|a, b| a.name.cmp(&b.name));
                DataReply::Id(id)
            }
            DataRequest::DeleteContact { id } => {
                self.contacts.retain(|c| c.id != *id);
                self.sharing.recipients.retain(|r| r != id);
                DataReply::Done
            }
            DataRequest::ListThreads { offset } => {
                let (total, items) = page(&self.sorted_threads(), *offset);
                DataReply::Threads { total, items }
            }
            DataRequest::ListMessages { number, offset } => {
                let mut all = self.newest();
                all.retain(|m| same(&m.number, number, self.home_country));
                let (total, items) = page(&all, *offset);
                DataReply::Messages { total, items }
            }
            DataRequest::MarkRead { number } => {
                let home = self.home_country;
                let ours = |m: &&mut Message| same(&m.number, number, home);
                for m in self.messages.iter_mut().filter(ours) {
                    if m.state == MessageState::ReceivedUnread {
                        m.state = MessageState::ReceivedRead;
                    }
                }
                DataReply::Done
            }
            DataRequest::DeleteThread { number } => {
                let home = self.home_country;
                self.messages.retain(|m| !same(&m.number, number, home));
                DataReply::Done
            }
            DataRequest::ListCalls { offset } => {
                let (total, items) = page(&self.calls, *offset);
                DataReply::Calls { total, items }
            }
            DataRequest::MarkCallsSeen => {
                self.calls.iter_mut().for_each(|c| c.unseen = false);
                DataReply::Done
            }
            DataRequest::Counts => DataReply::Counts {
                unread: self.sorted_threads().iter().map(|t| t.unread).sum(),
                missed: self.calls.iter().filter(|c| c.unseen).count() as u32,
            },
            DataRequest::GetSettings => DataReply::Settings(self.settings),
            DataRequest::SetSettings { settings } => {
                self.settings = *settings;
                DataReply::Done
            }
            DataRequest::GetHealth => DataReply::Health {
                recovered: self.recovered,
                messages_full: self.messages_full,
                home_country: self.home_country,
            },
            DataRequest::AcknowledgeRecovery => {
                self.recovered = false;
                self.notes |= notify::HEALTH_CHANGED;
                DataReply::Done
            }
            DataRequest::GetSharing => DataReply::Sharing(self.sharing.clone()),
            other => panic!("the interface may not send {other:?}"),
        }
    }

    fn phone(&mut self, request: &PhoneRequest, now: u64) -> PhoneReply {
        if let (false, Some(fault)) = (matches!(request, PhoneRequest::Status), self.refuse) {
            return PhoneReply::Fault(fault);
        }
        if !self.knows_calls {
            return match request {
                PhoneRequest::Status => PhoneReply::Status {
                    call: CallState::Idle,
                    network: self.network,
                },
                _ => PhoneReply::Fault(Fault::WrongState),
            };
        }
        match request {
            PhoneRequest::Status => PhoneReply::Status {
                call: self.call.clone(),
                network: self.network,
            },
            PhoneRequest::Dial { number } => {
                self.set_call(CallState::Dialing {
                    number: number.clone(),
                });
                PhoneReply::Done
            }
            PhoneRequest::Answer => match self.call.clone() {
                CallState::Incoming { number } => {
                    self.set_call(CallState::Active { number, since: now });
                    PhoneReply::Done
                }
                _ => PhoneReply::Fault(Fault::WrongState),
            },
            PhoneRequest::HangUp if self.slow_to_end => {
                let number = match self.call.clone() {
                    CallState::Dialing { number }
                    | CallState::Ringing { number }
                    | CallState::Incoming { number }
                    | CallState::Active { number, .. }
                    | CallState::Ending { number } => number,
                    _ => return PhoneReply::Fault(Fault::WrongState),
                };
                self.set_call(CallState::Ending { number });
                PhoneReply::Done
            }
            PhoneRequest::HangUp => {
                let (number, seconds) = match self.call.clone() {
                    CallState::Dialing { number }
                    | CallState::Ringing { number }
                    | CallState::Incoming { number } => (number, 0),
                    CallState::Active { number, since } => {
                        (number, ((now - since) / SECOND) as u32)
                    }
                    _ => return PhoneReply::Fault(Fault::WrongState),
                };
                self.set_call(CallState::Ended {
                    number,
                    reason: EndReason::Local,
                    seconds,
                });
                PhoneReply::Done
            }
            PhoneRequest::DismissEnded => {
                self.set_call(CallState::Idle);
                PhoneReply::Done
            }
            PhoneRequest::Tone { .. } => PhoneReply::Done,
            PhoneRequest::SendSms { number, text } => {
                let id = self.new_id();
                self.messages.push(Message {
                    id,
                    number: number.clone(),
                    text: text.clone(),
                    time: NOW + 1,
                    state: MessageState::Sending,
                });
                self.notes |= notify::MESSAGES_CHANGED;
                PhoneReply::Queued(id)
            }
            PhoneRequest::RetrySms { id } => {
                match self.messages.iter_mut().find(|m| m.id == *id) {
                    Some(m) if m.state == MessageState::Failed => m.state = MessageState::Sending,
                    _ => return PhoneReply::Fault(Fault::NotFound),
                }
                self.notes |= notify::MESSAGES_CHANGED;
                PhoneReply::Queued(*id)
            }
            PhoneRequest::Position
            | PhoneRequest::CancelQueued
            | PhoneRequest::SendOutcome { .. } => panic!("not for the interface"),
        }
    }

    fn location(&mut self, request: &LocationRequest) -> LocationReply {
        if let (false, Some(fault)) = (matches!(request, LocationRequest::Status), self.refuse) {
            return LocationReply::Fault(fault);
        }
        match request {
            LocationRequest::Status => LocationReply::Status {
                sharing: self.sharing.clone(),
                last_fault: self.location_fault,
            },
            LocationRequest::Configure {
                enabled,
                recipients,
                interval_minutes,
            } => {
                assert!(*enabled && !recipients.is_empty());
                self.sharing = Sharing {
                    enabled: true,
                    recipients: recipients.clone(),
                    interval_minutes: *interval_minutes,
                    last_tried: self.last_tried,
                    last_sent: None,
                };
                self.notes |= notify::SHARING_CHANGED;
                LocationReply::Done
            }
            LocationRequest::Revoke => {
                self.sharing.enabled = false;
                self.sharing.recipients.clear();
                self.notes |= notify::SHARING_CHANGED;
                LocationReply::Done
            }
            LocationRequest::ShareNow => LocationReply::Done,
        }
    }
}

/// The phone in somebody's hand.
pub struct Phone {
    pub app: App,
    pub services: Services,
    pub now: u64,
    pub wall_offset: u64,
    /// False if nobody has told the phone the time.
    pub clock: bool,
    /// Requests are kept unanswered while this is set.
    pub silent: bool,
    /// Requests this picks are put in `held` instead of being answered.
    pub hold_back: Option<fn(&Request) -> bool>,
    pub held: Vec<littleos_ui::Outgoing>,
    pub pending: VecDeque<littleos_ui::Outgoing>,
    pub pixels: Vec<u32>,
    pub dirty: Vec<Rect>,
}

impl Phone {
    pub fn new(services: Services) -> Self {
        let mut phone = Self {
            app: App::new(WIDTH as u32, HEIGHT as u32),
            services,
            now: 0,
            wall_offset: NOW,
            clock: true,
            silent: false,
            hold_back: None,
            held: Vec::new(),
            pending: VecDeque::new(),
            pixels: vec![0; WIDTH * HEIGHT],
            dirty: Vec::new(),
        };
        phone.wait(SECOND);
        phone
    }

    /// Carries requests and notifications until nothing is left to carry.
    pub fn serve(&mut self) {
        for _ in 0..500 {
            while let Some(out) = self.app.next_request() {
                self.pending.push_back(out);
            }
            if self.silent {
                return;
            }
            if let Some(out) = self.pending.pop_front() {
                if self.hold_back.is_some_and(|picks| picks(&out.request)) {
                    self.held.push(out);
                    continue;
                }
                let reply = self.services.answer(&out.request, self.now);
                self.app.reply(out.ticket, reply);
            } else if self.services.notes != 0 {
                self.app.notified(std::mem::take(&mut self.services.notes));
            } else {
                return;
            }
        }
        panic!("requests never stop");
    }

    fn tell_time(&mut self) {
        let wall = if self.clock {
            self.wall_offset + self.now / SECOND
        } else {
            UNKNOWN_TIME
        };
        self.app.advance(self.now, wall);
    }

    /// The phone does not know the time, and did not when any of this happened.
    /// Only the texts it received have one, if `stamped`.
    pub fn forget_time(&mut self, stamped: bool) {
        self.clock = false;
        for m in &mut self.services.messages {
            let received = matches!(
                m.state,
                MessageState::ReceivedUnread | MessageState::ReceivedRead
            );
            if !(received && stamped) {
                m.time = UNKNOWN_TIME;
            }
        }
        self.services
            .calls
            .iter_mut()
            .for_each(|c| c.time = UNKNOWN_TIME);
        let sharing = &mut self.services.sharing;
        for time in [&mut sharing.last_tried, &mut sharing.last_sent] {
            *time = time.map(|_| UNKNOWN_TIME);
        }
        self.app.notified(
            notify::MESSAGES_CHANGED
                | notify::CALLS_CHANGED
                | notify::SHARING_CHANGED
                | notify::SETTINGS_CHANGED,
        );
        self.wait(SECOND);
    }

    pub fn tick(&mut self) {
        self.tell_time();
        self.app.input(&[]);
        self.serve();
        self.draw();
    }

    /// Lets time pass the way the real program does: from deadline to deadline.
    pub fn wait(&mut self, time: u64) {
        let end = self.now + time;
        let mut wakes = 0;
        self.serve();
        while let Some(next) = self.app.deadline().filter(|d| *d < end) {
            assert!(next >= self.now);
            self.now = next;
            self.tick();
            wakes += 1;
            assert!(wakes < 20_000, "the interface never rests");
        }
        self.now = end;
        self.tick();
    }

    pub fn events(&mut self, events: &[(u16, u16, i32)]) {
        let events: Vec<InputEvent> = events
            .iter()
            .map(|&(kind, code, value)| InputEvent { kind, code, value })
            .collect();
        self.tell_time();
        self.app.input(&events);
        self.serve();
        self.draw();
    }

    /// One short press of a key.
    pub fn key(&mut self, code: u16) {
        self.events(&[(1, code, 1), (0, 0, 0)]);
        self.wait(40 * MS);
        self.events(&[(1, code, 0), (0, 0, 0)]);
        self.wait(40 * MS);
    }

    pub fn keys(&mut self, codes: &[u16]) {
        codes.iter().for_each(|c| self.key(*c));
    }

    pub fn hold(&mut self, code: u16, time: u64) {
        self.events(&[(1, code, 1), (0, 0, 0)]);
        self.wait(time);
        self.events(&[(1, code, 0), (0, 0, 0)]);
        self.wait(40 * MS);
    }

    /// Types digits, `*` and `#`. A space waits for the letter to settle.
    pub fn type_keys(&mut self, script: &str) {
        for c in script.chars() {
            match c {
                ' ' => self.wait(SECOND + MS),
                '0' => self.key(11),
                '1'..='9' => self.key(c as u16 - '0' as u16 + 1),
                '*' => self.key(keys::STAR),
                '#' => self.key(keys::HASH),
                _ => panic!("{c}"),
            }
        }
    }

    pub fn touch(&mut self, x: i32, y: i32, down: bool) {
        self.events(&[
            (3, 0, x),
            (3, 1, y),
            (1, keys::TOUCH, down.into()),
            (0, 0, 0),
        ]);
    }

    pub fn tap_at(&mut self, x: i32, y: i32) {
        self.touch(x, y, true);
        self.wait(60 * MS);
        self.touch(x, y, false);
        self.wait(40 * MS);
    }

    pub fn target(&self, label: &str) -> Rect {
        let d = self.app.describe();
        let found = d.targets.iter().find(|t| t.0 == label);
        found.unwrap_or_else(|| panic!("no {label} in {d:#?}")).1
    }

    pub fn tap(&mut self, label: &str) {
        let r = self.target(label);
        self.tap_at(r.x + r.w / 2, r.y + r.h / 2);
    }

    pub fn long_touch(&mut self, label: &str, time: u64) {
        let r = self.target(label);
        self.touch(r.x + r.w / 2, r.y + r.h / 2, true);
        self.wait(time);
        self.touch(r.x + r.w / 2, r.y + r.h / 2, false);
        self.wait(40 * MS);
    }

    pub fn drag(&mut self, from: (i32, i32), to: (i32, i32)) {
        self.touch(from.0, from.1, true);
        for i in 1..=8 {
            let at = |a: i32, b: i32| a + (b - a) * i / 8;
            self.events(&[
                (3, 0, at(from.0, to.0)),
                (3, 1, at(from.1, to.1)),
                (0, 0, 0),
            ]);
        }
        self.touch(to.0, to.1, false);
        self.wait(40 * MS);
    }

    /// Presses `code` until the focus is on `label`.
    pub fn focus(&mut self, label: &str, code: u16) {
        for _ in 0..60 {
            let d = self.app.describe();
            let here = d.focus.expect("focus");
            if d.targets.iter().any(|t| t.0 == label && t.1 == here) {
                return;
            }
            self.key(code);
        }
        panic!("cannot reach {label}: {:#?}", self.app.describe());
    }

    /// Goes down to an entry and selects it.
    pub fn pick(&mut self, label: &str) {
        self.focus(label, keys::DOWN);
        self.key(keys::SELECT);
    }

    pub fn see(&self) -> Description {
        self.app.describe()
    }

    pub fn screen(&self) -> &'static str {
        self.app.describe().screen
    }

    #[track_caller]
    pub fn on(&self, screen: &str) {
        assert_eq!(self.screen(), screen, "{:#?}", self.see().texts);
    }

    pub fn shows(&self, text: &str) -> bool {
        self.app.describe().texts.iter().any(|t| t.contains(text))
    }

    #[track_caller]
    pub fn sees(&self, text: &str) {
        assert!(self.shows(text), "no {text:?} in {:#?}", self.see().texts);
    }

    /// Draws only what changed, as the real program does after every step.
    pub fn draw(&mut self) -> Vec<Rect> {
        let dirty = self.app.render(&mut self.pixels, WIDTH);
        self.dirty.extend(&dirty);
        dirty
    }

    /// Everything drawn since the last call.
    pub fn drawn(&mut self) -> Vec<Rect> {
        self.draw();
        std::mem::take(&mut self.dirty)
    }

    /// Drawing piece by piece must leave the same as drawing it all at once.
    #[track_caller]
    pub fn draws_true(&mut self) {
        self.draw();
        let pieces = self.pixels.clone();
        self.app.invalidate();
        self.draw();
        let wrong = (0..pieces.len()).find(|i| pieces[*i] != self.pixels[*i]);
        let wrong = wrong.map(|i| (i % WIDTH, i / WIDTH));
        assert_eq!(wrong, None, "left over on {}", self.screen());
    }
}
