// Included by `recorded.rs`, and by a comparison of two versions of the crate.
// The including module brings `abi`, `proto` and `telephony` into scope.
//
// A modem, a data service and two programs that do what a number generator says.
// Everything that comes out of the phone is written down, in order.
use abi::manifest::Program;
use proto::*;
use std::fmt::Write as _;
use telephony::Now;
use telephony::phone::{Action, Phone};

const SECOND: u64 = 1_000_000_000;
const WALL: u64 = 1_798_167_900;
const NUMBERS: [&str; 3] = ["+61491570156", "+61491570157", "0491570158"];

struct Random(u64);

impl Random {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }

    fn below(&mut self, limit: u64) -> u64 {
        (self.next() >> 11) % limit
    }

    fn one_in(&mut self, n: u64) -> bool {
        self.below(n) == 0
    }

    fn pick<T: Copy>(&mut self, all: &[T]) -> T {
        all[self.below(all.len() as u64) as usize]
    }
}

struct Call {
    incoming: bool,
    status: u8,
    number: &'static str,
}

pub struct World {
    phone: Phone,
    random: Random,
    pub trace: String,
    /// Only what went to the modem.
    pub bytes: String,
    time: u64,
    connected: bool,
    /// Not taken by the port.
    waiting: Vec<u8>,
    room: usize,
    /// Taken, and not yet a whole command.
    line: Vec<u8>,
    commands: Vec<String>,
    /// The modem is in the `> ` prompt.
    prompt: bool,
    calls: Vec<Call>,
    registered: bool,
    reference: u8,
    /// Delivered and not acknowledged.
    unacknowledged: Option<String>,
    asked: Option<DataRequest>,
    messages: Vec<Message>,
    last_id: u32,
    failing: bool,
    token: u64,
}

impl World {
    pub fn new(seed: u64) -> Self {
        let now = Now {
            monotonic: 0,
            wall: WALL,
        };
        let mut world = World {
            phone: Phone::new(now),
            random: Random(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1),
            trace: String::new(),
            bytes: String::new(),
            time: 0,
            connected: false,
            waiting: vec![],
            room: usize::MAX,
            line: vec![],
            commands: vec![],
            prompt: false,
            calls: vec![],
            registered: true,
            reference: 0,
            unacknowledged: None,
            asked: None,
            messages: vec![],
            last_id: 0,
            failing: false,
            token: 0,
        };
        world.act();
        world
    }

    fn now(&self) -> Now {
        Now {
            monotonic: self.time,
            wall: WALL + self.time / SECOND,
        }
    }

    /// Carries out all actions but writes down each, then the deadline.
    fn act(&mut self) {
        while let Some(action) = self.phone.next_action() {
            match action {
                Action::Write(bytes) => {
                    let text = String::from_utf8(bytes.clone()).unwrap();
                    writeln!(self.trace, "write {text:?}").unwrap();
                    writeln!(self.bytes, "{text:?}").unwrap();
                    self.waiting.extend(bytes);
                    self.port_takes();
                }
                Action::Discard => {
                    self.trace += "discard\n";
                    self.bytes += "discard\n";
                    self.waiting.clear();
                }
                Action::Data(request) => {
                    writeln!(self.trace, "data {request:?}").unwrap();
                    assert!(self.asked.is_none(), "one at a time");
                    self.asked = Some(request);
                }
                Action::Reply { token, reply } => {
                    writeln!(self.trace, "reply {token} {reply:?}").unwrap();
                }
                Action::Notify { program, bits } => {
                    writeln!(self.trace, "notify {program:?} {bits}").unwrap();
                }
            }
        }
        let (deadline, in_call) = (self.phone.next_deadline(), self.phone.in_call());
        writeln!(self.trace, "until {deadline:?} {in_call}").unwrap();
    }

    fn port_takes(&mut self) {
        let count = self.waiting.len().min(self.room);
        self.room -= count;
        for byte in self.waiting.drain(..count) {
            match byte {
                b'\r' => {
                    let line = std::mem::take(&mut self.line);
                    self.commands.push(String::from_utf8(line).unwrap());
                }
                0x1A => {
                    self.line.clear();
                    self.commands.push("PDU".into());
                }
                0x1B if self.prompt => {
                    self.line.clear();
                    self.commands.push("ESC".into());
                }
                0x1B => self.line.clear(),
                0x08 => drop(self.line.pop()),
                _ => self.line.push(byte),
            }
        }
    }

