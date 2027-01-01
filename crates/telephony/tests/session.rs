//! Start, recovery, registration, position and permissions: TEL-001, SEC-001, REL-001.
mod common;
use common::*;
use littleos_abi::{manifest::Program, notify};
use littleos_proto::*;

fn network(rig: &mut Rig) -> (Registration, u8) {
    let n = rig.status().1;
    (n.registration, n.bars)
}

#[test]
fn starts_and_reports_the_network() {
    let mut rig = Rig::new();
    rig.silent();
    assert_eq!(network(&mut rig), (Registration::NoModem, 0));
    rig.link(true);
    rig.start();
    assert_eq!(network(&mut rig), (Registration::Home, 4));
    assert!(rig.notes.contains(&(Program::Ui, notify::NETWORK_CHANGED)));
    assert!(
        rig.notes
            .contains(&(Program::Location, notify::NETWORK_CHANGED))
    );
}

#[test]
fn stale_answers_and_garbage_do_not_confuse_the_start() {
    let mut rig = Rig::new();
    rig.link(true);
    rig.expect("\u{1B}AT+CSQ");
    rig.raw("\u{0}\u{7F}junk\r\nOK\r\n\r\nAT+CSQ\r\r\n");
    rig.raw(&"x".repeat(2000));
    rig.raw("\r\n");
    rig.silent();
    rig.wait(SECOND);
    rig.expect("\u{1B}AT+CSQ");
    // Both probes are answered at once. The second answer must not count as the
    // answer to whatever follows.
    rig.say("+CSQ: 9,0|OK");
    rig.wait(SECOND / 10);
    rig.say("+CSQ: 9,0|OK");
    rig.wait(SECOND / 10);
    rig.silent();
    rig.wait(SECOND / 10);
    rig.start_steps();
}

#[test]
fn an_unanswered_modem_is_reported_and_probed_again() {
    let mut rig = Rig::ready();
    rig.wait(10 * SECOND);
    rig.expect("AT+CSQ");
    rig.wait(5 * SECOND);
    rig.expect("\u{1B}AT+CSQ");
    assert_eq!(network(&mut rig).0, Registration::Home);
    rig.wait(5 * SECOND);
    assert_eq!(network(&mut rig), (Registration::NoModem, 0));
    rig.written.clear();
    rig.wait(SECOND);
    rig.start();
    assert_eq!(network(&mut rig), (Registration::Home, 4));
}

#[test]
fn a_modem_that_returns_is_set_up_again() {
    let mut rig = Rig::ready();
    rig.link(false);
    assert_eq!(network(&mut rig), (Registration::NoModem, 0));
    rig.raw("RING\r\n");
    assert_eq!(rig.call(), CallState::Idle);
    rig.wait(60 * SECOND);
    rig.silent();
    rig.link(true);
    rig.start();
    assert_eq!(network(&mut rig), (Registration::Home, 4));
}

#[test]
fn every_registration_status_and_signal() {
    let mut rig = Rig::ready();
    for status in 0..=12u8 {
        rig.say(&format!("+CREG: {status}"));
        rig.exchange("AT+CSQ", "+CSQ: 31,99|OK");
        let expected = match status {
            1 | 6 | 9 => (Registration::Home, 4),
            5 | 7 | 10 => (Registration::Roaming, 4),
            3 | 8 => (Registration::Denied, 0),
            _ => (Registration::Searching, 0),
        };
        assert_eq!(network(&mut rig), expected, "{status}");
    }
    rig.say("+CREG: 1");
    for rssi in 0..=99u8 {
        rig.exchange("AT+CSQ", &format!("+CSQ: {rssi},0|OK"));
        if rig.written.starts_with("AT+CNMI") {
            rig.exchange("AT+CNMI=2,2,0,1,0", "OK");
        }
        let bars = match rssi {
            2..=6 => 1,
            7..=12 => 2,
            13..=18 => 3,
            19..=31 => 4,
            _ => 0,
        };
        assert_eq!(network(&mut rig).1, bars, "{rssi}");
        rig.wait(10 * SECOND);
        if rig.written.starts_with("AT+CREG?") {
            rig.exchange("AT+CREG?", "+CREG: 1,1|OK");
        }
    }
}

#[test]
fn a_missing_sim_is_reported_and_noticed_when_ready() {
    for answer in ["+CME ERROR: 10", "+CPIN: SIM PIN|OK", "ERROR"] {
        let mut rig = Rig::new();
        rig.link(true);
        rig.exchange("\u{1B}AT+CSQ", "+CSQ: 25,0|OK");
        rig.wait(SECOND / 5);
        rig.exchange("ATE0", "OK");
        rig.exchange("AT+CMEE=1", "OK");
        rig.exchange("AT+CPIN?", answer);
        rig.exchange("AT+CIMI", "+CME ERROR: 10");
        for sms in ["AT+CMGF=0", "AT+CSMS=1", "AT+CNMI=2,2,0,1,0"] {
            rig.exchange(sms, "+CMS ERROR: 310");
        }
        for other in ["AT+CLIP=1", "AT+CCWA=1", "AT+CREG=1"] {
            rig.exchange(other, "ERROR");
        }
        rig.exchange("AT+CREG?", "+CREG: 1,0|OK");
        rig.exchange("AT+CLCC", "OK");
        rig.exchange("AT+CSQ", "+CSQ: 25,0|OK");
        assert_eq!(network(&mut rig), (Registration::NoSim, 0));
        rig.say("+CPIN: READY");
        rig.start_steps();
        assert_eq!(network(&mut rig).0, Registration::Home);
    }
}

