//! The messages about calls, texts, the network and the SIM.
mod common;

use common::*;
use littleos_qmi::Error;
use littleos_qmi::nas::{self, Registration, Serving, Signal, Time, Voice};
use littleos_qmi::qmi::Message;
use littleos_qmi::uim::Sim;
use littleos_qmi::voice::{self, Calls, Number, State};
use littleos_qmi::wms::{self, Arrival, Cause, Stored};

type Fields<'a> = &'a [(u8, &'a [u8])];

fn on<T>(bytes: &[u8], parse: impl Fn(&Message) -> T) -> T {
    parse(&Message::parse(bytes).unwrap())
}

#[test]
fn every_sample_is_read() {
    for s in samples() {
        assert_eq!(s.parse(&s.bytes()), Ok(()), "{:x}", s.id);
    }
}

#[test]
fn every_cut_of_every_message() {
    for s in samples() {
        let good = s.bytes();
        for cut in 0..good.len() {
            assert_eq!(
                s.parse(&good[..cut]),
                Err(Error::Length),
                "{:x} {cut}",
                s.id
            );
        }
    }
}

/// The lengths around it agree, so only the reader of the value can notice.
#[test]
fn every_cut_and_extra_byte_of_every_field() {
    for s in samples() {
        for at in 0..s.fields.len() {
            let change = |value: Vec<u8>| {
                let mut fields: Vec<_> = s.fields.clone();
                fields[at].1 = value;
                let fields: Vec<_> = fields.iter().map(|(id, v)| (*id, &v[..])).collect();
                let bytes = message(s.kind, s.id, &fields);
                assert_eq!(
                    s.parse(&bytes),
                    Err(Error::Length),
                    "{:x} {fields:x?}",
                    s.id
                );
            };
            let good = &s.fields[at].1;
            for cut in 0..good.len() {
                change(good[..cut].to_vec());
            }
            change([&good[..], &[0]].concat());
        }
    }
}

/// Every byte at these places belongs to a length or a count.
#[test]
fn every_length_and_count_wrong_by_one() {
    for (number, field, places) in [
        (0, 1, &[0][..]),
        (0, 2, &[0, 3, 18]),
        (1, 0, &[0]),
        (1, 1, &[0, 3, 18]),
        (3, 0, &[6, 7]),
        (6, 1, &[0, 1, 2, 3]),
        (7, 1, &[2, 3]),
        (8, 1, &[4]),
        (8, 2, &[4]),
        (9, 0, &[4]),
        (10, 1, &[4]),
        (16, 1, &[8, 14, 21, 38, 51]),
        (17, 0, &[8, 14, 21, 38, 51]),
    ] {
        let samples = samples();
        let s = &samples[number];
        for place in places {
            for wrong in [-1i8 as u8, 1] {
                let mut fields = s.fields.clone();
                let byte = &mut fields[field].1[*place];
                *byte = byte.wrapping_add(wrong);
                let fields: Vec<_> = fields.iter().map(|(id, v)| (*id, &v[..])).collect();
                let result = s.parse(&message(s.kind, s.id, &fields));
                assert!(result.is_err(), "{number} {field} {place} {wrong}");
            }
        }
    }
}

/// No parser takes a message of another kind or id, or a refusal for an answer.
#[test]
fn only_the_right_message() {
    for s in samples() {
        for kind in [0, 2, 4] {
            for id in 0..=0x100 {
                if (kind, id) == (s.kind, s.id) {
                    continue;
                }
                let bytes = message(kind, id, &[OK]);
                let result = s.parse(&bytes);
                // Some are both an answer and an event, and lack their field here.
                assert!(
                    matches!(result, Err(Error::Unknown | Error::Missing))
                        || id == 0x4F
                        || id == 0x51,
                    "{kind} {id:x} {result:?}"
                );
            }
        }
        if s.kind == RESPONSE {
            let bytes = message(s.kind, s.id, &[(2, &[1, 0, 3, 0])]);
            let result = s.parse(&bytes);
            // `sent` gives the cause.
            assert!(
                matches!(result, Err(Error::Refused(3))) || s.id == 0x20,
                "{result:?}"
            );
        }
    }
}

fn call(id: u8, state: u8, kind: u8, direction: u8) -> [u8; 7] {
    [id, state, kind, direction, 4, 0, 0]
}

fn listed(calls: &[[u8; 7]], numbers: Option<&[u8]>) -> Vec<u8> {
    let mut list = vec![calls.len() as u8];
    list.extend(calls.as_flattened());
    let mut fields: Vec<(u8, &[u8])> = vec![(0x01, &list)];
    fields.extend(numbers.map(|n| (0x10, n)));
    message(INDICATION, 0x2E, &fields)
}

#[test]
fn a_list_of_calls() {
    let numbers = b"\x02\x05\x00\x03000\x03\x01\x00";
    let bytes = listed(&[call(3, 7, 0, 2), call(5, 5, 0, 1)], Some(numbers));
    on(&bytes, |m| {
        let calls = Calls::parse(m).unwrap();
        let [second, ours] = calls.iter().collect::<Vec<_>>()[..] else {
            panic!()
        };
        assert!(second.id == 3 && second.incoming && second.state == State::Waiting);
        assert!(second.number == Number::Withheld);
        assert!(ours.id == 5 && !ours.incoming && ours.state == State::Alerting);
        assert!(ours.number == Number::Digits("000") && !ours.emergency);
    });
    // None at all.
    assert_eq!(
        on(&listed(&[], None), |m| Calls::parse(m)
            .unwrap()
            .iter()
            .count()),
        0
    );
}

#[test]
fn how_many_calls() {
    let all: Vec<_> = (1..=9).map(|id| call(id, 3, 0, 1)).collect();
    let count = |n| {
        on(&listed(&all[..n], None), |m| {
            Calls::parse(m).map(|c| c.iter().count())
        })
    };
    assert_eq!(count(8), Ok(8));
    assert_eq!(count(9), Err(Error::TooMany));
    let numbers = |n: u8| {
        let mut field = vec![n];
        field.extend((1..=n).flat_map(|id| [id, 0, 1, b'5']));
        on(&listed(&all[..8], Some(&field)), |m| {
            Calls::parse(m).map(drop)
        })
    };
    assert_eq!(numbers(8), Ok(()));
    assert_eq!(numbers(9), Err(Error::TooMany));
}

#[test]
fn the_ids_of_calls() {
    let result = |calls: &[[u8; 7]]| on(&listed(calls, None), |m| Calls::parse(m).map(drop));
    assert_eq!(result(&[call(255, 3, 0, 1)]), Ok(()));
    assert_eq!(result(&[call(0, 3, 0, 1)]), Err(Error::Unknown));
    let twice = [call(4, 3, 0, 1), call(5, 3, 0, 1), call(4, 6, 0, 1)];
    assert_eq!(result(&twice), Err(Error::Repeated));
    let numbers = |field: &[u8]| {
        on(&listed(&[call(4, 3, 0, 1)], Some(field)), |m| {
            Calls::parse(m).map(|c| c.iter().any(|c| c.number != Number::Unknown))
        })
    };
    assert_eq!(numbers(&[1, 4, 0, 1, b'5']), Ok(true));
    assert_eq!(
        numbers(&[1, 6, 0, 1, b'5']),
        Err(Error::Unknown),
        "of no call here"
    );
    assert_eq!(numbers(&[1, 0, 0, 1, b'5']), Err(Error::Unknown));
    assert_eq!(
        numbers(&[2, 4, 0, 1, b'5', 4, 0, 1, b'6']),
        Err(Error::Repeated)
    );
}

#[test]
fn every_value_in_a_call() {
    for value in 0..=255 {
        let first = |c: [u8; 7]| {
            on(&listed(&[c], None), |m| {
                Calls::parse(m).map(|calls| {
                    let c = calls.iter().next().unwrap();
                    (c.state, c.incoming, c.emergency)
                })
            })
        };
        let state = match value {
            1 => State::Starting,
            2 => State::Incoming,
            3 => State::Talking,
            4 => State::Connecting,
            5 => State::Alerting,
            6 => State::Held,
            7 => State::Waiting,
            8 => State::Ending,
            9 => State::Ended,
            10 => State::Setup,
            _ => State::Unknown(value),
        };
        assert_eq!(first(call(1, value, 0, 1)), Ok((state, false, false)));
        let emergency = Ok((State::Talking, false, value == 9));
        assert_eq!(first(call(1, 3, value, 1)), emergency);
        let direction = match value {
            1 => Ok((State::Talking, false, false)),
            2 => Ok((State::Talking, true, false)),
            _ => Err(Error::Unknown),
        };
        assert_eq!(first(call(1, 3, 0, value)), direction);
    }
}

#[test]
fn numbers_of_calls() {
    let digits = |presentation: u8, digits: &[u8], check: &dyn Fn(Number)| {
        let mut field = vec![1, 1, presentation, digits.len() as u8];
        field.extend(digits);
        on(&listed(&[call(1, 2, 0, 2)], Some(&field)), |m| {
            // The call is kept, whatever the number is.
            check(Calls::parse(m).unwrap().iter().next().unwrap().number);
        });
    };
    for length in 0..=255 {
        let text = "7".repeat(length);
        digits(0, text.as_bytes(), &|n| {
            let good = (1..=40).contains(&length);
            assert!(
                n == if good {
                    Number::Digits(&text)
                } else {
                    Number::Unknown
                }
            );
        });
    }
    for byte in 0..=255 {
        digits(0, &[b'1', byte], &|n| {
            let good = b"0123456789+*#".contains(&byte);
            assert_eq!(matches!(n, Number::Digits(_)), good, "{byte}");
            assert!(good || n == Number::Unknown);
        });
        digits(byte, b"123", &|n| match byte {
            0 => assert!(n == Number::Digits("123")),
            1 => assert!(n == Number::Withheld),
            _ => assert!(n == Number::Unknown),
        });
    }
}

#[test]
fn the_id_of_a_dialled_call() {
    for id in 0..=255 {
        let bytes = message(RESPONSE, 0x20, &[OK, (0x10, &[id])]);
        let expected = if id == 0 { Err(Error::Unknown) } else { Ok(id) };
        assert_eq!(on(&bytes, voice::dialled), expected);
    }
    let without = message(RESPONSE, 0x20, &[OK]);
    assert_eq!(on(&without, voice::dialled), Err(Error::Missing));
}

fn arrived(acknowledge: u8, format: u8, tpdu: &[u8]) -> Vec<u8> {
    let mut field = vec![acknowledge, 1, 2, 3, 4, format];
    field.extend((tpdu.len() as u16).to_le_bytes());
    field.extend(tpdu);
    message(INDICATION, 0x01, &[(0x11, &field)])
}

#[test]
fn a_text_arrives() {
    on(&arrived(0, 6, b"text"), |m| {
        let a = Arrival::parse(m).unwrap();
        assert!(a.wants_acknowledgement && a.key == 0x0403_0201 && a.tpdu == b"text");
    });
    let result = |bytes: &[u8]| {
        on(bytes, |m| {
            Arrival::parse(m).map(|a| a.wants_acknowledgement)
        })
    };
    for value in 0..=255 {
        let expected = match value {
            0 => Ok(true),
            1 => Ok(false),
            _ => Err(Error::Unknown),
        };
        assert_eq!(result(&arrived(value, 6, b"x")), expected);
        assert_eq!(
            result(&arrived(0, value, b"x")).is_ok(),
            value == 6,
            "{value}"
        );
    }
    assert_eq!(result(&arrived(0, 6, &[0; 176])), Ok(true));
    assert_eq!(result(&arrived(0, 6, &[0; 177])), Err(Error::TooLong));
    assert_eq!(result(&arrived(0, 6, &[])), Err(Error::Length));
    // An event about something else.
    assert_eq!(result(&message(INDICATION, 1, &[])), Err(Error::Missing));
}

#[test]
fn a_text_is_sent_or_not() {
    let sent = |fields: Fields| on(&message(RESPONSE, 0x20, fields), wms::sent);
    assert_eq!(sent(&[OK, (1, &[0x34, 0x12])]), Ok(Ok(0x1234)));
    assert_eq!(sent(&[OK]), Err(Error::Missing));
    let failed: (u8, &[u8]) = (2, &[1, 0, 54, 0]);
    let cause = Cause {
        error: 54,
        rp: None,
        tp: None,
        permanent: None,
    };
    assert_eq!(sent(&[failed]), Ok(Err(cause)));
    let full = Cause {
        rp: Some(38),
        tp: Some(0xC2),
        permanent: Some(false),
        ..cause
    };
    let causes: (u8, &[u8]) = (0x12, &[38, 0, 0xC2]);
    assert_eq!(sent(&[failed, causes, (0x13, &[0])]), Ok(Err(full)));
    for value in 0..=255 {
        let permanent = [Some(false), Some(true)]
            .get(value as usize)
            .copied()
            .flatten();
        let expected = Cause { permanent, ..cause };
        assert_eq!(sent(&[failed, (0x13, &[value])]), Ok(Err(expected)));
    }
}

#[test]
fn texts_that_the_modem_kept() {
    let list = |count: u32, items: u32| {
        let mut field = count.to_le_bytes().to_vec();
        for index in 0..items {
            field.extend(index.to_le_bytes());
            field.push(1);
        }
        on(&message(RESPONSE, 0x31, &[OK, (1, &field)]), |m| {
            Stored::parse(m).map(|s| {
                let expected = (0..items.min(255)).map(|i| (i, 1));
                assert!(s.iter().eq(expected));
                s.has_more()
            })
        })
    };
    assert_eq!(list(0, 0), Ok(false));
    assert_eq!(list(255, 255), Ok(false));
    assert_eq!(list(256, 256), Ok(true));
    for (count, items) in [(254, 255), (256, 255), (u32::MAX, 1), (1 << 30, 0), (0, 1)] {
        assert_eq!(list(count, items), Err(Error::Length), "{count} {items}");
    }
    let read = |length: usize| {
        let mut field = vec![0, 6];
        field.extend((length as u16).to_le_bytes());
        field.extend(vec![9; length]);
        on(&message(RESPONSE, 0x22, &[OK, (1, &field)]), |m| {
            wms::read(m).map(<[u8]>::len)
        })
    };
    assert_eq!(read(176), Ok(176));
    assert_eq!(read(177), Err(Error::TooLong));
}

/// The three fields that we read of a captured answer in the tests of libqmi
/// (`test_generated_nas_get_serving_system` at 1cad48593c83). Its place is left
/// out. libqmi reads 3G, country 222 and network 50. The name is packed in
/// another way and is not fit to show.
#[test]
fn a_published_registration() {
    let bytes = message(
        RESPONSE,
        0x24,
        &[
            OK,
            (0x01, &[1, 1, 1, 2, 1, 5]),
            (0x12, &[0xDE, 0, 0x32, 0, 5, 0x49, 0x76, 0x3A, 0x4C, 6]),
        ],
    );
    on(&bytes, |m| {
        let s = Serving::parse(m).unwrap();
        assert!(s.registration == Registration::Yes && s.radios == [5]);
        let network = s.network.unwrap();
        assert!((network.country, network.code) == (222, 50) && network.name.is_none());
    });
}

/// As above, from `test_generated_nas_get_system_info`: 4G calls "yes", IMS "no".
#[test]
fn a_published_answer_about_4g_calls() {
    let fields: Fields = &[OK, (0x21, &[1]), (0x29, &[0]), (0x2A, &[3, 0, 0, 0])];
    let expected = Voice {
        lte: Some(true),
        ims: Some(false),
        domain: Some(3),
    };
    assert_eq!(
        on(&message(RESPONSE, 0x4D, fields), Voice::parse),
        Ok(expected)
    );
    // The numbers mean something else in the event.
    let event = message(INDICATION, 0x4E, fields);
    assert_eq!(on(&event, Voice::parse), Err(Error::Unknown));
    let none = message(RESPONSE, 0x4D, &[OK]);
    assert_eq!(on(&none, Voice::parse).map(|v| v.ims), Ok(None));
    let odd = message(RESPONSE, 0x4D, &[OK, (0x29, &[2])]);
    assert_eq!(on(&odd, Voice::parse), Err(Error::Unknown));
}

#[test]
fn registration_and_names() {
    for state in 0..=255 {
        let bytes = message(INDICATION, 0x24, &[(1, &[state, 0, 0, 0, 0])]);
        let expected = match state {
            0 => Registration::No,
            1 => Registration::Yes,
            2 => Registration::Searching,
            3 => Registration::Denied,
            _ => Registration::Unknown,
        };
        on(&bytes, |m| {
            let s = Serving::parse(m).unwrap();
            assert!(s.registration == expected && s.network.is_none());
        });
    }
    let shown = |name: &[u8]| {
        let mut field = vec![0xF9, 1, 1, 0, name.len() as u8];
        field.extend(name);
        on(&message(RESPONSE, 0x25, &[OK, (1, &field)]), |m| {
            let home = nas::home(m).unwrap();
            assert_eq!((home.country, home.code), (505, 1));
            home.name.is_some()
        })
    };
    assert!(shown("한국 통신".as_bytes()));
    assert!(shown(&[b'a'; 64]));
    assert!(!shown(&[b'a'; 65]));
    assert!(!shown(b""));
    for byte in 0..=255u8 {
        let good = (0x20..0x7F).contains(&byte);
        assert_eq!(shown(&[b'a', byte]), good, "{byte:x}");
    }
    assert!(
        !shown("a\u{85}".as_bytes()),
        "a control character of two bytes"
    );
}

#[test]
fn signal() {
    let field: &[u8] = &[0xC4, 0xF5, 0xA0, 0xFF, 0x50, 0];
    let expected = Signal {
        rssi: -60,
        rsrq: -11,
        rsrp: -96,
        snr: 80,
    };
    let event = message(INDICATION, 0x51, &[(0x14, field)]);
    assert_eq!(on(&event, Signal::parse), Ok(Some(expected)));
    let other = message(RESPONSE, 0x4F, &[OK, (0x13, field)]);
    assert_eq!(on(&other, Signal::parse), Ok(None));
}

#[test]
fn network_time() {
    let time = |year: u16, rest: [u8; 5], offset: i8| {
        let mut field = year.to_le_bytes().to_vec();
        field.extend(rest);
        field.push(0);
        let event = message(INDICATION, 0x4C, &[(1, &field), (0x10, &[offset as u8])]);
        field.extend([offset as u8, 0, 8]);
        let answer = message(RESPONSE, 0x7D, &[OK, (0x11, &field)]);
        let result = on(&event, Time::parse);
        assert_eq!(result, on(&answer, Time::parse));
        result.is_ok()
    };
    assert!(time(2027, [1, 1, 10, 30, 59], 44));
    for value in 0..=255 {
        assert_eq!(
            time(2027, [value, 1, 0, 0, 0], 0),
            (1..=12).contains(&value)
        );
        assert_eq!(time(2027, [1, 1, value, 0, 0], 0), value < 24);
        assert_eq!(time(2027, [1, 1, 0, value, 0], 0), value < 60);
        assert_eq!(time(2027, [1, 1, 0, 0, value], 0), value < 60);
        let offset = value as i8;
        assert_eq!(
            time(2027, [1, 1, 0, 0, 0], offset),
            (-48..=56).contains(&offset)
        );
        for (year, month, days) in [
            (2027, 1, 31),
            (2027, 2, 28),
            (2028, 2, 29),
            (2100, 2, 28),
            (2000, 2, 29),
            (2027, 4, 30),
            (2027, 12, 31),
        ] {
            assert_eq!(
                time(year, [month, value, 0, 0, 0], 0),
                (1..=days).contains(&value)
            );
        }
    }
    let event = message(INDICATION, 0x4C, &[(1, &[0xEB, 7, 1, 2, 3, 4, 5, 6])]);
    let expected = Time {
        year: 2027,
        month: 1,
        day: 2,
        hour: 3,
        minute: 4,
        second: 5,
        offset: None,
    };
    assert_eq!(on(&event, Time::parse), Ok(expected));
}

/// Card states, each with the states of its applications.
fn sim(primary: u16, cards: &[(u8, &[u8])]) -> Result<Sim, Error> {
    let mut field = primary.to_le_bytes().to_vec();
    field.extend([0xFF; 6]);
    field.push(cards.len() as u8);
    for (state, applications) in cards {
        field.extend([*state, 0, 0, 0, 0, applications.len() as u8]);
        for application in *applications {
            field.extend([2, *application, 0, 0, 0, 0, 2, 0xA0, 0]);
            field.extend([0; 7]);
        }
    }
    on(&message(RESPONSE, 0x2F, &[OK, (0x10, &field)]), Sim::parse)
}

#[test]
fn sim_states() {
    for state in 0..=255 {
        let expected = match state {
            7 => Sim::Ready,
            2 => Sim::NeedsPin,
            3 => Sim::NeedsPuk,
            _ => Sim::NotReady,
        };
        assert_eq!(sim(0, &[(1, &[state])]), Ok(expected), "{state}");
    }
    assert_eq!(sim(0xFFFF, &[(1, &[7])]), Ok(Sim::NotReady), "not in use");
    assert_eq!(sim(0xFFFF, &[(0, &[])]), Ok(Sim::Missing));
    assert_eq!(sim(0xFFFF, &[]), Ok(Sim::Missing));
    assert_eq!(sim(0, &[(2, &[7])]), Ok(Sim::NotReady), "a broken card");
    assert_eq!(sim(0, &[(0, &[7])]), Ok(Sim::Missing));
    // The upper half counts cards, the lower half applications.
    assert_eq!(sim(0x0102, &[(1, &[2]), (1, &[1, 1, 7])]), Ok(Sim::Ready));
    assert_eq!(
        sim(0x0201, &[(1, &[2]), (1, &[1, 1, 7])]),
        Ok(Sim::NotReady)
    );
}

#[test]
fn how_many_cards_and_applications() {
    let empty: (u8, &[u8]) = (1, &[]);
    assert!(sim(0, &[empty; 4]).is_ok());
    assert_eq!(sim(0, &[empty; 5]), Err(Error::TooMany));
    assert!(sim(7, &[(1, &[7; 8])]).is_ok());
    assert_eq!(sim(0, &[(1, &[7; 9])]), Err(Error::TooMany));
}
