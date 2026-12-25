//! TEL-001: calls against a scripted modem. No real network, carrier or
//! emergency service is involved.
mod common;
use common::*;
use littleos_proto::*;

const IN_LIST: &str = "+CLCC: 1,1,4,0,0,\"+61491570156\",145|OK";

fn alerting(rig: &mut Rig) {
    rig.wait(SECOND / 2);
    rig.exchange("AT+CLCC", "+CLCC: 1,0,3,0,0,\"+61491570156\",145|OK");
}

fn setup(state: &str) -> Rig {
    let mut rig = if state == "waiting" {
        Rig::new()
    } else {
        Rig::ready()
    };
    match state {
        "idle" => {}
        "waiting" => {
            rig.link(true);
            rig.dial();
        }
        "sent" | "accepted" | "alerting" | "ended" => {
            rig.dial();
            rig.expect("ATD+61491570156;");
            match state {
                "sent" => {}
                "ended" => rig.say("BUSY"),
                _ => rig.say("OK"),
            }
            if state == "alerting" {
                alerting(&mut rig);
            }
        }
        _ => {
            rig.say("RING|+CLIP: \"+61491570156\",145");
            if state != "incoming" {
                assert_eq!(rig.ask(PhoneRequest::Answer), PhoneReply::Done);
                rig.expect("ATA");
            }
            if matches!(state, "active" | "ending") {
                rig.say("OK");
            }
            if state == "ending" {
                rig.ask(PhoneRequest::HangUp);
                rig.expect("AT+CHUP");
            }
        }
    }
    rig
}

fn name(state: &CallState) -> String {
    match state {
        CallState::Idle => "idle".into(),
        CallState::Dialing { .. } => "dialing".into(),
        CallState::Ringing { .. } => "ringing".into(),
        CallState::Incoming { .. } => "incoming".into(),
        CallState::Active { .. } => "active".into(),
        CallState::Ending { .. } => "ending".into(),
        CallState::Ended { reason, .. } => format!("{reason:?}"),
    }
}

/// Every call state against every event. `=` means no change, `!` that the
/// request is refused with `WrongState` and nothing changes.
#[test]
#[rustfmt::skip]
fn every_state_and_event() {
    let states = ["idle", "waiting", "sent", "accepted", "alerting", "incoming", "answering", "active", "ending", "ended"];
    let table = [
        ("dial",          ["dialing", "!", "!", "!", "!", "!", "!", "!", "!", "dialing"]),
        ("answer",        ["!", "!", "!", "!", "!", "=", "=", "!", "!", "!"]),
        ("hang up",       ["!", "Local", "ending", "ending", "ending", "ending", "ending", "ending", "=", "!"]),
        ("dismiss",       ["=", "!", "!", "!", "!", "!", "!", "!", "!", "idle"]),
        ("tone",          ["!", "!", "!", "!", "!", "!", "!", "=", "!", "!"]),
        ("RING",          ["incoming", "=", "=", "=", "=", "=", "=", "=", "=", "incoming"]),
        ("+CLIP: \"+61491570157\",145", ["incoming", "=", "=", "=", "=", "=", "=", "=", "=", "incoming"]),
        ("+CCWA: \"+61491570157\",145,1", ["incoming", "=", "=", "=", "=", "=", "=", "=", "=", "incoming"]),
        ("NO CARRIER",    ["=", "=", "Failed", "Failed", "Rejected", "Remote", "Remote", "Remote", "Local", "="]),
        ("BUSY",          ["=", "=", "Busy", "Busy", "Busy", "Remote", "Remote", "Remote", "Local", "="]),
        ("NO ANSWER",     ["=", "=", "NoAnswer", "NoAnswer", "NoAnswer", "Remote", "Remote", "Remote", "Local", "="]),
        ("NO DIALTONE",   ["=", "=", "Failed", "Failed", "Failed", "Remote", "incoming", "Remote", "Local", "="]),
        ("OK",            ["=", "=", "dialing", "=", "=", "=", "active", "=", "=", "="]),
        ("ERROR",         ["=", "=", "Failed", "=", "=", "=", "incoming", "=", "=", "="]),
        ("+CME ERROR: 30", ["=", "=", "Failed", "=", "=", "=", "incoming", "=", "=", "="]),
        ("+CREG: 2",      ["=", "=", "=", "=", "=", "=", "=", "=", "=", "="]),
        ("+CREG: 2|NO CARRIER", ["=", "=", "Failed", "Failed", "Failed", "NetworkLost", "NetworkLost", "NetworkLost", "Local", "="]),
        // A number that may not have reached the modem is dialled when it is back.
        ("disconnect",    ["=", "=", "=", "Failed", "Failed", "NetworkLost", "NetworkLost", "NetworkLost", "Local", "="]),
    ];
    for (event, row) in table {
        for (state, expected) in states.into_iter().zip(row) {
            let mut rig = setup(state);
            let before = name(&rig.call());
            let request = match event {
                "dial" => Some(PhoneRequest::Dial { number: OTHER.into() }),
                "answer" => Some(PhoneRequest::Answer),
                "hang up" => Some(PhoneRequest::HangUp),
                "dismiss" => Some(PhoneRequest::DismissEnded),
                "tone" => Some(PhoneRequest::Tone { digit: b'5' }),
                "disconnect" => { rig.link(false); None }
                lines => { rig.say(lines); None }
            };
            if let Some(request) = request {
                let refused = rig.ask(request) == PhoneReply::Fault(Fault::WrongState);
                assert_eq!(refused, expected == "!", "{event} while {state}");
            }
            let expected = if matches!(expected, "=" | "!") { before.as_str() } else { expected };
            assert_eq!(name(&rig.call()), expected, "{event} while {state}");
            // Nothing gets stuck afterwards.
            rig.wait(200 * SECOND);
        }
    }
}

