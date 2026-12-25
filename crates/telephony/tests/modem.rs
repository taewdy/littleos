//! Whole lives of a phone with a modem that behaves like one: it answers in
//! order, but may be slow, deaf while it sends an SMS, refuse to hang up, lose
//! commands or go away. TEL-001, MSG-001, LOC-001, REL-001.
//!
//! Unlike `robust.rs` this knows what really happened, so it can tell whether
//! the phone says so.
mod common;
use common::*;
use littleos_abi::manifest::Program;
use littleos_proto::*;
use std::collections::{HashMap, VecDeque};

#[derive(Default)]
struct Sms {
    prompted: bool,
    /// The part it is working on and when that ends.
    part: Option<(Id, usize)>,
    due: u64,
}

struct Call {
    id: u32,
    number: String,
    incoming: bool,
    active: bool,
    since: u64,
}

#[derive(Default)]
struct Modem {
    line: Vec<u8>,
    held: VecDeque<u8>,
    sms: Option<Sms>,
    call: Option<Call>,
    calls: u32,
    waiting: bool,
    registered: bool,
    /// Behaviour for now.
    slow: u64,
    deaf: bool,
    refuse_hang_up: u32,
    lose_next: bool,
    /// SMS from the network, and whether the first one is with the phone.
    incoming: VecDeque<String>,
    delivered: bool,
    /// What happened.
    pdus: HashMap<String, (Id, usize)>,
    accepted: HashMap<(Id, usize), u32>,
    acknowledged: Vec<String>,
    dialled: Vec<String>,
    reference: u8,
    references: HashMap<u8, (Id, usize)>,
    output: String,
}

impl Modem {
    fn say(&mut self, line: &str) {
        self.output += &format!("\r\n{line}\r\n");
    }

    fn feed(&mut self, bytes: &[u8], now: u64, store: &Store) {
        self.held.extend(bytes);
        self.work(now, store);
    }

    /// Everything that is due, in order.
    fn work(&mut self, now: u64, store: &Store) {
        loop {
            if let Some(sms) = &mut self.sms
                && now >= sms.due
            {
                if let Some(part) = sms.part {
                    self.sms = None;
                    if self.registered {
                        self.reference = self.reference.wrapping_add(1);
                        *self.accepted.entry(part).or_default() += 1;
                        self.references.insert(self.reference, part);
                        self.say(&format!("+CMGS: {}", self.reference));
                        self.say("OK");
                    } else {
                        self.say("+CMS ERROR: 331");
                    }
                } else if !sms.prompted {
                    sms.prompted = true;
                    self.line.clear();
                    self.output += "\r\n> ";
                }
            }
            let prompt = self
                .sms
                .as_ref()
                .is_some_and(|s| s.prompted && s.part.is_none());
            if self.deaf && self.sms.is_some() && !prompt {
                return;
            }
            let Some(byte) = self.held.pop_front() else {
                break;
            };
            match byte {
                0x1B if prompt => {
                    self.sms = None;
                    self.line.clear();
                    self.say("OK");
                }
                0x1A if prompt => {
                    let pdu = String::from_utf8(std::mem::take(&mut self.line)).unwrap();
                    let part = *self.pdus.get(&pdu).expect("a whole PDU");
                    let due = now + self.slow;
                    self.sms = Some(Sms {
                        prompted: true,
                        part: Some(part),
                        due,
                    });
                }
                0x08 => drop(self.line.pop()),
                b'\r' if !prompt => {
                    let line = String::from_utf8(std::mem::take(&mut self.line)).unwrap();
                    self.command(&line, now, store);
                }
                0x20.. => self.line.push(byte),
                _ => {}
            }
        }
        if !self.delivered
            && let Some(text) = self.incoming.front()
        {
            self.delivered = true;
            self.output += &format!("\r\n{}\r\n", cmt(text));
        }
    }

