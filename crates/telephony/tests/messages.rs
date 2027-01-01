//! MSG-001: sending, receiving, reports and recovery against a scripted modem.
mod common;
use common::*;
use littleos_abi::manifest::Program;
use littleos_proto::*;
use littleos_telephony::{gsm7, pdu};

/// A text of `count` parts that is easy to tell apart.
fn long(count: usize) -> String {
    let all: String = (0..)
        .flat_map(|i| format!("{i:04} ").chars().collect::<Vec<_>>())
        .take(153 * count - 10)
        .collect();
    assert_eq!(
        pdu::submit(NUMBER, &all[..all.len().min(600)], 0)
            .unwrap()
            .len(),
        count.min(4)
    );
    all
}

fn unread(rig: &Rig) {
    assert!(
        rig.store
            .messages
            .iter()
            .all(|m| m.state == MessageState::ReceivedUnread)
    );
}

#[test]
fn a_message_is_stored_before_it_is_sent_and_then_confirmed() {
    let mut rig = Rig::ready();
    rig.store.fault = Some(Fault::Storage);
    let request = PhoneRequest::SendSms {
        number: NUMBER.into(),
        text: "hi".into(),
    };
    assert_eq!(rig.ask(request), PhoneReply::Fault(Fault::Storage));
    rig.silent();
    rig.store.fault = None;
    let id = rig.send("안녕 😀");
    assert_eq!(rig.state(id), MessageState::Sending);
    let pdu = rig.take_part(9);
    assert_eq!(pdu, pdu::submit(NUMBER, "안녕 😀", 0).unwrap()[0].hex);
    assert_eq!(rig.state(id), MessageState::Sent);
    rig.say(&cds(9, 0x30));
    rig.exchange("AT+CNMA=1", "OK");
    assert_eq!(rig.state(id), MessageState::Sent, "still trying");
    rig.say(&cds(9, 0));
    rig.exchange("AT+CNMA=1", "OK");
    assert_eq!(rig.state(id), MessageState::Delivered);
}

#[test]
fn invalid_messages_are_refused() {
    let mut rig = Rig::ready();
    for (number, text) in [
        ("LittleBank", "x".into()),
        ("", "x".into()),
        ("12\r3", "x".into()),
        (NUMBER, String::new()),
        (NUMBER, "x".repeat(601)),
    ] {
        let request = PhoneRequest::SendSms {
            number: number.into(),
            text,
        };
        assert_eq!(rig.ask(request), PhoneReply::Fault(Fault::Invalid));
    }
    assert!(rig.store.messages.is_empty());
}

#[test]
fn delivered_only_when_every_part_is_in_every_order() {
    for order in [
        [0, 1, 2],
        [0, 2, 1],
        [1, 0, 2],
        [1, 2, 0],
        [2, 0, 1],
        [2, 1, 0],
    ] {
        // Each report may also come before the later parts have gone out.
        for early in 0..=2 {
            let mut rig = Rig::ready();
            let id = rig.send(&long(3));
            let mut reported = vec![];
            for part in 0..3u8 {
                rig.take_part(250u8.wrapping_add(part * 3));
                if !reported.is_empty() && rig.written.starts_with("AT+CNMA") {
                    rig.exchange("AT+CNMA=1", "OK");
                }
                if part + 1 == early {
                    rig.say(&cds(250u8.wrapping_add(part * 3), 0));
                    // The next part is already under way.
                    reported.push(part);
                }
            }
            assert_eq!(rig.state(id), MessageState::Sent);
            for part in order {
                if reported.contains(&part) {
                    continue;
                }
                assert_eq!(rig.state(id), MessageState::Sent);
                rig.say(&cds(250u8.wrapping_add(part * 3), 0));
                rig.exchange("AT+CNMA=1", "OK");
                reported.push(part);
            }
            assert_eq!(rig.state(id), MessageState::Delivered);
        }
    }
}

#[test]
fn a_failed_report_shows_and_strange_reports_do_nothing() {
    let mut rig = Rig::ready();
    let id = rig.send("x");
    rig.take_part(9);
    rig.say(&cds(8, 0));
    rig.exchange("AT+CNMA=1", "OK");
    let elsewhere = cds(9, 0).replace("911694510751F6", "911694510751F7");
    rig.say(&elsewhere);
    rig.exchange("AT+CNMA=1", "OK");
    assert_eq!(rig.state(id), MessageState::Sent);
    rig.say(&cds(9, 0x46));
    rig.exchange("AT+CNMA=1", "OK");
    assert_eq!(rig.state(id), MessageState::Failed);
}