#[test]
fn an_outgoing_call_from_dialling_to_remote_hang_up() {
    let mut rig = Rig::ready();
    rig.time = 5 * SECOND;
    rig.dial();
    assert_eq!(
        rig.call(),
        CallState::Dialing {
            number: NUMBER.into()
        }
    );
    rig.exchange("ATD+61491570156;", "OK");
    rig.wait(SECOND / 2);
    rig.exchange("AT+CLCC", "+CLCC: 1,0,2,0,0,\"+61491570156\",145|OK");
    alerting(&mut rig);
    assert_eq!(
        rig.call(),
        CallState::Ringing {
            number: NUMBER.into()
        }
    );
    rig.wait(SECOND / 2);
    rig.exchange("AT+CLCC", "+CLCC: 1,0,0,0,0,\"+61491570156\",145|OK");
    let since = rig.time;
    assert_eq!(
        rig.call(),
        CallState::Active {
            number: NUMBER.into(),
            since
        }
    );
    rig.wait(SECOND);
    rig.time += 64 * SECOND;
    rig.say("NO CARRIER");
    let ended = |reason, seconds| CallState::Ended {
        number: NUMBER.into(),
        reason,
        seconds,
    };
    assert_eq!(rig.call(), ended(EndReason::Remote, 65));
    assert_eq!(
        rig.store.calls,
        [CallRecord {
            id: 0,
            number: NUMBER.into(),
            kind: CallKind::Outgoing,
            time: WALL + 5,
            seconds: 65,
            unseen: false
        }]
    );
}

