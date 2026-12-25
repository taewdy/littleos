//! Every chunking of representative dialogues, and generated and damaged input.
mod common;
use common::*;
use littleos_abi::manifest::Program;
use littleos_proto::*;
use littleos_telephony::Now;
use littleos_telephony::phone::{Action, Phone};
use std::collections::VecDeque;

/// Runs a dialogue. The result is grouped into data requests, replies and
/// writes: how these interleave depends on when we look. Each step is an optional request and what the modem says.
/// `cut` splits the modem's bytes in that step, or every byte alone.
fn run(
    steps: &[(Option<PhoneRequest>, String)],
    cut: Option<(usize, usize)>,
    single: bool,
) -> Vec<String> {
    let mut store = Store::default();
    let mut phone = Phone::new(Now {
        monotonic: 0,
        wall: WALL,
    });
    let mut log = vec![];
    let mut time = 0;
    let mut drain = |phone: &mut Phone, now| {
        while let Some(action) = phone.next_action() {
            match action {
                Action::Write(bytes) => log.push(format!("W{}", String::from_utf8(bytes).unwrap())),
                Action::Data(request) => {
                    log.push(format!("D{request:?}"));
                    phone.data_reply(store.ask(request), now);
                }
                Action::Reply { token, reply } => log.push(format!("R{token}{reply:?}")),
                // How often a change is signalled may depend on when we look.
                Action::Notify { .. } => {}
                Action::Discard => panic!("the port takes everything here"),
            }
        }
    };
    phone.link(
        true,
        Now {
            monotonic: 0,
            wall: WALL,
        },
    );
    for (i, (request, bytes)) in steps.iter().enumerate() {
        // Past the settling time and the shortest poll.
        time += SECOND / 2;
        let now = Now {
            monotonic: time,
            wall: WALL,
        };
        phone.tick(now);
        drain(&mut phone, now);
        if let Some(request) = request {
            let sender = if *request == PhoneRequest::Position {
                Program::Location
            } else {
                Program::Ui
            };
            phone.request(sender, i as u64, request.clone(), now);
            drain(&mut phone, now);
        }
        let bytes = bytes.as_bytes();
        let chunks: Vec<&[u8]> = match cut {
            _ if single => bytes.chunks(1).collect(),
            Some((step, at)) if step == i => vec![&bytes[..at], &bytes[at..]],
            _ => vec![bytes],
        };
        for chunk in chunks {
            phone.bytes(chunk, now);
            drain(&mut phone, now);
        }
    }
    log.sort_by_key(|entry| entry.chars().next());
    log
}

fn dialogues() -> Vec<Vec<(Option<PhoneRequest>, String)>> {
    let lines = |l: &str| {
        l.split('|')
            .map(|l| format!("\r\n{l}\r\n"))
            .collect::<String>()
    };
    let mut start = vec![(None, lines("+CSQ: 25,0|OK"))];
    // Answers to the whole start sequence, given at once.
    start.push((
        None,
        lines(
            "OK|OK|+CPIN: READY|OK|001010000000001|OK|OK|+CSMS: 1,1,1|OK|OK|OK|OK|OK|+CREG: 1,1|OK|OK|+CSQ: 20,0|OK",
        ),
    ));
    let with = |steps: Vec<(Option<PhoneRequest>, String)>| [start.clone(), steps].concat();
    let long = "0123456789".repeat(20);
    let parts = parts(&long, 9);
    vec![
        with(vec![
            (
                Some(PhoneRequest::Dial {
                    number: "000".into(),
                }),
                lines("+CREG: 5|OK"),
            ),
            (None, lines("+CLCC: 1,0,3,0,0,\"000\",129|RING|OK|OK")),
            (None, lines("+CSQ: 3,0|OK|+CLCC: 1,0,0,0,0,\"000\",129|OK")),
            (
                Some(PhoneRequest::Tone { digit: b'5' }),
                lines("OK|+CREG: 2|NO CARRIER"),
            ),
        ]),
        with(vec![
            (None, lines("RING|+CLIP: \"+61491570156\",145,,,,0")),
            (
                Some(PhoneRequest::Answer),
                lines("OK|+CCWA: \"+61491570157\",145,1,"),
            ),
            (None, lines("OK")),
            (Some(PhoneRequest::HangUp), lines("OK")),
            (None, lines("OK")),
        ]),
        with(vec![
            (
                Some(PhoneRequest::SendSms {
                    number: NUMBER.into(),
                    text: long,
                }),
                format!(
                    "\r\n> {}\r\n> {}",
                    lines("+CMGS: 7|OK"),
                    lines("+CMGS: 8|OK")
                ),
            ),
            (None, lines(&format!("{}|OK|{}|OK", cds(8, 0), cds(7, 0)))),
        ]),
        // Each step answers only what was already asked, as a modem would.
        with(vec![
            (
                Some(PhoneRequest::SendSms {
                    number: NUMBER.into(),
                    text: "x".into(),
                }),
                format!("{}\r\n> ", lines(&parts[1])),
            ),
            (None, lines("+CMGS: 7|OK")),
            (None, lines("OK")),
            (
                Some(PhoneRequest::Position),
                format!(
                    "junk\u{0}\u{FF}{}",
                    lines(&format!(
                        "+LGNSS: 1,-33.856800,151.215300,12,1766620800|{}|OK",
                        parts[0]
                    ))
                ),
            ),
            (None, lines("OK")),
            (None, lines("+CMT: ,9|00")),
            (None, lines("OK")),
        ]),
    ]
}