#[test]
fn a_reused_reference_belongs_to_the_newest_message() {
    let mut rig = Rig::ready();
    let old = rig.send("old");
    rig.take_part(9);
    let new = rig.send("new");
    rig.take_part(9);
    rig.say(&cds(9, 0));
    assert_eq!(
        (rig.state(old), rig.state(new)),
        (MessageState::Sent, MessageState::Delivered)
    );
}

#[test]
fn a_report_is_acknowledged_only_once_its_effect_is_stored() {
    let mut rig = Rig::ready();
    let id = rig.send("x");
    rig.take_part(9);
    rig.store.fault = Some(Fault::Storage);
    rig.say(&cds(9, 0));
    rig.silent();
    rig.store.fault = None;
    rig.say(&cds(9, 0));
    rig.exchange("AT+CNMA=1", "OK");
    assert_eq!(rig.state(id), MessageState::Delivered);
}

#[test]
fn every_way_a_send_can_fail() {
    // Before and after the prompt, by refusal, silence and disconnection.
    for after_prompt in [false, true] {
        for how in ["+CMS ERROR: 38", "ERROR", "silence", "disconnect"] {
            let mut rig = Rig::ready();
            let id = rig.send(&long(2));
            if after_prompt {
                rig.raw("\r\n> ");
            }
            rig.written.clear();
            match how {
                "silence" => {
                    rig.wait(60 * SECOND);
                    assert!(rig.written.starts_with("\u{1B}AT+CSQ\r"));
                }
                "disconnect" => {
                    rig.link(false);
                    if !after_prompt {
                        // The modem has none of it, so it can still go out.
                        assert_eq!(rig.state(id), MessageState::Sending);
                        rig.link(true);
                        rig.start_until_sms();
                        rig.take_part(1);
                        rig.take_part(2);
                        assert_eq!(rig.state(id), MessageState::Sent);
                        continue;
                    }
                }
                refusal => {
                    rig.say(refusal);
                    rig.silent();
                }
            }
            assert_eq!(rig.state(id), MessageState::Failed, "{how}");
            assert!(!rig.written.contains("CMGS"), "never sent again by itself");
        }
    }
}

#[test]
fn a_late_ok_does_not_count_as_sent() {
    let mut rig = Rig::ready();
    let id = rig.send("x");
    rig.raw("\r\n> ");
    rig.say("OK");
    assert_eq!(rig.state(id), MessageState::Sending);
    rig.say("+CMGS: 4|OK");
    assert_eq!(rig.state(id), MessageState::Sent);
}

#[test]
fn a_message_waits_a_while_for_the_network() {
    let mut rig = Rig::ready();
    rig.say("+CREG: 2");
    rig.exchange("AT+CSQ", "+CSQ: 99,99|OK");
    let id = rig.send("x");
    rig.wait(9 * SECOND);
    rig.say("+CREG: 5");
    rig.take_part(1);
    assert_eq!(rig.state(id), MessageState::Sent);

    let mut rig = Rig::new();
    let id = rig.send("x");
    rig.wait(29 * SECOND);
    assert_eq!(rig.state(id), MessageState::Sending);
    rig.wait(SECOND);
    assert_eq!(rig.state(id), MessageState::Failed);
}

#[test]
fn messages_wait_while_a_call_is_set_up() {
    let mut rig = Rig::ready();
    rig.say("RING");
    rig.send("x");
    rig.silent();
    rig.say("NO CARRIER");
    rig.take_part(1);
}

#[test]
fn retry_sends_the_same_message_again() {
    let mut rig = Rig::ready();
    let id = rig.send("x");
    rig.exchange("AT+CMGS=15", "+CMS ERROR: 500");
    assert_eq!(
        rig.ask(PhoneRequest::RetrySms { id }),
        PhoneReply::Queued(id)
    );
    assert_eq!(
        rig.ask(PhoneRequest::RetrySms { id }),
        PhoneReply::Fault(Fault::WrongState)
    );
    assert_eq!(
        rig.take_part(1),
        pdu::submit(NUMBER, "x", id as u8).unwrap()[0].hex
    );
    assert_eq!(rig.state(id), MessageState::Sent);
    assert_eq!(
        rig.ask(PhoneRequest::RetrySms { id }),
        PhoneReply::Fault(Fault::WrongState)
    );
    assert_eq!(
        rig.ask(PhoneRequest::RetrySms { id: 99 }),
        PhoneReply::Fault(Fault::NotFound)
    );
    rig.silent();
}

