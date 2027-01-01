//! Whole tasks, done through input events only, against stand-in services.
//! Each is done by keypad alone and by touch alone. Simulation only.
mod phone;

use littleos_abi::{InputEvent, notify};
use littleos_proto::*;
use littleos_ui::keys::*;
use littleos_ui::{Reply, Request, Unreachable};
use phone::*;

fn lived_in() -> Phone {
    Phone::new(Services::lived_in())
}

fn empty() -> Phone {
    Phone::new(Services::empty())
}

fn dials(p: &Phone) -> Vec<String> {
    let dial = |r: &Request| match r {
        Request::Phone(PhoneRequest::Dial { number }) => Some(number.clone()),
        _ => None,
    };
    p.services.log.iter().filter_map(dial).collect()
}

fn texts(p: &Phone) -> Vec<(String, String)> {
    let sms = |r: &Request| match r {
        Request::Phone(PhoneRequest::SendSms { number, text }) => {
            Some((number.clone(), text.clone()))
        }
        _ => None,
    };
    p.services.log.iter().filter_map(sms).collect()
}

fn incoming(number: &str) -> CallState {
    CallState::Incoming {
        number: number.into(),
    }
}

fn ring(p: &mut Phone, number: &str) {
    p.services.set_call(incoming(number));
    p.wait(SECOND);
}

fn tap_digits(p: &mut Phone, digits: &str) {
    for d in digits.chars() {
        p.tap(d.encode_utf8(&mut [0; 4]));
    }
}

const REGISTRATIONS: [Registration; 6] = [
    Registration::NoModem,
    Registration::NoSim,
    Registration::Searching,
    Registration::Denied,
    Registration::Home,
    Registration::Roaming,
];

// Home

#[test]
fn home_shows_time_date_and_counts() {
    let p = lived_in();
    p.on("home");
    for text in [
        "09:41",
        "Friday, 25 December",
        "1 missed",
        "2 unread",
        "Phone",
        "Messages",
        "Contacts",
        "Settings",
    ] {
        p.sees(text);
    }
    let quiet = empty();
    assert!(!quiet.shows("missed") && !quiet.shows("unread"));
}

#[test]
fn the_clock_moves_with_the_minute() {
    let mut p = lived_in();
    p.wait(30 * SECOND);
    p.key(DOWN);
    p.wait(28 * SECOND);
    p.drawn();
    p.sees("09:41");
    p.wait(2 * SECOND);
    p.sees("09:42");
    let dirty = p.drawn();
    let area: i64 = dirty.iter().map(|r| r.area()).sum();
    assert!(
        area < (WIDTH * HEIGHT / 4) as i64,
        "only the clock changes: {dirty:?}"
    );
}

// Calls

#[test]
fn call_by_keypad_shows_every_state() {
    let mut p = lived_in();
    p.type_keys(MINA);
    p.on("dialler");
    p.sees("Mina Park");
    p.key(CALL);
    assert_eq!(dials(&p), [MINA]);
    p.on("dialing");
    p.sees("Calling…");
    p.services.set_call(CallState::Ringing {
        number: MINA.into(),
    });
    p.wait(SECOND);
    p.on("ringing");
    let since = p.now;
    p.services.set_call(CallState::Active {
        number: MINA.into(),
        since,
    });
    p.wait(65 * SECOND);
    // The screen has gone dark by now; a key only lights it.
    p.on("off");
    p.key(DOWN);
    p.on("active");
    p.sees("1:05");
    p.type_keys("5#");
    assert_eq!(
        p.services
            .asked(|r| matches!(r, Request::Phone(PhoneRequest::Tone { .. }))),
        2
    );
    p.key(END);
    p.on("ended");
    p.sees("Call ended");
    p.wait(6 * SECOND);
    p.on("dialler");
}

#[test]
fn call_by_touch() {
    let mut p = lived_in();
    p.tap("Phone");
    p.tap("Dial a number");
    tap_digits(&mut p, "0105550");
    p.tap("erase");
    p.tap("0");
    tap_digits(&mut p, "1234");
    p.tap("Call");
    assert_eq!(dials(&p), [MINA]);
    p.wait(SECOND);
    let since = p.now;
    p.services.set_call(CallState::Active {
        number: MINA.into(),
        since,
    });
    p.wait(SECOND);
    p.tap("Keypad");
    p.tap("7");
    p.tap("Hide keypad");
    p.tap("End call");
    p.wait(SECOND);
    p.on("ended");
    p.tap("Close");
    p.on("dialler");
    assert_eq!(
        p.services
            .asked(|r| *r == Request::Phone(PhoneRequest::Tone { digit: b'7' })),
        1
    );
    assert_eq!(
        p.services
            .asked(|r| *r == Request::Phone(PhoneRequest::DismissEnded)),
        1
    );
}

/// Emergency calls depend on this: what the phone believes about the network
/// never stops a valid number from being dialled.
#[test]
fn dialling_is_never_blocked_by_network_state() {
    for registration in REGISTRATIONS {
        for bars in 0..=4 {
            for number in ["112", "000", "119", MINA] {
                let mut p = lived_in();
                p.services.network = Network { registration, bars };
                p.app.notified(notify::NETWORK_CHANGED);
                p.wait(SECOND);
                p.type_keys(number);
                p.key(CALL);
                assert_eq!(dials(&p), [number], "{registration:?} {bars}");
                p.on("dialing");

                let mut p = lived_in();
                p.services.network = Network { registration, bars };
                p.app.notified(notify::NETWORK_CHANGED);
                p.wait(SECOND);
                p.tap("Phone");
                p.tap("Dial a number");
                tap_digits(&mut p, number);
                p.tap("Call");
                assert_eq!(dials(&p), [number], "{registration:?} {bars}");
            }
        }
    }
}

#[test]
fn dialling_is_sent_even_when_the_phone_service_seemed_down() {
    let mut p = lived_in();
    p.services.down.phone = true;
    p.app.notified(notify::NETWORK_CHANGED);
    p.wait(3 * SECOND);
    p.type_keys("112");
    p.sees("Phone not ready");
    p.key(CALL);
    assert_eq!(dials(&p), ["112"]);
    p.on("call-failed");
    p.sees("The phone service isn't answering.");
    p.services.down.phone = false;
    p.wait(SECOND);
    p.focus("Call again", UP);
    p.key(SELECT);
    assert_eq!(dials(&p), ["112", "112"]);
    p.wait(SECOND);
    p.on("dialing");
}

#[test]
fn failures_are_said_plainly() {
    for (fault, text) in [
        (Fault::NoNetwork, "There's no network here."),
        (Fault::Unavailable, "The phone isn't ready yet."),
        (Fault::WrongState, "Another call is in progress."),
    ] {
        let mut p = lived_in();
        p.services.refuse = Some(fault);
        p.type_keys("112");
        p.key(CALL);
        p.on("call-failed");
        p.sees(text);
        p.wait(SECOND);
        p.key(BACK);
        p.on("dialler");
    }
    for (reason, text) in [
        (EndReason::Busy, "They're on another call"),
        (EndReason::NoAnswer, "No answer"),
        (EndReason::NetworkLost, "The connection was lost"),
        (EndReason::Failed, "The call didn't go through"),
        (EndReason::Rejected, "Call declined"),
    ] {
        let mut p = lived_in();
        p.services.set_call(CallState::Ended {
            number: MINA.into(),
            reason,
            seconds: 0,
        });
        p.wait(SECOND);
        p.on("ended");
        p.sees(text);
        p.key(SELECT);
        p.on("home");
    }
}

#[test]
fn an_empty_number_is_not_dialled() {
    let mut p = lived_in();
    p.keys(&[SELECT, SELECT, CALL]);
    p.on("dialler");
    p.sees("Enter a number to call.");
    p.keys(&[SELECT]);
    assert!(dials(&p).is_empty());
}

#[test]
fn a_held_zero_writes_plus() {
    let mut p = lived_in();
    p.keys(&[SELECT, SELECT]);
    p.hold(11, SECOND);
    p.type_keys("8210");
    p.key(CALL);
    assert_eq!(dials(&p), ["+8210"]);
    let mut p = lived_in();
    p.tap("Phone");
    p.tap("Dial a number");
    p.long_touch("0", SECOND);
    p.tap("4");
    p.tap("Call");
    assert_eq!(dials(&p), ["+4"]);
}

#[test]
fn incoming_calls_are_answered_and_declined_both_ways() {
    for (answer, by_key) in [(true, true), (true, false), (false, true), (false, false)] {
        let mut p = lived_in();
        ring(&mut p, MINA);
        p.on("incoming");
        p.sees("Mina Park");
        match (answer, by_key) {
            (true, true) => p.key(CALL),
            (true, false) => p.tap("Answer"),
            (false, true) => p.key(END),
            (false, false) => p.tap("Decline"),
        }
        p.wait(SECOND);
        p.on(if answer { "active" } else { "ended" });
    }
    let mut p = lived_in();
    ring(&mut p, MINA);
    p.key(SELECT);
    p.on("active");
}

#[test]
fn a_press_meant_for_the_screen_before_does_not_answer() {
    let mut p = lived_in();
    p.services.set_call(incoming(MINA));
    p.app.notified(notify::CALLS_CHANGED);
    p.serve();
    p.on("incoming");
    p.keys(&[SELECT, CALL]);
    p.on("incoming");
    p.wait(SECOND);
    p.key(SELECT);
    p.on("active");
}

type Journey = (&'static str, fn(&mut Phone));

/// Steps to each screen from home, by keypad.
fn journeys() -> Vec<Journey> {
    vec![
        ("home", |_| {}),
        ("phone", |p| p.key(SELECT)),
        ("dialler", |p| p.type_keys("0105")),
        ("messages", |p| p.keys(&[DOWN, SELECT])),
        ("conversation", |p| {
            p.keys(&[DOWN, SELECT, DOWN, DOWN, SELECT]);
            p.type_keys("44 444");
        }),
        ("pick-contact", |p| p.keys(&[DOWN, SELECT, SELECT])),
        ("type-number", |p| {
            p.keys(&[DOWN, SELECT, SELECT, SELECT]);
            p.type_keys("0491");
        }),
        ("contacts", |p| p.keys(&[DOWN, DOWN, SELECT, DOWN])),
        ("person", |p| p.keys(&[DOWN, DOWN, SELECT, DOWN, SELECT])),
        ("edit-contact", |p| {
            p.keys(&[DOWN, DOWN, SELECT, SELECT]);
            p.type_keys("5 5");
        }),
        ("confirm", |p| {
            p.keys(&[DOWN, DOWN, SELECT, DOWN, SELECT]);
            p.pick("Delete contact");
        }),
        ("settings", |p| p.keys(&[UP, DOWN, DOWN, DOWN, SELECT])),
        ("appearance", |p| {
            p.keys(&[DOWN, DOWN, DOWN, SELECT]);
            p.pick("Appearance");
        }),
        ("time-zone", |p| {
            p.keys(&[DOWN, DOWN, DOWN, SELECT]);
            p.pick("Time zone");
        }),
        ("location", |p| {
            p.keys(&[DOWN, DOWN, DOWN, SELECT]);
            p.pick("Location sharing");
        }),
        ("recipients", |p| {
            p.keys(&[DOWN, DOWN, DOWN, SELECT]);
            p.pick("Location sharing");
            p.key(SELECT);
        }),
        ("lock", |p| p.keys(&[END, UP])),
        ("off", |p| p.key(END)),
        ("dialing", |p| {
            p.type_keys("1");
            p.key(CALL);
            p.wait(SECOND);
        }),
        ("ringing", |p| {
            p.services
                .set_call(CallState::Ringing { number: DAD.into() });
            p.wait(SECOND);
        }),
        ("incoming", |p| ring(p, DAD)),
        ("active", |p| {
            let since = p.now;
            p.services.set_call(CallState::Active {
                number: DAD.into(),
                since,
            });
            p.wait(SECOND);
        }),
        ("ended", |p| {
            let reason = EndReason::Busy;
            p.services.set_call(CallState::Ended {
                number: DAD.into(),
                reason,
                seconds: 0,
            });
            p.wait(SECOND);
        }),
        ("ending", |p| {
            p.type_keys("1");
            p.key(CALL);
            p.wait(SECOND);
            p.services.slow_to_end = true;
            p.key(END);
            p.wait(9 * SECOND);
        }),
        ("ending", |p| {
            ring(p, MINA);
            p.wait(SECOND);
            p.services.down.phone = true;
            p.key(END);
            p.wait(9 * SECOND);
        }),
        ("not-ended", |p| {
            ring(p, MINA);
            p.wait(SECOND);
            p.services.down.phone = true;
            p.key(END);
            p.wait(62 * SECOND);
        }),
        ("call-failed", |p| {
            p.services.refuse = Some(Fault::NoNetwork);
            p.type_keys("1");
            p.key(CALL);
            p.services.refuse = None;
            p.wait(SECOND);
        }),
    ]
}

/// A call takes any screen and gives it back exactly as it was.
fn hang_ups(p: &Phone) -> usize {
    p.services
        .asked(|r| *r == Request::Phone(PhoneRequest::HangUp))
}

/// Where End call and Close are, in every state of a call.
const END_AT: (i32, i32) = (240, 740);
const ANSWER_AT: (i32, i32) = (240, 636);

/// How somebody ends a call.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Ending {
    Key,
    Touch,
    /// The finger goes down before the change and comes up after it.
    Across,
}

fn call_states() -> [CallState; 5] {
    let number = || MINA.to_string();
    [
        CallState::Dialing { number: number() },
        CallState::Ringing { number: number() },
        CallState::Active {
            number: number(),
            since: 0,
        },
        CallState::Ending { number: number() },
        CallState::Ended {
            number: number(),
            reason: EndReason::Remote,
            seconds: 3,
        },
    ]
}

/// Presses `ending` `after` the call went from one state to another.
fn end_across(from: &CallState, to: &CallState, ending: Ending, after: u64) -> Phone {
    let mut p = lived_in();
    p.type_keys("112");
    p.key(CALL);
    p.services.set_call(from.clone());
    p.wait(SECOND);
    let (x, y) = END_AT;
    if ending == Ending::Across {
        p.touch(x, y, true);
    }
    p.services.set_call(to.clone());
    p.serve();
    p.wait(after);
    match ending {
        Ending::Key => p.events(&[(1, END, 1), (0, 0, 0)]),
        Ending::Touch => {
            p.touch(x, y, true);
            p.touch(x, y, false);
        }
        Ending::Across => p.touch(x, y, false),
    }
    p
}

#[test]
fn ending_a_call_works_in_every_moment_of_every_change() {
    let states = call_states();
    let own = [(0, 1), (0, 2), (1, 2), (2, 3), (1, 3), (0, 3)];
    for after in (0..=600).step_by(5) {
        for ending in [Ending::Key, Ending::Touch, Ending::Across] {
            for (from, to) in own {
                let p = end_across(&states[from], &states[to], ending, after * MS);
                assert_eq!(
                    hang_ups(&p),
                    1,
                    "state {from} to {to}, {ending:?} after {after} ms"
                );
            }
            // Too late: that only closes the screen.
            for from in 0..4 {
                let p = end_across(&states[from], &states[4], ending, after * MS);
                assert_eq!(hang_ups(&p), 0);
                p.on("dialler");
                assert_eq!(dials(&p).len(), 1);
            }
        }
    }
}

