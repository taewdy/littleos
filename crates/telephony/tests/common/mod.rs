//! A phone with a scripted modem and an in-memory data service that follows the
//! contract in `proto`.
#![allow(dead_code)]
use littleos_abi::manifest::Program;
use littleos_proto::*;
use littleos_telephony::Now;
use littleos_telephony::phone::{Action, Phone};

pub const SECOND: u64 = 1_000_000_000;
pub const WALL: u64 = 1_798_167_900;
pub const NUMBER: &str = "+61491570156";
pub const OTHER: &str = "+61491570157";

#[derive(Default)]
pub struct Store {
    pub messages: Vec<Message>,
    pub calls: Vec<CallRecord>,
    pub last_id: Id,
    /// Answers every request with this.
    pub fault: Option<Fault>,
    /// Does the work but loses the answer.
    pub lose_answers: bool,
}

impl Store {
    pub fn ask(&mut self, request: DataRequest) -> DataReply {
        assert!(request.permits(Program::Phone));
        assert!(request.encode().is_ok(), "over a limit");
        if let Some(fault) = self.fault {
            return DataReply::Fault(fault);
        }
        let reply = self.work(request);
        if self.lose_answers {
            return DataReply::Fault(Fault::Unavailable);
        }
        reply
    }

    fn work(&mut self, request: DataRequest) -> DataReply {
        match request {
            DataRequest::SaveMessage { mut message } => {
                if message.id == 0 {
                    self.last_id += 1;
                    message.id = self.last_id;
                    self.messages.push(message);
                    return DataReply::Id(self.last_id);
                }
                match self.messages.iter_mut().find(|m| m.id == message.id) {
                    Some(old) => *old = message.clone(),
                    None => return DataReply::Fault(Fault::NotFound),
                }
                DataReply::Id(message.id)
            }
            DataRequest::SetMessageState { id, state } => {
                match self.messages.iter_mut().find(|m| m.id == id) {
                    None => return DataReply::Fault(Fault::NotFound),
                    Some(m)
                        if state == MessageState::Sending && m.state != MessageState::Failed =>
                    {
                        return DataReply::Fault(Fault::WrongState);
                    }
                    Some(m) => m.state = state,
                }
                DataReply::Done
            }
            DataRequest::ListSending => {
                let all: Vec<_> = self
                    .messages
                    .iter()
                    .filter(|m| m.state == MessageState::Sending)
                    .cloned()
                    .collect();
                DataReply::Messages {
                    total: all.len() as u32,
                    items: all.into_iter().take(MAX_PAGE).collect(),
                }
            }
            DataRequest::SaveCall { call } => {
                self.last_id += 1;
                self.calls.push(call);
                DataReply::Id(self.last_id)
            }
            other => panic!("unexpected {other:?}"),
        }
    }
}

pub struct Rig {
    pub phone: Phone,
    pub store: Store,
    pub time: u64,
    /// Everything written to the modem and not yet looked at.
    pub written: String,
    pub replies: Vec<(u64, PhoneReply)>,
    pub notes: Vec<(Program, u64)>,
    token: u64,
}

impl Rig {
    pub fn with_store(store: Store) -> Self {
        let mut rig = Rig {
            phone: Phone::new(Now {
                monotonic: 0,
                wall: WALL,
            }),
            store,
            time: 0,
            written: String::new(),
            replies: vec![],
            notes: vec![],
            token: 0,
        };
        rig.run();
        rig
    }

    pub fn new() -> Self {
        Self::with_store(Store::default())
    }

    /// Started, registered at home with full signal, nothing happening.
    pub fn ready() -> Self {
        Self::ready_with(Store::default())
    }

    pub fn ready_with(store: Store) -> Self {
        let mut rig = Self::with_store(store);
        rig.link(true);
        rig.start();
        rig.notes.clear();
        rig
    }

    pub fn now(&self) -> Now {
        Now {
            monotonic: self.time,
            wall: WALL + self.time / SECOND,
        }
    }

    pub fn run(&mut self) {
        while let Some(action) = self.phone.next_action() {
            match action {
                Action::Write(bytes) => self.written += &String::from_utf8(bytes).unwrap(),
                Action::Data(request) => {
                    let reply = self.store.ask(request);
                    self.phone.data_reply(reply, self.now());
                }
                Action::Reply { token, reply } => self.replies.push((token, reply)),
                Action::Notify { program, bits } => self.notes.push((program, bits)),
            }
        }
    }

    pub fn link(&mut self, up: bool) {
        self.phone.link(up, self.now());
        self.run();
    }

    /// Modem lines separated by `|`.
    pub fn say(&mut self, lines: &str) {
        for line in lines.split('|') {
            self.raw(&format!("\r\n{line}\r\n"));
        }
    }

    pub fn raw(&mut self, text: &str) {
        self.phone.bytes(text.as_bytes(), self.now());
        self.run();
    }

    #[track_caller]
    pub fn expect(&mut self, command: &str) {
        assert_eq!(self.written, format!("{command}\r"));
        self.written.clear();
    }

    #[track_caller]
    pub fn silent(&mut self) {
        assert_eq!(self.written, "");
    }