fn message(id: Id, state: MessageState) -> Message {
    Message {
        id,
        number: NUMBER.into(),
        text: format!("text {id}"),
        time: WALL,
        state,
    }
}

#[test]
fn a_retry_hidden_by_other_messages_never_sends_the_wrong_one() {
    let mut rig = Rig::ready();
    // Messages in `Sending` that this service does not know, older than ours.
    rig.store.messages = (1..=16)
        .map(|id| message(id, MessageState::Sending))
        .collect();
    rig.store.messages.push(message(17, MessageState::Failed));
    assert_eq!(
        rig.ask(PhoneRequest::RetrySms { id: 17 }),
        PhoneReply::Fault(Fault::Full)
    );
    assert_eq!(rig.state(17), MessageState::Failed);
    rig.silent();
}

#[test]
fn after_a_restart_interrupted_messages_are_failed_not_resent() {
    for count in [1, 16, 17, 40] {
        let store = Store {
            messages: (1..=count)
                .map(|id| message(id, MessageState::Sending))
                .collect(),
            last_id: count,
            ..Store::default()
        };
        let mut rig = Rig::ready_with(store);
        rig.silent();
        assert!((1..=count).all(|id| rig.state(id) == MessageState::Failed));
        assert_eq!(
            rig.ask(PhoneRequest::RetrySms { id: count }),
            PhoneReply::Queued(count)
        );
        rig.take_part(1);
    }
}

#[test]
fn a_finished_message_that_reappears_as_sending_is_failed() {
    let mut rig = Rig::ready();
    let running = rig.send("x");
    rig.store.messages.push(message(99, MessageState::Sending));
    rig.phone.data_recovered(rig.now());
    rig.run();
    assert_eq!(rig.state(99), MessageState::Failed);
    rig.take_part(1);
    assert_eq!(rig.state(running), MessageState::Sent);
}

#[test]
fn recovery_waits_for_the_data_service() {
    let store = Store {
        messages: (1..=20)
            .map(|id| message(id, MessageState::Sending))
            .collect(),
        last_id: 20,
        fault: Some(Fault::Unavailable),
        ..Store::default()
    };
    let mut rig = Rig::with_store(store);
    rig.wait(7 * SECOND);
    rig.store.fault = None;
    // A new message in the meantime is not mistaken for an interrupted one.
    let new = rig.send("new");
    rig.wait(6 * SECOND);
    assert!((1..=20).all(|id| rig.state(id) == MessageState::Failed));
    assert_eq!(rig.state(new), MessageState::Sending);
}

#[test]
fn a_message_stored_although_the_answer_was_lost_is_failed() {
    let mut rig = Rig::ready();
    rig.store.lose_answers = true;
    let request = PhoneRequest::SendSms {
        number: NUMBER.into(),
        text: "x".into(),
    };
    assert_eq!(rig.ask(request), PhoneReply::Fault(Fault::Unavailable));
    rig.store.lose_answers = false;
    rig.silent();
    rig.wait(6 * SECOND);
    assert_eq!(rig.state(1), MessageState::Failed);
}

#[test]
fn a_state_that_could_not_be_stored_is_stored_later() {
    let mut rig = Rig::ready();
    let id = rig.send("x");
    rig.store.fault = Some(Fault::Storage);
    rig.take_part(3);
    rig.wait(6 * SECOND);
    assert_eq!(rig.state(id), MessageState::Sending);
    rig.store.fault = None;
    rig.wait(5 * SECOND);
    assert_eq!(rig.state(id), MessageState::Sent);
}

#[test]
fn the_outbox_is_bounded() {
    let mut rig = Rig::new();
    for _ in 0..16 {
        rig.send("x");
    }
    let request = PhoneRequest::SendSms {
        number: NUMBER.into(),
        text: "x".into(),
    };
    assert_eq!(
        rig.ask_as(Program::Location, request),
        Some(PhoneReply::Fault(Fault::Full))
    );
}