#[test]
fn a_call_can_be_ended_from_the_first_moment() {
    for after in (0..=600).step_by(5) {
        for ending in [Ending::Key, Ending::Touch] {
            // Just dialled.
            let mut p = lived_in();
            p.type_keys("112");
            p.events(&[(1, CALL, 1), (1, CALL, 0), (0, 0, 0)]);
            p.wait(after * MS);
            match ending {
                Ending::Key => p.key(END),
                _ => p.tap_at(END_AT.0, END_AT.1),
            }
            assert_eq!(hang_ups(&p), 1, "dialled, {ending:?} after {after} ms");
            // Just answered, however slowly the service follows.
            let mut p = lived_in();
            ring(&mut p, MINA);
            p.events(&[(1, CALL, 1), (1, CALL, 0), (0, 0, 0)]);
            p.wait(after * MS);
            match ending {
                Ending::Key => p.key(END),
                _ => p.tap_at(END_AT.0, END_AT.1),
            }
            assert_eq!(hang_ups(&p), 1, "answered, {ending:?} after {after} ms");
        }
    }
}

/// The second press may come before or after the service has answered.
#[test]
fn pressing_answer_twice_only_answers() {
    for slow in [0, 100, 700] {
        for after in (0..400).step_by(5) {
            for press in [CALL, SELECT, 0] {
                let mut p = lived_in();
                ring(&mut p, MINA);
                p.silent = slow > 0;
                let twice = |p: &mut Phone| {
                    if press == 0 {
                        p.touch(ANSWER_AT.0, ANSWER_AT.1, true);
                        p.touch(ANSWER_AT.0, ANSWER_AT.1, false);
                    } else {
                        p.events(&[(1, press, 1), (1, press, 0), (0, 0, 0)]);
                    }
                };
                twice(&mut p);
                p.wait(slow * MS);
                p.silent = false;
                p.serve();
                p.wait(after * MS);
                twice(&mut p);
                p.wait(20 * MS);
                p.on("active");
                let what = format!("{press} again {after} ms after {slow} ms");
                assert_eq!(hang_ups(&p), 0, "{what}");
                assert!(!p.shows("Hide keypad"), "{what}");
            }
        }
    }
}

/// What the caller's giving up puts under the finger must not call them.
#[test]
fn answering_too_late_does_not_call_back() {
    for after in (0..400).step_by(5) {
        for press in [CALL, SELECT, 0] {
            let mut p = lived_in();
            ring(&mut p, MINA);
            p.services.set_call(CallState::Ended {
                number: MINA.into(),
                reason: EndReason::Remote,
                seconds: 0,
            });
            p.serve();
            p.wait(after * MS);
            if press == 0 {
                p.tap_at(ANSWER_AT.0, ANSWER_AT.1);
            } else {
                p.key(press);
            }
            assert!(dials(&p).is_empty(), "{press} after {after} ms");
        }
    }
}

#[test]
fn dialling_twice_does_not_hang_up_and_ending_twice_does_not_redial() {
    for after in (0..400).step_by(5) {
        for press in [CALL, SELECT, 0] {
            let mut p = lived_in();
            p.type_keys("112");
            let call = p.target("Call");
            // The lowest edge is nearest to End call.
            let at = (call.x + call.w / 2, call.bottom() - 1);
            for _ in 0..2 {
                if press == 0 {
                    p.touch(at.0, at.1, true);
                    p.touch(at.0, at.1, false);
                } else {
                    p.events(&[(1, press, 1), (1, press, 0), (0, 0, 0)]);
                }
                p.wait(after * MS);
            }
            p.on("dialing");
            assert_eq!((dials(&p).len(), hang_ups(&p)), (1, 0), "{press} {after}");
        }
        // Cancelled before the phone service even answered.
        for touch in [false, true] {
            let mut p = lived_in();
            p.type_keys("112");
            p.silent = true;
            p.key(CALL);
            for _ in 0..2 {
                if touch {
                    p.touch(END_AT.0, END_AT.1, true);
                    p.touch(END_AT.0, END_AT.1, false);
                } else {
                    p.events(&[(1, END, 1), (1, END, 0), (0, 0, 0)]);
                }
                p.wait(after * MS);
            }
            p.on("dialler");
            p.sees("112");
        }
    }
}

/// A key whose release was lost still ends the call.
#[test]
fn a_lost_release_does_not_keep_a_call_going() {
    let mut p = lived_in();
    p.events(&[(1, END, 1), (0, 0, 0)]);
    p.wait(SECOND);
    p.key(SELECT);
    p.hold(CALL, 700 * MS);
    p.on("dialler");
    p.type_keys("112");
    p.key(CALL);
    p.wait(SECOND);
    p.events(&[(1, END, 1), (0, 0, 0)]);
    assert_eq!(hang_ups(&p), 1);
}

/// The screen goes dark after 30 seconds, perhaps just before a touch.
#[test]
fn a_touch_as_the_screen_goes_dark_still_ends_the_call() {
    for (after, ends) in [(0, 1), (300, 1), (900, 1), (1500, 0)] {
        let mut p = lived_in();
        ring(&mut p, MINA);
        p.key(CALL);
        while p.app.is_screen_on() {
            p.wait(10 * MS);
        }
        p.wait(after * MS);
        p.tap_at(END_AT.0, END_AT.1);
        assert_eq!(hang_ups(&p), ends, "{after} ms after going dark");
        assert!(p.app.is_screen_on());
        p.tap_at(END_AT.0, END_AT.1);
        assert!(hang_ups(&p) >= 1);
    }
}

/// Requests are carried one at a time, so what a call needs goes first and
/// ending is never given up while something else is being carried.
#[test]
fn ending_goes_before_everything_else_that_waits() {
    let mut p = lived_in();
    p.type_keys("112");
    p.key(CALL);
    p.wait(SECOND);
    p.silent = true;
    // The program is busy with one request for as long as any may take.
    p.app.notified(notify::CONTACTS_CHANGED);
    let busy = p.app.next_request().expect("a request");
    p.app
        .notified(notify::MESSAGES_CHANGED | notify::SETTINGS_CHANGED | notify::HEALTH_CHANGED);
    p.now += 10 * MS;
    let events =
        [(1, END, 1), (0, 0, 0)].map(|(kind, code, value)| InputEvent { kind, code, value });
    p.app.advance(p.now, NOW);
    p.app.input(&events);
    for _ in 0..13 {
        p.now += SECOND;
        p.app.advance(p.now, NOW);
        p.app.input(&[]);
    }
    p.app.reply(busy.ticket, Err(Unreachable));
    // After so long it might meet another call, so that is looked at first.
    let next = p.app.next_request().expect("a look at the call");
    assert_eq!(next.request, Request::Phone(PhoneRequest::Status));
    let reply = p.services.answer(&next.request, p.now);
    p.app.reply(next.ticket, reply);
    let next = p.app.next_request().expect("the ending");
    assert_eq!(next.request, Request::Phone(PhoneRequest::HangUp));
    // Its time starts now, so its answer still counts.
    p.now += SECOND;
    p.app.advance(p.now, NOW);
    assert!(!p.shows("That didn't work"));
}

#[test]
fn a_call_returns_to_the_screen_it_interrupted() {
    for (name, go) in journeys().into_iter().take(16) {
        let mut p = lived_in();
        go(&mut p);
        p.wait(2 * SECOND);
        p.on(name);
        let before = p.see();
        ring(&mut p, DAD);
        p.on("incoming");
        p.keys(&[CALL]);
        p.wait(SECOND);
        p.on("active");
        p.key(END);
        p.wait(SECOND);
        p.key(SELECT);
        p.on(name);
        let after = p.see();
        assert_eq!(before.focus, after.focus, "{name}");
        assert_eq!(before.texts, after.texts, "{name}");
    }
}

#[test]
fn a_restarted_interface_finds_the_call_in_progress() {
    let mut services = Services::lived_in();
    services.call = CallState::Active {
        number: MINA.into(),
        since: 0,
    };
    let p = Phone::new(services);
    p.on("active");
    p.sees("Mina Park");
}

#[test]
fn a_dead_phone_service_does_not_trap_the_user_in_a_call() {
    let mut p = lived_in();
    ring(&mut p, MINA);
    p.key(CALL);
    p.on("active");
    p.services.down.phone = true;
    p.wait(8 * SECOND);
    p.on("active");
    p.sees("The phone service isn't answering.");
    p.key(BACK);
    p.on("home");
    p.services.down.phone = false;
    p.services.call = CallState::Idle;
    p.wait(20 * SECOND);
    p.on("home");
    assert!(!p.shows("Phone not ready"));
}

// Ending a call although the phone service stops (TEL-001, REL-001)

fn active(number: &str, since: u64) -> CallState {
    CallState::Active {
        number: number.into(),
        since,
    }
}

/// init starts the phone service again. It finds the modem, and only then the
/// call that the modem has.
fn phone_returns(p: &mut Phone, call: CallState) {
    p.services.down.phone = false;
    p.services.knows_calls = false;
    let network = p.services.network;
    p.services.network = Network {
        registration: Registration::NoModem,
        bars: 0,
    };
    p.services.notes |= notify::NETWORK_CHANGED;
    p.wait(300 * MS);
    p.services.network = network;
    p.services.notes |= notify::NETWORK_CHANGED;
    p.wait(700 * MS);
    p.services.knows_calls = true;
    p.services.set_call(call);
}

/// Presses End or Decline once, in the way `touch` says.
fn end_once(p: &mut Phone, touch: bool) {
    if touch {
        p.tap_at(END_AT.0, END_AT.1);
    } else {
        p.key(END);
    }
}

fn in_a_call(call: &CallState) -> Phone {
    let mut p = lived_in();
    p.services.set_call(call.clone());
    p.wait(SECOND);
    p
}

fn live_calls() -> [CallState; 4] {
    let [dialing, ringing, active, ..] = call_states();
    [dialing, ringing, active, incoming(MINA)]
}

#[test]
fn one_press_ends_the_call_although_the_phone_service_dies() {
    for call in live_calls() {
        for touch in [false, true] {
            for deaths in 1..=5 {
                let mut p = in_a_call(&call);
                p.services.dies_on_hang_up = deaths;
                end_once(&mut p, touch);
                for death in 1..=deaths {
                    p.wait(2 * SECOND);
                    assert!(p.services.down.phone, "{call:?}: death {death} of {deaths}");
                    p.on("ending");
                    p.sees("Ending…");
                    p.sees("Mina Park");
                    assert!(!p.shows("That didn't work"));
                    let mut back = call.clone();
                    if let CallState::Active { since, .. } = &mut back {
                        *since = p.now;
                    }
                    phone_returns(&mut p, back);
                    p.on("ending");
                    p.wait(2 * SECOND);
                }
                p.on("ended");
                assert_eq!(hang_ups(&p) as u32, deaths + 1);
                p.wait(120 * SECOND);
                assert_eq!(hang_ups(&p) as u32, deaths + 1);
            }
        }
    }
}

/// A hung service keeps the request for seconds before the kernel ends it.
#[test]
fn a_press_shows_at_once_although_nobody_answers() {
    for call in live_calls() {
        for touch in [false, true] {
            let mut p = in_a_call(&call);
            p.hold_back = Some(|r| matches!(r, Request::Phone(_)));
            assert!(!p.shows("Ending…"));
            end_once(&mut p, touch);
            assert!(p.shows("Ending…"), "{call:?}");
        }
    }
}

/// It accepted the wish and then died with it.
#[test]
fn a_hang_up_that_was_accepted_and_forgotten_is_repeated() {
    let mut p = in_a_call(&active(MINA, 0));
    p.services.slow_to_end = true;
    p.key(END);
    p.wait(3 * SECOND);
    assert_eq!(hang_ups(&p), 1, "not while the service is ending it");
    p.services.down.phone = true;
    p.wait(3 * SECOND);
    p.on("ending");
    p.services.slow_to_end = false;
    let since = p.now;
    phone_returns(&mut p, active(MINA, since));
    p.wait(2 * SECOND);
    assert_eq!(hang_ups(&p), 2);
    p.on("ended");
}

#[test]
fn a_wish_to_end_one_call_never_ends_another() {
    let other = |number: &str| {
        [
            incoming(number),
            active(number, SECOND),
            CallState::Dialing {
                number: number.into(),
            },
            CallState::Ringing {
                number: number.into(),
            },
        ]
    };
    for call in live_calls() {
        let mut others = other(DAD).to_vec();
        others.extend(other(""));
        // The same person, but it cannot be the same call.
        match call {
            CallState::Incoming { .. } => others.extend(other(MINA).into_iter().skip(2)),
            CallState::Active { .. } => {
                others.push(incoming(MINA));
                others.extend(other(MINA).into_iter().skip(2));
            }
            _ => others.push(incoming(MINA)),
        }
        for new in others {
            let mut p = in_a_call(&call);
            p.services.dies_on_hang_up = 1;
            p.key(END);
            p.wait(2 * SECOND);
            phone_returns(&mut p, new.clone());
            p.wait(90 * SECOND);
            assert_eq!(hang_ups(&p), 1, "{call:?} then {new:?}");
            assert_eq!(p.services.call, new);
            assert!(!p.shows("Ending…"), "{call:?} then {new:?}");
            // That one can be ended as well.
            p.key(END);
            assert_eq!(hang_ups(&p), 2, "{call:?} then {new:?}");
        }
    }
}

#[test]
fn a_new_call_during_the_wish_takes_over_like_any_other() {
    let mut p = in_a_call(&active(MINA, 0));
    p.services.dies_on_hang_up = 1;
    p.key(END);
    p.wait(2 * SECOND);
    p.on("ending");
    phone_returns(&mut p, incoming(DAD));
    p.serve();
    p.on("incoming");
    p.sees("Dad");
    // Meant for the call before.
    p.key(END);
    p.key(SELECT);
    p.on("incoming");
    assert_eq!(hang_ups(&p), 1);
    p.wait(SECOND);
    p.key(CALL);
    p.on("active");
    p.wait(90 * SECOND);
    assert!(matches!(&p.services.call, CallState::Active { number, .. } if number == DAD));
    assert_eq!(hang_ups(&p), 1);
}

#[test]
fn a_call_that_ended_meanwhile_drops_the_wish() {
    for call in live_calls() {
        // The service restarted and there is no call any more.
        let mut p = in_a_call(&call);
        p.services.dies_on_hang_up = 1;
        p.key(END);
        p.wait(2 * SECOND);
        phone_returns(&mut p, CallState::Idle);
        p.wait(2 * SECOND);
        p.on("ending");
        p.wait(5 * SECOND);
        p.on("home");
        // The same caller again, later.
        ring(&mut p, MINA);
        p.wait(20 * SECOND);
        p.on("incoming");
        assert_eq!(hang_ups(&p), 1);
        // It was only slow, and knows how the call ended.
        let mut p = in_a_call(&call);
        p.services.dies_on_hang_up = 1;
        p.key(END);
        p.wait(2 * SECOND);
        p.services.down.phone = false;
        p.services.set_call(CallState::Ended {
            number: MINA.into(),
            reason: EndReason::Remote,
            seconds: 3,
        });
        p.wait(SECOND);
        p.on("ended");
        ring(&mut p, MINA);
        p.wait(20 * SECOND);
        assert_eq!(hang_ups(&p), 1);
    }
}

#[test]
fn a_wish_is_given_up_after_a_minute_and_says_so() {
    for call in live_calls() {
        for touch in [false, true] {
            let mut p = in_a_call(&call);
            p.services.down.phone = true;
            end_once(&mut p, touch);
            p.wait(58 * SECOND);
            p.on("ending");
            p.sees("still trying to end the call");
            check(&mut p, "ending without a service");
            p.wait(4 * SECOND);
            p.on("not-ended");
            p.sees("Couldn't end the call");
            p.sees("It may still be on. Try ending it again.");
            p.sees("Mina Park");
            assert!(!p.shows("Ending…") && !p.shows("Call ended"));
            check(&mut p, "not ended");
            let before = hang_ups(&p);
            p.wait(20 * SECOND);
            assert_eq!(hang_ups(&p), before, "given up");
            // Pressed again, it is wanted again.
            end_once(&mut p, touch);
            p.on("ending");
            phone_returns(&mut p, call.clone());
            p.wait(2 * SECOND);
            p.on("ended");
        }
    }
}