#[test]
fn chunking_never_matters() {
    for (i, steps) in dialogues().into_iter().enumerate() {
        let whole = run(&steps, None, false);
        assert!(whole.len() > 15, "dialogue {i} ran: {whole:#?}");
        assert_eq!(run(&steps, None, true), whole, "dialogue {i}, single bytes");
        for (step, (_, bytes)) in steps.iter().enumerate() {
            for at in 0..=bytes.len() {
                assert_eq!(
                    run(&steps, Some((step, at)), false),
                    whole,
                    "dialogue {i}, step {step}, byte {at}"
                );
            }
        }
    }
}

#[test]
fn the_dialogues_reach_their_ends() {
    let logs: Vec<String> = dialogues()
        .iter()
        .map(|d| run(d, None, false).concat())
        .collect();
    assert!(logs[0].contains("kind: Outgoing"), "{}", logs[0]);
    assert!(
        logs[1].contains("kind: Missed") && logs[1].contains("kind: Incoming"),
        "{}",
        logs[1]
    );
    assert!(logs[2].contains("state: Delivered"), "{}", logs[2]);
    assert!(
        logs[3].contains("Position(Fix") && logs[3].contains("AT+CNMA=2"),
        "{}",
        logs[3]
    );
}

/// Everything written must be one well-formed command, or a PDU after a prompt.
fn check_written(bytes: &[u8]) {
    let text = std::str::from_utf8(bytes).unwrap();
    if text == "\u{1B}" {
        return;
    }
    if let Some(pdu) = text.strip_suffix('\u{1A}') {
        return assert!(pdu.bytes().all(|b| b.is_ascii_hexdigit()));
    }
    let command = text.strip_suffix('\r').unwrap();
    let command = command.strip_prefix('\u{1B}').unwrap_or(command);
    assert!(command.starts_with("AT"));
    assert!(command.bytes().all(|b| matches!(b, b'0'..=b'9' | b'A'..=b'Z' | b'+' | b'=' | b',' | b'?' | b';' | b'*' | b'#')), "{command:?}");
}