// Receiving

#[test]
fn acknowledged_only_when_durable() {
    let mut rig = Rig::ready();
    rig.say(&cmt("Hello"));
    rig.expect("AT+CNMA=1");
    assert_eq!(
        rig.store.messages,
        [Message {
            id: 1,
            number: NUMBER.into(),
            text: "Hello".into(),
            time: WALL,
            state: MessageState::ReceivedUnread
        }]
    );

    for fault in [Fault::Storage, Fault::Unavailable, Fault::Full] {
        let mut rig = Rig::ready();
        rig.store.fault = Some(fault);
        rig.say(&cmt("Hello"));
        rig.wait(9 * SECOND);
        rig.silent();
        assert!(rig.store.messages.is_empty());
        rig.store.fault = None;
        // It is tried again after 7 and 12 s.
        rig.wait(SECOND);
        rig.exchange("AT+CSQ", "+CSQ: 25,0|OK");
        rig.silent();
        rig.wait(2 * SECOND);
        assert_eq!(rig.texts(), ["Hello"]);
        // The modem had given up, which it says. It is told at once to deliver.
        rig.exchange("AT+CNMA=1", "+CMS ERROR: 340");
        rig.exchange("AT+CNMI=2,2,0,1,0", "OK");
        rig.say(&cmt("Hello"));
        rig.exchange("AT+CNMA=1", "OK");
        assert_eq!(rig.texts(), ["Hello"]);
    }
}

#[test]
fn a_message_delivered_twice_is_stored_once() {
    let mut rig = Rig::ready();
    rig.say(&cmt("Hello"));
    rig.expect("AT+CNMA=1");
    // The modem went away before it saw the acknowledgement.
    rig.link(false);
    rig.link(true);
    rig.start();
    rig.say(&cmt("Hello"));
    rig.exchange("AT+CNMA=1", "OK");
    assert_eq!(rig.texts(), ["Hello"]);
}

#[test]
fn one_acknowledgement_settles_a_message_that_crossed_it() {
    let mut rig = Rig::ready();
    rig.say(&cmt("Hello"));
    rig.expect("AT+CNMA=1");
    // Delivered again before the modem saw that.
    rig.say(&cmt("Hello"));
    rig.store.fault = Some(Fault::Full);
    rig.say("OK");
    rig.say(&cmt("Next"));
    assert!(!rig.written.contains("CNMA"), "Next is not stored");
}

#[test]
fn an_old_delivery_is_not_acknowledged_in_place_of_a_new_one() {
    let mut rig = Rig::ready();
    rig.data_time = 20 * SECOND;
    rig.say(&cmt("Hello"));
    // The modem gave up waiting and delivers another one.
    rig.say(&cmt("Next"));
    rig.time += 20 * SECOND;
    rig.data_works();
    rig.run();
    assert_eq!(rig.texts(), ["Hello"]);
    assert!(!rig.written.contains("CNMA"), "Next is not stored");
}

#[test]
fn an_undecodable_message_is_refused_and_the_next_one_works() {
    for bad in [
        "+CMT: ,20|0004",
        "+CMT: ,x|00",
        "+CMT: ,20|xyz",
        "+CMT|0004",
        "+CMT: ,20|RING",
        "+CMT: ,2|0001FF",
    ] {
        let mut rig = Rig::ready();
        rig.say(bad);
        rig.exchange("AT+CNMA=2", "OK");
        rig.say(&cmt("Hello"));
        rig.expect("AT+CNMA=1");
        assert_eq!(rig.texts(), ["Hello"], "{bad}");
    }
}

#[test]
fn a_binary_message_is_shown_as_unsupported() {
    let mut rig = Rig::ready();
    rig.say("+CMT: ,20\r\n00040B911694510751F600046221524150004401FF");
    rig.exchange("AT+CNMA=1", "OK");
    assert_eq!(rig.texts(), ["[Unsupported message]"]);
}