/// Given up, and then the service comes back: the call shows as it is.
#[test]
fn after_giving_up_nothing_is_ended_without_a_press() {
    let mut p = in_a_call(&active(MINA, 0));
    p.services.down.phone = true;
    p.key(END);
    p.wait(62 * SECOND);
    p.on("not-ended");
    let before = hang_ups(&p);
    let since = p.now;
    phone_returns(&mut p, active(MINA, since));
    p.wait(3 * SECOND);
    p.on("active");
    assert_eq!(hang_ups(&p), before);
    p.key(END);
    assert_eq!(hang_ups(&p), before + 1);
}

#[test]
fn answering_or_dialling_cancels_the_wish() {
    // The green key on a call that was just declined.
    let mut p = in_a_call(&incoming(MINA));
    p.services.dies_on_hang_up = 1;
    p.key(END);
    p.wait(SECOND);
    p.on("ending");
    p.key(CALL);
    phone_returns(&mut p, incoming(MINA));
    p.wait(20 * SECOND);
    p.on("incoming");
    assert_eq!(hang_ups(&p), 1);
    // Left the call and dialled the same number again.
    let mut p = in_a_call(&active(MINA, 0));
    p.services.dies_on_hang_up = 1;
    p.key(END);
    p.wait(SECOND);
    p.key(BACK);
    p.on("home");
    p.type_keys(MINA);
    p.key(CALL);
    phone_returns(
        &mut p,
        CallState::Dialing {
            number: MINA.into(),
        },
    );
    p.wait(20 * SECOND);
    p.on("dialing");
    assert_eq!(hang_ups(&p), 1);
}

#[test]
fn only_ending_is_repeated_by_itself() {
    let mut p = lived_in();
    p.type_keys("112");
    p.services.down.phone = true;
    p.key(CALL);
    p.wait(3 * SECOND);
    phone_returns(&mut p, CallState::Idle);
    p.wait(90 * SECOND);
    assert_eq!((dials(&p).len(), hang_ups(&p)), (1, 0));
    let mut p = in_a_call(&incoming(MINA));
    p.services.down.phone = true;
    p.key(CALL);
    p.wait(3 * SECOND);
    phone_returns(&mut p, incoming(MINA));
    p.wait(90 * SECOND);
    let answers = |r: &Request| *r == Request::Phone(PhoneRequest::Answer);
    assert_eq!((p.services.asked(answers), hang_ups(&p)), (1, 0));
}

/// The modem may have dialled before the service died.
#[test]
fn a_call_cancelled_while_it_was_being_dialled_is_ended_once_it_shows_up() {
    for died_first in [false, true] {
        let mut p = lived_in();
        p.type_keys("112");
        if died_first {
            p.services.down.phone = true;
            p.key(CALL);
            p.on("call-failed");
        } else {
            p.services.dies_on_hang_up = 1;
            p.key(CALL);
            p.on("dialing");
        }
        p.key(END);
        p.wait(SECOND);
        phone_returns(
            &mut p,
            CallState::Dialing {
                number: "112".into(),
            },
        );
        p.wait(2 * SECOND);
        assert!(matches!(p.services.call, CallState::Ended { .. }));
        assert_eq!(dials(&p).len(), 1);
    }
}

/// Without a press the call stays on the screen, and it can still be ended.
#[test]
fn a_call_does_not_vanish_while_the_phone_service_restarts() {
    for call in live_calls() {
        for press in [false, true] {
            let mut p = in_a_call(&call);
            let screen = p.screen();
            p.services.knows_calls = false;
            p.services.notes |= notify::CALLS_CHANGED;
            p.wait(SECOND);
            p.on(screen);
            if press {
                p.key(END);
                p.on("ending");
            }
            p.services.knows_calls = true;
            p.services.notes |= notify::CALLS_CHANGED;
            p.wait(2 * SECOND);
            p.on(if press { "ended" } else { screen });
            assert_eq!(hang_ups(&p), if press { 2 } else { 0 });
        }
        // It really is over.
        let mut p = in_a_call(&call);
        p.services.call = CallState::Idle;
        p.wait(15 * SECOND);
        p.on("home");
        assert_eq!(hang_ups(&p), 0);
    }
}

#[test]
fn a_hang_up_that_waited_long_is_checked_first() {
    for new in [incoming(MINA), incoming(DAD)] {
        let mut p = in_a_call(&incoming(MINA));
        p.app.notified(notify::SETTINGS_CHANGED);
        let busy = p.app.next_request().expect("a request");
        let press = [(1, END, 1), (0, 0, 0), (1, END, 0)];
        p.app
            .input(&press.map(|(kind, code, value)| InputEvent { kind, code, value }));
        for _ in 0..6 {
            p.now += SECOND;
            p.app.advance(p.now, NOW);
            p.app.input(&[]);
        }
        p.services.call = new.clone();
        p.app.reply(busy.ticket, Err(Unreachable));
        p.wait(20 * SECOND);
        let same = new == incoming(MINA);
        assert_eq!(hang_ups(&p), usize::from(same), "{new:?}");
        p.on(if same { "home" } else { "incoming" });
    }
}

/// The network sends the number a moment after the first ring.
#[test]
fn a_caller_whose_number_comes_late_is_declined_all_the_same() {
    let mut p = in_a_call(&incoming(""));
    p.app.notified(notify::CALLS_CHANGED);
    let status = p.app.next_request().expect("a request");
    let press = [(1, END, 1), (0, 0, 0), (1, END, 0)];
    p.app
        .input(&press.map(|(kind, code, value)| InputEvent { kind, code, value }));
    p.services.call = incoming(MINA);
    let reply = p.services.answer(&status.request, p.now);
    p.app.reply(status.ticket, reply);
    p.wait(2 * SECOND);
    assert_eq!(hang_ups(&p), 1);
    assert!(matches!(p.services.call, CallState::Ended { .. }));
}

/// Somebody else calls, just as the press waits its turn.
#[test]
fn a_hang_up_that_was_not_sent_yet_is_taken_back() {
    let mut p = in_a_call(&active(MINA, 0));
    p.app.notified(notify::CALLS_CHANGED);
    let status = p.app.next_request().expect("a request");
    let press = [(1, END, 1), (0, 0, 0), (1, END, 0)];
    p.app
        .input(&press.map(|(kind, code, value)| InputEvent { kind, code, value }));
    p.services.call = incoming(DAD);
    let reply = p.services.answer(&status.request, p.now);
    p.app.reply(status.ticket, reply);
    p.wait(20 * SECOND);
    p.on("incoming");
    assert_eq!(hang_ups(&p), 0);
}

/// Cancelling a call that never came about leaves nothing behind.
#[test]
fn a_cancelled_call_that_was_refused_is_forgotten() {
    let mut p = lived_in();
    p.services.network.registration = Registration::NoModem;
    p.services.refuse = Some(Fault::Invalid);
    p.type_keys("112");
    p.wait(SECOND);
    let press = [
        (1, CALL, 1),
        (0, 0, 0),
        (1, CALL, 0),
        (0, 0, 0),
        (1, END, 1),
        (0, 0, 0),
        (1, END, 0),
    ];
    p.app
        .input(&press.map(|(kind, code, value)| InputEvent { kind, code, value }));
    for _ in 0..120 {
        p.wait(SECOND);
        assert!(!p.shows("Couldn't end the call"));
    }
    assert_eq!(dials(&p).len(), 1);
}

/// "No call" from a service that keeps being restarted proves nothing.
#[test]
fn only_an_unbroken_no_call_counts() {
    let mut p = in_a_call(&active(MINA, 0));
    p.services.dies_on_hang_up = 1;
    p.key(END);
    p.wait(SECOND);
    p.services.knows_calls = false;
    for _ in 0..4 {
        p.services.down.phone = false;
        p.services.notes |= notify::NETWORK_CHANGED;
        p.wait(3 * SECOND);
        p.on("ending");
        p.services.down.phone = true;
        p.wait(6 * SECOND);
        p.on("ending");
    }
    let since = p.now;
    phone_returns(&mut p, active(MINA, since));
    p.wait(2 * SECOND);
    p.on("ended");
}

/// It may still be on, so the screen going dark does not hide that.
#[test]
fn a_call_that_could_not_be_ended_still_shows_after_the_screen_went_dark() {
    let mut p = in_a_call(&active(MINA, 0));
    p.services.down.phone = true;
    p.key(END);
    p.wait(62 * SECOND);
    p.on("not-ended");
    p.wait(300 * SECOND);
    p.on("off");
    p.key(DOWN);
    p.on("not-ended");
    p.sees("It may still be on.");
}

/// A restarted service that never finds its modem does not leave an old call
/// on the screen for ever.
#[test]
fn a_lost_call_without_a_modem_is_not_shown_for_ever() {
    for call in live_calls() {
        let mut p = in_a_call(&call);
        p.services.network.registration = Registration::NoModem;
        p.services.set_call(CallState::Idle);
        p.wait(50 * SECOND);
        assert!(p.app.describe().screen != "home");
        p.wait(30 * SECOND);
        assert!(!p.shows("Mina Park") || p.screen() == "off", "{call:?}");
    }
}

// A live call that comes back into view (TEL-001, UI-001)

/// It has just appeared. The display is lit, goes dark at the usual time and
/// is not lit again by later reports. One press then still ends the call.
fn lights_once(p: &mut Phone, what: &str) {
    let screen = p.screen();
    let names = ["dialing", "ringing", "active", "incoming"];
    assert!(names.contains(&screen), "{what}: {screen}");
    assert!(p.app.is_screen_on(), "{what}");
    p.wait(25 * SECOND);
    p.on(screen);
    p.wait(6 * SECOND);
    // Only a call that has been answered goes dark.
    let later = if screen == "active" { "off" } else { screen };
    for _ in 0..40 {
        p.on(later);
        p.wait(3 * SECOND);
        p.services.notes |= notify::CALLS_CHANGED;
    }
    let before = hang_ups(p);
    p.key(END);
    assert_eq!(hang_ups(p), before + 1, "{what}");
    assert!(matches!(p.services.call, CallState::Ended { .. }), "{what}");
}

/// The same call as a restarted service reports it.
fn found_again(call: &CallState, now: u64) -> CallState {
    match call {
        CallState::Active { number, .. } => active(number, now),
        call => call.clone(),
    }
}

#[test]
fn a_closed_call_that_is_still_on_comes_back_and_lights_the_display() {
    for call in live_calls() {
        // Closed after ending failed, or without a press on End.
        for gave_up in [false, true] {
            // Still lit, or dark and locked by then.
            for dark in [false, true] {
                for restarted in [false, true] {
                    let what = format!("{call:?} {gave_up} {dark} {restarted}");
                    let mut p = in_a_call(&call);
                    p.services.down.phone = true;
                    if gave_up {
                        p.key(END);
                        p.wait(62 * SECOND);
                        p.on("not-ended");
                    } else {
                        p.wait(8 * SECOND);
                    }
                    p.tap("Close");
                    p.on("home");
                    p.wait(if dark { 90 } else { 5 } * SECOND);
                    p.on(if dark { "off" } else { "home" });
                    if restarted {
                        let back = found_again(&call, p.now);
                        phone_returns(&mut p, back);
                    } else {
                        // It only hung, and has nothing new to tell.
                        p.services.down.phone = false;
                        let hidden = |p: &Phone| ["home", "off"].contains(&p.screen());
                        for _ in 0..16 {
                            if hidden(&p) {
                                p.wait(SECOND);
                            }
                        }
                    }
                    p.wait(SECOND);
                    lights_once(&mut p, &what);
                }
            }
        }
    }
}

/// By touch, the same press as on any call.
#[test]
fn a_call_that_came_back_ends_with_one_touch() {
    let mut p = in_a_call(&active(MINA, 0));
    p.services.down.phone = true;
    p.key(END);
    p.wait(62 * SECOND);
    p.tap("Close");
    p.wait(90 * SECOND);
    p.on("off");
    let since = p.now;
    phone_returns(&mut p, active(MINA, since));
    p.wait(SECOND);
    p.on("active");
    p.tap_at(END_AT.0, END_AT.1);
    p.on("ended");
}

#[test]
fn a_restarted_interface_shows_and_lights_a_live_call() {
    for call in live_calls() {
        for service_late in [false, true] {
            let mut services = Services::lived_in();
            services.call = call.clone();
            services.down.phone = service_late;
            let mut p = Phone::new(services);
            p.wait(SECOND);
            if service_late {
                p.wait(90 * SECOND);
                p.on("off");
                let back = found_again(&call, p.now);
                phone_returns(&mut p, back);
                p.wait(SECOND);
            }
            lights_once(&mut p, &format!("{call:?} {service_late}"));
        }
    }
}

#[test]
fn another_call_in_place_of_the_dark_one_lights_the_display() {
    let mut p = in_a_call(&active(MINA, 0));
    p.wait(40 * SECOND);
    p.on("off");
    p.services.down.phone = true;
    p.wait(3 * SECOND);
    let since = p.now;
    phone_returns(&mut p, active(DAD, since));
    p.wait(SECOND);
    p.sees("Dad");
    lights_once(&mut p, "another call");
}

/// The person closed a live call and could not dial either. Then it is found.
#[test]
fn a_live_call_in_place_of_a_failed_one_does_not_go_dark_at_once() {
    let mut p = in_a_call(&active(MINA, 0));
    p.services.down.phone = true;
    p.wait(8 * SECOND);
    p.tap("Close");
    p.type_keys("112");
    p.key(CALL);
    p.on("call-failed");
    p.wait(45 * SECOND);
    p.on("call-failed");
    let since = p.now;
    phone_returns(&mut p, active(MINA, since));
    p.wait(SECOND);
    lights_once(&mut p, "after a failed call");
}

/// It was on the screen all along, so its time-out stays as it was.
#[test]
fn a_dark_call_stays_dark_when_the_phone_service_restarts() {
    let mut p = in_a_call(&active(MINA, 0));
    p.wait(40 * SECOND);
    p.on("off");
    p.services.down.phone = true;
    p.wait(3 * SECOND);
    let since = p.now;
    phone_returns(&mut p, active(MINA, since));
    for _ in 0..20 {
        p.wait(3 * SECOND);
        p.on("off");
    }
    p.key(END);
    p.on("ended");
}

#[test]
fn nobody_is_trapped_while_the_phone_service_is_gone() {
    for touch in [false, true] {
        let mut p = in_a_call(&active(MINA, 0));
        p.services.down.phone = true;
        end_once(&mut p, touch);
        p.wait(2 * SECOND);
        if touch {
            p.tap("Close");
        } else {
            p.key(BACK);
        }
        p.on("home");
        p.wait(10 * SECOND);
        p.on("home");
        // The wish still holds.
        phone_returns(&mut p, active(MINA, 0));
        p.wait(2 * SECOND);
        assert!(matches!(p.services.call, CallState::Ended { .. }));
        // And if it fails, the person hears of it.
        let mut p = in_a_call(&active(MINA, 0));
        p.services.down.phone = true;
        p.key(END);
        p.wait(2 * SECOND);
        p.key(BACK);
        p.wait(62 * SECOND);
        p.on("not-ended");
        if touch {
            p.tap("Close");
        } else {
            p.key(BACK);
        }
        p.on("home");
        p.wait(20 * SECOND);
        p.on("home");
    }
}

/// Two hidden numbers cannot be told apart, but a hidden and a shown one can.
#[test]
fn a_hidden_number_is_only_the_same_as_a_hidden_number() {
    for (before, after, ends) in [("", "", 2), ("", MINA, 1), (MINA, "", 1)] {
        let mut p = in_a_call(&incoming(before));
        p.services.dies_on_hang_up = 1;
        p.key(END);
        p.wait(SECOND);
        phone_returns(&mut p, incoming(after));
        p.wait(3 * SECOND);
        assert_eq!(hang_ups(&p), ends, "{before:?} then {after:?}");
    }
}