    #[track_caller]
    pub fn exchange(&mut self, command: &str, answer: &str) {
        self.expect(command);
        self.say(answer);
    }

    /// Moves time on, calling `tick` at each deadline.
    pub fn wait(&mut self, time: u64) {
        let end = self.time + time;
        while let Some(at) = self.phone.next_deadline().filter(|at| *at <= end) {
            assert!(at >= self.time, "deadline in the past");
            self.time = at;
            self.phone.tick(self.now());
            self.run();
            assert!(
                self.phone.next_deadline().is_none_or(|next| next > at),
                "stuck"
            );
        }
        self.time = end;
    }

    #[track_caller]
    pub fn start(&mut self) {
        self.exchange("\u{1B}AT+CSQ", "+CSQ: 25,0|OK");
        self.wait(SECOND / 5);
        self.start_steps();
        self.exchange("AT+CLCC", "OK");
        self.exchange("AT+CSQ", "+CSQ: 25,0|OK");
        self.silent();
    }

    #[track_caller]
    pub fn start_steps(&mut self) {
        self.exchange("ATE0", "OK");
        self.exchange("AT+CMEE=1", "OK");
        self.exchange("AT+CPIN?", "+CPIN: READY|OK");
        self.exchange("AT+CMGF=0", "OK");
        self.exchange("AT+CSMS=1", "+CSMS: 1,1,0|OK");
        self.exchange("AT+CNMI=2,2,0,1,0", "OK");
        self.exchange("AT+CLIP=1", "OK");
        self.exchange("AT+CCWA=1", "OK");
        self.exchange("AT+CREG=1", "OK");
        self.exchange("AT+CREG?", "+CREG: 1,1|OK");
    }

    pub fn ask_as(&mut self, sender: Program, request: PhoneRequest) -> Option<PhoneReply> {
        self.token += 1;
        self.phone.request(sender, self.token, request, self.now());
        self.run();
        let at = self.replies.iter().position(|(t, _)| *t == self.token)?;
        Some(self.replies.remove(at).1)
    }

    pub fn ask(&mut self, request: PhoneRequest) -> PhoneReply {
        self.ask_as(Program::Ui, request).expect("no reply")
    }

    pub fn dial(&mut self) {
        assert_eq!(
            self.ask(PhoneRequest::Dial {
                number: NUMBER.into()
            }),
            PhoneReply::Done
        );
    }

    pub fn send(&mut self, text: &str) -> Id {
        match self.ask(PhoneRequest::SendSms {
            number: NUMBER.into(),
            text: text.into(),
        }) {
            PhoneReply::Queued(id) => id,
            other => panic!("{other:?}"),
        }
    }

    /// Accepts one part and returns its PDU.
    #[track_caller]
    pub fn take_part(&mut self, reference: u8) -> String {
        let sent = std::mem::take(&mut self.written);
        assert!(sent.starts_with("AT+CMGS="), "{sent:?}");
        self.raw("\r\n> ");
        let pdu = std::mem::take(&mut self.written);
        let pdu = pdu.strip_suffix('\u{1A}').unwrap().to_string();
        self.say(&format!("+CMGS: {reference}|OK"));
        pdu
    }

    pub fn call(&mut self) -> CallState {
        self.status().0
    }

    pub fn status(&mut self) -> (CallState, Network) {
        match self.ask(PhoneRequest::Status) {
            PhoneReply::Status { call, network } => (call, network),
            other => panic!("{other:?}"),
        }
    }

    pub fn state(&self, id: Id) -> MessageState {
        self.store
            .messages
            .iter()
            .find(|m| m.id == id)
            .unwrap()
            .state
    }

    pub fn texts(&self) -> Vec<&str> {
        self.store
            .messages
            .iter()
            .map(|m| m.text.as_str())
            .collect()
    }
}

/// An SMS-DELIVER from NUMBER sent at WALL, with its `+CMT` header.
pub fn cmt(text: &str) -> String {
    let parts = parts(text, 0);
    assert_eq!(parts.len(), 1);
    parts[0].clone()
}

pub fn parts(text: &str, reference: u8) -> Vec<String> {
    let submits = littleos_telephony::pdu::submit(NUMBER, text, reference).unwrap();
    let deliver = |hex: &str| {
        let first = if hex[2..4] == *"71" { "44" } else { "04" };
        let (address, dcs, data) = (&hex[6..22], &hex[22..26], &hex[28..]);
        let pdu = format!("{first}{address}{dcs}62215241500044{data}");
        format!("+CMT: ,{}\r\n00{pdu}", pdu.len() / 2)
    };
    submits.iter().map(|s| deliver(&s.hex)).collect()
}

/// A delivery report for NUMBER.
pub fn cds(reference: u8, status: u8) -> String {
    let pdu = format!("06{reference:02X}0B911694510751F66221524150004462215241500044{status:02X}");
    format!("+CDS: {}\r\n00{pdu}", pdu.len() / 2)
}

/// A small repeatable generator.
pub struct Random(pub u64);

impl Random {
    pub fn below(&mut self, limit: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 >> 16) as usize % limit
    }
}