    pub fn link(&mut self, up: bool) {
        writeln!(self.trace, "-- link {up}").unwrap();
        self.connected = up;
        self.waiting.clear();
        self.line.clear();
        self.commands.clear();
        (self.prompt, self.room) = (false, usize::MAX);
        self.phone.link(up, self.now());
        self.act();
    }

    pub fn raw(&mut self, text: &str) {
        writeln!(self.trace, "-- modem {text:?}").unwrap();
        self.phone.bytes(text.as_bytes(), self.now());
        self.act();
    }

    pub fn say(&mut self, lines: &str) {
        for line in lines.split('|') {
            let text = format!("\r\n{line}\r\n");
            if self.random.one_in(4) {
                let at = self.random.below(text.len() as u64) as usize;
                self.raw(&text[..at]);
                self.raw(&text[at..]);
            } else {
                self.raw(&text);
            }
        }
    }

    pub fn ask(&mut self, sender: Program, request: PhoneRequest) {
        self.token += 1;
        writeln!(self.trace, "-- {sender:?} asks {} {request:?}", self.token).unwrap();
        self.phone.request(sender, self.token, request, self.now());
        self.act();
    }

    /// Goes to the next deadline, or as far as `most` if that is sooner.
    fn wait(&mut self, most: u64) {
        let end = self.time.saturating_add(most);
        let at = self.phone.next_deadline().map_or(end, |at| at.min(end));
        self.time = self.time.max(at);
        writeln!(self.trace, "-- tick {}", self.time).unwrap();
        self.phone.unsent(self.waiting.len());
        self.phone.tick(self.now());
        self.act();
    }

    pub fn pass(&mut self, time: u64) {
        let end = self.time + time;
        while self.time < end {
            self.wait(end - self.time);
            self.serve();
        }
    }

    /// The data service answers, as in `proto`.
    fn serve_one(&mut self) -> bool {
        let Some(request) = self.asked.take() else {
            return false;
        };
        let reply = match request {
            _ if self.failing => DataReply::Fault(Fault::Unavailable),
            DataRequest::SaveMessage { mut message } => {
                let old = self.messages.iter().position(|m| m.id == message.id);
                if message.id == 0 {
                    self.last_id += 1;
                    message.id = self.last_id;
                    self.messages.push(message);
                    DataReply::Id(self.last_id)
                } else if let Some(at) = old {
                    self.messages[at] = message;
                    DataReply::Id(self.messages[at].id)
                } else {
                    DataReply::Fault(Fault::NotFound)
                }
            }
            DataRequest::SetMessageState { id, state } => {
                match self.messages.iter_mut().find(|m| m.id == id) {
                    None => DataReply::Fault(Fault::NotFound),
                    Some(m)
                        if state == MessageState::Sending && m.state != MessageState::Failed =>
                    {
                        DataReply::Fault(Fault::WrongState)
                    }
                    Some(m) => {
                        m.state = state;
                        DataReply::Done
                    }
                }
            }
            DataRequest::ListSending => {
                let sending = |m: &&Message| m.state == MessageState::Sending;
                let items: Vec<_> = self.messages.iter().filter(sending).cloned().collect();
                DataReply::Messages {
                    total: items.len() as u32,
                    items: items.into_iter().take(MAX_PAGE).collect(),
                }
            }
            DataRequest::SaveCall { .. } => {
                self.last_id += 1;
                DataReply::Id(self.last_id)
            }
            _ => DataReply::Done,
        };
        self.phone.data_reply(reply, self.now());
        self.act();
        true
    }

    pub fn serve(&mut self) {
        while self.serve_one() {}
    }