#[test]
fn strange_senders_are_stored() {
    let named = |name: &str| {
        let septets = gsm7::encode(name).unwrap();
        let packed = gsm7::pack(&septets, 0);
        let hex: String = packed.iter().map(|b| format!("{b:02X}")).collect();
        format!("{:02X}D0{hex}", (septets.len() * 7).div_ceil(4))
    };
    for (address, sender) in [
        ("0081".into(), ""),
        (named("LittleBank"), "LittleBank"),
        (named("a\nb"), "a b"),
        (
            "1491214365870921436587092143".into(),
            "+1234567890123456789",
        ),
    ] {
        let mut rig = Rig::ready();
        let pdu = format!("04{address}0000622152415000440161");
        rig.say(&format!("+CMT: ,{}\r\n00{pdu}", pdu.len() / 2));
        rig.exchange("AT+CNMA=1", "OK");
        assert_eq!(rig.store.messages[0].number, sender);
    }
}

fn deliver_all<'a>(rig: &mut Rig, parts: impl IntoIterator<Item = &'a String>) {
    for part in parts {
        rig.say(part);
        rig.exchange("AT+CNMA=1", "OK");
        unread(rig);
    }
}

#[test]
fn parts_in_every_order_make_one_message() {
    let text = format!("{}€{{한 not gsm}}", long(3));
    let korean: String = "안녕하세요 😀 ".chars().cycle().take(200).collect();
    for text in [&long(4)[..600], &korean, &text[..300]] {
        let all = parts(text, 42);
        let n = all.len();
        let mut order: Vec<usize> = (0..n).collect();
        // Heap's algorithm.
        let mut c = vec![0; n];
        let check = |order: &[usize]| {
            let mut rig = Rig::ready();
            for (seen, i) in order.iter().enumerate() {
                deliver_all(&mut rig, [&all[*i]]);
                assert_eq!(rig.store.messages.len(), 1);
                assert_eq!(rig.texts()[0].contains('…'), seen + 1 < n);
                // Again, as if the acknowledgement had been lost.
                deliver_all(&mut rig, [&all[*i]]);
            }
            assert_eq!(rig.texts(), [text]);
        };
        check(&order);
        let mut i = 0;
        while i < n {
            if c[i] < i {
                order.swap(if i % 2 == 0 { 0 } else { c[i] }, i);
                check(&order);
                c[i] += 1;
                i = 0;
            } else {
                c[i] = 0;
                i += 1;
            }
        }
    }
}

#[test]
fn a_missing_part_shows_what_arrived_and_is_given_up_in_the_end() {
    let text = long(3);
    let all = parts(&text, 42);
    let mut rig = Rig::ready();
    deliver_all(&mut rig, [&all[0], &all[2]]);
    let shown = format!("{}…{}", &text[..153], &text[306..]);
    assert_eq!(rig.texts(), [shown.as_str()]);
    rig.link(false);
    rig.wait(24 * 3600 * SECOND);
    assert_eq!(rig.texts(), [shown.as_str()]);
    rig.link(true);
    rig.start();
    deliver_all(&mut rig, [&all[1]]);
    assert_eq!(
        rig.texts()[1],
        format!("…{}…", &text[153..306]).as_str(),
        "nothing is lost"
    );
}

#[test]
fn a_restart_between_parts_loses_no_text() {
    let text = long(3);
    let all = parts(&text, 42);
    let mut rig = Rig::ready();
    deliver_all(&mut rig, [&all[0]]);
    let mut rig = Rig::ready_with(rig.store);
    deliver_all(&mut rig, [&all[1], &all[2]]);
    assert_eq!(
        rig.texts(),
        [format!("{}…", &text[..153]), format!("…{}", &text[153..])]
    );
}

#[test]
fn text_over_one_record_is_split_and_the_last_part_waits_for_all() {
    let text = long(9);
    // Built from raw PDUs, since we never send this much ourselves.
    let all: Vec<String> = (0..9)
        .map(|i| {
            let start = 153 * i;
            let piece = &text[start..(start + 153).min(text.len())];
            // Pad to two parts to get a header, then set total and number.
            let filler = "x".repeat(161 - piece.len());
            let one = parts(&format!("{piece}{filler}"), 42)[0].clone();
            one.replacen("0500032A0201", &format!("0500032A09{:02X}", i + 1), 1)
        })
        .collect();
    let mut rig = Rig::ready();
    let order = [8, 0, 3, 1, 7, 2, 6, 5];
    deliver_all(&mut rig, order.iter().map(|i| &all[*i]));
    rig.store.fault = Some(Fault::Storage);
    rig.say(&all[4]);
    rig.silent();
    rig.store.fault = None;
    rig.say(&all[4]);
    rig.wait(SECOND);
    rig.exchange("AT+CNMA=1", "OK");
    let joined = rig.texts().concat();
    assert!(joined.starts_with(&text), "every part in its place");
    assert!(
        rig.store
            .messages
            .iter()
            .all(|m| m.text.chars().count() <= 600)
    );
    assert_eq!(rig.store.messages.len(), 3);
}

