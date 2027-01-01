//! QRTR packets and the QMI header and fields.
mod common;

use common::*;
use littleos_qmi::Error;
use littleos_qmi::qmi::{Kind, MAX_FIELDS, Message};
use littleos_qmi::qrtr::*;

const CTRL: u32 = 0xFFFF_FFFE;

fn parse(frame: &[u8]) -> Result<Packet<'_>, Error> {
    Packet::parse(frame, PHONE_FRAME)
}

fn error(frame: &[u8]) -> Error {
    parse(frame).err().unwrap()
}

#[test]
fn both_versions_say_the_same() {
    let old = frame([1, 1, 0, 9, 1, 5, 1, 0x4001], b"hello");
    let mut new = vec![3, 1, 1, 0, 5, 0, 0, 0, 0, 0, 9, 0, 1, 0, 1, 0x40];
    new.extend(b"hello\0\0\0");
    assert!(parse(&old) == parse(&new));
    let packet = parse(&old).unwrap();
    assert_eq!(packet.from, Address { node: 0, port: 9 });
    assert_eq!(
        packet.to,
        Address {
            node: 1,
            port: 0x4001
        }
    );
    assert!(packet.confirm && packet.content == Content::Data(b"hello"));
    // Options of version 2 are skipped, but must be there.
    new[3] = 4;
    new.splice(16..16, [1, 2, 3, 4]);
    assert!(parse(&old) == parse(&new));
    new[3] = 255;
    assert_eq!(error(&new), Error::Length);
}

#[test]
fn control_packets() {
    let words = [9, 2 | 1 << 8, 0, 21];
    let address = Address { node: 0, port: 21 };
    let server = Server {
        service: 9,
        version: 2,
        instance: 1,
        address,
    };
    for (kind, expected) in [
        (2, Content::Hello),
        (3, Content::Bye),
        (4, Content::NewServer(server)),
        (5, Content::ServerGone(server)),
        (8, Content::Other(8)),
        (10, Content::Other(10)),
    ] {
        assert!(
            parse(&control_frame(kind, words)).unwrap().content == expected,
            "{kind}"
        );
    }
    let client = [0, 21, 0, 0];
    assert!(parse(&control_frame(6, client)).unwrap().content == Content::ClientGone(address));
    assert!(parse(&control_frame(7, client)).unwrap().content == Content::Resume(address));
}

#[test]
fn a_control_packet_is_for_the_control_port() {
    let mut payload = [0; 20];
    for kind in 2..=11 {
        payload[0] = kind as u8;
        for (port, good) in [
            (CTRL, true),
            // As older software writes it.
            (0xFFFF, true),
            (0x4001, kind == 7),
        ] {
            let bytes = frame([1, kind, 0, CTRL, 0, 20, 1, port], &payload);
            assert_eq!(parse(&bytes).is_ok(), good, "{kind} {port:x}");
        }
    }
    // The type is written twice.
    let bytes = frame(
        [1, 5, 0, CTRL, 0, 20, 1, CTRL],
        &4u32.to_le_bytes().repeat(5),
    );
    assert_eq!(error(&bytes), Error::Unknown);
    // The short form.
    let mut bytes = vec![3, 2, 0, 0, 20, 0, 0, 0, 0, 0, 0xFE, 0xFF, 1, 0, 0xFE, 0xFF];
    payload[0] = 2;
    bytes.extend(payload);
    let packet = parse(&bytes).unwrap();
    assert_eq!((packet.from.port, packet.to.port), (CTRL, CTRL));
}

#[test]
fn versions_that_do_not_exist() {
    let good = data_frame(b"x");
    for version in 0..=255 {
        let mut bytes = good.clone();
        bytes[0] = version;
        assert_eq!(parse(&bytes).is_ok(), version == 1, "{version}");
        bytes[0] = 1;
        bytes[1] = version;
        assert_eq!(parse(&bytes).is_ok(), version == 0, "{version}");
    }
}