    fn command(&mut self, line: &str, now: u64, store: &Store) {
        if std::mem::take(&mut self.lose_next) {
            return;
        }
        let call = self.call.as_mut();
        if let Some(number) = line.strip_prefix("ATD") {
            let number = number.strip_suffix(';').unwrap();
            self.dialled.push(number.into());
            if call.is_some() || !self.registered {
                return self.say("+CME ERROR: 30");
            }
            self.start_call(number, false, now);
        } else if line == "ATA" {
            match call {
                Some(call) if call.incoming && !call.active => call.active = true,
                _ => return self.say("NO CARRIER"),
            }
        } else if line == "AT+CHUP" {
            if call.is_some() && self.refuse_hang_up > 0 {
                self.refuse_hang_up -= 1;
                return self.say("ERROR");
            }
            self.call = None;
        } else if line == "AT+CHLD=0" {
            if !std::mem::take(&mut self.waiting) {
                return self.say("+CME ERROR: 3");
            }
        } else if line == "AT+CLCC" {
            if let Some(call) = call {
                let status = match call {
                    Call { active: true, .. } => 0,
                    Call { incoming: true, .. } => 4,
                    _ => 3,
                };
                let (direction, number) = (u8::from(call.incoming), call.number.clone());
                self.say(&format!(
                    "+CLCC: 1,{direction},{status},0,0,\"{number}\",145"
                ));
            }
        } else if line.starts_with("AT+CMGS=") {
            assert!(self.sms.is_none(), "two at a time");
            assert!(self.call.is_none(), "an SMS during a call");
            self.sms = Some(Sms {
                due: now + self.slow / 2,
                ..Sms::default()
            });
            return;
        } else if line == "AT+CNMA=1" {
            if !self.delivered {
                return self.say("+CMS ERROR: 340");
            }
            let text = self.incoming.pop_front().unwrap();
            self.delivered = false;
            self.acknowledged.push(text.clone());
            let sent = self.acknowledged.iter().filter(|t| **t == text).count();
            let stored = store.messages.iter().filter(|m| m.text == text).count();
            assert_eq!(stored, sent, "acknowledged and not stored, or twice");
        } else if line.starts_with("AT+CNMI") {
            // Delivery starts anew.
            self.delivered = false;
        } else if line.ends_with("AT+CSQ") {
            self.say("+CSQ: 25,0");
        } else if line == "AT+CPIN?" {
            self.say("+CPIN: READY");
        } else if line == "AT+CREG?" {
            let status = if self.registered { 1 } else { 2 };
            self.say(&format!("+CREG: 1,{status}"));
        } else if line == "AT+CIMI" {
            self.say("001010000000001");
        } else {
            assert!(line.starts_with("AT"), "{line:?}");
        }
        self.say("OK");
    }

    fn start_call(&mut self, number: &str, incoming: bool, now: u64) {
        self.calls += 1;
        self.call = Some(Call {
            id: self.calls,
            number: number.into(),
            incoming,
            active: false,
            since: now,
        });
    }

    fn restart(&mut self) {
        *self = Modem {
            incoming: std::mem::take(&mut self.incoming),
            pdus: std::mem::take(&mut self.pdus),
            accepted: std::mem::take(&mut self.accepted),
            acknowledged: std::mem::take(&mut self.acknowledged),
            dialled: std::mem::take(&mut self.dialled),
            references: std::mem::take(&mut self.references),
            reference: self.reference,
            calls: self.calls,
            registered: true,
            ..Modem::default()
        };
    }
}

struct World {
    rig: Rig,
    modem: Modem,
    link: bool,
    /// How often the person asked for each message.
    wanted: HashMap<Id, u32>,
    from_location: Vec<Id>,
    /// Tokens of requests that have no answer yet. Holds the message for a
    /// retry, and none for a text from the location service.
    open: HashMap<u64, Option<Id>>,
    /// Cancelled messages, with how often each part had been accepted, and how
    /// many of them were allowed to get through.
    cancelled: Vec<(Vec<(Id, u32)>, u32)>,
    /// The latest call when the person hung up, and whether they were dialling.
    /// Then somebody else may still be ringing.
    hung_up: Option<(u32, bool)>,
    seed: u64,
}

impl World {
    /// Passes bytes both ways until both sides rest.
    fn exchange(&mut self) {
        loop {
            self.rig.run();
            // Messages whose saving has just been confirmed.
            for m in &self.rig.store.messages {
                let received = m.state == MessageState::ReceivedUnread;
                if self.wanted.contains_key(&m.id) || received {
                    continue;
                }
                let parts = littleos_telephony::pdu::submit(&m.number, &m.text, m.id as u8);
                for (i, part) in parts.unwrap().into_iter().enumerate() {
                    self.modem.pdus.insert(part.hex, (m.id, i));
                }
                self.wanted.insert(m.id, 1);
            }
            for (token, reply) in std::mem::take(&mut self.rig.replies) {
                let Some(retried) = self.open.remove(&token) else {
                    continue;
                };
                match (retried, reply) {
                    (Some(id), PhoneReply::Queued(_)) => {
                        *self.wanted.entry(id).or_default() += 1;
                        self.from_location.retain(|i| *i != id);
                        for (messages, _) in &mut self.cancelled {
                            messages.retain(|(i, _)| *i != id);
                        }
                    }
                    (None, PhoneReply::Queued(id)) => self.from_location.push(id),
                    _ => {}
                }
            }
            let written = std::mem::take(&mut self.rig.written);
            if self.link {
                self.modem
                    .feed(written.as_bytes(), self.rig.time, &self.rig.store);
            }
            let output = std::mem::take(&mut self.modem.output);
            if output.is_empty() {
                break;
            }
            if self.link {
                self.rig.raw(&output);
            }
        }
        self.check();
    }