#[test]
fn random_events_keep_every_promise() {
    let vocabulary: Vec<String> = [
        "OK",
        "OK",
        "OK",
        "ERROR",
        "+CME ERROR: 30",
        "+CMS ERROR: 500",
        "NO CARRIER",
        "BUSY",
        "NO ANSWER",
        "RING",
        "+CLIP: \"+61491570156\",145",
        "+CCWA: \"5550100\",129,1,",
        "+CREG: 1",
        "+CREG: 2",
        "+CREG: 1,5",
        "+CSQ: 14,0",
        "+CPIN: READY",
        "+CPIN: SIM PIN",
        "+CLCC: 1,0,0,0,0,\"000\",129",
        "+CLCC: 1,1,4,0,0",
        "+CLCC: 2,1,5,0,0,\"5550101\",129",
        "+CMGS: 5",
        "+CMGS: 6",
        "+LGNSS: 0",
        "+LGNSS: 1,1.000000,2.000000,3,4",
        "+CMT: ,5",
        "00",
        "+CLCC: ,,,,,",
        "+CREG:",
        "+CMGS:",
    ]
    .into_iter()
    .map(|l| format!("\r\n{l}\r\n"))
    .chain([
        "\r\n> ".to_string(),
        "x\u{0}y".into(),
        "\"".into(),
        "z".repeat(600),
    ])
    .chain((0..3).map(|i| format!("\r\n{}\r\n", parts(&"0123456789".repeat(40), 3)[i])))
    .chain([5, 6].map(|r| format!("\r\n{}\r\n", cds(r, 0))))
    .chain([format!("\r\n{}\r\n", cmt("한글"))])
    .collect();

    for seed in 1..=200u64 {
        let mut random = Random(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15));
        let mut time = 0;
        let mut store = Store::default();
        let mut phone = Phone::new(Now {
            monotonic: 0,
            wall: WALL,
        });
        let mut open: Vec<u64> = vec![];
        let mut token = 0;
        let mut asked: VecDeque<DataRequest> = VecDeque::new();
        for _ in 0..1000 {
            let now = Now {
                monotonic: time,
                wall: WALL + time / SECOND,
            };
            match random.below(20) {
                0..=8 => {
                    let mut line = vocabulary[random.below(vocabulary.len())]
                        .clone()
                        .into_bytes();
                    if random.below(10) == 0 {
                        let at = random.below(line.len());
                        line[at] = random.below(256) as u8;
                    }
                    phone.bytes(&line, now);
                }
                9..=11 => {
                    // The usual good answer to what is in flight.
                    phone.bytes(b"\r\n+CSQ: 20,0\r\n\r\n+CPIN: READY\r\n\r\n+CREG: 1,1\r\n\r\n+CMGS: 5\r\n\r\nOK\r\n", now);
                }
                12..=14 => {
                    let request = match random.below(9) {
                        0 => PhoneRequest::Status,
                        1 | 2 => PhoneRequest::Dial {
                            number: "000".into(),
                        },
                        3 => PhoneRequest::Answer,
                        4 => PhoneRequest::HangUp,
                        5 => PhoneRequest::Tone { digit: b'#' },
                        6 => PhoneRequest::SendSms {
                            number: NUMBER.into(),
                            text: "x".repeat(random.below(400) + 1),
                        },
                        7 => PhoneRequest::RetrySms {
                            id: random.below(9) as Id,
                        },
                        _ => PhoneRequest::Position,
                    };
                    let sender = if request == PhoneRequest::Position {
                        Program::Location
                    } else {
                        Program::Ui
                    };
                    token += 1;
                    open.push(token);
                    phone.request(sender, token, request, now);
                }
                15 => phone.link(random.below(4) != 0, now),
                16 => {
                    store.fault = [None, None, Some(Fault::Storage), Some(Fault::Unavailable)]
                        [random.below(4)]
                }
                _ => time += [SECOND / 10, SECOND, 7 * SECOND, 70 * SECOND][random.below(4)],
            }
            let now = Now {
                monotonic: time,
                wall: WALL + time / SECOND,
            };
            phone.tick(now);
            loop {
                while let Some(action) = phone.next_action() {
                    match action {
                        Action::Write(bytes) => {
                            check_written(&bytes);
                        }
                        Action::Discard => panic!("the port takes everything here"),
                        Action::Data(request) => asked.push_back(request),
                        Action::Reply { token, .. } => {
                            let at = open
                                .iter()
                                .position(|t| *t == token)
                                .expect("answered twice");
                            open.remove(at);
                        }
                        Action::Notify { program, .. } => {
                            assert!(matches!(program, Program::Ui | Program::Location));
                        }
                    }
                }
                assert!(asked.len() <= 1, "one data request at a time");
                let Some(request) = asked.pop_front() else {
                    break;
                };
                phone.data_reply(store.ask(request), now);
            }
            assert!(
                phone.next_deadline().is_none_or(|at| at > time),
                "seed {seed}: busy loop"
            );
        }
        // With everything quiet and storage back, every request is answered and
        // no message is left in between.
        store.fault = None;
        phone.link(
            false,
            Now {
                monotonic: time,
                wall: WALL,
            },
        );
        for _ in 0..200 {
            let now = Now {
                monotonic: time,
                wall: WALL,
            };
            phone.tick(now);
            while let Some(action) = phone.next_action() {
                match action {
                    Action::Data(request) => phone.data_reply(store.ask(request), now),
                    Action::Reply { token, .. } => open.retain(|t| *t != token),
                    _ => {}
                }
            }
            time += SECOND;
        }
        assert!(open.is_empty(), "seed {seed}: unanswered {open:?}");
        assert!(
            store
                .messages
                .iter()
                .all(|m| m.state != MessageState::Sending),
            "seed {seed}"
        );
    }
}

#[test]
fn random_bytes_never_panic() {
    let mut random = Random(77);
    let mut rig = Rig::ready();
    for _ in 0..20_000 {
        let bytes: Vec<u8> = (0..random.below(40))
            .map(|_| random.below(256) as u8)
            .collect();
        rig.phone.bytes(&bytes, rig.now());
        rig.run();
        rig.written.clear();
        if random.below(50) == 0 {
            rig.wait(SECOND);
        }
    }
    // It still works afterwards.
    rig.link(false);
    rig.link(true);
    rig.written.clear();
    rig.wait(SECOND);
    rig.start();
}
