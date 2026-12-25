//! GSM 7-bit default alphabet and septet packing, 3GPP TS 23.038 v18.0.0
//! clauses 6.1.2.1 and 6.2.1.
use alloc::string::String;
use alloc::vec::Vec;

const ESCAPE: u8 = 0x1B;

/// The space at 0x1B is what a lone escape shows as.
const BASIC: &str = "@£$¥èéùìòÇ\nØø\rÅåΔ_ΦΓΛΩΠΨΣΘΞ ÆæßÉ !\"#¤%&'()*+,-./0123456789:;<=>?\
    ¡ABCDEFGHIJKLMNOPQRSTUVWXYZÄÖÑÜ§¿abcdefghijklmnopqrstuvwxyzäöñüà";

const EXTENSION: [(u8, char); 9] = [
    (0x14, '^'),
    (0x28, '{'),
    (0x29, '}'),
    (0x2F, '\\'),
    (0x3C, '['),
    (0x3D, '~'),
    (0x3E, ']'),
    (0x40, '|'),
    (0x65, '€'),
];
const PAGE_BREAK: u8 = 0x0A;

/// None if any character is outside the alphabet and its extension table.
pub fn encode(text: &str) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    for c in text.chars() {
        if let Some((code, _)) = EXTENSION.iter().find(|(_, e)| *e == c) {
            out.extend([ESCAPE, *code]);
        } else {
            let at = |(i, b): (usize, char)| (b == c && i != ESCAPE as usize).then_some(i as u8);
            out.push(BASIC.chars().enumerate().find_map(at)?);
        }
    }
    Some(out)
}

pub fn decode(septets: &[u8]) -> String {
    let basic = |code: u8| BASIC.chars().nth(code as usize & 0x7F).unwrap_or(' ');
    let mut out = String::new();
    let mut codes = septets.iter().copied();
    while let Some(code) = codes.next() {
        if code != ESCAPE {
            out.push(basic(code));
            continue;
        }
        out.push(match codes.next() {
            None => ' ',
            Some(PAGE_BREAK) => '\n',
            Some(next) => EXTENSION
                .iter()
                .find(|(e, _)| *e == next)
                .map_or_else(|| basic(next), |(_, c)| *c),
        });
    }
    out
}

/// Packs after `offset` unused bits.
pub fn pack(septets: &[u8], offset: usize) -> Vec<u8> {
    let mut out = Vec::with_capacity((offset + septets.len() * 7).div_ceil(8));
    let (mut held, mut bits) = (0u32, offset);
    for septet in septets {
        held |= u32::from(septet & 0x7F) << bits;
        bits += 7;
        while bits >= 8 {
            out.push(held as u8);
            held >>= 8;
            bits -= 8;
        }
    }
    if bits > 0 {
        out.push(held as u8);
    }
    out
}

/// None if `bytes` holds fewer than `count` septets after `offset` bits.
pub fn unpack(bytes: &[u8], offset: usize, count: usize) -> Option<Vec<u8>> {
    (0..count)
        .map(|i| {
            let bit = offset + i * 7;
            let low = u16::from(*bytes.get(bit / 8)?);
            let shift = bit % 8;
            let high = match shift {
                0 | 1 => 0,
                _ => u16::from(*bytes.get(bit / 8 + 1)?),
            };
            Some(((high << 8 | low) >> shift) as u8 & 0x7F)
        })
        .collect()
}
