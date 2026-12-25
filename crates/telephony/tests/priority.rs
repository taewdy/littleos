//! Calls before SMS, a modem that is slow, silent or stalled, and SMS results
//! that come late: TEL-001, MSG-001, REL-001.
mod common;
use common::*;
use littleos_abi::manifest::Program;
use littleos_proto::*;

const PROBE: &str = "\u{1B}AT+CSQ";

/// An SMS is with the modem and has no result.
fn submitted(rig: &mut Rig) -> Id {
    let id = rig.send("hello");
    rig.raw("\r\n> ");
    rig.written.clear();
    id
}

fn active() -> Rig {
    let mut rig = Rig::ready();
    rig.say("RING|+CLIP: \"+61491570156\",145");
    rig.ask(PhoneRequest::Answer);
    rig.exchange("ATA", "OK");
    rig
}

#[test]
fn every_call_command_goes_ahead_after_a_second() {
    let ring = "RING|+CLIP: \"+61491570156\",145";
    for (request, command) in [
        (
            PhoneRequest::Dial {
                number: "000".into(),
            },
            "ATD000;",
        ),
        (PhoneRequest::Answer, "ATA"),
        (PhoneRequest::HangUp, "AT+CHUP"),
    ] {
        for after_prompt in [false, true] {
            let mut rig = Rig::ready();
            let id = rig.send("hello");
            rig.written.clear();
            if after_prompt {
                rig.raw("\r\n> ");
                rig.written.clear();
            }
            if !command.starts_with("ATD") {
                rig.say(ring);
            }
            rig.wait(3 * SECOND);
            rig.silent();
            assert_eq!(rig.ask(request.clone()), PhoneReply::Done);
            rig.wait(SECOND - 1);
            rig.silent();
            rig.wait(1);
            rig.expect(command);
            assert_eq!(rig.state(id), MessageState::Sending);
        }
    }
}

#[test]
fn a_waiting_call_refuses_the_prompt_and_the_message_goes_out_afterwards() {
    let mut rig = Rig::ready();
    let id = rig.send("hello");
    rig.written.clear();
    rig.dial();
    rig.raw("\r\n> ");
    assert_eq!(rig.written, "\u{1B}");
    rig.written.clear();
    rig.say("OK");
    rig.exchange("ATD+61491570156;", "BUSY");
    // The network never saw the first attempt.
    rig.take_part(3);
    assert_eq!(rig.state(id), MessageState::Sent);
}

#[test]
fn a_prompt_that_comes_after_dialling_is_refused_and_the_dialling_checked() {
    let mut rig = Rig::ready();
    rig.send("hello");
    rig.written.clear();
    rig.dial();
    rig.wait(SECOND);
    rig.expect("ATD+61491570156;");
    rig.raw("\r\n> ");
    assert_eq!(rig.written, "\u{1B}");
    rig.written.clear();
    // This answers the escape. The number went into the abandoned message.
    rig.say("OK");
    rig.wait(SECOND);
    rig.exchange(PROBE, "+CSQ: 25,0|OK");
    rig.wait(SECOND / 5);
    rig.exchange("AT+CLCC", "OK");
    rig.exchange("ATD+61491570156;", "OK");
    assert!(matches!(rig.call(), CallState::Dialing { .. }));
}

#[test]
fn an_unanswered_dial_is_never_repeated_if_the_modem_has_the_call() {
    let mut rig = Rig::ready();
    rig.dial();
    rig.expect("ATD+61491570156;");
    rig.wait(30 * SECOND);
    rig.exchange(PROBE, "+CSQ: 25,0|OK");
    rig.wait(SECOND / 5);
    rig.exchange("AT+CLCC", "+CLCC: 1,0,3,0,0,\"+61491570156\",145|OK");
    assert!(matches!(rig.call(), CallState::Ringing { .. }));
    assert!(!rig.written.contains("ATD"));
}

