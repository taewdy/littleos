//! Texts and delivery reports that arrive while the data service cannot store
//! them (MSG-001, REL-001). The modem waits for an acknowledgement as long as
//! TS 24.011 clause 10.1 allows, and shorter and longer, and then ends all
//! delivery as TS 27.005 clause 4.6 requires.
mod common;
use common::*;
use littleos_proto::*;
use std::collections::VecDeque;

const TENTH: u64 = SECOND / 10;

struct Modem {
    /// How long it waits for an acknowledgement.
    patience: u64,
    routing: bool,
    /// `+CMT` or `+CDS` with the PDU, oldest first.
    queue: VecDeque<String>,
    /// When the wait for the front one ends.
    waits_until: Option<u64>,
    /// With the time.
    acknowledged: Vec<(u64, String)>,
    gave_up: Vec<u64>,
    commands: Vec<(u64, String)>,
    /// The next delivery is damaged on the line.
    garble_next: bool,
}

struct World {
    rig: Rig,
    modem: Modem,
}

impl World {
    fn new(patience: u64) -> Self {
        World {
            rig: Rig::ready(),
            modem: Modem {
                patience,
                routing: true,
                queue: VecDeque::new(),
                waits_until: None,
                acknowledged: vec![],
                gave_up: vec![],
                commands: vec![],
                garble_next: false,
            },
        }
    }

    /// The modem and the phone talk until both rest.
    fn talk(&mut self) {
        loop {
            let written = std::mem::take(&mut self.rig.written);
            let now = self.rig.time;
            let m = &mut self.modem;
            if m.waits_until.take_if(|at| now >= *at).is_some() {
                m.routing = false;
                m.gave_up.push(now);
            }
            let mut out = String::new();
            for line in written.split_terminator('\r') {
                let line = line.trim_start_matches('\u{1B}');
                m.commands.push((now, line.into()));
                out += match line {
                    "AT+CNMA=1" if m.waits_until.take().is_some() => {
                        let done = m.queue.pop_front().unwrap();
                        m.acknowledged.push((now, done));
                        "\r\nOK\r\n"
                    }
                    "AT+CNMA=1" => "\r\n+CMS ERROR: 340\r\n",
                    "AT+CNMI=2,2,0,1,0" => {
                        m.routing = true;
                        "\r\nOK\r\n"
                    }
                    "AT+CSQ" => "\r\n+CSQ: 25,0\r\n\r\nOK\r\n",
                    "AT+CREG?" => "\r\n+CREG: 1,1\r\n\r\nOK\r\n",
                    "AT+CPIN?" => "\r\n+CPIN: READY\r\n\r\nOK\r\n",
                    "AT+CIMI" => "\r\n001010000000001\r\n\r\nOK\r\n",
                    _ => "\r\nOK\r\n",
                };
            }
            if m.routing
                && m.waits_until.is_none()
                && let Some(next) = m.queue.front()
            {
                m.waits_until = Some(now + m.patience);
                if std::mem::take(&mut m.garble_next) {
                    out += "\r\n+C\u{1}\r\n";
                } else {
                    out += &format!("\r\n{next}\r\n");
                }
            }
            if out.is_empty() {
                return;
            }
            self.rig.raw(&out);
        }
    }

    fn pass(&mut self, time: u64) {
        let end = self.rig.time + time;
        self.talk();
        while self.rig.time < end {
            self.rig.wait(TENTH);
            self.talk();
        }
    }

    /// The data service refuses everything for so long.
    fn outage(&mut self, fault: Fault, time: u64, tells: bool) {
        self.rig.store.fault = Some(fault);
        let settled = self.modem.acknowledged.len();
        self.pass(time);
        assert_eq!(self.modem.acknowledged.len(), settled, "not durable");
        self.rig.store.fault = None;
        if tells {
            self.rig.phone.data_recovered(self.rig.now());
            self.rig.run();
            // It pauses for a moment if it was refused just now.
            self.pass(3 * TENTH);
        }
    }

    fn count(&self, command: &str) -> usize {
        self.modem
            .commands
            .iter()
            .filter(|(_, c)| c == command)
            .count()
    }

    #[track_caller]
    fn all_settled(&self) {
        assert!(self.modem.queue.is_empty(), "still with the modem");
    }
}

/// Shorter than allowed, both ends of what is allowed, the simulator's, longer.
const PATIENCE: [u64; 6] = [
    5 * SECOND,
    12 * SECOND + TENTH,
    15 * SECOND,
    20 * SECOND - TENTH,
    45 * SECOND,
    300 * SECOND,
];
/// Tenths of a second that the data service is away.
const OUTAGES: [u64; 5] = [5, 50, 140, 200, 600];
const FAULTS: [Fault; 3] = [Fault::Unavailable, Fault::Storage, Fault::Full];