    /// Does the oldest command as a modem would. False if there is none.
    pub fn answer(&mut self) -> bool {
        if self.commands.is_empty() {
            return false;
        }
        let command = self.commands.remove(0);
        let answer = match command.as_str() {
            "AT+CSQ" => "+CSQ: 25,0|OK".into(),
            "AT+CPIN?" => "+CPIN: READY|OK".into(),
            "AT+CIMI" => "505010000000001|OK".into(),
            "AT+CSMS=1" => "+CSMS: 1,1,1|OK".into(),
            "AT+CREG?" => format!("+CREG: 1,{}|OK", if self.registered { 1 } else { 2 }),
            "AT+LGNSS?" => "+LGNSS: 1,-33.868820,151.209290,12,1798167900|OK".into(),
            "AT+CLCC" => {
                let mut text = String::new();
                for (i, call) in self.calls.iter().enumerate() {
                    let (incoming, status) = (u8::from(call.incoming), call.status);
                    let number = call.number;
                    write!(text, "+CLCC: {},{incoming},{status},0,0,\"{number}\",145|", i + 1)
                        .unwrap();
                }
                text + "OK"
            }
            "ATA" => match self.calls.iter_mut().find(|c| c.status == 4) {
                Some(call) => {
                    call.status = 0;
                    "OK".into()
                }
                None => "NO CARRIER".into(),
            },
            "AT+CHUP" => {
                self.calls.clear();
                "OK".into()
            }
            "AT+CHLD=0" => {
                self.calls.retain(|c| c.status < 4);
                "OK".into()
            }
            "AT+CNMA=1" | "AT+CNMA=2" => match self.unacknowledged.take() {
                Some(_) => "OK".into(),
                None => "+CMS ERROR: 340".into(),
            },
            "PDU" => {
                self.prompt = false;
                self.reference = self.reference.wrapping_add(1);
                format!("+CMGS: {}|OK", self.reference)
            }
            "ESC" => {
                self.prompt = false;
                "OK".into()
            }
            text if text.starts_with("AT+CMGS=") => {
                self.prompt = true;
                self.raw("\r\n> ");
                return true;
            }
            text if text.starts_with("ATD") => {
                let known = |n: &&&str| text.contains(**n);
                let number = NUMBERS.iter().find(known).copied().unwrap_or("");
                self.calls.push(Call {
                    incoming: false,
                    status: 2,
                    number,
                });
                "OK".into()
            }
            _ => "OK".into(),
        };
        self.say(&answer);
        true
    }

    /// Commands and data requests are done until nothing is left to do.
    pub fn settle(&mut self) {
        while self.answer() || self.serve_one() {}
    }

    pub fn ring(&mut self, number: &'static str) {
        let waiting = !self.calls.is_empty();
        self.calls.push(Call {
            incoming: true,
            status: if waiting { 5 } else { 4 },
            number,
        });
        if waiting {
            self.say(&format!("+CCWA: \"{number}\",145,1"));
        } else {
            self.say(&format!("RING|+CLIP: \"{number}\",145"));
        }
    }

    /// The other end of our call: it rings, answers or ends.
    pub fn far_end(&mut self, status: Option<u8>, line: &str) {
        match status {
            Some(status) => {
                if let Some(call) = self.calls.iter_mut().find(|c| !c.incoming) {
                    call.status = status;
                }
            }
            None => self.calls.clear(),
        }
        if !line.is_empty() {
            self.say(line);
        }
    }

    pub fn deliver(&mut self, pdu: &str) {
        let length = pdu.len() / 2 - 1;
        self.unacknowledged = Some(pdu.into());
        self.say(&format!("+CMT: ,{length}|{pdu}"));
    }

    /// A delivery report for a part sent before.
    pub fn report(&mut self, reference: u8) {
        let pdu = format!("0006{reference:02X}0B911694510751F66221521291000062215212910000000");
        let pdu = &pdu[..pdu.len() - 1];
        let length = pdu.len() / 2 - 1;
        self.unacknowledged = Some(pdu.into());
        self.say(&format!("+CDS: {length}|{pdu}"));
    }

    pub fn set_registered(&mut self, registered: bool) {
        self.registered = registered;
        self.say(if registered { "+CREG: 1" } else { "+CREG: 2" });
    }