#[test]
fn a_dial_waits_for_the_modem_until_the_person_cancels() {
    let mut rig = Rig::new();
    rig.link(true);
    rig.ask(PhoneRequest::Dial {
        number: "000".into(),
    });
    for round in 0..200 {
        rig.wait(7 * SECOND);
        if round % 5 == 4 {
            rig.link(false);
            rig.wait(SECOND);
            rig.link(true);
        }
        assert!(matches!(rig.call(), CallState::Dialing { .. }));
        assert!(!rig.written.contains("ATD"));
    }
    let mut cancelled = Rig::new();
    cancelled.link(true);
    cancelled.dial();
    cancelled.wait(100 * SECOND);
    cancelled.ask(PhoneRequest::HangUp);
    assert!(matches!(cancelled.call(), CallState::Ended { .. }));
    cancelled.written.clear();
    cancelled.wait(SECOND);
    cancelled.start();

    rig.written.clear();
    rig.wait(SECOND);
    rig.exchange(PROBE, "+CSQ: 25,0|OK");
    rig.wait(SECOND / 5);
    rig.expect("ATD000;");
}

#[test]
fn a_caller_does_not_stop_a_number_that_waits_for_the_modem() {
    let mut rig = Rig::ready();
    submitted(&mut rig);
    rig.dial();
    rig.say("RING|+CLIP: \"+61491570157\",145");
    rig.wait(SECOND);
    rig.exchange("AT+CHUP", "OK");
    rig.exchange("ATD+61491570156;", "OK");
    let missed = &rig.store.calls[0];
    assert_eq!(
        (missed.number.as_str(), missed.kind),
        (OTHER, CallKind::Missed)
    );
}

#[test]
fn no_part_starts_during_a_call() {
    let mut rig = active();
    let id = rig.send(&"0123456789".repeat(20));
    for _ in 0..30 {
        rig.wait(2 * SECOND);
        assert!(!rig.written.contains("CMGS"));
        let list = "+CLCC: 1,1,0,0,0,\"+61491570156\",145|OK";
        match std::mem::take(&mut rig.written).as_str() {
            "" => {}
            "AT+CLCC\r" => rig.say(list),
            "AT+CSQ\r" => rig.say("+CSQ: 25,0|OK"),
            "AT+CREG?\r" => rig.say("+CREG: 1,1|OK"),
            _ => rig.say("OK"),
        }
    }
    assert_eq!(rig.state(id), MessageState::Sending, "it waits its turn");
    rig.say("NO CARRIER");
    for _ in 0..4 {
        rig.answer_routine();
    }
    assert!(rig.written.starts_with("AT+CMGS="), "{:?}", rig.written);
    // Between two parts a call takes over as well.
    rig.raw("\r\n> ");
    rig.written.clear();
    rig.say("RING|+CMGS: 5|OK");
    for _ in 0..4 {
        assert!(!rig.written.contains("CMGS"));
        rig.answer_routine();
    }
    rig.silent();
    rig.say("NO CARRIER");
    rig.take_part(6);
    assert_eq!(rig.state(id), MessageState::Sent);
}

#[test]
fn an_end_is_shown_only_when_the_call_is_gone() {
    let mut rig = active();
    rig.ask(PhoneRequest::HangUp);
    for answer in ["ERROR", "OK", "+CME ERROR: 3"].repeat(5) {
        rig.exchange("AT+CHUP", answer);
        rig.exchange("AT+CLCC", "+CLCC: 1,1,0,0,0,\"+61491570156\",145|OK");
        rig.answer_routine();
        rig.wait(SECOND);
        if rig.written != "AT+CHUP\r" {
            rig.answer_routine();
        }
        assert!(matches!(rig.call(), CallState::Ending { .. }));
        assert!(rig.store.calls.is_empty());
    }
    rig.exchange("AT+CHUP", "OK");
    rig.exchange("AT+CLCC", "OK");
    assert!(matches!(rig.call(), CallState::Ended { .. }));
    assert_eq!(rig.store.calls.len(), 1);
}

#[test]
fn what_remains_after_hanging_up_is_taken_over() {
    let mut rig = active();
    rig.ask(PhoneRequest::HangUp);
    rig.exchange("AT+CHUP", "OK");
    rig.exchange("AT+CLCC", "+CLCC: 2,1,4,0,0,\"+61491570157\",145|OK");
    assert_eq!(
        rig.call(),
        CallState::Incoming {
            number: OTHER.into()
        }
    );
    assert_eq!(rig.store.calls.len(), 1);
}