/// Every size around the true one and at the ends of the range.
#[test]
fn the_size_must_be_that_of_the_payload() {
    for length in 1..=64usize {
        let good = data_frame(&vec![7; length]);
        let padded = length.next_multiple_of(4);
        for size in (0..=80).chain([u32::MAX - 3, u32::MAX - 1, u32::MAX, 1 << 31]) {
            let mut bytes = good.clone();
            bytes[20..24].copy_from_slice(&size.to_le_bytes());
            // Which bytes are padding cannot be told, so these fit too.
            let fits = (padded - 3..=padded).contains(&(size as usize));
            match parse(&bytes) {
                Ok(packet) => {
                    assert!(fits);
                    assert!(
                        packet.content == Content::Data(&vec![7; padded][..size as usize])
                            || size as usize > length
                    );
                }
                Err(e) => assert!(!fits && e == Error::Length),
            }
        }
    }
}

#[test]
fn every_cut_and_every_extra_byte_of_a_frame() {
    let mut short = vec![
        3, 1, 0, 4, 5, 0, 0, 0, 0, 0, 9, 0, 1, 0, 1, 0x40, 0, 0, 0, 0,
    ];
    short.extend(b"hello\0\0\0");
    for good in [
        data_frame(b"hello"),
        control_frame(4, [9, 1, 0, 21]),
        control_frame(7, [0, 21, 0, 0]),
        short,
    ] {
        assert!(parse(&good).is_ok());
        for cut in 0..good.len() {
            assert_eq!(error(&good[..cut]), Error::Length, "{cut}");
        }
        for extra in 1..9 {
            let mut bytes = good.clone();
            bytes.resize(good.len() + extra, 0);
            assert_eq!(error(&bytes), Error::Length, "{extra}");
        }
    }
}

/// A control packet whose size is consistent but not 20.
#[test]
fn a_control_packet_has_20_bytes() {
    for size in 1..=28u32 {
        let mut payload = vec![0; size as usize];
        payload[0] = 4;
        let bytes = frame([1, 4, 0, CTRL, 0, size, 1, CTRL], &payload);
        assert_eq!(parse(&bytes).is_ok(), size == 20, "{size}");
    }
}

#[test]
fn the_longest_frame() {
    for limit in [PHONE_FRAME, LINK_FRAME] {
        let at = |length: usize| {
            let bytes = data_frame(&vec![1; length - 32]);
            assert_eq!(bytes.len(), length);
            Packet::parse(&bytes, limit).map(drop)
        };
        assert_eq!(at(limit), Ok(()));
        assert_eq!(at(limit + 4), Err(Error::TooLong));
        assert_eq!(
            Packet::parse(&vec![1; limit + 1], limit).err(),
            Some(Error::TooLong)
        );
    }
    assert_eq!((PHONE_FRAME, LINK_FRAME), (4096, 16384));
}

fn announce(services: &mut Services, kind: u32, service: u32, node: u32, port: u32) -> bool {
    let bytes = control_frame(kind, [service, 1, node, port]);
    services.update(&parse(&bytes).unwrap()).is_ok()
}

#[test]
fn announced_services() {
    let mut services = Services::default();
    assert!(services.find(9).is_none());
    for port in 1..=256 {
        assert!(announce(&mut services, 4, port % 4, 0, port));
    }
    assert!(!announce(&mut services, 4, 9, 0, 257), "one too many");
    assert!(services.find(9).is_none());
    // The same address again takes no place.
    assert!(announce(&mut services, 4, 9, 0, 7));
    assert_eq!(services.find(9).unwrap().address.port, 7);
    // Only a known node, and only about itself.
    assert!(announce(&mut services, 5, 9, 5, 7));
    assert!(services.find(9).is_some());
    assert!(announce(&mut services, 5, 9, 0, 7));
    assert!(services.find(9).is_none());
    assert!(announce(&mut services, 4, 9, 5, 257));
    assert!(services.find(9).is_none());
    let mut foreign = control_frame(4, [9, 1, 0, 300]);
    foreign[8] = 5;
    services.update(&parse(&foreign).unwrap()).unwrap();
    assert!(services.find(9).is_none());
    let mut foreign = control_frame(3, [0; 4]);
    foreign[8] = 5;
    services.update(&parse(&foreign).unwrap()).unwrap();
    assert!(services.find(1).is_some());
    assert!(announce(&mut services, 3, 0, 0, 0));
    assert!((0..4).all(|s| services.find(s).is_none()));
}