#[test]
fn an_incoming_call_answered_and_ended_here() {
    let mut rig = Rig::ready();
    rig.say("RING");
    assert_eq!(rig.call(), CallState::Incoming { number: "".into() });
    rig.say("+CLIP: \"+61491570156\",145,,,,0|RING|+CLIP: \"+61491570156\",145,,,,0");
    assert_eq!(
        rig.call(),
        CallState::Incoming {
            number: NUMBER.into()
        }
    );
    rig.ask(PhoneRequest::Answer);
    // Rings again before the answer arrives.
    rig.say("RING|+CLIP: \"+61491570156\",145");
    rig.exchange("ATA", "OK");
    rig.time += 3 * SECOND;
    assert_eq!(rig.ask(PhoneRequest::HangUp), PhoneReply::Done);
    rig.wait(0);
    rig.exchange("AT+CHUP", "OK");
    assert_eq!(name(&rig.call()), "ending");
    assert!(rig.store.calls.is_empty());
    rig.exchange("AT+CLCC", "OK");
    assert_eq!(name(&rig.call()), "Local");
    assert_eq!(rig.store.calls.len(), 1);
    assert_eq!(
        (rig.store.calls[0].kind, rig.store.calls[0].seconds),
        (CallKind::Incoming, 3)
    );
}

#[test]
fn rejecting_ignores_rings_until_the_modem_has_released_the_call() {
    let mut rig = setup("incoming");
    rig.ask(PhoneRequest::HangUp);
    rig.say("RING|+CLIP: \"+61491570156\",145");
    assert_eq!(name(&rig.call()), "ending");
    rig.exchange("AT+CHUP", "OK");
    rig.say("RING|+CLIP: \"+61491570156\",145");
    rig.exchange("AT+CLCC", "OK");
    assert_eq!(name(&rig.call()), "Rejected");
    assert_eq!(rig.store.calls.len(), 1);
    assert_eq!(rig.store.calls[0].kind, CallKind::Rejected);
    rig.say("RING|+CLIP: \"+61491570157\",145");
    assert_eq!(
        rig.call(),
        CallState::Incoming {
            number: OTHER.into()
        }
    );
}

#[test]
fn a_caller_who_gives_up_is_missed_with_or_without_an_end_code() {
    let mut rig = setup("incoming");
    rig.say("NO CARRIER");
    let record = rig.store.calls.pop().unwrap();
    assert_eq!((record.kind, record.unseen), (CallKind::Missed, true));

    let mut rig = setup("incoming");
    for _ in 0..3 {
        rig.wait(SECOND);
        rig.exchange("AT+CLCC", IN_LIST);
    }
    for _ in 0..2 {
        assert_eq!(name(&rig.call()), "incoming");
        rig.wait(SECOND);
        rig.exchange("AT+CLCC", "OK");
    }
    assert_eq!(name(&rig.call()), "Remote");
    assert_eq!(rig.store.calls.pop().unwrap().kind, CallKind::Missed);
}

/// Somebody who dials 000 must not think they had been connected.
#[test]
fn a_call_that_never_connected_is_not_called_lost() {
    for state in ["sent", "accepted", "alerting"] {
        for lines in ["NO CARRIER|+CREG: 2", "+CREG: 2|NO CARRIER"] {
            let mut rig = setup(state);
            rig.say(lines);
            assert_eq!(name(&rig.call()), "Failed", "{lines} while {state}");
        }
    }
}

#[test]
fn loss_of_network_explains_an_end_in_either_order() {
    let mut rig = setup("active");
    rig.say("NO CARRIER|+CREG: 2");
    assert_eq!(name(&rig.call()), "NetworkLost");
    let mut rig = setup("active");
    rig.say("NO CARRIER");
    rig.wait(3 * SECOND);
    rig.say("+CREG: 2");
    assert_eq!(name(&rig.call()), "Remote");
}

