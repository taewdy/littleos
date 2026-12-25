//! Defects found by an independent review of TEL-001 and MSG-001, each shown by
//! the behaviour that is wanted.
mod common;
use common::*;
use littleos_proto::*;

fn dial000(r: &mut Rig) {
    r.ask(PhoneRequest::Dial {
        number: "000".into(),
    });
}

// Expiry of the outbox head while its CMGS is in flight, second message queued later.
#[test]
fn a_never_sent_message_is_not_shown_as_sent() {
    let mut r = Rig::ready();
    let a = r.send("first");
    r.raw("\r\n> ");
    r.written.clear();
    r.say("+CREG: 2");
    r.wait(10 * SECOND);
    let b = r.send("second");
    r.wait(21 * SECOND);
    r.say("+CMGS: 7|OK");
    r.say("+CREG: 1");
    r.say("+CSQ: 20,0|OK");
    r.raw(&format!("\r\n{}\r\n", cds(7, 0)));
    assert_eq!(r.state(a), MessageState::Delivered);
    assert_eq!(r.state(b), MessageState::Sending);
}

// Dial between AT+CMGS and its prompt.
#[test]
fn an_emergency_call_is_not_held_when_dialled_before_the_prompt() {
    let mut r = Rig::ready();
    r.send("hello");
    r.written.clear();
    dial000(&mut r);
    r.wait(SECOND / 10);
    r.raw("\r\n> ");
    r.written.clear();
    r.wait(6 * SECOND);
    let early = r.written.clone();
    // Sent without another probe, which is better still.
    assert!(early.contains("ATD000;"));
}

// Off-by-one acknowledgement after a restart of the AT session.
#[test]
fn nothing_is_acknowledged_before_it_is_stored_after_a_timeout() {
    let mut r = Rig::ready();
    r.send("out");
    r.raw("\r\n> ");
    r.written.clear();
    r.raw(&format!("\r\n{}\r\n", cmt("A")));
    r.wait(60 * SECOND);
    r.exchange("\u{1B}AT+CSQ", "+CSQ: 25,0|OK");
    r.wait(SECOND / 5);
    r.exchange("ATE0", "OK");
    r.exchange("AT+CMEE=1", "OK");
    r.exchange("AT+CPIN?", "+CPIN: READY|OK");
    r.exchange("AT+CIMI", "001010000000001|OK");
    r.exchange("AT+CMGF=0", "OK");
    r.exchange("AT+CSMS=1", "+CSMS: 1,1,0|OK");
    r.exchange("AT+CNMI=2,2,0,1,0", "OK");
    // Routing is on again, so the modem delivers A again.
    r.raw(&format!("\r\n{}\r\n", cmt("A")));
    r.exchange("AT+CLIP=1", "OK");
    r.exchange("AT+CCWA=1", "OK");
    r.exchange("AT+CREG=1", "OK");
    r.exchange("AT+CREG?", "+CREG: 1,1|OK");
    r.exchange("AT+CLCC", "OK");
    r.store.fault = Some(Fault::Full);
    r.expect("AT+CNMA=1");
    // The modem takes that for A and delivers B, which cannot be stored.
    r.raw(&format!("\r\nOK\r\n\r\n{}\r\n", cmt("B")));
    assert!(!r.written.contains("AT+CNMA=1"));
}

// AT+CHUP refused.
#[test]
fn a_call_that_was_not_released_is_noticed() {
    let mut r = Rig::ready();
    dial000(&mut r);
    r.exchange("ATD000;", "OK");
    r.wait(SECOND / 2);
    r.exchange("AT+CLCC", "+CLCC: 1,0,0,0,0,\"000\",129|OK");
    r.ask(PhoneRequest::HangUp);
    r.exchange("AT+CHUP", "ERROR");
    let mut lists = 0;
    for _ in 0..120 {
        r.wait(SECOND);
        let w = std::mem::take(&mut r.written);
        if w.contains("CLCC") {
            lists += 1;
            r.say("+CLCC: 1,0,0,0,0,\"000\",129|OK");
        } else if w.contains("CSQ") {
            r.say("+CSQ: 20,0|OK");
        } else if w.contains("CREG?") {
            r.say("+CREG: 1,1|OK");
        } else if !w.is_empty() {
            r.say("OK");
        }
    }
    assert!(lists > 0);
}

fn active() -> Rig {
    let mut r = Rig::ready();
    r.say("RING|+CLIP: \"+61491570156\",145");
    r.ask(PhoneRequest::Answer);
    r.exchange("ATA", "OK");
    r
}

// Hang up while an SMS is in flight.
#[test]
fn hanging_up_does_not_wait_for_an_sms() {
    let mut r = active();
    r.send("hello");
    r.raw("\r\n> ");
    r.written.clear();
    r.ask(PhoneRequest::HangUp);
    let mut waited = 0;
    while !r.written.contains("AT+CHUP") && waited < 100 {
        r.wait(SECOND);
        waited += 1;
        if r.written.contains("AT+CSQ") {
            r.written.clear();
            r.say("+CSQ: 25,0|OK");
        }
    }
    assert!(waited <= 6);
}

// Answer while an SMS is in flight.
#[test]
fn answering_does_not_wait_for_an_sms() {
    let mut r = Rig::ready();
    r.send("hello");
    r.raw("\r\n> ");
    r.written.clear();
    r.say("RING|+CLIP: \"+61491570156\",145");
    r.ask(PhoneRequest::Answer);
    let mut waited = 0;
    while !r.written.contains("ATA") && waited < 100 {
        r.wait(SECOND);
        waited += 1;
        if r.written.contains("AT+CSQ") {
            r.written.clear();
            r.say("+CSQ: 25,0|OK");
        }
    }
    assert!(waited <= 6);
}

// Dial against a modem that stays busy with the SMS and answers nothing.
#[test]
fn dial_with_a_modem_busy_for_forty_seconds() {
    let mut r = Rig::ready();
    r.send("hello");
    r.raw("\r\n> ");
    r.written.clear();
    dial000(&mut r);
    r.wait(40 * SECOND);
    assert!(r.written.contains("ATD000"));
}

// The adopted outgoing call without a number, as CLCC allows.
#[test]
fn adopted_call_record_is_valid() {
    let mut r = Rig::new();
    r.link(true);
    r.exchange("\u{1B}AT+CSQ", "+CSQ: 25,0|OK");
    r.wait(SECOND / 5);
    r.start_steps();
    r.exchange("AT+CLCC", "+CLCC: 1,0,0,0,0|OK");
    r.say("NO CARRIER");
    assert_eq!(r.store.calls.len(), 1);
    assert_eq!(r.store.calls[0].kind, CallKind::Outgoing);
    assert!(r.store.calls.iter().all(|c| check::call(c).is_ok()));
}

// Two genuinely separate, identical messages in the same second.
#[test]
fn identical_messages_in_one_second() {
    let mut r = Rig::ready();
    for _ in 0..2 {
        r.raw(&format!("\r\n{}\r\n", cmt("ok")));
        r.exchange("AT+CNMA=1", "OK");
    }
    assert_eq!(r.texts().len(), 2);
}