#[test]
fn kinds_of_messages() {
    for kind in 0..=255 {
        let expected = match kind {
            0 => Ok(Kind::Request),
            2 => Ok(Kind::Response),
            4 => Ok(Kind::Indication),
            _ => Err(Error::Unknown),
        };
        let bytes = message(kind, 0x1234, &[]);
        let parsed = Message::parse(&bytes);
        assert_eq!(parsed.map(|m| m.kind), expected);
        if let Ok(m) = parsed {
            assert_eq!((m.id, m.transaction), (0x1234, 7));
        }
    }
}

#[test]
fn the_message_length_is_exact() {
    let good = message(4, 1, &[(1, b"abc"), (9, b"")]);
    let m = Message::parse(&good).unwrap();
    assert_eq!(m.field(1), Some(&b"abc"[..]));
    assert_eq!(m.field(9), Some(&b""[..]));
    assert_eq!(m.field(2), None);
    let right = u16::from_le_bytes([good[5], good[6]]);
    for length in 0..=u16::MAX {
        let mut bytes = good.clone();
        bytes[5..7].copy_from_slice(&length.to_le_bytes());
        assert_eq!(Message::parse(&bytes).is_ok(), length == right, "{length}");
    }
}

#[test]
fn the_length_of_a_field_must_fit() {
    let good = message(4, 1, &[(1, b"abc")]);
    for length in 0..=u16::MAX {
        let mut bytes = good.clone();
        bytes[8..10].copy_from_slice(&length.to_le_bytes());
        // With 0 the value would be read as a field of its own, which has a
        // length far too large.
        assert_eq!(Message::parse(&bytes).is_ok(), length == 3, "{length}");
    }
}

#[test]
fn the_number_of_fields() {
    let all: Vec<(u8, &[u8])> = (0..=255).map(|id| (id, &b"x"[..])).collect();
    assert!(Message::parse(&message(4, 1, &all[..MAX_FIELDS])).is_ok());
    let more = message(4, 1, &all[..MAX_FIELDS + 1]);
    assert_eq!(Message::parse(&more).err(), Some(Error::TooMany));
    assert_eq!(MAX_FIELDS, 64);
}

#[test]
fn no_field_appears_twice() {
    for id in 0..=255u8 {
        let other = id.wrapping_add(1);
        let bytes = message(4, 1, &[(id, b"a"), (other, b"b"), (id, b"a")]);
        assert_eq!(Message::parse(&bytes).err(), Some(Error::Repeated), "{id}");
    }
}

#[test]
fn results() {
    let check =
        |kind, fields: &[(u8, &[u8])]| Message::parse(&message(kind, 1, fields)).unwrap().check();
    assert_eq!(check(RESPONSE, &[OK]), Ok(()));
    assert_eq!(
        check(RESPONSE, &[(2, &[1, 0, 0x34, 0x12])]),
        Err(Error::Refused(0x1234))
    );
    // Any other status is a failure too.
    assert_eq!(
        check(RESPONSE, &[(2, &[0, 1, 0, 0])]),
        Err(Error::Refused(0))
    );
    assert_eq!(check(RESPONSE, &[]), Err(Error::Missing));
    assert_eq!(check(RESPONSE, &[(2, &[0, 0, 0])]), Err(Error::Length));
    assert_eq!(
        check(RESPONSE, &[(2, &[0, 0, 0, 0, 0])]),
        Err(Error::Length)
    );
    assert_eq!(check(INDICATION, &[]), Ok(()));
}