    /// One step of a run that nobody planned.
    fn step(&mut self) {
        match self.random.below(100) {
            0..30 => {
                let (wrong, silent) = (self.random.one_in(12), self.random.one_in(15));
                if silent && !self.commands.is_empty() {
                    self.commands.remove(0);
                } else if wrong && !self.commands.is_empty() {
                    let command = self.commands.remove(0);
                    self.prompt &= !matches!(command.as_str(), "PDU" | "ESC");
                    let answers = [
                        "ERROR",
                        "+CME ERROR: 10",
                        "+CMS ERROR: 500",
                        "NO CARRIER",
                        "BUSY",
                        "NO ANSWER",
                        "NO DIALTONE",
                        "OK",
                    ];
                    let answer = self.random.pick(&answers);
                    self.say(answer);
                } else {
                    self.answer();
                }
            }
            30..46 => drop(self.serve_one()),
            46..58 => {
                let most = self.random.pick(&[SECOND / 100, SECOND / 2, 3 * SECOND, 70 * SECOND]);
                self.wait(most);
            }
            58..78 => self.request(),
            78..94 => self.surprise(),
            94..96 => {
                self.room = if self.room == 0 {
                    usize::MAX
                } else {
                    self.random.below(12) as usize
                };
                self.port_takes();
            }
            96 => {
                let up = !self.connected;
                self.link(up);
            }
            97 => self.failing = !self.failing,
            98 => {
                self.trace += "-- data recovered\n";
                self.phone.data_recovered(self.now());
                self.act();
            }
            _ => self.wait(200 * SECOND),
        }
    }

    fn request(&mut self) {
        let number = self.random.pick(&NUMBERS).to_string();
        let id = 1 + self.random.below(u64::from(self.last_id) + 1) as u32;
        let texts = ["Hello", "안녕하세요 😀", ""];
        let text = match self.random.pick(&texts) {
            "" => "A long text. ".repeat(20),
            text => text.into(),
        };
        let (sender, request) = match self.random.below(16) {
            0..3 => (Program::Ui, PhoneRequest::Dial { number }),
            3 | 4 => (Program::Ui, PhoneRequest::Answer),
            5 | 6 => (Program::Ui, PhoneRequest::HangUp),
            7 => (Program::Ui, PhoneRequest::DismissEnded),
            8 => (Program::Ui, PhoneRequest::Tone { digit: b'5' }),
            9..12 => (Program::Ui, PhoneRequest::SendSms { number, text }),
            12 => (Program::Location, PhoneRequest::SendSms { number, text }),
            13 => (Program::Ui, PhoneRequest::RetrySms { id }),
            14 => (Program::Location, PhoneRequest::Position),
            _ if self.random.one_in(2) => (Program::Location, PhoneRequest::CancelQueued),
            _ => (Program::Location, PhoneRequest::SendOutcome { id }),
        };
        self.ask(sender, request);
        self.ask(Program::Ui, PhoneRequest::Status);
    }

    fn surprise(&mut self) {
        let number = self.random.pick(&NUMBERS);
        match self.random.below(16) {
            0..3 => self.ring(number),
            3 => self.far_end(Some(3), ""),
            4 | 5 => self.far_end(Some(0), ""),
            6 => {
                let line = self.random.pick(&["NO CARRIER", "BUSY", "NO ANSWER", ""]);
                self.far_end(None, line);
            }
            7 => {
                let registered = !self.registered;
                self.set_registered(registered);
            }
            8..11 => {
                let pdu = match (&self.unacknowledged, self.random.below(4)) {
                    (Some(pdu), 0) => pdu.clone(),
                    (_, 1) => "00".into(),
                    (_, n) => {
                        // The person's own text, or one part of two.
                        let part = 1 + self.random.below(2);
                        let head = if n == 2 { "04" } else { "44" };
                        let day = 1 + self.random.below(3);
                        let start = format!("00{head}0B911694510751F600006221{day:02}21910000");
                        if n == 2 {
                            start + "05C8329BFD06"
                        } else {
                            format!("{start}0B0500030902{part:02}906536FB0D")
                        }
                    }
                };
                self.deliver(&pdu);
            }
            11 | 12 => {
                let reference = self.reference;
                self.report(reference);
            }
            13 => self.raw("\r\n> "),
            14 => self.say("+CPIN: READY"),
            _ => {
                let rubbish = ["\u{7}\r\n", "AT+CSQ\r\n", "+CMT: ,5\r\n", "OK\r\n", "\r\n+CL"];
                let text = self.random.pick(&rubbish);
                self.raw(text);
            }
        }
    }

    pub fn run(seed: u64, steps: u32) -> Self {
        let mut world = World::new(seed);
        world.link(true);
        // Most of the time from a modem that works.
        if !seed.is_multiple_of(4) {
            world.settle();
            world.pass(SECOND);
            world.settle();
        }
        for _ in 0..steps {
            world.step();
        }
        world
    }
}