/// Hanging up is a request. Until it is confirmed nobody may think it is over.
#[test]
fn a_call_is_not_over_until_the_phone_says_so() {
    let mut p = lived_in();
    let since = p.now;
    p.services.set_call(CallState::Active {
        number: MINA.into(),
        since,
    });
    p.wait(20 * SECOND);
    p.services.slow_to_end = true;
    p.key(END);
    p.on("ending");
    p.sees("Ending");
    p.sees("Mina Park");
    assert!(!p.shows("Call ended"));
    // The time talked stays, and stands still.
    let timer = |p: &Phone| {
        p.see()
            .texts
            .iter()
            .find(|t| t.contains(':') && t.len() == 4)
            .cloned()
    };
    let before = timer(&p);
    assert!(
        before.as_deref().is_some_and(|t| t.starts_with("0:2")),
        "{before:?}"
    );
    p.wait(7 * SECOND);
    p.on("ending");
    assert_eq!(timer(&p), before);
    p.sees("still trying to end");
    // Every way of ending a call can be used again.
    let asked = |p: &Phone| {
        p.services
            .asked(|r| *r == Request::Phone(PhoneRequest::HangUp))
    };
    assert_eq!(asked(&p), 1);
    p.key(END);
    assert_eq!(asked(&p), 2);
    p.key(SELECT);
    assert_eq!(asked(&p), 3);
    p.tap("End call");
    assert_eq!(asked(&p), 4);
    p.on("ending");
    p.services.set_call(CallState::Ended {
        number: MINA.into(),
        reason: EndReason::Local,
        seconds: 20,
    });
    p.wait(SECOND);
    p.on("ended");
    p.sees("Call ended");
}

/// The network may take long. The person decides how long to wait.
#[test]
fn dialling_goes_on_until_it_is_cancelled() {
    let mut p = lived_in();
    p.type_keys("112");
    p.key(CALL);
    p.on("dialing");
    assert!(!p.shows("Still trying"));
    p.wait(6 * SECOND);
    p.sees("Still trying");
    p.wait(600 * SECOND);
    p.on("dialing");
    p.sees("Still trying");
    assert_eq!(p.see().focus, Some(p.target("End call")));
    assert_eq!(
        p.services
            .asked(|r| matches!(r, Request::Phone(PhoneRequest::Dial { .. }))),
        1,
        "never dialled twice"
    );
    p.key(END);
    p.on("ended");
    // Nothing of it is left on a call that rings.
    p.services.set_call(CallState::Ringing {
        number: MINA.into(),
    });
    p.wait(20 * SECOND);
    p.on("ringing");
    assert!(!p.shows("Still trying"));
}

// Sharing and changed numbers

fn sharing_with(people: &[u32]) -> Phone {
    let mut services = Services::lived_in();
    services.sharing.enabled = true;
    services.sharing.recipients = people.to_vec();
    services.sharing.interval_minutes = 120;
    Phone::new(services)
}

/// Changes the end of Dad's number, up to pressing Save.
fn change_dads_number(p: &mut Phone) {
    p.keys(&[DOWN, DOWN, SELECT]);
    p.pick("Dad");
    p.pick("Edit");
    p.on("edit-contact");
    p.keys(&[SELECT, DELETE, 2, SELECT, SELECT]);
}

/// Goes up from the harmless answer to the other one.
fn agree(p: &mut Phone, label: &str) {
    p.focus(label, UP);
    p.key(SELECT);
}

const DAD_NOW: &str = "01055505671";

#[test]
fn a_new_number_ends_sharing_with_that_person_and_says_so_first() {
    let number = |p: &Phone| {
        let dad = p.services.contacts.iter().find(|c| c.id == 1);
        dad.unwrap().number.clone()
    };
    for others in [&[1, 3][..], &[1]] {
        let mut p = sharing_with(others);
        change_dads_number(&mut p);
        p.on("confirm");
        p.sees("Dad gets your location");
        assert_eq!(number(&p), DAD, "nothing is saved before the answer");
        check(&mut p, "warning");
        // The harmless answer has the focus and goes back to the form.
        p.key(SELECT);
        p.on("edit-contact");
        assert_eq!(number(&p), DAD);
        assert_eq!(p.services.sharing.recipients, others);
        p.pick("Save");
        p.on("confirm");
        agree(&mut p, "Save");
        assert_eq!(number(&p), DAD_NOW);
        assert!(!p.services.sharing.recipients.contains(&1));
        // Offered again, and only the usual question starts it.
        p.on("confirm");
        p.sees("Share with Dad again?");
        check(&mut p, "offer");
        agree(&mut p, "Choose again");
        p.on("location");
        p.sees("Dad");
        assert!(!p.services.sharing.recipients.contains(&1));
        p.pick(if others.len() > 1 {
            "Save changes"
        } else {
            "Start sharing"
        });
        p.sees("will get a text with your location now");
        p.sees("until you stop");
        agree(&mut p, "Start sharing");
        let mut now = p.services.sharing.recipients.clone();
        now.sort();
        assert_eq!(now, others);
        assert_eq!(p.services.sharing.interval_minutes, 120);
        p.key(BACK);
        p.on("person");
    }
    // The offer can be refused.
    let mut p = sharing_with(&[1, 3]);
    change_dads_number(&mut p);
    agree(&mut p, "Save");
    p.sees("Share with Dad again?");
    p.key(SELECT);
    p.on("person");
    assert_eq!(p.services.sharing.recipients, [3]);
}

#[test]
fn nothing_is_asked_when_sharing_is_not_concerned() {
    // Somebody else gets the location.
    let mut p = sharing_with(&[3]);
    change_dads_number(&mut p);
    p.on("person");
    p.sees("Saved.");
    // Only the name changes.
    let mut p = sharing_with(&[1]);
    p.keys(&[DOWN, DOWN, SELECT]);
    p.pick("Dad");
    p.pick("Edit");
    p.type_keys("2");
    p.pick("Save");
    p.on("person");
    assert_eq!(p.services.sharing.recipients, [1]);
    // Saving fails: nothing was taken away, so nothing is offered.
    let mut p = sharing_with(&[1]);
    change_dads_number(&mut p);
    p.services.refuse = Some(Fault::Storage);
    agree(&mut p, "Save");
    p.on("edit-contact");
    p.sees("Couldn't save.");
    p.wait(20 * SECOND);
    p.on("edit-contact");
    assert_eq!(p.services.sharing.recipients, [1]);
}

/// A text that has left cannot be called back.
#[test]
fn stopping_promises_only_what_is_known() {
    let mut p = sharing_with(&[1]);
    p.keys(&[DOWN, DOWN, DOWN, SELECT]);
    p.pick("Location sharing");
    p.silent = true;
    p.pick("Stop sharing");
    p.sees("Stopping");
    p.sees("Sharing location");
    assert!(!p.shows("Sharing stopped") && !p.shows("Sharing is off"));
    p.silent = false;
    p.wait(SECOND);
    p.sees("Sharing stopped.");
    p.sees("A text already on its way may still arrive.");
    assert!(!p.shows("Nobody will get"));
}

// Health of the stored data

fn acknowledged(p: &Phone) -> usize {
    p.services
        .asked(|r| *r == Request::Data(DataRequest::AcknowledgeRecovery))
}

#[test]
fn damaged_data_is_said_once_and_plainly() {
    let mut services = Services::lived_in();
    services.recovered = true;
    let ways: [fn(&mut Phone); 5] = [
        |p| p.key(SELECT),
        |p| p.tap("OK"),
        |p| p.key(BACK),
        |p| p.key(END),
        |p| p.tap("Back"),
    ];
    for leave in ways {
        let mut services = Services::lived_in();
        services.recovered = true;
        let mut p = Phone::new(services);
        p.on("confirm");
        p.sees("Some information was damaged");
        p.sees("may be missing");
        p.sees("deleted ones may be back");
        p.sees("Location sharing was turned off");
        assert_eq!(acknowledged(&p), 0, "not before it was seen");
        leave(&mut p);
        p.on("home");
        assert_eq!(acknowledged(&p), 1);
        p.wait(120 * SECOND);
        p.key(SELECT);
        p.hold(SELECT, 700 * MS);
        p.on("home");
        assert_eq!(acknowledged(&p), 1);
    }
    // If it cannot be acknowledged now, it does not come back again and again.
    let mut p = Phone::new(services);
    p.services.down.data = true;
    p.key(SELECT);
    p.on("home");
    p.services.down.data = false;
    p.app.notified(notify::HEALTH_CHANGED);
    p.wait(30 * SECOND);
    p.on("home");
}

#[test]
fn news_of_damage_never_stands_in_the_way_of_a_call() {
    let damaged = || {
        let mut services = Services::lived_in();
        services.recovered = true;
        Phone::new(services)
    };
    // Digits go to the dialler, from the first one on.
    let mut p = damaged();
    p.on("confirm");
    p.type_keys("112");
    p.on("dialler");
    p.key(CALL);
    p.on("dialing");
    assert_eq!(dials(&p), ["112"]);
    p.wait(SECOND);
    p.key(END);
    p.wait(SECOND);
    p.key(SELECT);
    p.on("dialler");
    // Nobody has read it yet.
    assert_eq!(acknowledged(&p), 0);
    p.wait(SECOND);
    p.key(END);
    p.on("confirm");
    p.sees("Some information was damaged");
    let mut p = damaged();
    p.key(CALL);
    p.on("phone");
    let mut p = damaged();
    ring(&mut p, MINA);
    p.on("incoming");
    p.key(CALL);
    p.on("active");
    // It waits for a quiet moment instead of covering what someone is doing.
    let mut p = lived_in();
    p.keys(&[DOWN, SELECT, DOWN, DOWN, SELECT]);
    p.type_keys("44 444");
    p.services.recovered = true;
    p.services.notes |= notify::HEALTH_CHANGED;
    p.wait(SECOND);
    p.on("conversation");
    // A press meant for home does not close it unread.
    p.events(&[(1, END, 1), (1, END, 0), (0, 0, 0)]);
    p.on("confirm");
    p.key(SELECT);
    p.on("confirm");
    p.wait(SECOND);
    p.key(SELECT);
    p.on("home");
    // On a locked phone it waits for the unlocking.
    let mut p = lived_in();
    p.keys(&[END, UP]);
    p.services.recovered = true;
    p.services.notes |= notify::HEALTH_CHANGED;
    p.wait(SECOND);
    p.on("lock");
    p.hold(CALL, 700 * MS);
    p.on("dialler");
}

#[test]
fn full_messages_are_said_on_home_and_in_messages() {
    let mut p = lived_in();
    assert!(!p.shows("Little room for new texts"));
    p.services.messages_full = true;
    p.services.notes |= notify::HEALTH_CHANGED;
    p.wait(SECOND);
    p.sees("Little room for new texts");
    p.keys(&[DOWN, SELECT]);
    p.sees("New texts may not arrive until you delete some messages.");
    p.services.messages_full = false;
    p.services.notes |= notify::HEALTH_CHANGED;
    p.wait(SECOND);
    assert!(!p.shows("New texts may not arrive"));
    p.key(BACK);
    assert!(!p.shows("Little room for new texts"));
}

#[test]
fn news_and_warnings_fit_in_every_look() {
    for theme in [Theme::Light, Theme::Dark, Theme::Terminal] {
        for language in [Language::English, Language::Korean] {
            for large_text in [true, false] {
                let mut services = Services::lived_in();
                services.settings.theme = theme;
                services.settings.language = language;
                services.settings.large_text = large_text;
                services.messages_full = true;
                services.recovered = true;
                let mut p = Phone::new(services);
                p.on("confirm");
                check(&mut p, "damaged");
                p.key(SELECT);
                check(&mut p, "home, full");
                let last = p.target(if language == Language::English {
                    "Settings"
                } else {
                    "설정"
                });
                assert!(last.h >= 64 && last.bottom() <= 728, "all of home shows");
                p.keys(&[DOWN, SELECT]);
                p.on("messages");
                check(&mut p, "messages, full");
            }
        }
    }
}

/// The service does not say whether the network refused a text or could not
/// deliver it, so the words have to be true for both.
#[test]
fn a_failed_text_is_called_not_delivered_in_every_look() {
    for theme in [Theme::Light, Theme::Dark, Theme::Terminal] {
        for (language, line, prefix) in [
            (
                Language::English,
                "Not delivered. Select to try again.",
                "Not delivered: Can Jun",
            ),
            (
                Language::Korean,
                "전달 안 됨. 선택하면 다시 보냅니다.",
                "전달 안 됨: Can Jun",
            ),
        ] {
            for large_text in [true, false] {
                let mut services = Services::lived_in();
                services.settings.theme = theme;
                services.settings.language = language;
                services.settings.large_text = large_text;
                let mut p = Phone::new(services);
                p.keys(&[DOWN, SELECT]);
                p.sees(prefix);
                assert!(!p.shows("Not sent") && !p.shows("전송 실패"));
                check(&mut p, "list with a failed text");
                p.tap("Mina Park");
                p.on("conversation");
                p.sees(line);
                assert!(!p.shows("Not sent") && !p.shows("전송 실패"));
                check(&mut p, "failed text");
            }
        }
    }
}

/// 0105550... and +82105550... are one line only for a Korean SIM.
#[test]
fn names_follow_the_country_of_the_sim() {
    let mut p = lived_in();
    ring(&mut p, "+821055501234");
    assert!(!p.shows("Mina Park"));
    p.services.home_country = Some(82);
    p.services.notes |= notify::HEALTH_CHANGED;
    p.wait(SECOND);
    p.sees("Mina Park");
    p.services.home_country = Some(61);
    p.services.notes |= notify::HEALTH_CHANGED;
    p.wait(SECOND);
    assert!(!p.shows("Mina Park"));
}

/// The data service then lists the conversation under the other form.
fn regroup(p: &mut Phone) {
    p.services.home_country = Some(82);
    for m in &mut p.services.messages {
        if m.number == MINA {
            m.number = "+821055501234".into();
        }
    }
    p.services.notes |= notify::HEALTH_CHANGED | notify::MESSAGES_CHANGED;
    p.wait(SECOND);
}

#[test]
fn a_draft_is_kept_when_its_conversation_gets_another_form_of_the_number() {
    let mut p = lived_in();
    p.keys(&[DOWN, SELECT]);
    p.tap("Mina Park");
    p.type_keys("44 444");
    p.sees("Hi");
    p.key(BACK);
    regroup(&mut p);
    p.tap("Mina Park");
    p.on("conversation");
    p.sees("Hi");
}

#[test]
fn a_text_on_its_way_is_not_sent_again_under_another_form_of_the_number() {
    let is_send = |r: &Request| matches!(r, Request::Phone(PhoneRequest::SendSms { .. }));
    let mut p = lived_in();
    regroup(&mut p);
    // Written from the contact, which has the local form...
    p.tap("Contacts");
    p.tap("Mina Park");
    p.tap("Message");
    p.on("conversation");
    p.type_keys("44 444");
    p.wait(2 * SECOND);
    p.silent = true;
    p.tap("Send");
    let at = p.pending.iter().position(|o| is_send(&o.request));
    let held = p.pending.remove(at.expect("sent")).unwrap();
    p.silent = false;
    // ...and opened again from the list, which has the international one.
    p.key(END);
    p.tap("Messages");
    p.tap("Mina Park");
    p.on("conversation");
    p.sees("Hi");
    p.tap("Send");
    assert_eq!(
        p.services.asked(is_send),
        0,
        "the first is still on its way"
    );
    let reply = p.services.answer(&held.request, p.now);
    p.app.reply(held.ticket, reply);
    p.wait(SECOND);
    assert_eq!(p.services.asked(is_send), 1);
    p.sees("Write a message");
}

// Lock

