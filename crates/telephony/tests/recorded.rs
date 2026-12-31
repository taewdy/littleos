//! What the phone says to a modem, recorded before the rules and the AT dialogue
//! were separated. These files must not change with the way the code is divided,
//! only with a decision to say something else.
//!
//! To record again: `RECORD=1 cargo test -p littleos-telephony --test recorded`.
use littleos_abi as abi;
use littleos_proto as proto;
use littleos_telephony as telephony;

mod driver {
    use super::{abi, proto, telephony};
    include!("recorded/driver.rs");
}

use abi::manifest::Program;
use driver::World;
use proto::PhoneRequest;
use std::fmt::Write as _;

const SECOND: u64 = 1_000_000_000;
const NUMBER: &str = "+61491570156";
const HELLO: &str = "00040B911694510751F600006221012191000005C8329BFD06";

fn compare(name: &str, now: &str) {
    let path = format!("{}/tests/recorded/{name}.txt", env!("CARGO_MANIFEST_DIR"));
    if std::env::var_os("RECORD").is_some() {
        return std::fs::write(path, now).unwrap();
    }
    let before = std::fs::read_to_string(path).unwrap();
    for (i, (a, b)) in before.lines().zip(now.lines()).enumerate() {
        assert_eq!(a, b, "{name}, line {}", i + 1);
    }
    assert_eq!(before, now, "{name}");
}

fn started() -> World {
    let mut world = World::new(1);
    world.link(true);
    world.settle();
    world.pass(SECOND / 5);
    world.settle();
    world
}

fn text(world: &mut World, text: &str) {
    let (number, text) = (NUMBER.into(), text.into());
    world.ask(Program::Ui, PhoneRequest::SendSms { number, text });
}

fn dial(world: &mut World, number: &str) {
    let number = number.into();
    world.ask(Program::Ui, PhoneRequest::Dial { number });
}

/// Every write, in order, for dialogues that people know.
#[test]
fn dialogues() {
    let mut all = String::new();
    let mut add = |name: &str, act: &dyn Fn(&mut World)| {
        let mut world = started();
        let before = if name == "start" {
            0
        } else {
            world.bytes.len()
        };
        act(&mut world);
        writeln!(all, "[{name}]\n{}", &world.bytes[before..]).unwrap();
    };
    add("start", &|_| {});
    add("outgoing call", &|w| {
        dial(w, NUMBER);
        w.settle();
        w.far_end(Some(3), "");
        w.pass(SECOND);
        w.settle();
        w.far_end(Some(0), "");
        w.pass(SECOND);
        w.settle();
        w.ask(Program::Ui, PhoneRequest::Tone { digit: b'#' });
        w.settle();
        w.ask(Program::Ui, PhoneRequest::HangUp);
        w.settle();
    });
    add("incoming call, then a second caller", &|w| {
        w.ring(NUMBER);
        w.ask(Program::Ui, PhoneRequest::Answer);
        w.settle();
        w.ring("+61491570157");
        w.settle();
        w.far_end(None, "NO CARRIER");
        w.settle();
    });
    add("incoming call rejected", &|w| {
        w.ring(NUMBER);
        w.ask(Program::Ui, PhoneRequest::HangUp);
        w.settle();
    });
    add("000 while a text waits for its prompt", &|w| {
        text(w, "Hello");
        w.serve();
        dial(w, "000");
        w.settle();
        w.ask(Program::Ui, PhoneRequest::HangUp);
        w.settle();
    });
    add("000 while a text has no answer", &|w| {
        text(w, "Hello");
        w.serve();
        w.answer();
        dial(w, "000");
        w.pass(2 * SECOND);
        w.settle();
    });
    add("a text in two parts and its reports", &|w| {
        text(w, &"안녕하세요 ".repeat(14));
        w.settle();
        w.report(1);
        w.settle();
        w.report(2);
        w.settle();
    });
    add("a text arrives twice, and one that is damaged", &|w| {
        w.deliver(HELLO);
        w.settle();
        w.deliver(HELLO);
        w.settle();
        w.deliver("00");
        w.settle();
    });
    add("End pressed, then the modem goes and returns", &|w| {
        dial(w, NUMBER);
        w.settle();
        w.ask(Program::Ui, PhoneRequest::HangUp);
        w.link(false);
        w.link(true);
        w.settle();
        w.pass(SECOND / 5);
        w.settle();
    });
    add("a modem that says nothing", &|w| {
        w.ask(Program::Location, PhoneRequest::Position);
        w.pass(20 * SECOND);
    });
    compare("dialogues", &all);
}

fn digest(text: &str) -> u64 {
    let step = |hash: u64, byte: u8| (hash ^ u64::from(byte)).wrapping_mul(0x100_0000_01B3);
    text.bytes().fold(0xCBF2_9CE4_8422_2325, step)
}

/// All actions, their order and the deadlines of runs that nobody planned.
#[test]
#[ignore = "generated input: run it through tools/guard.py"]
fn generated() {
    let mut all = String::new();
    let mut bytes = String::new();
    for seed in 0..400 {
        let world = World::run(seed, 1000);
        writeln!(all, "{seed} {:016x}", digest(&world.trace)).unwrap();
        bytes += &world.bytes;
    }
    for wanted in [
        "ATD+",
        "ATA\\r",
        "AT+CHUP",
        "AT+CHLD=0",
        "AT+VTS=5",
        "AT+CNMA=1",
        "AT+CNMA=2",
        "AT+CMGS=",
        "\\u{1a}",
        "\\u{1b}\"",
        "\\u{8}",
        "AT+LGNSS?",
        "discard",
        "AT+CNMI",
    ] {
        assert!(bytes.matches(wanted).count() > 20, "{wanted} is rare");
    }
    compare("generated", &all);
}