#[test]
fn position() {
    let ask = |answer: &str| {
        let mut rig = Rig::ready();
        assert_eq!(rig.ask_as(Program::Location, PhoneRequest::Position), None);
        rig.exchange("AT+LGNSS?", answer);
        rig.silent();
        rig.replies.pop().unwrap().1
    };
    let fix = |latitude_e6, longitude_e6| {
        PhoneReply::Position(Fix {
            latitude_e6,
            longitude_e6,
            accuracy_m: 12,
            time: 1_766_620_800,
        })
    };
    assert_eq!(
        ask("+LGNSS: 1,-33.856800,151.215300,12,1766620800|OK"),
        fix(-33_856_800, 151_215_300)
    );
    assert_eq!(
        ask("+LGNSS: 1,-0.000001,-180.000000,12,1766620800|OK"),
        fix(-1, -180_000_000)
    );
    assert_eq!(ask("+LGNSS: 0|OK"), PhoneReply::Fault(Fault::NotFound));
    for bad in [
        "ERROR",
        "+LGNSS: 1,-33.8568,151.215300,12,1766620800|OK",
        "+LGNSS: 1,90.000001,151.215300,12,1766620800|OK",
        "+LGNSS: 1,-33.856800,180.000001,12,1766620800|OK",
        "+LGNSS: 1,--3.856800,151.215300,12,1766620800|OK",
        "+LGNSS: 1,-33.+56800,151.215300,12,1766620800|OK",
        "+LGNSS: 1,-33.856800,151.215300,12|OK",
        "+LGNSS: 2|OK",
    ] {
        assert_eq!(ask(bad), PhoneReply::Fault(Fault::Unavailable), "{bad}");
    }

    // Always answered in time, whatever the modem does.
    let mut rig = Rig::ready();
    rig.ask_as(Program::Location, PhoneRequest::Position);
    rig.wait(3 * SECOND);
    assert_eq!(
        rig.replies.pop().unwrap().1,
        PhoneReply::Fault(Fault::Unavailable)
    );
    let mut rig = Rig::ready();
    rig.ask_as(Program::Location, PhoneRequest::Position);
    rig.link(false);
    assert_eq!(
        rig.replies.pop().unwrap().1,
        PhoneReply::Fault(Fault::Unavailable)
    );
    let reply = rig.ask_as(Program::Location, PhoneRequest::Position);
    assert_eq!(reply, Some(PhoneReply::Fault(Fault::Unavailable)));
}

#[test]
fn every_request_from_every_sender() {
    let requests = || {
        [
            (PhoneRequest::Status, true),
            (
                PhoneRequest::Dial {
                    number: NUMBER.into(),
                },
                false,
            ),
            (PhoneRequest::Answer, false),
            (PhoneRequest::HangUp, false),
            (PhoneRequest::DismissEnded, false),
            (PhoneRequest::Tone { digit: b'1' }, false),
            (
                PhoneRequest::SendSms {
                    number: NUMBER.into(),
                    text: "x".into(),
                },
                true,
            ),
            (PhoneRequest::RetrySms { id: 1 }, false),
            (PhoneRequest::Position, true),
        ]
    };
    for (i, (request, location)) in requests().into_iter().enumerate() {
        for sender in Program::ALL {
            let allowed = match sender {
                Program::Ui => request != PhoneRequest::Position,
                Program::Location => location,
                _ => false,
            };
            let mut rig = Rig::ready();
            let reply = rig.ask_as(sender, request.clone());
            let denied = reply == Some(PhoneReply::Fault(Fault::Denied));
            assert_eq!(denied, !allowed, "request {i} from {sender:?}");
            if denied {
                rig.silent();
                assert!(rig.store.messages.is_empty());
            }
        }
    }
}

#[test]
fn actions_do_not_print_personal_data() {
    use littleos_telephony::phone::Action;
    let action = Action::Reply {
        token: 1,
        reply: PhoneReply::Position(Fix {
            latitude_e6: 123,
            longitude_e6: 456,
            accuracy_m: 7,
            time: 8,
        }),
    };
    assert_eq!(format!("{action:?}"), "Reply");
    assert_eq!(format!("{:?}", Action::Write(b"ATD000;".to_vec())), "Write");
}