#[test]
fn the_phone_locks_and_only_a_hold_opens_it() {
    let mut p = lived_in();
    p.wait(61 * SECOND);
    p.on("off");
    p.draw();
    assert!(p.pixels.iter().all(|px| *px == 0));
    p.key(SELECT);
    p.on("lock");
    p.sees("2 unread");
    p.key(SELECT);
    p.tap("Hold to unlock");
    p.on("lock");
    p.hold(SELECT, 700 * MS);
    p.on("home");
    p.key(END);
    p.on("off");
    p.tap_at(200, 200);
    p.on("lock");
    p.long_touch("Hold to unlock", 700 * MS);
    p.on("home");
    p.key(END);
    p.key(UP);
    p.wait(11 * SECOND);
    p.on("off");
}

#[test]
fn the_dialler_is_reachable_from_the_lock_screen() {
    let mut p = lived_in();
    p.keys(&[END, UP]);
    p.hold(CALL, 700 * MS);
    p.on("dialler");
    p.type_keys("112");
    p.key(CALL);
    assert_eq!(dials(&p), ["112"]);

    let mut p = lived_in();
    p.keys(&[END, UP, DOWN]);
    p.hold(SELECT, 700 * MS);
    p.on("dialler");

    let mut p = lived_in();
    p.key(END);
    p.tap_at(100, 300);
    p.long_touch("Hold to dial", 700 * MS);
    p.on("dialler");
    tap_digits(&mut p, "112");
    p.tap("Call");
    assert_eq!(dials(&p), ["112"]);
}

/// Short presses of anything, in any order, as in a pocket.
/// While a service or drawing keeps the program busy, a release waits unread.
/// The time until it is read must not count as holding.
#[test]
fn a_short_press_during_a_stall_is_not_a_hold() {
    let key = |code, value| InputEvent {
        kind: 1,
        code,
        value,
    };
    // One step down, not four.
    let mut p = lived_in();
    p.app.input(&[key(DOWN, 1)]);
    p.now += 900 * MS;
    p.app.advance(p.now, NOW);
    p.app.input(&[key(DOWN, 0)]);
    p.key(SELECT);
    p.on("messages");
    // Nor does it unlock.
    let mut p = lived_in();
    p.keys(&[END, UP]);
    p.on("lock");
    p.app.input(&[key(SELECT, 1)]);
    p.now += 900 * MS;
    p.app.advance(p.now, NOW);
    p.app.input(&[key(SELECT, 0)]);
    p.wait(SECOND);
    p.on("lock");
    // A key that is still down has been held.
    p.app.input(&[key(SELECT, 1)]);
    p.now += 900 * MS;
    p.app.advance(p.now, NOW);
    p.app.input(&[]);
    p.on("home");
}

#[test]
fn a_pocket_cannot_unlock_dial_or_answer() {
    let mut seed = 99u64;
    let mut random = |n: u64| {
        seed = seed
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        (seed >> 33) % n
    };
    let mut p = lived_in();
    p.key(END);
    let keys: Vec<u16> = (1..=120).filter(|k| !matches!(*k, CALL | END)).collect();
    for step in 0..3000 {
        if step == 1500 {
            ring(&mut p, MINA);
        }
        if random(2) == 0 {
            let key = keys[random(keys.len() as u64) as usize];
            p.hold(key, random(500) * MS);
        } else {
            let (x, y) = (random(480) as i32, random(800) as i32);
            p.touch(x, y, true);
            p.wait(random(500) * MS);
            p.touch(x, y, false);
        }
        assert!(
            matches!(p.screen(), "off" | "lock" | "incoming"),
            "{}",
            p.screen()
        );
    }
    // Green and red are meant to work at once when it rings, even in the dark.
    assert!(dials(&p).is_empty() && texts(&p).is_empty());
    p.key(CALL);
    p.on("active");
}

#[test]
fn a_locked_phone_answers_after_a_hold_and_locks_again() {
    let mut p = lived_in();
    p.key(END);
    ring(&mut p, MINA);
    p.on("incoming");
    p.tap("Answer");
    p.key(SELECT);
    p.on("incoming");
    p.long_touch("Answer", 700 * MS);
    p.on("active");
    p.wait(SECOND);
    p.key(END);
    p.wait(6 * SECOND);
    p.on("lock");
}

#[test]
fn an_idle_phone_sleeps() {
    let mut p = lived_in();
    p.key(END);
    let start = p.services.log.len();
    let mut wakes = 0;
    let end = p.now + 3600 * SECOND;
    while let Some(next) = p.app.deadline().filter(|d| *d < end) {
        p.now = next;
        p.tick();
        wakes += 1;
    }
    assert!(
        wakes <= 61,
        "{wakes} wake-ups in an hour with the screen off"
    );
    assert!(p.services.log.len() - start <= 61);
}

// Messages

#[test]
fn text_by_keypad_in_english_and_korean() {
    let mut p = empty();
    p.keys(&[DOWN, SELECT, SELECT, SELECT]);
    p.type_keys(MINA);
    p.key(SELECT);
    p.key(SELECT);
    p.on("conversation");
    p.sees("Nothing here yet.");
    p.type_keys("4433555 555666");
    p.key(SELECT);
    p.key(SELECT);
    assert_eq!(texts(&p), [(MINA.to_string(), "Hello".to_string())]);
    p.sees("Hello");
    p.sees("Sending…");
    p.services.messages[0].state = MessageState::Sent;
    p.app.notified(notify::MESSAGES_CHANGED);
    p.wait(SECOND);
    p.sees("· Sent");
    p.services.messages[0].state = MessageState::Delivered;
    p.app.notified(notify::MESSAGES_CHANGED);
    p.wait(SECOND);
    p.sees("· Delivered");
    // Round to the Korean keypad: Abc, ABC, 123, then Hangul.
    p.keys(&[LEFT_SOFT, LEFT_SOFT, LEFT_SOFT]);
    p.sees("가나다");
    p.type_keys("0125 5221088128211 0223");
    p.keys(&[SELECT, SELECT]);
    assert_eq!(texts(&p)[1].1, "안녕하세요");
}

#[test]
fn text_by_touch_in_korean() {
    let mut services = Services::lived_in();
    services.settings.language = Language::Korean;
    let mut p = Phone::new(services);
    p.tap("메시지");
    p.tap("새 메시지");
    p.tap("할머니");
    p.on("conversation");
    for key in ["ㅇㅁ", "ㅣ", "ㆍ", "ㄴㄹ"] {
        p.tap(key);
    }
    p.wait(2 * SECOND);
    for key in ["ㄴㄹ", "ㆍ", "ㆍ", "ㅣ", "ㅇㅁ", "␣", ".,?!", "erase"] {
        // The space key is drawn, not lettered.
        p.tap(key);
    }
    p.tap("보내기");
    assert_eq!(
        texts(&p),
        [("01055507777".to_string(), "안녕 ".to_string())]
    );
}

/// The drawn key is smaller than the area that answers to it.
#[test]
fn every_typing_key_can_be_touched_over_at_least_64_pixels() {
    let mut p = lived_in();
    p.tap("Messages");
    p.tap("Mina Park");
    p.tap("Write a message");
    let mut pads = 0;
    for _ in 0..4 {
        let d = p.see();
        let keys: Vec<_> = d
            .targets
            .iter()
            .filter(|t| t.2.y > 400 && t.2.w <= 160)
            .collect();
        assert!(keys.len() >= 16, "{d:#?}");
        for (label, seen, whole) in keys {
            assert!(whole.w >= 64 && whole.h >= 64, "{label} {whole:?}");
            assert_eq!(seen, whole, "{label} is partly hidden");
        }
        pads += 1;
        let mode = ["Abc", "abc", "ABC", "123", "가나다"]
            .into_iter()
            .find(|m| d.targets.iter().any(|t| t.0 == *m && t.2.y < 720));
        p.tap(mode.unwrap_or_else(|| panic!("no mode key in {d:#?}")));
    }
    assert_eq!(pads, 4);
    // The very corner of a key works, right beside its neighbours.
    let mut p = lived_in();
    p.tap("Phone");
    p.tap("Dial a number");
    let five = p.target("5");
    p.tap_at(five.x + 1, five.y + 1);
    p.tap_at(five.right() - 2, five.bottom() - 2);
    p.sees("55");
}

#[test]
fn a_failed_message_is_retried_both_ways() {
    for touch in [false, true] {
        let mut p = lived_in();
        if touch {
            p.tap("Messages");
            p.tap("Mina Park");
            p.tap("Can Jun come as well?");
        } else {
            p.keys(&[DOWN, SELECT, DOWN, DOWN, SELECT, UP, SELECT]);
        }
        let retry = Request::Phone(PhoneRequest::RetrySms { id: 5 });
        assert_eq!(p.services.asked(|r| *r == retry), 1);
        assert!(!p.shows("Not delivered."));
        assert!(texts(&p).is_empty(), "a retry is not a second message");
    }
}

#[test]
fn a_refused_text_stays_in_the_field() {
    let mut p = lived_in();
    p.keys(&[DOWN, SELECT, DOWN, DOWN, SELECT]);
    p.type_keys("44 444");
    p.services.refuse = Some(Fault::NoNetwork);
    p.keys(&[SELECT, SELECT]);
    p.sees("There's no network here.");
    p.sees("Your text is still here.");
    p.sees("Hi");
    p.services.refuse = None;
    p.keys(&[SELECT, SELECT]);
    assert_eq!(texts(&p).len(), 2);
    assert!(p.services.messages.iter().any(|m| m.text == "Hi"));
    p.sees("Write a message");
}

#[test]
fn a_text_without_an_answer_is_never_repeated() {
    let mut p = lived_in();
    p.keys(&[DOWN, SELECT, DOWN, DOWN, SELECT]);
    p.type_keys("44 444");
    p.silent = true;
    p.keys(&[SELECT, SELECT, SELECT, SELECT, SELECT]);
    p.sees("Sending…");
    p.wait(11 * SECOND);
    p.sees("Check the conversation before sending again.");
    p.sees("Hi");
    p.pending.clear();
    p.silent = false;
    p.wait(30 * SECOND);
    assert!(
        texts(&p).is_empty(),
        "nothing is sent behind the user's back"
    );
}

#[test]
fn drafts_survive_leaving_and_locking() {
    let mut p = lived_in();
    p.keys(&[DOWN, SELECT, DOWN, DOWN, SELECT]);
    p.type_keys("44 444");
    p.wait(70 * SECOND);
    p.on("off");
    p.key(UP);
    p.hold(SELECT, 700 * MS);
    p.on("conversation");
    p.sees("Hi");
    p.key(BACK);
    p.on("messages");
    p.key(END);
    p.on("home");
    p.keys(&[SELECT, DOWN, DOWN, SELECT]);
    p.sees("Hi");
}

#[test]
fn reading_marks_as_read_and_a_new_text_appears() {
    let mut p = lived_in();
    p.sees("2 unread");
    p.keys(&[DOWN, SELECT, DOWN, SELECT]);
    p.sees("책 반납해야 해");
    p.services.receive("01055509999", "지금 가도 돼?", NOW + 5);
    p.wait(6 * SECOND);
    p.sees("지금 가도 돼?");
    p.key(END);
    assert!(!p.shows("unread"));
}

#[test]
fn a_new_text_does_not_light_the_screen() {
    let mut p = lived_in();
    p.key(END);
    p.services.receive(DAD, "Dinner!", NOW + 5);
    p.wait(5 * SECOND);
    p.on("off");
    p.key(UP);
    p.sees("3 unread");
}

#[test]
fn a_conversation_is_deleted_after_asking() {
    let mut p = lived_in();
    p.keys(&[DOWN, SELECT, DOWN, DOWN, LEFT_SOFT]);
    p.on("person");
    p.pick("Delete conversation");
    p.on("confirm");
    p.key(SELECT);
    p.on("person");
    assert!(p.services.messages.iter().any(|m| m.number == MINA));
    p.pick("Delete conversation");
    p.keys(&[UP, SELECT]);
    p.on("messages");
    p.sees("Deleted.");
    assert!(!p.shows("Mina Park"));
}

#[test]
fn senders_without_a_number_offer_no_reply_call_or_contact() {
    for (sender, name, why) in [
        (SHOP, SHOP, "uses a name instead of a number"),
        ("", "Unknown", "number is hidden"),
    ] {
        let mut p = empty();
        p.services.receive(sender, "Hello from a machine", NOW);
        p.wait(SECOND);
        p.keys(&[DOWN, SELECT]);
        p.pick(name);
        p.on("conversation");
        p.sees(why);
        for absent in ["Write a message", "Send"] {
            assert!(!p.see().targets.iter().any(|t| t.0 == absent));
        }
        p.type_keys("234");
        p.key(CALL);
        assert!(dials(&p).is_empty() && texts(&p).is_empty());
        p.key(LEFT_SOFT);
        p.on("person");
        for absent in ["Call", "Message", "Add to contacts"] {
            assert!(!p.see().targets.iter().any(|t| t.0 == absent));
        }
        // The exact sender is still the key for reading and deleting.
        let read = Request::Data(DataRequest::MarkRead {
            number: sender.into(),
        });
        assert_eq!(p.services.asked(|r| *r == read), 1);
        p.keys(&[SELECT, UP, SELECT]);
        assert!(p.services.messages.is_empty());

        let mut p = empty();
        ring(&mut p, sender);
        p.sees(name);
        p.key(END);
        assert!(!p.see().targets.iter().any(|t| t.0 == "Call again"));
    }
}

// Contacts

#[test]
fn contacts_by_keypad() {
    let mut p = empty();
    p.keys(&[DOWN, DOWN, SELECT]);
    p.sees("No contacts yet.");
    p.key(SELECT);
    p.keys(&[SELECT, SELECT, SELECT]);
    p.sees("Enter a name.");
    p.sees("Use digits");
    p.type_keys("2 66");
    p.key(SELECT);
    p.type_keys("112");
    p.key(SELECT);
    p.key(SELECT);
    p.on("contacts");
    p.sees("Saved.");
    assert_eq!(p.services.contacts[0].name, "An");
    assert_eq!(p.services.contacts[0].number, "112");
    p.pick("An");
    p.pick("Edit");
    p.type_keys("3");
    p.keys(&[SELECT, SELECT, SELECT]);
    p.on("person");
    p.sees("And");
    p.pick("Delete contact");
    p.keys(&[UP, SELECT]);
    p.on("contacts");
    assert!(p.services.contacts.is_empty());
}

#[test]
fn contacts_by_touch() {
    let mut p = empty();
    p.tap("Contacts");
    p.tap("New contact");
    for key in ["abc", "mno", "mno"] {
        p.tap(key);
    }
    // The number field is the second one.
    let fields: Vec<_> = p
        .see()
        .targets
        .iter()
        .filter(|t| t.0.is_empty())
        .map(|t| t.1)
        .collect();
    p.tap_at(fields[1].x + 40, fields[1].y + 20);
    tap_digits(&mut p, "119");
    p.tap("Save");
    p.on("contacts");
    p.tap("An");
    p.tap("Delete contact");
    p.tap("Delete");
    p.on("contacts");
    assert!(p.services.contacts.is_empty());
}

#[test]
fn unsaved_changes_are_not_lost_by_accident() {
    for leave in [BACK, END] {
        let mut p = lived_in();
        p.keys(&[DOWN, DOWN, SELECT, SELECT]);
        p.type_keys("2");
        p.key(leave);
        p.on("confirm");
        p.key(SELECT);
        p.on("edit-contact");
        p.key(leave);
        p.keys(&[UP, SELECT]);
        p.on(if leave == BACK { "contacts" } else { "home" });
    }
}