    fn accepted(&self, id: Id) -> u32 {
        let all = self.modem.accepted.iter().filter(|((i, _), _)| *i == id);
        all.map(|(_, n)| n).sum()
    }

    fn check(&mut self) {
        let seed = self.seed;
        for m in &self.rig.store.messages {
            if !matches!(m.state, MessageState::Sent | MessageState::Delivered) {
                continue;
            }
            let parts = self.modem.pdus.values().filter(|(id, _)| *id == m.id);
            for part in parts {
                assert!(
                    self.modem.accepted.contains_key(part),
                    "seed {seed}: {part:?} was never sent"
                );
            }
        }
        for ((id, part), count) in &self.modem.accepted {
            let wanted = self.wanted[id];
            assert!(*count <= wanted, "seed {seed}: part {part} of {id} again");
        }
        for (messages, allowed) in &self.cancelled {
            let escaped = messages.iter().filter(|(id, n)| self.accepted(*id) > *n);
            assert!(
                escaped.count() <= *allowed as usize,
                "seed {seed}: sent after it was cancelled"
            );
        }
        let state = self.rig.call();
        if let CallState::Ended {
            reason: EndReason::Local | EndReason::Rejected,
            ..
        } = state
            && let Some((last, dialling)) = self.hung_up
            && self.link
        {
            let meant = |c: &Call| c.id <= last && !(dialling && c.incoming);
            let up = self.modem.call.as_ref().is_some_and(meant);
            assert!(!up, "seed {seed}: the line is still open");
        }
        if !matches!(state, CallState::Ending { .. } | CallState::Ended { .. }) {
            self.hung_up = None;
        }
    }

    /// Moves on to `end`, stopping whenever either side has something to do.
    fn wait(&mut self, time: u64) {
        let end = self.rig.time + time;
        let mut still = 0;
        loop {
            let sms = self.modem.sms.as_ref();
            let due = sms
                .filter(|s| !s.prompted || s.part.is_some())
                .map(|s| s.due);
            let data = self.rig.asked.as_ref().map(|(at, _)| *at);
            let next = [due, data, self.rig.phone.next_deadline()]
                .into_iter()
                .flatten()
                .min()
                .unwrap_or(end)
                .max(self.rig.time);
            if next > end {
                break;
            }
            let earlier = self.rig.time;
            self.rig.time = next;
            self.rig.data_works();
            self.rig.phone.tick(self.rig.now());
            self.modem.work(self.rig.time, &self.rig.store);
            self.exchange();
            if next == end {
                break;
            }
            still = if next > earlier { 0 } else { still + 1 };
            assert!(still < 9, "seed {}: busy loop", self.seed);
        }
        self.rig.time = end;
    }

    /// Notes the token before the answer can come.
    fn ask_later(&mut self, sender: Program, request: PhoneRequest, note: Option<Option<Id>>) {
        let reply = self.rig.ask_as(sender, request);
        let token = self.rig.last_token();
        if let Some(note) = note {
            self.open.insert(token, note);
        }
        self.rig.replies.extend(reply.map(|r| (token, r)));
    }

