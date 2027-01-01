//! Messages built from the layouts in `docs/architecture/modem-qmi.md`. Numbers
//! and names are invented.
#![allow(dead_code, reason = "each test program uses a part")]
use littleos_qmi::Error;
use littleos_qmi::nas::{self, Serving, Signal, Time, Voice};
use littleos_qmi::qmi::Message;
use littleos_qmi::uim::Sim;
use littleos_qmi::voice::{self, Calls};
use littleos_qmi::wms::{self, Arrival, Stored};

pub const OK: (u8, &[u8]) = (0x02, &[0, 0, 0, 0]);
pub const RESPONSE: u8 = 2;
pub const INDICATION: u8 = 4;

pub fn message(kind: u8, id: u16, fields: &[(u8, &[u8])]) -> Vec<u8> {
    let mut body = vec![];
    for (id, value) in fields {
        body.push(*id);
        body.extend((value.len() as u16).to_le_bytes());
        body.extend(*value);
    }
    let mut all = vec![kind, 7, 0];
    all.extend(id.to_le_bytes());
    all.extend((body.len() as u16).to_le_bytes());
    all.extend(body);
    all
}

/// Version 1.
pub fn frame(words: [u32; 8], payload: &[u8]) -> Vec<u8> {
    let mut all: Vec<u8> = words.iter().flat_map(|w| w.to_le_bytes()).collect();
    all.extend(payload);
    all.resize(all.len().next_multiple_of(4), 0);
    all
}

pub fn data_frame(payload: &[u8]) -> Vec<u8> {
    frame([1, 1, 0, 9, 1, payload.len() as u32, 1, 0x4001], payload)
}

pub fn control_frame(kind: u32, words: [u32; 4]) -> Vec<u8> {
    let mut payload = kind.to_le_bytes().to_vec();
    payload.extend(words.iter().flat_map(|w| w.to_le_bytes()));
    frame([1, kind, 0, 0xFFFF_FFFE, 0, 20, 1, 0xFFFF_FFFE], &payload)
}

/// Reads all that a typed parser gives, so that nothing is left unvisited.
pub type Parser = fn(&Message) -> Result<(), Error>;

pub struct Sample {
    pub kind: u8,
    pub id: u16,
    pub fields: Vec<(u8, Vec<u8>)>,
    pub parser: Parser,
}

impl Sample {
    pub fn bytes(&self) -> Vec<u8> {
        let fields: Vec<_> = self.fields.iter().map(|(id, v)| (*id, &v[..])).collect();
        message(self.kind, self.id, &fields)
    }

    pub fn parse(&self, bytes: &[u8]) -> Result<(), Error> {
        (self.parser)(&Message::parse(bytes)?)
    }
}

pub fn calls(m: &Message) -> Result<(), Error> {
    let calls = Calls::parse(m)?;
    let list: Vec<_> = calls.iter().collect();
    assert!(list.len() <= voice::MAX_CALLS);
    for (i, call) in list.iter().enumerate() {
        assert!(call.id != 0 && list[..i].iter().all(|c| c.id != call.id));
        if let voice::Number::Digits(digits) = call.number {
            assert!((1..=voice::MAX_DIGITS).contains(&digits.len()));
            assert!(digits.bytes().all(|b| b"0123456789+*#".contains(&b)));
        }
    }
    Ok(())
}

fn arrival(m: &Message) -> Result<(), Error> {
    let size = Arrival::parse(m)?.tpdu.len();
    assert!((1..=wms::MAX_PDU).contains(&size));
    Ok(())
}

fn read(m: &Message) -> Result<(), Error> {
    assert!((1..=wms::MAX_PDU).contains(&wms::read(m)?.len()));
    Ok(())
}

fn stored(m: &Message) -> Result<(), Error> {
    assert!(Stored::parse(m)?.iter().count() <= wms::MAX_STORED);
    Ok(())
}

fn fit(network: Option<nas::Network>) {
    if let Some(name) = network.and_then(|n| n.name) {
        assert!((1..=nas::MAX_NAME).contains(&name.len()));
        assert!(!name.chars().any(char::is_control));
    }
}

fn serving(m: &Message) -> Result<(), Error> {
    fit(Serving::parse(m)?.network);
    Ok(())
}

fn home(m: &Message) -> Result<(), Error> {
    fit(Some(nas::home(m)?));
    Ok(())
}