#[test]
fn a_modem_without_a_list_of_calls_is_believed() {
    let mut rig = active();
    rig.ask(PhoneRequest::HangUp);
    rig.exchange("AT+CHUP", "OK");
    rig.exchange("AT+CLCC", "ERROR");
    assert!(matches!(rig.call(), CallState::Ended { .. }));
}

#[test]
fn a_late_result_belongs_to_its_message() {
    let mut rig = Rig::ready();
    let first = submitted(&mut rig);
    rig.wait(60 * SECOND);
    assert_eq!(rig.state(first), MessageState::Failed);
    rig.start();
    let second = rig.send("second");
    rig.wait(5 * SECOND);
    assert!(!rig.written.contains("CMGS"));
    // It went out after all, so this is what the person sees.
    rig.written.clear();
    rig.say("+CMGS: 7|OK");
    assert_eq!(rig.state(first), MessageState::Sent);
    assert_eq!(rig.state(second), MessageState::Sending);
    rig.take_part(8);
    rig.say(&cds(7, 0));
    assert_eq!(rig.state(first), MessageState::Delivered);
    assert_eq!(rig.state(second), MessageState::Sent);
}

#[test]
fn a_late_result_makes_a_retry_needless() {
    let mut rig = Rig::ready();
    let id = submitted(&mut rig);
    rig.wait(60 * SECOND);
    rig.start();
    assert_eq!(
        rig.ask(PhoneRequest::RetrySms { id }),
        PhoneReply::Queued(id)
    );
    rig.say("+CMGS: 7|OK");
    assert_eq!(rig.state(id), MessageState::Sent);
    rig.wait(SECOND);
    assert!(!rig.written.contains("CMGS"));
}

#[test]
fn a_result_that_never_comes_does_not_block_messages_forever() {
    let mut rig = Rig::ready();
    let first = submitted(&mut rig);
    rig.wait(60 * SECOND);
    rig.start();
    let second = rig.send("second");
    let mut waited = 0;
    while !rig.written.contains("CMGS") {
        rig.wait(SECOND);
        waited += 1;
        assert!(waited <= 121);
        rig.answer_routine();
    }
    rig.take_part(9);
    assert_eq!(rig.state(first), MessageState::Failed);
    assert_eq!(rig.state(second), MessageState::Sent);
}

#[test]
fn a_stalled_port_gets_nothing_stale() {
    for room in 0..=9 {
        let mut rig = Rig::ready();
        rig.room = room;
        rig.ask(PhoneRequest::Dial {
            number: "000".into(),
        });
        let mut most = 0;
        for _ in 0..600 {
            rig.wait(SECOND);
            most = most.max(rig.waiting.len());
        }
        assert!(most <= 30, "{most} bytes held");
        assert!(matches!(rig.call(), CallState::Dialing { .. }));
        rig.ask(PhoneRequest::HangUp);
        rig.make_room(usize::MAX);
        let line = edited(&rig.written);
        if room < 8 {
            assert_eq!(line, [PROBE], "{room}: {:?}", rig.written);
            rig.written.clear();
            rig.say("+CSQ: 25,0|OK");
            rig.wait(SECOND / 5);
            assert!(matches!(rig.call(), CallState::Ended { .. }));
        }
        assert!(!rig.written.contains("ATD") || room >= 8);
    }
}

/// Complete lines as a modem sees them that lets a backspace erase.
fn edited(text: &str) -> Vec<String> {
    let mut lines = vec![];
    let mut line = String::new();
    for c in text.chars() {
        match c {
            '\u{8}' => drop(line.pop()),
            '\r' => lines.push(std::mem::take(&mut line)),
            c => line.push(c),
        }
    }
    lines
}