#[test]
fn a_second_call_is_rejected_and_logged_as_missed() {
    let ways = [
        "+CCWA: \"+61491570157\",145,1",
        "+CCWA: \"+61491570157\",145,1,",
        "RING|+CLIP: \"+61491570157\",145",
    ];
    for state in ["accepted", "alerting", "active"] {
        for way in ways {
            let mut rig = setup(state);
            let before = rig.call();
            rig.say(way);
            rig.say(way);
            rig.exchange("AT+CHLD=0", "OK");
            assert_eq!(rig.call(), before);
            assert_eq!(rig.store.calls.len(), 1, "{state} {way}");
            let record = &rig.store.calls[0];
            assert_eq!(
                (record.number.as_str(), record.kind, record.unseen),
                (OTHER, CallKind::Missed, true)
            );
        }
    }
    // Noticed only in the list of calls.
    let mut rig = setup("active");
    rig.wait(2 * SECOND);
    rig.exchange(
        "AT+CLCC",
        "+CLCC: 1,1,0,0,0,\"+61491570156\",145|+CLCC: 2,1,5,0,0,\"+61491570157\",145|OK",
    );
    rig.exchange("AT+CHLD=0", "ERROR");
    rig.wait(2 * SECOND);
    rig.exchange(
        "AT+CLCC",
        "+CLCC: 1,1,0,0,0,\"+61491570156\",145|+CLCC: 2,1,5,0,0,\"+61491570157\",145|OK",
    );
    rig.silent();
    assert_eq!(
        rig.store.calls.len(),
        1,
        "logged once although it could not be rejected"
    );
    assert_eq!(name(&rig.call()), "active");
}

#[test]
fn an_end_code_during_a_second_call_does_not_end_the_wrong_one() {
    let mut rig = setup("active");
    rig.say("+CCWA: \"+61491570157\",145,1|NO CARRIER");
    rig.exchange("AT+CHLD=0", "OK");
    rig.exchange("AT+CLCC", "+CLCC: 1,1,0,0,0,\"+61491570156\",145|OK");
    assert_eq!(name(&rig.call()), "active");
}

#[test]
fn a_collision_offers_the_incoming_call_if_dialling_failed() {
    for refusal in ["ERROR", "NO CARRIER"] {
        let mut rig = setup("sent");
        rig.say("RING|+CLIP: \"+61491570157\",145");
        rig.say(refusal);
        if refusal == "NO CARRIER" {
            // It may be the caller who gave up, so the list decides.
            rig.exchange("AT+CLCC", "+CLCC: 1,1,4,0,0,\"+61491570157\",145|OK");
        }
        assert_eq!(
            rig.call(),
            CallState::Incoming {
                number: OTHER.into()
            }
        );
        assert_eq!(rig.store.calls.len(), 1);
        assert_eq!(rig.store.calls[0].kind, CallKind::Outgoing);
    }
    // The caller gave up, and the number is not forgotten.
    for (list, next) in [
        ("+CLCC: 1,0,2,0,0,\"+61491570156\",145|OK", ""),
        ("OK", "ATD+61491570156;\r"),
    ] {
        let mut rig = setup("sent");
        rig.say("RING|+CLIP: \"+61491570157\",145|NO CARRIER");
        rig.exchange("AT+CLCC", list);
        assert_eq!(rig.written, next);
        assert_eq!(name(&rig.call()), "dialing");
    }
    let mut rig = setup("sent");
    rig.say("RING|+CLIP: \"+61491570157\",145|OK");
    rig.exchange("AT+CHLD=0", "OK");
    assert_eq!(
        rig.call(),
        CallState::Dialing {
            number: NUMBER.into()
        }
    );
    assert_eq!(rig.store.calls[0].kind, CallKind::Missed);
}

#[test]
fn hanging_up_while_dialling_releases_the_call_before_the_next() {
    let mut rig = setup("sent");
    assert_eq!(rig.ask(PhoneRequest::HangUp), PhoneReply::Done);
    let next = PhoneRequest::Dial {
        number: OTHER.into(),
    };
    assert_eq!(rig.ask(next.clone()), PhoneReply::Fault(Fault::WrongState));
    rig.silent();
    rig.say("OK");
    rig.exchange("AT+CHUP", "OK");
    rig.exchange("AT+CLCC", "OK");
    assert_eq!(name(&rig.call()), "Local");
    assert_eq!(rig.ask(next), PhoneReply::Done);
    rig.exchange("ATD+61491570157;", "OK");
    assert_eq!(
        rig.call(),
        CallState::Dialing {
            number: OTHER.into()
        }
    );
}