    fn step(&mut self, random: &mut Random) {
        const TIMES: [u64; 5] = [
            SECOND / 20,
            SECOND / 2,
            2 * SECOND,
            20 * SECOND,
            90 * SECOND,
        ];
        let time = self.rig.time;
        match random.below(26) {
            0..=2 => {
                let number = if random.below(2) == 0 { "000" } else { NUMBER };
                self.rig.ask(PhoneRequest::Dial {
                    number: number.into(),
                });
            }
            3 | 4 => drop(self.rig.ask(PhoneRequest::Answer)),
            5..=7 => {
                let dialling = matches!(self.rig.call(), CallState::Dialing { .. });
                let last = self.modem.calls;
                if self.rig.ask(PhoneRequest::HangUp) == PhoneReply::Done {
                    self.hung_up = Some((last, dialling));
                }
            }
            8..=11 => {
                let sender = [Program::Ui, Program::Location][random.below(2)];
                let count = self.rig.last_token();
                let text = format!("{count} {}", "x".repeat(random.below(400)));
                let request = PhoneRequest::SendSms {
                    number: NUMBER.into(),
                    text,
                };
                let is_location = sender == Program::Location;
                self.ask_later(sender, request, is_location.then_some(None));
            }
            12 => {
                let failed = |m: &&Message| m.state == MessageState::Failed;
                let id = self.rig.store.messages.iter().find(failed).map(|m| m.id);
                if let Some(id) = id {
                    let request = PhoneRequest::RetrySms { id };
                    self.ask_later(Program::Ui, request, Some(Some(id)));
                }
            }
            13 => {
                let reply = self
                    .rig
                    .ask_as(Program::Location, PhoneRequest::CancelQueued);
                let Some(PhoneReply::Cancelled { in_flight }) = reply else {
                    panic!("{reply:?}")
                };
                let ids = std::mem::take(&mut self.from_location);
                let counts = ids.iter().map(|id| (*id, self.accepted(*id))).collect();
                self.cancelled.push((counts, in_flight));
            }
            14 | 15 => {
                // Few different ones, so that identical messages occur.
                let text = format!("in {}", random.below(3));
                self.modem.incoming.push_back(text);
            }
            16 if self.modem.call.is_none() => {
                self.modem.start_call(OTHER, true, time);
                self.modem.say("RING");
                self.modem.say(&format!("+CLIP: \"{OTHER}\",145"));
            }
            16 => {
                let active = self.modem.call.as_ref().is_some_and(|c| c.active);
                if active && !self.modem.waiting {
                    self.modem.waiting = true;
                    self.modem.say("+CCWA: \"+61491570158\",145,1,");
                }
            }
            17 => {
                if let Some(call) = &mut self.modem.call {
                    // Answered there, or left.
                    if !call.incoming && !call.active && time > call.since {
                        call.active = true;
                    } else {
                        self.modem.call = None;
                        self.modem.say("NO CARRIER");
                    }
                }
            }
            18 => {
                self.modem.slow =
                    [0, 0, SECOND, 8 * SECOND, 40 * SECOND, 90 * SECOND][random.below(6)];
                self.modem.deaf = random.below(2) == 0;
            }
            19 => self.modem.refuse_hang_up = random.below(4) as u32,
            20 => self.modem.lose_next = true,
            21 => {
                self.modem.registered = random.below(3) != 0;
                let status = if self.modem.registered { 1 } else { 2 };
                self.modem.say(&format!("+CREG: {status}"));
            }
            22 => {
                self.rig.store.fault =
                    [None, None, Some(Fault::Storage), Some(Fault::Unavailable)][random.below(4)];
            }
            23 if random.below(3) == 0 => {
                self.link = false;
                self.rig.link(false);
                self.wait(TIMES[random.below(5)]);
                self.modem.restart();
                self.link = true;
                self.rig.link(true);
            }
            24 => {
                self.rig.data_time = [0, SECOND / 5, 3 * SECOND, 30 * SECOND][random.below(4)];
            }
            _ => {}
        }
        self.exchange();
        self.wait(TIMES[random.below(5)]);
    }
}

#[test]
fn the_phone_says_what_happened() {
    let (mut sent, mut received, mut dialled) = (0, 0, 0);
    for seed in 1..=400u64 {
        let mut random = Random(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15));
        let mut world = World {
            rig: Rig::new(),
            modem: Modem::default(),
            link: true,
            wanted: HashMap::new(),
            from_location: vec![],
            open: HashMap::new(),
            cancelled: vec![],
            hung_up: None,
            seed,
        };
        world.modem.registered = true;
        world.rig.link(true);
        for _ in 0..150 {
            world.step(&mut random);
        }
        // Everything works again. The person hangs up, then dials once more.
        world.rig.store.fault = None;
        world.rig.data_time = 0;
        (world.modem.slow, world.modem.refuse_hang_up) = (0, 0);
        world.modem.registered = true;
        world.modem.say("+CREG: 1");
        world.exchange();
        world.wait(200 * SECOND);
        world.rig.ask(PhoneRequest::HangUp);
        world.exchange();
        world.wait(200 * SECOND);
        assert!(world.modem.call.is_none(), "seed {seed}: line open");
        let messages = &world.rig.store.messages;
        let stuck = |m: &Message| m.state == MessageState::Sending;
        assert!(!messages.iter().any(stuck), "seed {seed}: still sending");
        assert!(world.modem.incoming.is_empty(), "seed {seed}: not taken");
        sent += messages
            .iter()
            .filter(|m| m.state == MessageState::Sent)
            .count();
        received += world.modem.acknowledged.len();
        world.modem.dialled.clear();
        assert_eq!(
            world.rig.ask(PhoneRequest::Dial {
                number: "000".into()
            }),
            PhoneReply::Done
        );
        world.exchange();
        world.wait(10 * SECOND);
        assert_eq!(world.modem.dialled, ["000"], "seed {seed}");
        dialled += 1;
    }
    println!("{sent} sent, {received} received, {dialled} dialled");
    assert!(sent > 1000 && received > 1000);
}