/// One or more of every message that has a parser.
pub fn samples() -> Vec<Sample> {
    let sample = |kind, id, parser: Parser, fields: &[(u8, &[u8])]| Sample {
        kind,
        id,
        parser,
        fields: fields.iter().map(|(id, v)| (*id, v.to_vec())).collect(),
    };
    let list: &[u8] = &[2, 1, 3, 0, 1, 4, 0, 0, 2, 7, 0, 2, 4, 0, 0];
    let numbers = b"\x02\x01\x00\x0C+61491570156\x02\x01\x00";
    let cards: &[u8] = &[
        0, 0, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 2, //
        1, 0, 0, 0, 0, 2, //
        2, 7, 0, 0, 0, 0, 3, 0xA0, 0, 0, 0, 1, 3, 10, 1, 3, 10, //
        5, 1, 0, 0, 0, 0, 0, 0, 1, 3, 10, 1, 3, 10, //
        0, 0, 0, 0, 0, 0,
    ];
    let sent = |m: &Message| wms::sent(m).map(drop);
    let time: &[u8] = &[0xEB, 7, 1, 1, 10, 30, 0, 4];
    let time_answer: &[u8] = &[0xEB, 7, 1, 1, 10, 30, 0, 4, 44, 1, 8];
    let signal: &[u8] = &[0xC4, 0xF5, 0xA0, 0xFF, 0x50, 0];
    vec![
        sample(RESPONSE, 0x2F, calls, &[OK, (0x10, list), (0x11, numbers)]),
        sample(INDICATION, 0x2E, calls, &[(0x01, list), (0x10, numbers)]),
        sample(
            RESPONSE,
            0x20,
            |m| voice::dialled(m).map(drop),
            &[OK, (0x10, &[1])],
        ),
        sample(
            INDICATION,
            0x01,
            arrival,
            &[(0x11, &[0, 9, 0, 0, 0, 6, 3, 0, 0x04, 0x0B, 0x91])],
        ),
        sample(RESPONSE, 0x20, sent, &[OK, (0x01, &[5, 0])]),
        sample(
            RESPONSE,
            0x20,
            sent,
            &[(0x02, &[1, 0, 54, 0]), (0x12, &[38, 0, 0]), (0x13, &[1])],
        ),
        sample(
            RESPONSE,
            0x31,
            stored,
            &[OK, (0x01, &[2, 0, 0, 0, 0, 0, 0, 0, 1, 3, 0, 0, 0, 1])],
        ),
        sample(
            RESPONSE,
            0x22,
            read,
            &[OK, (0x01, &[1, 6, 2, 0, 0x04, 0x0B])],
        ),
        sample(
            RESPONSE,
            0x24,
            serving,
            &[
                OK,
                (0x01, &[1, 1, 1, 1, 1, 8]),
                (0x12, b"\xF9\x01\x01\x00\x04Test"),
            ],
        ),
        sample(INDICATION, 0x24, serving, &[(0x01, &[2, 2, 2, 0, 0])]),
        sample(
            RESPONSE,
            0x25,
            home,
            &[OK, (0x01, b"\xF9\x01\x01\x00\x04Test")],
        ),
        sample(
            RESPONSE,
            0x4D,
            |m| Voice::parse(m).map(drop),
            &[OK, (0x21, &[1]), (0x29, &[1]), (0x2A, &[1, 0, 0, 0])],
        ),
        sample(
            RESPONSE,
            0x4F,
            |m| Signal::parse(m).map(drop),
            &[OK, (0x14, signal)],
        ),
        sample(
            INDICATION,
            0x51,
            |m| Signal::parse(m).map(drop),
            &[(0x14, signal)],
        ),
        sample(
            INDICATION,
            0x4C,
            |m| Time::parse(m).map(drop),
            &[(0x01, time), (0x10, &[44])],
        ),
        sample(
            RESPONSE,
            0x7D,
            |m| Time::parse(m).map(drop),
            &[OK, (0x11, time_answer)],
        ),
        sample(
            RESPONSE,
            0x2F,
            |m| Sim::parse(m).map(drop),
            &[OK, (0x10, cards)],
        ),
        sample(
            INDICATION,
            0x32,
            |m| Sim::parse(m).map(drop),
            &[(0x10, cards)],
        ),
    ]
}