#[test]
fn a_hang_up_without_an_answer_is_repeated() {
    let mut rig = setup("active");
    rig.ask(PhoneRequest::HangUp);
    rig.expect("AT+CHUP");
    rig.wait(10 * SECOND);
    rig.exchange("\u{1B}AT+CSQ", "+CSQ: 25,0|OK");
    rig.wait(SECOND / 5);
    rig.exchange("AT+CHUP", "OK");
    rig.exchange("AT+CLCC", "OK");
    assert_eq!(name(&rig.call()), "Local");
    // The start sequence is complete all the same.
    rig.start_steps();
    rig.exchange("AT+CLCC", "OK");
}

#[test]
fn any_number_is_dialled_whatever_the_registration_or_sim() {
    // Fakes only: this shows what we send, not that an emergency call works.
    for number in ["000", "112", "911", "110", "08", "999", NUMBER] {
        for status in [0, 2, 3, 4, 8] {
            let mut rig = Rig::ready();
            rig.say(&format!("+CREG: {status}"));
            rig.exchange("AT+CSQ", "+CSQ: 99,99|OK");
            assert_eq!(
                rig.ask(PhoneRequest::Dial {
                    number: number.into()
                }),
                PhoneReply::Done
            );
            rig.exchange(&format!("ATD{number};"), "OK");
            assert_eq!(
                rig.call(),
                CallState::Dialing {
                    number: number.into()
                }
            );
        }
        // Registered for SMS only: the refusal must show.
        let mut rig = Rig::ready();
        rig.say("+CREG: 6");
        rig.exchange("AT+CSQ", "+CSQ: 20,99|OK");
        rig.ask(PhoneRequest::Dial {
            number: number.into(),
        });
        rig.exchange(&format!("ATD{number};"), "+CME ERROR: 3");
        assert_eq!(name(&rig.call()), "Failed");
        // The modem is still starting: before SIM, SMS and network setup.
        let mut rig = Rig::new();
        rig.link(true);
        rig.ask(PhoneRequest::Dial {
            number: number.into(),
        });
        rig.exchange("\u{1B}AT+CSQ", "+CSQ: 99,99|OK");
        rig.wait(SECOND / 5);
        rig.exchange(&format!("ATD{number};"), "OK");
        rig.expect("ATE0");
        // Without a modem nothing can be promised.
        let mut rig = Rig::new();
        let reply = rig.ask(PhoneRequest::Dial {
            number: number.into(),
        });
        assert_eq!(reply, PhoneReply::Fault(Fault::Unavailable));
    }
}

#[test]
fn a_call_does_not_wait_long_for_an_sms() {
    let mut rig = Rig::ready();
    let id = rig.send("hello");
    rig.raw("\r\n> ");
    rig.written.clear();
    rig.ask(PhoneRequest::Dial {
        number: "000".into(),
    });
    rig.wait(SECOND - 1);
    rig.silent();
    rig.wait(1);
    rig.expect("ATD000;");
    assert_eq!(rig.state(id), MessageState::Sending, "outcome unknown");
    // The results may come in either order.
    let mut other = Rig::ready();
    let other_id = other.send("hello");
    other.raw("\r\n> ");
    other.written.clear();
    other.dial();
    other.wait(SECOND);
    other.exchange("ATD+61491570156;", "OK|+CMGS: 7|OK");
    assert_eq!(other.state(other_id), MessageState::Sent);
    assert_eq!(name(&other.call()), "dialing");
    rig.say("+CMGS: 7|OK|OK");
    assert_eq!(rig.state(id), MessageState::Sent);
    rig.wait(SECOND / 2);
    rig.expect("AT+CLCC");
}