#[test]
fn an_early_text_is_stored_as_soon_as_the_data_service_is_ready() {
    for patience in PATIENCE {
        for tenths in OUTAGES {
            for fault in FAULTS {
                for tells in [true, false] {
                    let case = format!("{patience} {tenths} {fault:?} {tells}");
                    let mut w = World::new(patience);
                    w.modem.queue.push_back(cmt("Hello early"));
                    w.modem.queue.push_back(cmt("Next"));
                    let ready = w.rig.time + tenths * TENTH;
                    w.outage(fault, tenths * TENTH, tells);
                    if !tells {
                        while w.rig.store.messages.is_empty() {
                            w.pass(TENTH);
                            assert!(w.rig.time <= ready + 5 * SECOND, "{case}");
                        }
                    }
                    assert_eq!(w.rig.texts()[0], "Hello early", "{case}");
                    // Whether or not the modem had given up, the rest follows.
                    w.pass(5 * SECOND);
                    assert_eq!(w.rig.texts(), ["Hello early", "Next"], "{case}");
                    w.all_settled();
                    let first = w.modem.acknowledged[0].0;
                    if tells {
                        assert!(first <= ready + 2 * SECOND, "{case}");
                    }
                    if tells && ready + 3 * TENTH < patience {
                        assert!(first <= ready + 3 * TENTH, "{case}");
                        assert!(w.modem.gave_up.is_empty(), "{case}");
                    }
                    // Nothing is stored twice later either.
                    w.pass(90 * SECOND);
                    assert_eq!(w.rig.store.messages.len(), 2, "{case}");
                }
            }
        }
    }
}

#[test]
fn a_delivery_report_is_kept_in_the_same_way() {
    for patience in PATIENCE {
        for tenths in OUTAGES {
            for tells in [true, false] {
                let case = format!("{patience} {tenths} {tells}");
                let mut w = World::new(patience);
                let id = w.rig.send("x");
                w.rig.take_part(9);
                assert_eq!(w.rig.state(id), MessageState::Sent);
                w.modem.queue.push_back(cds(9, 0));
                w.modem.queue.push_back(cmt("After it"));
                w.outage(Fault::Unavailable, tenths * TENTH, tells);
                if tells {
                    assert_eq!(w.rig.state(id), MessageState::Delivered, "{case}");
                }
                w.pass(7 * SECOND);
                assert_eq!(w.rig.state(id), MessageState::Delivered, "{case}");
                w.all_settled();
                assert_eq!(w.rig.texts(), ["x", "After it"], "{case}");
            }
        }
    }
}

#[test]
fn every_part_of_a_long_text_survives_its_own_outage() {
    let text = "Long and early. ".repeat(28);
    let all = parts(&text, 7);
    assert_eq!(all.len(), 3);
    for patience in PATIENCE {
        for tenths in OUTAGES {
            for hit in 0..all.len() {
                for tells in [true, false] {
                    let case = format!("{patience} {tenths} {hit} {tells}");
                    let mut w = World::new(patience);
                    w.modem.queue.extend(all[..hit].iter().cloned());
                    w.pass(TENTH);
                    w.modem.queue.extend(all[hit..].iter().cloned());
                    w.outage(Fault::Unavailable, tenths * TENTH, tells);
                    w.pass(10 * SECOND);
                    w.all_settled();
                    assert_eq!(w.rig.texts(), [text.as_str()], "{case}");
                }
            }
        }
    }
}

/// The data service stops, comes back, is busy opening its disk, and stops once
/// more. It tells everybody each time it is ready.
#[test]
fn a_data_service_that_restarts_again_and_again() {
    for patience in PATIENCE {
        let mut w = World::new(patience);
        for (n, tenths) in [3, 8, 31, 77, 160].into_iter().enumerate() {
            w.modem.queue.push_back(cmt(&format!("Text {n}")));
            w.outage(Fault::Unavailable, tenths * TENTH, true);
            assert_eq!(w.rig.texts().last(), Some(&&*format!("Text {n}")));
            // Gone again at once, before the modem has anything more to say.
            w.outage(Fault::Unavailable, 2 * TENTH, true);
        }
        w.pass(5 * SECOND);
        w.all_settled();
        assert_eq!(w.rig.store.messages.len(), 5);
    }
}

/// The phone cannot know that this one is waiting. The repetition finds it.
#[test]
fn a_text_that_the_phone_never_saw_comes_soon_after_the_modem_gave_up() {
    for patience in PATIENCE {
        for start in 0..12 {
            let mut w = World::new(patience);
            w.pass(start * SECOND);
            w.modem.garble_next = true;
            w.modem.queue.push_back(cmt("Hello"));
            w.pass(patience + 10 * SECOND + 2 * TENTH);
            w.all_settled();
            assert_eq!(w.rig.texts(), ["Hello"], "{patience} {start}");
        }
    }
}