#[test]
fn saving_that_fails_keeps_the_form() {
    for (fault, text) in [
        (Fault::Full, "Your contacts are full."),
        (Fault::Storage, "Couldn't save."),
    ] {
        let mut p = lived_in();
        p.keys(&[DOWN, DOWN, SELECT, SELECT]);
        p.type_keys("2");
        p.key(SELECT);
        p.type_keys("119");
        p.services.refuse = Some(fault);
        p.keys(&[SELECT, SELECT]);
        p.on("edit-contact");
        p.sees(text);
        p.sees("119");
    }
}

#[test]
fn five_hundred_contacts_scroll_jump_and_drag() {
    let mut services = Services::empty();
    for i in 0..500 {
        let first = char::from(b'A' + (i / 20) as u8);
        services.contacts.push(contact(
            i + 1,
            &format!("{first}lex {i:03}"),
            &format!("0491{i:06}"),
        ));
    }
    let mut p = Phone::new(services);
    p.keys(&[DOWN, DOWN, SELECT]);
    p.type_keys("9");
    p.sees("Wlex 440");
    p.type_keys("9");
    p.sees("Wlex 441");
    p.type_keys("2");
    p.sees("Alex 000");
    p.hold(DOWN, 3 * SECOND);
    let far = p.see().texts;
    assert!(
        !far.iter().any(|t| t == "Alex 000"),
        "holding an arrow scrolls"
    );
    p.drag((200, 600), (200, 200));
    p.on("contacts");
    let d = p.see();
    assert!(d.focus.is_some_and(|f| f.h > 40));
    assert_ne!(d.texts, far);
}

#[test]
fn long_histories_load_as_they_are_read() {
    let mut services = Services::empty();
    for i in 0..100u32 {
        services.messages.push(Message {
            id: i + 1,
            number: MINA.into(),
            text: format!("Message {i}"),
            time: NOW - u64::from(100 - i) * 60,
            state: MessageState::ReceivedRead,
        });
    }
    let mut p = Phone::new(services);
    p.keys(&[DOWN, SELECT, DOWN, SELECT]);
    p.sees("Message 99");
    assert!(!p.shows("Message 60"));
    for _ in 0..99 {
        p.key(UP);
        let d = p.see();
        assert!(d.focus.is_some_and(|f| f.h > 40));
    }
    p.key(UP);
    assert!(p.see().targets.iter().any(|t| t.0 == "Message 0"));
}

/// Text and bubble must be measured with the same line breaks.
#[test]
fn long_texts_stay_inside_their_bubble() {
    let numbered =
        |n: u32, word: &str| -> String { (1..=n).map(|i| format!("{word} {i:03} ")).collect() };
    let (paper, card) = (0xf3f4f1, 0xe4e7e3);
    for text in [
        numbered(25, "잔액"),
        numbered(20, "abcde"),
        numbered(9, "AVAVA Wo. To"),
        "가".repeat(100),
        "W".repeat(90),
    ] {
        for large_text in [true, false] {
            let mut services = Services::empty();
            services.settings.large_text = large_text;
            services.receive("Bank 24", &text, NOW);
            let mut p = Phone::new(services);
            p.keys(&[DOWN, SELECT, DOWN, SELECT, UP]);
            p.on("conversation");
            // Out of the way of the scroll bar, whose colour is another.
            p.draw();
            let rows: Vec<&[u32]> = p.pixels.chunks(WIDTH).map(|r| &r[..470]).collect();
            // Rows of the bubble, without its rounded corners.
            let bubble: Vec<usize> = (124..640)
                .filter(|y| rows[*y][20..200].iter().filter(|x| **x == card).count() > 60)
                .collect();
            let (first, last) = (bubble[0], bubble[bubble.len() - 1]);
            assert!(last - first > 80, "{text}");
            for (y, row) in rows.iter().enumerate().take(last - 20).skip(first + 20) {
                let edge = row.iter().rposition(|x| *x != paper).unwrap();
                assert_eq!(row[edge], card, "row {y} of {text:?}, large {large_text}");
            }
            // The last line of text comes close to the bottom edge.
            let ink = |y: &usize| rows[*y][30..].contains(&0x141b1d);
            let lowest = (first..last).rfind(ink).unwrap();
            assert!(
                last - lowest < 30,
                "{} empty rows under {text:?}",
                last - lowest
            );
        }
    }
}

/// Memory is limited, so a very long history is cut and says so.
#[test]
fn a_huge_history_stays_bounded() {
    let mut services = Services::empty();
    for i in 0..1000u32 {
        services.messages.push(Message {
            id: i + 1,
            number: MINA.into(),
            text: format!("Message {i}"),
            time: NOW - u64::from(1000 - i) * 60,
            state: MessageState::ReceivedRead,
        });
    }
    let mut p = Phone::new(services);
    p.keys(&[DOWN, SELECT, DOWN, SELECT]);
    for _ in 0..305 {
        p.key(UP);
    }
    p.sees("Older messages are kept but not shown here.");
    assert!(p.services.log.len() < 100);
}

// Settings

#[test]
fn every_setting_is_saved() {
    let mut p = lived_in();
    p.keys(&[DOWN, DOWN, DOWN, SELECT]);
    p.pick("Text size");
    p.pick("Appearance");
    p.on("appearance");
    for (name, theme) in [
        ("Dark", Theme::Dark),
        ("Terminal", Theme::Terminal),
        ("Light", Theme::Light),
        ("Terminal", Theme::Terminal),
    ] {
        p.focus(name, if name == "Light" { UP } else { DOWN });
        p.key(SELECT);
        assert_eq!(p.services.settings.theme, theme);
        p.on("appearance");
        p.sees("In use");
    }
    p.key(BACK);
    p.pick("24-hour clock");
    p.pick("Time zone");
    p.focus("+ 1 hour", RIGHT);
    p.keys(&[SELECT, SELECT]);
    p.focus("+ 15 min", DOWN);
    p.key(SELECT);
    p.sees("UTC+2:15");
    p.sees("It is now 11:56 am");
    p.pick("Save");
    p.focus("Language", UP);
    p.key(SELECT);
    p.sees("설정");
    assert_eq!(
        p.services.settings,
        Settings {
            language: Language::Korean,
            large_text: false,
            theme: Theme::Terminal,
            clock_24h: false,
            utc_offset_minutes: 135,
        }
    );
    let mut t = lived_in();
    t.tap("Settings");
    for label in [
        "Text size",
        "24-hour clock",
        "Appearance",
        "Dark",
        "Terminal",
    ] {
        t.tap(label);
    }
    assert_eq!(t.services.settings.theme, Theme::Terminal);
    t.tap("Back");
    t.tap("Time zone");
    t.tap("− 15 min");
    t.tap("Save");
    t.tap("Language");
    assert_eq!(t.services.settings.utc_offset_minutes, -15);
    assert_eq!(t.services.settings.language, Language::Korean);
}

#[test]
fn a_setting_that_cannot_be_saved_goes_back() {
    let mut p = lived_in();
    p.keys(&[DOWN, DOWN, DOWN, SELECT]);
    p.services.refuse = Some(Fault::Storage);
    p.pick("Text size");
    p.sees("Couldn't change the setting.");
    p.sees("Large");
}

#[test]
fn unknown_settings_are_never_overwritten() {
    let mut services = Services::lived_in();
    services.down.data = true;
    let mut p = Phone::new(services);
    p.keys(&[DOWN, DOWN, DOWN, SELECT]);
    p.sees("This can't be shown right now.");
    for _ in 0..8 {
        p.keys(&[SELECT, DOWN]);
    }
    assert_eq!(
        p.services
            .asked(|r| matches!(r, Request::Data(DataRequest::SetSettings { .. }))),
        0
    );
}

// What counts as seen

#[test]
fn a_text_opened_right_after_the_call_list_counts_as_read() {
    let mut p = lived_in();
    p.tap("Phone");
    p.key(BACK);
    p.tap("Messages");
    p.tap("김민준");
    p.on("conversation");
    p.keys(&[BACK, BACK]);
    p.on("home");
    p.wait(SECOND);
    assert!(!p.shows("1 missed") && !p.shows("2 unread"));
}

#[test]
fn a_late_answer_about_one_conversation_says_nothing_about_another() {
    let mut p = lived_in();
    let time = p.wall_offset;
    p.services.receive(MINA, "See you", time);
    p.services.notes |= notify::MESSAGES_CHANGED;
    p.wait(SECOND);
    let is_mark = |r: &Request| matches!(r, Request::Data(DataRequest::MarkRead { .. }));
    p.tap("Messages");
    // The first answer is held back until the other conversation is open.
    p.hold_back = Some(is_mark);
    p.tap("Mina Park");
    p.key(BACK);
    p.tap("김민준");
    p.on("conversation");
    p.keys(&[BACK, BACK]);
    p.wait(SECOND);
    assert_eq!(p.held.len(), 2, "both are to be marked, without waiting");
    p.hold_back = None;
    for out in std::mem::take(&mut p.held) {
        let reply = p.services.answer(&out.request, p.now);
        p.app.reply(out.ticket, reply);
    }
    p.wait(SECOND);
    p.on("home");
    assert!(!p.shows("unread"));
}

// Location

/// "Last sent" is only ever what the network accepted.
#[test]
fn sharing_says_what_was_sent_and_what_was_not() {
    let (early, late) = (NOW - 7200, NOW - 1500);
    let (failed, unknown) = (Some(Fault::NoNetwork), Some(Fault::Unavailable));
    let didnt = "Last try: 09:16. It didn't go through. The phone will try again.";
    let partly = "The latest one didn't go to everyone.";
    let maybe = "Last try: 09:16. It may not have gone through. The phone will try again.";
    let maybe_partly = "The latest one may not have gone to everyone.";
    let never = "Nothing sent yet.";
    for (tried, sent, fault, says, problem) in [
        (None, None, None, never, None),
        (Some(late), Some(late), None, "Last sent: 09:16", None),
        (Some(late), None, failed, never, Some(didnt)),
        (
            Some(late),
            Some(early),
            failed,
            "Last sent: 07:41",
            Some(didnt),
        ),
        (
            Some(late),
            Some(late + 5),
            failed,
            "Last sent: 09:16",
            Some(partly),
        ),
        // A restart forgot what became of it.
        (Some(late), None, unknown, never, Some(maybe)),
        (
            Some(late),
            Some(early),
            unknown,
            "Last sent: 07:41",
            Some(maybe),
        ),
        (
            Some(late),
            Some(late),
            unknown,
            "Last sent: 09:16",
            Some(maybe_partly),
        ),
        // On its way, or not known: nothing is claimed.
        (Some(late), Some(early), None, "Last sent: 07:41", None),
        (Some(late), None, None, never, None),
        // Not even tried, for example without a position.
        (
            None,
            None,
            failed,
            never,
            Some("The last try didn't go through. The phone will try again."),
        ),
        // Stored when nobody knew the time of the try.
        (
            Some(early + 1),
            Some(early),
            failed,
            "Last sent: 07:41",
            Some("The last try didn't go through. The phone will try again."),
        ),
        (
            Some(early),
            Some(early),
            failed,
            "Last sent: 07:41",
            Some(partly),
        ),
    ] {
        let mut services = Services::lived_in();
        services.sharing.enabled = true;
        services.sharing.recipients = vec![1, 2];
        services.sharing.last_tried = tried;
        services.sharing.last_sent = sent;
        services.location_fault = fault;
        let mut p = Phone::new(services);
        p.keys(&[DOWN, DOWN, DOWN, SELECT]);
        p.pick("Location sharing");
        p.sees(says);
        for text in [
            didnt,
            partly,
            maybe,
            maybe_partly,
            "The last try didn't go through. The phone will try again.",
        ] {
            assert_eq!(
                p.shows(text),
                problem == Some(text),
                "{text} {tried:?} {sent:?}"
            );
        }
        assert_eq!(p.shows("Last sent"), sent.is_some());
        check(&mut p, "what was sent");
    }
}

/// Someone who shared by mistake can take it back at once, whatever is said.
#[test]
fn stopping_can_be_touched_as_soon_as_sharing_is_on() {
    let faults = [None, Some(Fault::Unavailable)];
    for theme in [Theme::Light, Theme::Dark, Theme::Terminal] {
        for (language, large_text) in [
            (Language::English, true),
            (Language::English, false),
            (Language::Korean, true),
            (Language::Korean, false),
        ] {
            for (fault, refuse) in faults.into_iter().flat_map(|f| faults.map(|r| (f, r))) {
                let mut services = Services::lived_in();
                services.settings.theme = theme;
                services.settings.language = language;
                services.settings.large_text = large_text;
                services.location_fault = fault;
                services.last_tried = fault.map(|_| NOW - 1500);
                let mut p = Phone::new(services);
                let say = |english, korean| match language {
                    Language::English => english,
                    Language::Korean => korean,
                };
                let stop = say("Stop sharing", "공유 중지");
                p.keys(&[DOWN, DOWN, DOWN, SELECT]);
                p.pick(say("Location sharing", "위치 공유"));
                p.focus(say("People", "받는 사람"), UP);
                p.key(SELECT);
                p.pick("Mina Park");
                p.key(LEFT_SOFT);
                p.pick(say("Start sharing", "공유 시작"));
                agree(&mut p, say("Start sharing", "공유 시작"));
                p.on("location");
                let looks = format!("{theme:?} {language:?} {large_text} {fault:?} {refuse:?}");
                let whole = |p: &Phone, when: &str| {
                    let r = p.target(stop);
                    assert!(r.h >= 60, "{when} {r:?} {looks}");
                };
                whole(&p, "started");
                p.services.refuse = refuse;
                p.tap(say("Send now", "지금 보내기"));
                whole(&p, "sent now");
                p.services.refuse = Some(Fault::Unavailable);
                p.tap(stop);
                assert!(p.services.sharing.enabled);
                whole(&p, "could not stop");
                p.services.refuse = None;
                p.tap(stop);
                assert!(!p.services.sharing.enabled, "{looks}");
            }
        }
    }
}

#[test]
fn sharing_is_chosen_shown_everywhere_and_stopped() {
    let mut p = lived_in();
    p.keys(&[DOWN, DOWN, DOWN, SELECT]);
    p.pick("Location sharing");
    p.sees("Sharing is off.");
    p.pick("Start sharing");
    p.sees("Choose at least one person first.");
    p.focus("People", UP);
    p.key(SELECT);
    p.on("recipients");
    p.pick("Mina Park");
    p.key(LEFT_SOFT);
    p.pick("How often");
    p.sees("Every 2 hours");
    p.pick("Start sharing");
    p.on("confirm");
    p.sees("Mina Park will get a text with your location now");
    p.key(SELECT);
    p.on("location");
    assert!(!p.services.sharing.enabled, "the safe answer comes first");
    p.pick("Start sharing");
    p.keys(&[UP, SELECT]);
    p.on("location");
    assert!(p.services.sharing.enabled);
    assert_eq!(p.services.sharing.recipients, [3]);
    assert_eq!(p.services.sharing.interval_minutes, 120);
    p.pick("Send now");
    p.sees("Your location is being sent.");
    let sharing = p.services.sharing.clone();

    for (name, go) in journeys() {
        let mut services = Services::lived_in();
        services.sharing = sharing.clone();
        let mut q = Phone::new(services);
        go(&mut q);
        q.on(name);
        if name != "off" {
            q.sees("Sharing location");
        }
    }

    p.focus("Stop sharing", UP);
    p.key(SELECT);
    p.sees("Sharing stopped.");
    assert!(!p.services.sharing.enabled && p.services.sharing.recipients.is_empty());
    assert!(!p.see().texts.iter().any(|t| t == "Sharing location"));
}