#[test]
fn nothing_but_a_number_reaches_the_modem() {
    let mut accepted = 0;
    for c in (0..=0x2FFF).filter_map(char::from_u32) {
        for number in [format!("12{c}3"), format!("{c}123"), format!("123{c}")] {
            let mut rig = Rig::ready();
            let reply = rig.ask(PhoneRequest::Dial {
                number: number.clone(),
            });
            let fine = matches!(c, '0'..='9' | '*' | '#') || number.starts_with('+');
            assert_eq!(reply == PhoneReply::Done, fine, "{number:?}");
            if fine {
                rig.expect(&format!("ATD{number};"));
                accepted += 1;
            } else {
                assert_eq!(reply, PhoneReply::Fault(Fault::Invalid));
                rig.silent();
            }
        }
    }
    assert_eq!(accepted, 12 * 3 + 1);
    for bad in [
        "",
        "+",
        "*",
        "#",
        "123456789012345678901",
        "**21*123#",
        "*#06#",
        "#31#",
        "1;AT+CHUP",
        "1\rATD2",
        "0 00",
    ] {
        let mut rig = Rig::ready();
        let reply = rig.ask(PhoneRequest::Dial { number: bad.into() });
        assert_eq!(reply, PhoneReply::Fault(Fault::Invalid), "{bad:?}");
        rig.silent();
    }
}

#[test]
fn every_tone() {
    for digit in 0..=255u8 {
        let mut rig = setup("active");
        let reply = rig.ask(PhoneRequest::Tone { digit });
        if matches!(digit, b'0'..=b'9' | b'*' | b'#') {
            assert_eq!(reply, PhoneReply::Done);
            rig.expect(&format!("AT+VTS={}", digit as char));
        } else {
            assert_eq!(reply, PhoneReply::Fault(Fault::Invalid));
            rig.silent();
        }
    }
    let mut rig = setup("active");
    for digit in b"12#" {
        rig.ask(PhoneRequest::Tone { digit: *digit });
    }
    rig.exchange("AT+VTS=1", "OK");
    rig.exchange("AT+VTS=2", "OK");
    rig.exchange("AT+VTS=#", "OK");
    for _ in 0..33 {
        rig.ask(PhoneRequest::Tone { digit: b'1' });
    }
    assert_eq!(
        rig.ask(PhoneRequest::Tone { digit: b'1' }),
        PhoneReply::Fault(Fault::Full)
    );
}

#[test]
fn a_live_call_survives_a_restart_of_the_service() {
    for (list, state) in [
        ("+CLCC: 1,0,0,0,0,\"+61491570156\",145|OK", "active"),
        ("+CLCC: 1,0,3,0,0,\"+61491570156\",145|OK", "dialing"),
        (IN_LIST, "incoming"),
        ("+CLCC: 1,0,0,1,0,\"+61491570156\",145|OK", "idle"),
        ("+CLCC: rubbish|+CLCC: 1,0,9,0,0|OK", "idle"),
    ] {
        let mut rig = Rig::new();
        rig.link(true);
        rig.exchange("\u{1B}AT+CSQ", "+CSQ: 25,0|OK");
        rig.wait(SECOND / 5);
        rig.start_steps();
        rig.exchange("AT+CLCC", list);
        assert_eq!(name(&rig.call()), state);
    }
}

#[test]
fn call_records_wait_for_storage() {
    let mut rig = setup("incoming");
    rig.store.fault = Some(Fault::Storage);
    rig.say("NO CARRIER");
    rig.wait(12 * SECOND);
    assert!(rig.store.calls.is_empty());
    rig.store.fault = None;
    rig.wait(5 * SECOND);
    assert_eq!(rig.store.calls.len(), 1);
}

#[test]
fn odd_callers_are_cleaned() {
    for (clip, shown) in [
        ("\"\",128,,,,1", ""),
        ("\"LittleBank\",208", "LittleBank"),
        ("\"a,b\",129", "a,b"),
        (
            "\"123456789012345678901234567890\",129",
            "12345678901234567890",
        ),
    ] {
        let mut rig = Rig::ready();
        rig.say(&format!("RING|+CLIP: {clip}"));
        assert_eq!(
            rig.call(),
            CallState::Incoming {
                number: shown.into()
            }
        );
        rig.say("NO CARRIER");
        assert_eq!(rig.store.calls[0].number, shown);
    }
}