#[test]
fn more_parts_than_can_be_joined_are_stored_one_by_one() {
    let mut rig = Rig::ready();
    let part = parts(&"x".repeat(200), 42)[0].replacen("0500032A0201", "0500032AFF07", 1);
    deliver_all(&mut rig, [&part]);
    assert!(rig.texts()[0].starts_with("(7/255) xxx"));
}

#[test]
fn a_deleted_partial_message_is_stored_again() {
    let text = long(2);
    let all = parts(&text, 42);
    let mut rig = Rig::ready();
    deliver_all(&mut rig, [&all[0]]);
    rig.store.messages.clear();
    deliver_all(&mut rig, [&all[1]]);
    assert_eq!(rig.texts(), [text.as_str()]);
}

#[test]
fn a_reused_reference_starts_a_new_message() {
    let (first, second) = (long(2), long(2).replace('0', "z"));
    let mut rig = Rig::ready();
    deliver_all(&mut rig, [&parts(&first, 42)[0]]);
    deliver_all(&mut rig, &parts(&second, 42));
    assert_eq!(rig.texts()[1], second.as_str());
}

#[test]
fn many_unfinished_messages_are_bounded_and_kept_in_storage() {
    let mut rig = Rig::ready();
    for reference in 0..50 {
        deliver_all(&mut rig, [&parts(&long(2), reference)[0]]);
    }
    assert_eq!(rig.store.messages.len(), 50);
    deliver_all(&mut rig, [&parts(&long(2), 49)[1]]);
    assert_eq!(rig.texts()[49], long(2).as_str());
}

#[test]
fn a_character_split_between_parts_by_the_sender_is_joined() {
    let mut rig = Rig::ready();
    // UCS-2, one unit per part: D83D then DE00.
    for (part, unit) in [("02", "DE00"), ("01", "D83D")] {
        let pdu = format!("440B911694510751F600086221524150004408050003AA02{part}{unit}");
        rig.say(&format!("+CMT: ,{}\r\n00{pdu}", pdu.len() / 2));
        rig.exchange("AT+CNMA=1", "OK");
    }
    assert_eq!(rig.texts(), ["😀"]);
}

#[test]
fn a_time_in_the_future_is_not_believed() {
    let mut rig = Rig::ready();
    rig.say(&cmt("x").replace("62215241500044", "82215241500044"));
    assert_eq!(rig.store.messages[0].time, WALL);
    rig.say(&cmt("y").replace("62215241500044", "FFFFFFFFFFFFFF"));
    assert_eq!(rig.store.messages[1].time, WALL);
}

#[test]
fn the_location_service_learns_what_became_of_its_own_messages_only() {
    let mut rig = Rig::ready();
    let own = rig.send("mine");
    let request = PhoneRequest::SendSms {
        number: "+61491570156".into(),
        text: "here".into(),
    };
    let Some(PhoneReply::Queued(id)) = rig.ask_as(Program::Location, request) else {
        panic!()
    };
    let ask = |rig: &mut Rig, id| {
        let request = PhoneRequest::SendOutcome { id };
        rig.ask_as(Program::Location, request).unwrap()
    };
    let is = |state| PhoneReply::Outcome { state };
    let unknown = PhoneReply::Fault(Fault::NotFound);
    assert_eq!(ask(&mut rig, id), is(MessageState::Sending));
    for other in [own, 0, id + 1, Id::MAX] {
        assert_eq!(ask(&mut rig, other), unknown);
    }
    rig.take_part(1);
    assert_eq!(rig.told_location(), 0, "not about others");
    rig.take_part(2);
    assert_ne!(rig.told_location(), 0);
    assert_eq!(ask(&mut rig, id), is(MessageState::Sent));
    assert_eq!(ask(&mut rig, own), unknown);
    let request = PhoneRequest::SendOutcome { id };
    let denied = Some(PhoneReply::Fault(Fault::Denied));
    assert_eq!(rig.ask_as(Program::Ui, request), denied);
}