/// Read aloud, for every choice in both languages.
#[test]
fn sharing_question_reads_well_for_every_interval() {
    let choices = [
        ("every 15 min", "15분마다"),
        ("every 30 min", "30분마다"),
        ("every hour", "1시간마다"),
        ("every 2 hours", "2시간마다"),
        ("every 4 hours", "4시간마다"),
        ("every 8 hours", "8시간마다"),
        ("every 12 hours", "12시간마다"),
        ("once a day", "하루에 한 번"),
    ];
    let minutes = [15, 30, 60, 120, 240, 480, 720, 1440];
    for (minutes, (english, korean)) in minutes.into_iter().zip(choices) {
        for language in [Language::English, Language::Korean] {
            let mut services = lived_in().services;
            services.settings.language = language;
            services.sharing.recipients = vec![1];
            services.sharing.interval_minutes = minutes;
            let mut p = Phone::new(services);
            p.keys(&[DOWN, DOWN, DOWN, SELECT]);
            if language == Language::English {
                p.pick("Location sharing");
                p.pick("Start sharing");
                p.sees(&format!(
                    "Dad will get a text with your location now, then {english} until you stop."
                ));
            } else {
                p.pick("위치 공유");
                p.pick("공유 시작");
                p.sees(&format!(
                    "Dad에게 지금 내 위치를 문자로 보내고, 중지할 때까지 {korean} 보냅니다."
                ));
            }
        }
    }
}

#[test]
fn several_recipients_are_named_in_a_sentence() {
    let mut p = lived_in();
    p.keys(&[DOWN, DOWN, DOWN, SELECT]);
    p.pick("Location sharing");
    for (person, sentence) in [
        ("Dad", "Dad will get a text"),
        ("Grandma Rose", "Dad and Grandma Rose will get a text"),
        (
            "Mina Park",
            "Dad, Grandma Rose and Mina Park will get a text",
        ),
    ] {
        p.focus("People", UP);
        p.key(SELECT);
        p.pick(person);
        p.key(BACK);
        p.pick("Start sharing");
        p.sees(sentence);
        p.key(BACK);
    }
}

#[test]
fn at_most_ten_people_can_be_chosen() {
    let mut p = lived_in();
    for i in 0..12 {
        let extra = contact(
            20 + i,
            &format!("Friend {i:02}"),
            &format!("04915701{i:02}"),
        );
        p.services.contacts.push(extra);
    }
    p.app.notified(notify::CONTACTS_CHANGED);
    p.keys(&[DOWN, DOWN, DOWN, SELECT]);
    p.pick("Location sharing");
    p.key(SELECT);
    for _ in 0..11 {
        p.keys(&[SELECT, DOWN]);
    }
    p.sees("You can choose up to 10 people.");
    p.key(BACK);
    p.sees("10 people");
}

/// Stopping can take a while. It is only called done once it is.
#[test]
fn stopping_is_not_claimed_before_it_is_confirmed() {
    let mut p = lived_in();
    p.services.sharing.enabled = true;
    p.services.sharing.recipients = vec![1];
    p.app.notified(notify::SHARING_CHANGED);
    p.serve();
    p.keys(&[DOWN, DOWN, DOWN, SELECT]);
    p.pick("Location sharing");
    p.silent = true;
    p.pick("Stop sharing");
    let revoke = p
        .pending
        .iter()
        .find(|o| o.request == Request::Location(LocationRequest::Revoke));
    assert_eq!(revoke.map(|o| o.timeout), Some(12 * SECOND));
    for _ in 0..13 {
        p.sees("Stopping…");
        p.sees("Sharing location");
        p.sees("Sharing is on.");
        p.wait(SECOND);
    }
    p.pending.clear();
    p.wait(2 * SECOND);
    p.sees("Sharing may still be on.");
    p.sees("Sharing location");
    p.silent = false;
    p.wait(20 * SECOND);
    let asked = |r: &Request| *r == Request::Location(LocationRequest::Status);
    assert!(p.services.asked(asked) >= 2, "the truth is read again");
}

#[test]
fn service_codes_are_refused_plainly() {
    let mut p = lived_in();
    p.services.refuse = Some(Fault::Invalid);
    p.type_keys("*#06#");
    p.key(CALL);
    p.on("call-failed");
    p.sees("Codes with * or # don't work on this phone.");
}

#[test]
fn sharing_by_touch() {
    let mut p = lived_in();
    p.tap("Settings");
    p.tap("Location sharing");
    p.tap("People");
    p.tap("Dad");
    p.tap("Done");
    p.tap("Start sharing");
    p.tap("Start sharing");
    assert_eq!(p.services.sharing.recipients, [1]);
    p.wait(6 * SECOND);
    p.drag((200, 600), (200, 300));
    p.tap("Stop sharing");
    assert!(!p.services.sharing.enabled);
}

#[test]
fn sharing_that_may_still_be_on_is_never_hidden() {
    let mut services = Services::lived_in();
    services.sharing.enabled = true;
    services.sharing.recipients = vec![1];
    services.down.location = true;
    // The data service still knows.
    let mut p = Phone::new(services);
    p.wait(3 * SECOND);
    p.sees("Sharing location");
    p.keys(&[DOWN, DOWN, DOWN, SELECT]);
    p.pick("Location sharing");
    p.pick("Stop sharing");
    p.sees("Sharing may still be on.");
    p.sees("Sharing location");
    p.services.down.location = false;
    p.wait(20 * SECOND);
    p.pick("Stop sharing");
    p.sees("Sharing stopped.");

    let mut services = Services::lived_in();
    services.down.location = true;
    services.down.data = true;
    let mut p = Phone::new(services);
    p.wait(3 * SECOND);
    p.sees("Sharing unknown");
}

// Everything, with everything

#[test]
fn any_service_can_fail_and_return() {
    for down in [
        Down {
            data: true,
            ..Down::default()
        },
        Down {
            phone: true,
            ..Down::default()
        },
        Down {
            location: true,
            ..Down::default()
        },
        Down {
            data: true,
            phone: true,
            location: true,
        },
    ] {
        for (name, go) in journeys().into_iter().take(18) {
            let mut p = lived_in();
            go(&mut p);
            p.services.down = down;
            p.app.notified(!0xffff);
            p.wait(3 * SECOND);
            p.key(DOWN);
            assert!(p.see().focus.is_some(), "{name} {down:?}");
            p.services.down = Down::default();
            p.wait(20 * SECOND);
            p.key(UP);
            let d = p.see();
            assert!(
                !d.texts.iter().any(|t| t.contains("can't be shown")),
                "{name} {down:?}: {d:?}"
            );
        }
    }
}

/// Checks that hold on every lit screen.
fn check(p: &mut Phone, what: &str) {
    let d = p.see();
    if d.screen == "off" {
        return;
    }
    let focus = d
        .focus
        .unwrap_or_else(|| panic!("{what}: no focus on {}", d.screen));
    assert!(
        focus.w >= 64 && focus.h >= 40,
        "{what}: focus {focus:?} on {}",
        d.screen
    );
    for (label, _, whole) in &d.targets {
        assert!(
            whole.w >= 64 && whole.h >= 64,
            "{what}: {label} is {whole:?} on {}",
            d.screen
        );
    }
    assert!(d.cut.is_empty(), "{what}: {:?} on {}", d.cut, d.screen);
    // Drawing only the changes gives the same picture as drawing everything.
    p.draws_true();
    // The focus is painted in its own colour.
    let ink = match p.services.settings.theme {
        Theme::Light => 0x1c2b30,
        Theme::Dark => 0xe3e8e3,
        Theme::Terminal => 0x6cf598,
    };
    let painted = (focus.y..focus.bottom())
        .flat_map(|y| (focus.x..focus.right()).map(move |x| (x, y)))
        .filter(|(x, y)| p.pixels[*y as usize * WIDTH + *x as usize] == ink)
        .count();
    assert!(
        painted > 200,
        "{what}: focus is not visible on {}",
        d.screen
    );
    // Text can have that colour too, so there must also be an unbroken edge.
    let edge = (focus.y..focus.bottom()).any(|y| {
        let row = &p.pixels[y as usize * WIDTH..][focus.x as usize..focus.right() as usize];
        row.split(|x| *x != ink).any(|run| run.len() >= 40)
    });
    assert!(edge, "{what}: focus has no outline on {}", d.screen);
}

#[test]
fn every_screen_takes_every_key() {
    let codes = (1..=120).chain([TOUCH, 330, 0, 511, u16::MAX]);
    let codes: Vec<u16> = codes.collect();
    for (name, go) in journeys() {
        for &code in &codes {
            let mut p = lived_in();
            go(&mut p);
            p.on(name);
            p.key(code);
            check(&mut p, &format!("{name} + {code}"));
        }
    }
}

#[test]
fn every_screen_fits_in_every_look() {
    for language in [Language::English, Language::Korean] {
        for large_text in [true, false] {
            for theme in [Theme::Dark, Theme::Light, Theme::Terminal] {
                for (name, go) in journeys() {
                    // Journeys look for English words, so change after them.
                    let mut p = lived_in();
                    go(&mut p);
                    p.services.settings = Settings {
                        language,
                        large_text,
                        theme,
                        clock_24h: false,
                        utc_offset_minutes: 0,
                    };
                    p.app.notified(notify::SETTINGS_CHANGED);
                    p.wait(SECOND);
                    for key in [UP, DOWN, DOWN] {
                        check(
                            &mut p,
                            &format!("{name} {language:?} large {large_text} {theme:?}"),
                        );
                        p.key(key);
                    }
                }
            }
        }
    }
}

/// Every place that shows a time says that it is unknown, or shows nothing, and
/// never the time that stands for "unknown".
#[test]
fn an_unknown_time_is_never_shown_as_a_time() {
    for (language, unknown) in [
        (Language::English, "Time unknown"),
        (Language::Korean, "시간 모름"),
    ] {
        for large_text in [true, false] {
            for theme in [Theme::Dark, Theme::Light, Theme::Terminal] {
                for (name, go) in journeys() {
                    let what = format!("{name} {language:?} large {large_text} {theme:?}");
                    let mut services = Services::lived_in();
                    // One round went out, the next one failed.
                    services.sharing = Sharing {
                        enabled: true,
                        recipients: vec![1],
                        interval_minutes: 60,
                        last_tried: Some(NOW),
                        last_sent: Some(NOW),
                    };
                    let mut p = Phone::new(services);
                    go(&mut p);
                    p.on(name);
                    p.services.settings = Settings {
                        language,
                        large_text,
                        theme,
                        clock_24h: false,
                        utc_offset_minutes: 0,
                    };
                    p.forget_time(false);
                    let texts = p.see().texts;
                    // A clock, a date in 1970, or a day.
                    for text in &texts {
                        for bad in [
                            "1970",
                            "12:0",
                            "AM",
                            "PM",
                            "오전",
                            "오후",
                            "January",
                            " Jan",
                            "1월",
                            "Today",
                            "오늘",
                            "It is now",
                            "지금 시각",
                        ] {
                            assert!(!text.contains(bad), "{what}: {text}");
                        }
                    }
                    let says = texts.iter().filter(|t| t.contains(unknown)).count();
                    let wanted = match name {
                        "home" | "lock" => 1..=1,
                        // Entries, bubbles, and the last round.
                        "phone" | "messages" | "conversation" => 2..=20,
                        "location" => 1..=1,
                        _ => 0..=20,
                    };
                    assert!(wanted.contains(&says), "{what}: {texts:?}");
                    for key in [UP, DOWN, DOWN] {
                        check(&mut p, &what);
                        p.key(key);
                    }
                }
            }
        }
    }
}

/// Who called is told by the number alone if nobody saved it.
#[test]
fn an_unknown_time_never_cuts_a_number_in_the_call_list() {
    let longest = [
        "888888888888888",
        "+888888888888888",
        "01088888888",
        "0488888888",
    ];
    for (language, unknown) in [
        (Language::English, "Time unknown"),
        (Language::Korean, "시간 모름"),
    ] {
        for large_text in [true, false] {
            for theme in [Theme::Dark, Theme::Light, Theme::Terminal] {
                let mut services = Services::lived_in();
                services.settings.language = language;
                services.settings.large_text = large_text;
                services.settings.theme = theme;
                let mut calls = services.calls[..4].to_vec();
                for (i, (call, number)) in calls.iter_mut().zip(longest).enumerate() {
                    call.number = number.into();
                    call.seconds = [0, 1260, 36_000, 0][i];
                    call.kind = [
                        CallKind::Rejected,
                        CallKind::Incoming,
                        CallKind::Outgoing,
                        CallKind::Missed,
                    ][i];
                }
                services.calls = calls;
                let mut p = Phone::new(services);
                p.key(SELECT);
                p.on("phone");
                p.forget_time(false);
                let what = format!("{language:?} large {large_text} {theme:?}");
                let texts = p.see().texts;
                for number in [longest[0], longest[1], "010-8888-8888", "0488 888 888"] {
                    assert!(texts.iter().any(|t| t == number), "{what}: {texts:?}");
                }
                // The second line may be shortened, but never the first.
                for text in p.see().shortened {
                    assert!(text.ends_with(unknown), "{what}: {text} is cut");
                }
                // All rows alike: the kind, the length if there is one, the time.
                let ends = texts
                    .iter()
                    .filter(|t| t.ends_with(&format!(" · {unknown}")));
                assert_eq!(ends.count(), 4, "{what}: {texts:?}");
                assert!(!texts.iter().any(|t| t == unknown), "{what}: {texts:?}");
                check(&mut p, &what);
            }
        }
    }
}

/// The same with a known time, however long it is. Whatever else may be cut.
#[test]
fn a_known_time_never_cuts_an_unsaved_number_in_the_call_list() {
    const DAY: u64 = 86_400;
    let long_name = "Grandma Rose from the swimming club";
    let mut moved = 0;
    for language in [Language::English, Language::Korean] {
        for large_text in [true, false] {
            for theme in [Theme::Dark, Theme::Light, Theme::Terminal] {
                for clock_24h in [true, false] {
                    for ago in [60, DAY, 5 * DAY, 200 * DAY, 370 * DAY] {
                        let mut services = Services::lived_in();
                        services.settings = Settings {
                            language,
                            large_text,
                            theme,
                            clock_24h,
                            utc_offset_minutes: 0,
                        };
                        services.contacts[0].name = long_name.into();
                        let numbers = [
                            DAD,
                            "01088888888",
                            "+61488888888",
                            "888888888888888",
                            "+888888888888888",
                        ];
                        let first = services.calls[0].clone();
                        services.calls = numbers
                            .iter()
                            .enumerate()
                            .map(|(i, number)| CallRecord {
                                id: i as Id + 1,
                                number: (*number).into(),
                                kind: CallKind::Incoming,
                                time: NOW - ago - i as u64,
                                seconds: 36_000,
                                ..first.clone()
                            })
                            .collect();
                        let settings = services.settings;
                        let mut p = Phone::new(services);
                        p.key(SELECT);
                        p.on("phone");
                        let what = format!("{settings:?} {ago}");
                        let d = p.see();
                        for number in ["010-8888-8888", numbers[2], numbers[3], numbers[4]] {
                            assert!(d.texts.iter().any(|t| t == number), "{what}: {number}");
                            assert!(
                                !d.shortened.iter().any(|t| t == number),
                                "{what}: {number} is cut"
                            );
                        }
                        // The saved name keeps its time beside it: no more than the
                        // four numbers may have it below.
                        let below = d.texts.iter().filter(|t| t.matches(" · ").count() == 2);
                        let below = below.count();
                        assert!(below <= 4, "{what}: {:?}", d.texts);
                        assert!(d.shortened.iter().any(|t| t == long_name), "{what}");
                        moved += below;
                        check(&mut p, &what);
                    }
                }
            }
        }
    }
    assert!(moved > 0);
}

