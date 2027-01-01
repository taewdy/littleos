//! Damaged and random input. Run it only through the guard:
//! `python3 tools/guard.py --seconds 300 --megabytes 2048 -- cargo test -p
//! littleos-qmi --locked --test generated -- --ignored`
mod common;

use common::*;
use littleos_qmi::Error;
use littleos_qmi::qmi::Message;
use littleos_qmi::qrtr::{Content, LINK_FRAME, Packet, Services};

struct Random(u64);

impl Random {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0 >> 11
    }

    fn below(&mut self, limit: usize) -> usize {
        (self.next() % limit as u64) as usize
    }
}

fn damage(bytes: &mut Vec<u8>, random: &mut Random) {
    for _ in 0..=random.below(3) {
        let at = random.below(bytes.len().max(1)).min(bytes.len());
        match random.below(6) {
            _ if bytes.is_empty() => bytes.push(random.next() as u8),
            0 => bytes[at] = random.next() as u8,
            1 => bytes[at] ^= 1 << random.below(8),
            2 => bytes[at] = [0, 1, 0x7F, 0x80, 0xFE, 0xFF][random.below(6)],
            3 => drop(bytes.remove(at)),
            4 => bytes.insert(at, random.next() as u8),
            _ => bytes.truncate(at),
        }
    }
}

/// The parsers in `common` check the limits of what they accept.
#[test]
#[ignore = "generated input: run it through tools/guard.py"]
fn nothing_breaks_the_parsers() {
    let samples = samples();
    let mut random = Random(0x5EED);
    let (mut accepted, mut refused) = (vec![0; samples.len()], 0);
    let mut services = Services::default();
    for round in 0..20_000_000usize {
        let at = round % samples.len();
        let s = &samples[at];
        let mut data = match round % 8 {
            0 => (0..random.below(96)).map(|_| random.next() as u8).collect(),
            _ => {
                // Damage in a value, with correct lengths around it.
                let mut fields = s.fields.clone();
                if round % 8 < 5 {
                    let which = random.below(fields.len());
                    damage(&mut fields[which].1, &mut random);
                }
                let fields: Vec<_> = fields.iter().map(|(id, v)| (*id, &v[..])).collect();
                message(s.kind, s.id, &fields)
            }
        };
        if round % 8 >= 5 {
            damage(&mut data, &mut random);
        }
        match Message::parse(&data).and_then(|m| (s.parser)(&m)) {
            Ok(()) => accepted[at] += 1,
            Err(_) => refused += 1,
        }

        let mut packet = if round % 2 == 0 {
            data_frame(&data)
        } else {
            let words = [
                random.below(16),
                random.below(300),
                random.below(2),
                random.below(600),
            ];
            control_frame(2 + random.below(6) as u32, words.map(|w| w as u32))
        };
        if round % 4 < 2 {
            damage(&mut packet, &mut random);
        }
        if let Ok(packet) = Packet::parse(&packet, LINK_FRAME) {
            match services.update(&packet) {
                Ok(()) | Err(Error::TooMany) => {}
                Err(e) => panic!("{e:?}"),
            }
            if let Content::Data(inner) = packet.content {
                assert!(!inner.is_empty() && inner.len() <= LINK_FRAME);
            }
        }
    }
    println!("accepted {accepted:?}, refused {refused}");
    assert!(accepted.iter().all(|n| *n > 1000) && refused > 1_000_000);
}