#[test]
fn a_message_cut_off_by_a_stalled_port_was_not_sent() {
    let mut rig = Rig::ready();
    let id = rig.send("hello");
    rig.written.clear();
    rig.room = 10;
    rig.raw("\r\n> ");
    rig.wait(60 * SECOND);
    rig.written.clear();
    rig.make_room(usize::MAX);
    // The escape abandons the half message.
    assert!(rig.written.ends_with(&format!("{PROBE}\r")));
    assert!(!rig.written.contains('\u{1A}'));
    assert_eq!(rig.state(id), MessageState::Sending);
    rig.written.clear();
    rig.say("OK|+CSQ: 25,0|OK");
    rig.wait(SECOND / 5);
    rig.start_steps();
    rig.exchange("AT+CLCC", "OK");
    rig.take_part(1);
    assert_eq!(rig.state(id), MessageState::Sent);
}

fn location_sms(rig: &mut Rig, text: &str) -> Id {
    match rig.ask_as(
        Program::Location,
        PhoneRequest::SendSms {
            number: NUMBER.into(),
            text: text.into(),
        },
    ) {
        Some(PhoneReply::Queued(id)) => id,
        other => panic!("{other:?}"),
    }
}

fn cancel(rig: &mut Rig) -> u32 {
    match rig.ask_as(Program::Location, PhoneRequest::CancelQueued) {
        Some(PhoneReply::Cancelled { in_flight }) => in_flight,
        other => panic!("{other:?}"),
    }
}

#[test]
fn cancelling_stops_all_but_what_is_on_its_way() {
    let mut rig = Rig::ready();
    assert_eq!(cancel(&mut rig), 0);
    let first = location_sms(&mut rig, "1");
    rig.raw("\r\n> ");
    rig.written.clear();
    let own = rig.send("mine");
    let queued = [location_sms(&mut rig, "2"), location_sms(&mut rig, "3")];
    assert_eq!(cancel(&mut rig), 1);
    for id in queued {
        assert_eq!(rig.state(id), MessageState::Failed);
    }
    rig.say("+CMGS: 1|OK");
    assert_eq!(rig.state(first), MessageState::Sent, "it did escape");
    let pdu = rig.take_part(2);
    assert!(
        pdu.ends_with("04EDB4BB0C"),
        "the person's own message: {pdu}"
    );
    assert_eq!(rig.state(own), MessageState::Sent);
    rig.wait(SECOND);
    assert!(!rig.written.contains("CMGS"));
}

#[test]
fn a_message_cancelled_before_its_prompt_never_leaves() {
    let mut rig = Rig::ready();
    let id = location_sms(&mut rig, "1");
    rig.expect("AT+CMGS=15");
    assert_eq!(cancel(&mut rig), 0);
    rig.raw("\r\n> ");
    assert_eq!(rig.written, "\u{1B}");
    rig.written.clear();
    rig.say("OK");
    assert_eq!(rig.state(id), MessageState::Failed);
    rig.wait(SECOND);
    assert!(!rig.written.contains("CMGS"));
}

#[test]
fn a_long_message_is_cut_short_and_counts_as_escaped() {
    let mut rig = Rig::ready();
    let id = location_sms(&mut rig, &"0123456789".repeat(40));
    rig.take_part(1);
    rig.raw("\r\n> ");
    rig.written.clear();
    assert_eq!(cancel(&mut rig), 1);
    rig.say("+CMGS: 2|OK");
    assert_eq!(rig.state(id), MessageState::Failed);
    assert!(!rig.written.contains("CMGS"));
}

#[test]
fn the_home_country_comes_from_the_sim() {
    for (imsi, country) in [("505010000000001", Some(61)), ("001010000000001", None)] {
        let mut rig = Rig::new();
        rig.link(true);
        rig.exchange(PROBE, "+CSQ: 25,0|OK");
        rig.wait(SECOND / 5);
        rig.exchange("ATE0", "OK");
        rig.exchange("AT+CMEE=1", "OK");
        rig.exchange("AT+CPIN?", "+CPIN: READY|OK");
        rig.store.fault = Some(Fault::Unavailable);
        rig.exchange("AT+CIMI", &format!("{imsi}|OK"));
        assert_eq!(rig.store.country, None);
        rig.store.fault = None;
        rig.wait(5 * SECOND);
        assert_eq!(rig.store.country, country, "{imsi}");
    }
}