/// The failed round is one second later than the last good one, whatever that is.
#[test]
fn a_failed_round_without_a_time_is_told_without_one() {
    for (language, wanted) in [
        (
            Language::English,
            "The last try didn't go through. The phone will try again.",
        ),
        (
            Language::Korean,
            "마지막 시도에서 보내지 못했습니다. 다시 시도합니다.",
        ),
    ] {
        for large_text in [true, false] {
            for theme in [Theme::Dark, Theme::Light, Theme::Terminal] {
                let mut services = Services::lived_in();
                services.sharing.enabled = true;
                services.sharing.recipients = vec![1];
                services.location_fault = Some(Fault::Invalid);
                let mut p = Phone::new(services);
                p.keys(&[DOWN, DOWN, DOWN, SELECT]);
                p.pick("Location sharing");
                p.services.settings.language = language;
                p.services.settings.large_text = large_text;
                p.services.settings.theme = theme;
                p.forget_time(false);
                p.services.sharing.last_sent = Some(UNKNOWN_TIME);
                p.services.sharing.last_tried = Some(UNKNOWN_TIME + 1);
                p.app.notified(notify::SHARING_CHANGED);
                p.wait(SECOND);
                let said = p.see().texts.join(" ");
                assert!(said.contains(wanted), "{said}");
                check(&mut p, wanted);
            }
        }
    }
}

/// A received text has the network's time although the phone has none.
#[test]
fn a_known_time_is_shown_in_full_while_now_is_unknown() {
    let mut p = lived_in();
    p.keys(&[DOWN, SELECT, DOWN, DOWN, SELECT]);
    p.on("conversation");
    p.forget_time(true);
    let texts = p.see().texts;
    assert!(texts.iter().any(|t| t.contains("Dec 2026")), "{texts:?}");
    // Up to the text that was sent before.
    p.keys(&[UP, UP, UP, UP, UP]);
    p.sees("Time unknown · Sent");
    // Nothing on the screen changes with the minute, so it sleeps on.
    let mut q = lived_in();
    q.forget_time(true);
    q.app.input(&[]);
    q.draw();
    let before = q.pixels.clone();
    q.clock = true;
    // The next notification or key brings the time.
    q.key(DOWN);
    assert!(
        q.pixels != before && q.shows("09:4") && !q.shows("Time unknown"),
        "the clock appears once it is known: {:?}",
        q.see().texts
    );
}

/// A text or missed call is noticed on whatever screen the person is on.
#[test]
fn unread_and_missed_show_on_every_screen() {
    for theme in [Theme::Light, Theme::Dark, Theme::Terminal] {
        for (name, go) in journeys() {
            for sharing in [false, true] {
                let mut services = Services::lived_in();
                services.settings.theme = theme;
                services.sharing.enabled = sharing;
                services.sharing.recipients = vec![1];
                // Nothing waiting yet.
                for m in &mut services.messages {
                    if m.state == MessageState::ReceivedUnread {
                        m.state = MessageState::ReceivedRead;
                    }
                }
                services.calls.iter_mut().for_each(|c| c.unseen = false);
                let mut p = Phone::new(services);
                go(&mut p);
                p.wait(SECOND);
                p.draw();
                assert!(!p.shows("unread") && !p.shows("missed"), "{name}");
                let before = p.pixels.clone();
                let screen = p.screen();
                p.services.receive("01055508888", "On my way", NOW + 1);
                p.services.calls[0].kind = CallKind::Missed;
                p.services.calls[0].unseen = true;
                p.services.notes |= notify::CALLS_CHANGED;
                p.wait(SECOND);
                p.draw();
                assert_eq!(p.screen(), screen, "nothing pops up");
                if screen == "off" {
                    // Seen when it is next lit.
                    p.key(DOWN);
                    p.draw();
                }
                let words = theme == Theme::Terminal && !matches!(name, "home" | "lock" | "off");
                // Beside "Sharing location" there is only room for the sum.
                let sum = words && sharing && name != "phone";
                let new = match (sum, words) {
                    (true, _) => "2 new",
                    (_, true) => "1 new",
                    _ => "1 unread",
                };
                assert!(p.shows(new), "{name} {theme:?}: {:?}", p.see().texts);
                // The call log is itself the place where a missed call is seen.
                if name != "phone" && !sum {
                    assert!(p.shows("1 missed"), "{name} {theme:?}: {:?}", p.see().texts);
                }
                assert_eq!(p.shows("Sharing"), sharing || name == "location", "{name}");
                if !matches!(name, "home" | "lock" | "off") {
                    let top = 44 * WIDTH;
                    assert!(before[..top] != p.pixels[..top], "{name} {theme:?}");
                }
                check(&mut p, name);
            }
        }
        // And without touching the phone at all, once it is woken.
        let mut services = Services::lived_in();
        services.settings.theme = theme;
        let mut p = Phone::new(services);
        p.wait(70 * SECOND);
        p.key(DOWN);
        p.on("lock");
        p.sees("unread");
        p.sees("missed");
    }
}

/// Words a child can read, not signs, beside everything else that may be there.
#[test]
fn the_terminal_status_bar_uses_words() {
    let bar = |unread: u32, missed: u32, sharing, language, clock_24h| {
        let mut services = Services::lived_in();
        services.settings.theme = Theme::Terminal;
        services.settings.language = language;
        services.settings.clock_24h = clock_24h;
        services.sharing.enabled = sharing;
        services.sharing.recipients = vec![1];
        services.messages.clear();
        services.calls.clear();
        for i in 0..unread {
            services.receive(DAD, "Hello", NOW - u64::from(i));
        }
        for id in 0..missed {
            services.calls.push(CallRecord {
                id: id + 1,
                number: MINA.into(),
                kind: CallKind::Missed,
                time: NOW,
                seconds: 0,
                unseen: true,
            });
        }
        let mut p = Phone::new(services);
        p.keys(&[DOWN, DOWN, SELECT]);
        p.on("contacts");
        check(&mut p, "status bar");
        p.see().texts
    };
    use Language::*;
    let has = |texts: &[String], text: &str| {
        assert!(texts.iter().any(|t| t == text), "no {text:?} in {texts:?}");
    };
    let t = bar(2, 1, false, English, true);
    has(&t, "2 new 1 missed");
    has(&bar(2, 0, false, English, true), "2 new");
    has(&bar(0, 1, false, English, true), "1 missed");
    let t = bar(2, 1, true, English, true);
    // Being located stays spelled out; the counts are added up instead.
    has(&t, "3 new");
    has(&t, "[@ Sharing location]");
    let t = bar(2, 0, true, English, false);
    has(&t, "2 new");
    has(&t, "[@ Sharing location]");
    let t = bar(2, 1, true, Korean, true);
    has(&t, "[@ 위치 공유 중]");
    has(&t, "새 소식 3");
    let t = bar(2, 1, true, Korean, false);
    has(&t, "새 소식 3");
    has(&t, "[@ 위치 공유 중]");
    let t = bar(120, 120, true, English, false);
    has(&t, "99+ new");
    assert!(t.iter().any(|t| t.starts_with("[@ Sharing")));
}

/// The look must not change what anything does.
#[test]
fn every_flow_works_in_the_terminal_look() {
    THEME.set(Theme::Terminal);
    let flows: &[(&str, fn())] = &[
        (
            "home_shows_time_date_and_counts",
            home_shows_time_date_and_counts,
        ),
        (
            "the_clock_moves_with_the_minute",
            the_clock_moves_with_the_minute,
        ),
        (
            "call_by_keypad_shows_every_state",
            call_by_keypad_shows_every_state,
        ),
        ("call_by_touch", call_by_touch),
        (
            "dialling_is_never_blocked_by_network_state",
            dialling_is_never_blocked_by_network_state,
        ),
        (
            "dialling_is_sent_even_when_the_phone_service_seemed_down",
            dialling_is_sent_even_when_the_phone_service_seemed_down,
        ),
        ("failures_are_said_plainly", failures_are_said_plainly),
        (
            "an_empty_number_is_not_dialled",
            an_empty_number_is_not_dialled,
        ),
        ("a_held_zero_writes_plus", a_held_zero_writes_plus),
        (
            "incoming_calls_are_answered_and_declined_both_ways",
            incoming_calls_are_answered_and_declined_both_ways,
        ),
        (
            "a_press_meant_for_the_screen_before_does_not_answer",
            a_press_meant_for_the_screen_before_does_not_answer,
        ),
        (
            "a_call_returns_to_the_screen_it_interrupted",
            a_call_returns_to_the_screen_it_interrupted,
        ),
        (
            "a_restarted_interface_finds_the_call_in_progress",
            a_restarted_interface_finds_the_call_in_progress,
        ),
        (
            "a_dead_phone_service_does_not_trap_the_user_in_a_call",
            a_dead_phone_service_does_not_trap_the_user_in_a_call,
        ),
        (
            "the_phone_locks_and_only_a_hold_opens_it",
            the_phone_locks_and_only_a_hold_opens_it,
        ),
        (
            "the_dialler_is_reachable_from_the_lock_screen",
            the_dialler_is_reachable_from_the_lock_screen,
        ),
        (
            "a_pocket_cannot_unlock_dial_or_answer",
            a_pocket_cannot_unlock_dial_or_answer,
        ),
        (
            "a_locked_phone_answers_after_a_hold_and_locks_again",
            a_locked_phone_answers_after_a_hold_and_locks_again,
        ),
        ("an_idle_phone_sleeps", an_idle_phone_sleeps),
        (
            "text_by_keypad_in_english_and_korean",
            text_by_keypad_in_english_and_korean,
        ),
        ("text_by_touch_in_korean", text_by_touch_in_korean),
        (
            "every_typing_key_can_be_touched_over_at_least_64_pixels",
            every_typing_key_can_be_touched_over_at_least_64_pixels,
        ),
        (
            "a_failed_message_is_retried_both_ways",
            a_failed_message_is_retried_both_ways,
        ),
        (
            "a_refused_text_stays_in_the_field",
            a_refused_text_stays_in_the_field,
        ),
        (
            "a_text_without_an_answer_is_never_repeated",
            a_text_without_an_answer_is_never_repeated,
        ),
        (
            "drafts_survive_leaving_and_locking",
            drafts_survive_leaving_and_locking,
        ),
        (
            "reading_marks_as_read_and_a_new_text_appears",
            reading_marks_as_read_and_a_new_text_appears,
        ),
        (
            "a_new_text_does_not_light_the_screen",
            a_new_text_does_not_light_the_screen,
        ),
        (
            "a_conversation_is_deleted_after_asking",
            a_conversation_is_deleted_after_asking,
        ),
        (
            "senders_without_a_number_offer_no_reply_call_or_contact",
            senders_without_a_number_offer_no_reply_call_or_contact,
        ),
        ("contacts_by_keypad", contacts_by_keypad),
        ("contacts_by_touch", contacts_by_touch),
        (
            "unsaved_changes_are_not_lost_by_accident",
            unsaved_changes_are_not_lost_by_accident,
        ),
        (
            "saving_that_fails_keeps_the_form",
            saving_that_fails_keeps_the_form,
        ),
        (
            "five_hundred_contacts_scroll_jump_and_drag",
            five_hundred_contacts_scroll_jump_and_drag,
        ),
        (
            "long_histories_load_as_they_are_read",
            long_histories_load_as_they_are_read,
        ),
        ("a_huge_history_stays_bounded", a_huge_history_stays_bounded),
        (
            "a_setting_that_cannot_be_saved_goes_back",
            a_setting_that_cannot_be_saved_goes_back,
        ),
        (
            "unknown_settings_are_never_overwritten",
            unknown_settings_are_never_overwritten,
        ),
        (
            "sharing_is_chosen_shown_everywhere_and_stopped",
            sharing_is_chosen_shown_everywhere_and_stopped,
        ),
        (
            "sharing_question_reads_well_for_every_interval",
            sharing_question_reads_well_for_every_interval,
        ),
        (
            "several_recipients_are_named_in_a_sentence",
            several_recipients_are_named_in_a_sentence,
        ),
        (
            "at_most_ten_people_can_be_chosen",
            at_most_ten_people_can_be_chosen,
        ),
        (
            "stopping_is_not_claimed_before_it_is_confirmed",
            stopping_is_not_claimed_before_it_is_confirmed,
        ),
        (
            "service_codes_are_refused_plainly",
            service_codes_are_refused_plainly,
        ),
        ("sharing_by_touch", sharing_by_touch),
        (
            "sharing_that_may_still_be_on_is_never_hidden",
            sharing_that_may_still_be_on_is_never_hidden,
        ),
        (
            "any_service_can_fail_and_return",
            any_service_can_fail_and_return,
        ),
    ];
    for (name, flow) in flows {
        println!("{name}");
        flow();
    }
}

struct Random(u64);

impl Random {
    fn below(&mut self, n: u64) -> u64 {
        self.0 = self
            .0
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        (self.0 >> 33) % n
    }
}

/// Random input, services failing at random, answers lost, late or wrong.
#[test]
fn random_use_never_breaks_it() {
    let common = [
        SELECT, SELECT, SELECT, UP, DOWN, LEFT, RIGHT, BACK, CALL, END, LEFT_SOFT, RIGHT_SOFT,
        DELETE,
    ];
    for seed in 0..24 {
        let mut r = Random(seed);
        let mut p = lived_in();
        for step in 0..1500 {
            match r.below(20) {
                0..=8 => p.key(common[r.below(13) as usize]),
                9..=11 => p.key(r.below(130) as u16),
                12..=14 => p.tap_at(r.below(500) as i32 - 10, r.below(820) as i32 - 10),
                15 => p.drag(
                    (r.below(480) as i32, r.below(800) as i32),
                    (r.below(480) as i32, r.below(800) as i32),
                ),
                16 => p.wait(r.below(3000) * MS),
                17 => {
                    p.services.down = Down {
                        data: r.below(4) == 0,
                        phone: r.below(4) == 0,
                        location: r.below(4) == 0,
                    };
                    p.services.refuse = (r.below(4) == 0).then_some(Fault::Storage);
                    p.services.recovered = r.below(4) == 0;
                    p.services.messages_full = r.below(4) == 0;
                    p.services.slow_to_end = r.below(4) == 0;
                    p.services.knows_calls = r.below(4) != 0;
                    p.services.dies_on_hang_up = r.below(3) as u32;
                    p.app.notified(r.below(1 << 23));
                }
                18 => {
                    let number = [MINA, DAD, "", SHOP][r.below(4) as usize].to_string();
                    // Now and then for longer than a wish to end a call holds.
                    if r.below(8) == 0 {
                        p.wait(70 * SECOND);
                    }
                    let call = match r.below(4) {
                        0 => CallState::Idle,
                        1 => CallState::Incoming { number },
                        2 => CallState::Active {
                            number,
                            since: p.now,
                        },
                        _ => CallState::Ended {
                            number,
                            reason: EndReason::Busy,
                            seconds: 3,
                        },
                    };
                    p.services.set_call(call);
                    p.wait(SECOND);
                }
                _ => {
                    // Raw events in no sensible order, and an answer of the wrong kind.
                    let events: Vec<(u16, u16, i32)> = (0..8)
                        .map(|_| {
                            (
                                r.below(4) as u16,
                                [0, 1, 28, 330, 272][r.below(5) as usize],
                                r.below(900) as i32 - 50,
                            )
                        })
                        .collect();
                    p.events(&events);
                    p.app
                        .reply(r.below(3000) as u32, Ok(Reply::Data(DataReply::Done)));
                    p.key(SELECT);
                }
            }
            if step % 10 == 0 {
                check(&mut p, &format!("seed {seed} step {step}"));
            }
        }
    }
}

#[test]
fn odd_displays_and_values_do_not_panic() {
    for (w, h) in [
        (0, 0),
        (1, 1),
        (100, 90),
        (240, 320),
        (800, 480),
        (1080, 2400),
    ] {
        let mut app = littleos_ui::App::new(w, h);
        app.advance(u64::MAX - 5, u64::MAX);
        app.deadline();
        app.notified(u64::MAX);
        let mut pixels = vec![0; (w * h) as usize];
        app.render(&mut pixels, w as usize);
        // A buffer smaller than promised is not written past its end.
        app.invalidate();
        app.render(&mut [0; 7], w as usize);
    }
}
