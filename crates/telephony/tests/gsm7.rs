//! MSG-001: GSM 7-bit alphabet and packing.
use littleos_telephony::gsm7::{decode, encode, pack, unpack};

/// Unicode's GSM0338.TXT, table version 2.0, SHA-256 a5278e9c1ae79c49...3376.
/// It gives 0x09 as a small c-cedilla; TS 23.038 v18.0.0 clause 6.2.1 prints the
/// capital, which its note defines as the glyph to show. 0x1B is the escape.
#[rustfmt::skip]
const PUBLISHED: [u32; 128] = [
    0x0040, 0x00A3, 0x0024, 0x00A5, 0x00E8, 0x00E9, 0x00F9, 0x00EC,
    0x00F2, 0x00E7, 0x000A, 0x00D8, 0x00F8, 0x000D, 0x00C5, 0x00E5,
    0x0394, 0x005F, 0x03A6, 0x0393, 0x039B, 0x03A9, 0x03A0, 0x03A8,
    0x03A3, 0x0398, 0x039E, 0x00A0, 0x00C6, 0x00E6, 0x00DF, 0x00C9,
    0x0020, 0x0021, 0x0022, 0x0023, 0x00A4, 0x0025, 0x0026, 0x0027,
    0x0028, 0x0029, 0x002A, 0x002B, 0x002C, 0x002D, 0x002E, 0x002F,
    0x0030, 0x0031, 0x0032, 0x0033, 0x0034, 0x0035, 0x0036, 0x0037,
    0x0038, 0x0039, 0x003A, 0x003B, 0x003C, 0x003D, 0x003E, 0x003F,
    0x00A1, 0x0041, 0x0042, 0x0043, 0x0044, 0x0045, 0x0046, 0x0047,
    0x0048, 0x0049, 0x004A, 0x004B, 0x004C, 0x004D, 0x004E, 0x004F,
    0x0050, 0x0051, 0x0052, 0x0053, 0x0054, 0x0055, 0x0056, 0x0057,
    0x0058, 0x0059, 0x005A, 0x00C4, 0x00D6, 0x00D1, 0x00DC, 0x00A7,
    0x00BF, 0x0061, 0x0062, 0x0063, 0x0064, 0x0065, 0x0066, 0x0067,
    0x0068, 0x0069, 0x006A, 0x006B, 0x006C, 0x006D, 0x006E, 0x006F,
    0x0070, 0x0071, 0x0072, 0x0073, 0x0074, 0x0075, 0x0076, 0x0077,
    0x0078, 0x0079, 0x007A, 0x00E4, 0x00F6, 0x00F1, 0x00FC, 0x00E0,
];

const EXTENSION: [(u8, char); 9] = [
    (0x14, '^'),
    (0x28, '{'),
    (0x29, '}'),
    (0x2F, '\\'),
    (0x3C, '['),
    (0x3D, '~'),
    (0x3E, ']'),
    (0x40, '|'),
    (0x65, '\u{20AC}'),
];

fn expected(code: u8) -> char {
    match code {
        0x09 => '\u{C7}',
        _ => char::from_u32(PUBLISHED[code as usize]).unwrap(),
    }
}

#[test]
fn every_basic_character_both_ways() {
    for code in (0..128).filter(|c| *c != 0x1B) {
        let c = expected(code);
        assert_eq!(decode(&[code]), c.to_string(), "{code:#x}");
        assert_eq!(encode(&c.to_string()), Some(vec![code]), "{code:#x}");
    }
}

#[test]
fn every_code_after_an_escape() {
    for code in 0..128 {
        let shown = decode(&[0x1B, code]);
        if let Some((_, c)) = EXTENSION.iter().find(|(e, _)| *e == code) {
            assert_eq!(shown, c.to_string());
            assert_eq!(encode(&shown), Some(vec![0x1B, code]));
        } else if code == 0x0A {
            assert_eq!(shown, "\n", "page break");
        } else if code == 0x1B {
            assert_eq!(shown, " ", "reserved second escape");
        } else {
            assert_eq!(shown, expected(code).to_string(), "{code:#x}");
        }
    }
    assert_eq!(decode(&[0x1B]), " ");
}

#[test]
fn only_alphabet_characters_encode() {
    let mut count = 0;
    for c in (0..=0x10FFFF).filter_map(char::from_u32) {
        if let Some(code) = encode(&c.to_string()) {
            assert_eq!(decode(&code), c.to_string());
            count += 1;
        }
    }
    assert_eq!(count, 127 + EXTENSION.len());
}

#[test]
fn published_packings() {
    // Widely published "hellohello" example.
    let packed = [0xE8, 0x32, 0x9B, 0xFD, 0x46, 0x97, 0xD9, 0xEC, 0x37];
    assert_eq!(pack(&encode("hellohello").unwrap(), 0), packed);
    assert_eq!(decode(&unpack(&packed, 0, 10).unwrap()), "hellohello");
}

/// A deliberately naive model: write each bit to its place.
fn bit_by_bit(septets: &[u8], offset: usize) -> Vec<u8> {
    let bits = offset + septets.len() * 7;
    let mut out = vec![0; bits.div_ceil(8)];
    for (i, septet) in septets.iter().enumerate() {
        for b in 0..7 {
            let at = offset + i * 7 + b;
            out[at / 8] |= (septet >> b & 1) << (at % 8);
        }
    }
    out
}

#[test]
fn every_offset_and_length() {
    for offset in 0..7 {
        for length in 0..=160 {
            let septets: Vec<u8> = (0..length).map(|i| (i * 37 + 91) as u8 & 0x7F).collect();
            let packed = pack(&septets, offset);
            assert_eq!(packed, bit_by_bit(&septets, offset));
            assert_eq!(unpack(&packed, offset, length), Some(septets));
            assert_eq!(unpack(&packed, offset, packed.len() * 8 / 7 + 1), None);
        }
    }
}