/// Setting the delivery up again while the modem waits could make it take the
/// acknowledgement of one text for another.
#[test]
fn delivery_is_not_set_up_while_an_acknowledgement_is_owed() {
    let mut w = World::new(300 * SECOND);
    w.pass(SECOND);
    let before = w.count("AT+CNMI=2,2,0,1,0");
    w.modem.queue.push_back(cmt("Hello"));
    w.outage(Fault::Storage, 120 * SECOND, false);
    assert_eq!(w.count("AT+CNMI=2,2,0,1,0"), before);
    w.pass(11 * SECOND);
    assert!(w.count("AT+CNMI=2,2,0,1,0") > before);
}

#[test]
fn a_long_outage_is_no_busy_loop() {
    let mut rig = Rig::ready();
    rig.store.fault = Some(Fault::Full);
    rig.say(&cmt("Hello"));
    let mut deadlines = 0;
    let end = rig.time + 600 * SECOND;
    while let Some(at) = rig.phone.next_deadline().filter(|at| *at < end) {
        rig.time = at;
        rig.phone.tick(rig.now());
        rig.run();
        rig.answer_routine();
        deadlines += 1;
    }
    // Every 5 s for the text, every 10 s for the signal, every 60 s for the rest.
    assert!(deadlines < 250, "{deadlines}");

    // A service that tells of a change after each refusal is not asked for ever.
    let mut asked = 0;
    for _ in 0..1000 {
        rig.store.refused = 0;
        rig.phone.data_recovered(rig.now());
        rig.run();
        asked += rig.store.refused;
    }
    // One question each time is for messages whose sending was interrupted.
    assert!(asked <= 1002, "{asked}");
}

/// A modem that refuses every acknowledgement and delivers the text each time.
#[test]
fn a_modem_that_refuses_acknowledgements_causes_no_busy_loop() {
    let mut rig = Rig::ready();
    rig.say(&cmt("Hello"));
    let mut commands = 0;
    for _ in 0..600 {
        for _ in 0..50 {
            let written = std::mem::take(&mut rig.written);
            if written.is_empty() {
                break;
            }
            commands += 1;
            match written.as_str() {
                "AT+CNMA=1\r" => rig.say("+CMS ERROR: 340"),
                "AT+CNMI=2,2,0,1,0\r" => {
                    rig.say("OK");
                    rig.say(&cmt("Hello"));
                }
                _ => {
                    rig.written = written;
                    rig.answer_routine();
                }
            }
        }
        rig.wait(TENTH);
    }
    assert_eq!(rig.texts(), ["Hello"]);
    assert!(commands < 100, "{commands} commands in a minute");
}

#[test]
fn a_call_goes_before_a_text_that_waits_to_be_stored() {
    let mut rig = Rig::ready();
    rig.store.fault = Some(Fault::Unavailable);
    rig.say(&cmt("Hello"));
    rig.dial();
    rig.exchange(&format!("ATD{NUMBER};"), "OK");
    // Tries go on during the call, and the acknowledgement waits its turn.
    rig.store.fault = None;
    rig.time += SECOND / 4;
    rig.phone.data_recovered(rig.now());
    assert_eq!(rig.ask(PhoneRequest::HangUp), PhoneReply::Done);
    rig.exchange("AT+CHUP", "OK");
    rig.exchange("AT+CLCC", "OK");
    rig.exchange("AT+CNMA=1", "OK");
    assert_eq!(rig.texts(), ["Hello"]);
}

/// The link goes away while a text waits, and the modem delivers it again.
#[test]
fn a_text_that_waits_survives_the_modem_going_away() {
    for back_first in [true, false] {
        let mut rig = Rig::ready();
        rig.store.fault = Some(Fault::Unavailable);
        rig.say(&cmt("Hello"));
        rig.link(false);
        if back_first {
            rig.link(true);
            rig.start();
            rig.say(&cmt("Hello"));
            rig.silent();
        }
        rig.store.fault = None;
        rig.time += SECOND / 2;
        rig.phone.data_recovered(rig.now());
        rig.run();
        assert_eq!(rig.texts(), ["Hello"]);
        if !back_first {
            rig.silent();
            rig.link(true);
            rig.start();
            rig.say(&cmt("Hello"));
        }
        rig.exchange("AT+CNMA=1", "OK");
        assert_eq!(rig.texts(), ["Hello"]);
    }
}

/// Trying again would not help, and must not keep others out.
#[test]
fn a_text_that_can_never_be_stored_does_not_hold_up_the_next() {
    for fault in [Fault::Invalid, Fault::Denied, Fault::NotFound] {
        let mut rig = Rig::ready();
        rig.store.fault = Some(fault);
        rig.say(&cmt("Never"));
        rig.silent();
        rig.store.fault = None;
        rig.say(&cmt("Next"));
        rig.exchange("AT+CNMA=1", "OK");
        assert_eq!(rig.texts(), ["Next"], "{fault:?}");
    }
}
