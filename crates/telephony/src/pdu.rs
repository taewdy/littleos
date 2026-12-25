//! SMS transfer PDUs, 3GPP TS 23.040 v18.0.0 clause 9.2, in the hexadecimal form
//! used by TS 27.005 v18.0.0. Decoding accepts any input without panicking.
use crate::gsm7;
use alloc::string::String;
use alloc::vec::Vec;
use core::fmt::Write;
use littleos_proto::{Fault, MAX_NUMBER_CHARS, Time, check};

const INTERNATIONAL: u8 = 0x91;
const UNKNOWN_TYPE: u8 = 0x81;
/// Relative validity period of 24 hours, clause 9.2.3.12.1.
const ONE_DAY: u8 = 0xA7;
const DCS_GSM: u8 = 0x00;
const DCS_UCS2: u8 = 0x08;

/// One SMS-SUBMIT ready for `AT+CMGS=<length>`.
#[derive(Clone, PartialEq, Eq)]
pub struct Submit {
    /// TPDU octets, without the service centre field.
    pub length: usize,
    pub hex: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Concat {
    pub reference: u16,
    pub total: u8,
    /// 1..=total.
    pub part: u8,
}

/// Kept undecoded because a sender may split a character across parts.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Content {
    Gsm(Vec<u8>),
    Ucs2(Vec<u16>),
    /// Binary, compressed or damaged.
    Unsupported,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Deliver {
    /// At most 20 characters, no control or bidi characters. May be empty.
    pub sender: String,
    pub time: Option<Time>,
    pub content: Content,
    pub concat: Option<Concat>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    Delivered,
    /// Still being tried, or the network cannot tell.
    Pending,
    Failed,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Report {
    pub reference: u8,
    pub recipient: String,
    pub outcome: Outcome,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Incoming {
    Deliver(Deliver),
    Report(Report),
}

/// Splits `text` into as many parts as it needs. `reference` ties them together.
pub fn submit(number: &str, text: &str, reference: u8) -> Result<Vec<Submit>, Fault> {
    check::number(number)?;
    check::text(text)?;
    let units: Vec<u16> = text.encode_utf16().collect();
    let gsm = gsm7::encode(text);
    // Limits per clause 9.2.3.24.1.
    let parts: Vec<(&[u8], &[u16])> = match &gsm {
        Some(septets) => split(septets, 160, 153, |s| *s == 0x1B)
            .map(|s| (s, &[][..]))
            .collect(),
        None => split(&units, 70, 67, |u| (0xD800..0xDC00).contains(u))
            .map(|u| (&[][..], u))
            .collect(),
    };
    let total = u8::try_from(parts.len()).map_err(|_| Fault::Invalid)?;
    let encode = |(i, (septets, units)): (usize, &(&[u8], &[u16]))| {
        let header: &[u8] = &[5, 0, 3, reference, total, i as u8 + 1];
        let header = if total > 1 { header } else { &[] };
        // SUBMIT, relative validity period, status report requested.
        let mut tpdu = alloc::vec![if total > 1 { 0x71 } else { 0x31 }, 0];
        put_address(&mut tpdu, number);
        let dcs = if gsm.is_some() { DCS_GSM } else { DCS_UCS2 };
        tpdu.extend([0, dcs, ONE_DAY]);
        if gsm.is_some() {
            let header_septets = (header.len() * 8).div_ceil(7);
            tpdu.push((header_septets + septets.len()) as u8);
            tpdu.extend(header);
            tpdu.extend(gsm7::pack(septets, header_septets * 7 - header.len() * 8));
        } else {
            tpdu.push((header.len() + units.len() * 2) as u8);
            tpdu.extend(header);
            tpdu.extend(units.iter().flat_map(|u| u.to_be_bytes()));
        }
        let mut hex = String::from("00");
        for byte in &tpdu {
            let _ = write!(hex, "{byte:02X}");
        }
        Submit {
            length: tpdu.len(),
            hex,
        }
    };
    Ok(parts.iter().enumerate().map(encode).collect())
}

/// Splits without separating an item for which `joined` holds from its successor.
fn split<T>(
    all: &[T],
    single: usize,
    multi: usize,
    joined: impl Fn(&T) -> bool,
) -> impl Iterator<Item = &[T]> {
    let limit = if all.len() <= single { single } else { multi };
    let mut rest = all;
    core::iter::from_fn(move || {
        let mut end = rest.len().min(limit);
        if end == 0 {
            return None;
        }
        if end < rest.len() && joined(&rest[end - 1]) {
            end -= 1;
        }
        let (part, after) = rest.split_at(end);
        rest = after;
        Some(part)
    })
}

/// `length` is the TPDU octet count given by the modem. None unless it matches
/// and the PDU is an SMS-DELIVER or SMS-STATUS-REPORT with whole fixed fields.
pub fn decode(hex: &str, length: usize) -> Option<Incoming> {
    let bytes = from_hex(hex)?;
    let mut r = Reader(&bytes);
    let smsc = r.byte()?;
    r.take(smsc.into())?;
    if r.0.len() != length {
        return None;
    }
    let first = r.byte()?;
    match first & 3 {
        // Clause 9.2.3.1: a reserved type is read as a DELIVER.
        0 | 3 => {
            let sender = r.address()?;
            let _protocol = r.byte()?;
            let dcs = r.byte()?;
            let time = timestamp(r.take(7)?);
            let length = r.byte()?;
            let (concat, content) = user_data(r.0, length, dcs, first & 0x40 != 0)
                .unwrap_or((None, Content::Unsupported));
            Some(Incoming::Deliver(Deliver {
                sender,
                time,
                content,
                concat,
            }))
        }
        2 => {
            let reference = r.byte()?;
            let recipient = r.address()?;
            r.take(14)?;
            // Clause 9.2.3.15. 1 and 2 are final but do not confirm delivery.
            let outcome = match r.byte()? {
                0 => Outcome::Delivered,
                0x40..=0x7F => Outcome::Failed,
                _ => Outcome::Pending,
            };
            Some(Incoming::Report(Report {
                reference,
                recipient,
                outcome,
            }))
        }
        _ => None,
    }
}

/// Makes an untrusted sender or caller safe to store and show.
pub fn clean_sender(raw: &str) -> String {
    let bidi = |c| matches!(c, '\u{61C}' | '\u{200E}' | '\u{200F}' | '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}');
    raw.chars()
        .map(|c| if c.is_control() || bidi(c) { ' ' } else { c })
        .take(MAX_NUMBER_CHARS)
        .collect()
}

struct Reader<'a>(&'a [u8]);

impl<'a> Reader<'a> {
    fn take(&mut self, count: usize) -> Option<&'a [u8]> {
        let (head, rest) = self.0.split_at_checked(count)?;
        self.0 = rest;
        Some(head)
    }

    fn byte(&mut self) -> Option<u8> {
        self.take(1).map(|b| b[0])
    }

    /// Clause 9.1.2.5. The length counts semi-octets.
    fn address(&mut self) -> Option<String> {
        let digits = usize::from(self.byte()?);
        let kind = self.byte()?;
        let bytes = self.take(digits.div_ceil(2))?;
        let raw = match kind >> 4 & 7 {
            5 => gsm7::decode(&gsm7::unpack(bytes, 0, digits * 4 / 7)?),
            ton => {
                let nibbles = bytes.iter().flat_map(|b| [b & 15, b >> 4]).take(digits);
                let plus = (ton == 1).then_some('+');
                let symbols = nibbles.filter_map(|n| "0123456789*#abc".chars().nth(n.into()));
                plus.into_iter().chain(symbols).collect()
            }
        };
        Some(clean_sender(&raw))
    }
}

fn put_address(out: &mut Vec<u8>, number: &str) {
    let digits = number.strip_prefix('+');
    let kind = if digits.is_some() {
        INTERNATIONAL
    } else {
        UNKNOWN_TYPE
    };
    let digits = digits.unwrap_or(number).as_bytes();
    out.extend([digits.len() as u8, kind]);
    let nibble = |b: &u8| match b {
        b'*' => 0xA,
        b'#' => 0xB,
        digit => digit & 15,
    };
    for pair in digits.chunks(2) {
        out.push(nibble(&pair[0]) | pair.get(1).map_or(0xF, nibble) << 4);
    }
}

fn from_hex(hex: &str) -> Option<Vec<u8>> {
    let digits = hex.as_bytes();
    if !digits.len().is_multiple_of(2) {
        return None;
    }
    let value = |b: u8| (b as char).to_digit(16);
    digits
        .chunks_exact(2)
        .map(|p| Some((value(p[0])? << 4 | value(p[1])?) as u8))
        .collect()
}

#[derive(PartialEq)]
enum Alphabet {
    Gsm,
    Ucs2,
    Other,
}

/// TS 23.038 v18.0.0 clause 4. Reserved values are read as the default alphabet.
fn alphabet(dcs: u8) -> Alphabet {
    match dcs {
        0x00..=0x7F if dcs & 0x20 != 0 => Alphabet::Other,
        0x00..=0x7F if dcs & 0x0C == 0x04 => Alphabet::Other,
        0x00..=0x7F if dcs & 0x0C == 0x08 => Alphabet::Ucs2,
        0xE0..=0xEF => Alphabet::Ucs2,
        0xF0..=0xFF if dcs & 0x04 != 0 => Alphabet::Other,
        _ => Alphabet::Gsm,
    }
}

/// `length` counts septets in the 7-bit alphabet, otherwise octets, and includes
/// the header. None if the data is shorter than it claims.
fn user_data(data: &[u8], length: u8, dcs: u8, header: bool) -> Option<(Option<Concat>, Content)> {
    let length = usize::from(length);
    let mut r = Reader(data);
    let mut concat = None;
    let mut used = 0;
    if header {
        let size = usize::from(r.byte()?);
        used = size + 1;
        let mut elements = Reader(r.take(size)?);
        while !elements.0.is_empty() {
            let id = elements.byte()?;
            let size = elements.byte()?.into();
            let (reference, total, part) = match (id, elements.take(size)?) {
                (0x00, &[reference, total, part]) => (reference.into(), total, part),
                (0x08, &[high, low, total, part]) => (u16::from_be_bytes([high, low]), total, part),
                _ => continue,
            };
            if part >= 1 && part <= total {
                concat = Some(Concat {
                    reference,
                    total,
                    part,
                });
            }
        }
    }
    let content = match alphabet(dcs) {
        Alphabet::Gsm => {
            let used_septets = (used * 8).div_ceil(7);
            let count = length.checked_sub(used_septets)?;
            Content::Gsm(gsm7::unpack(r.0, used_septets * 7 - used * 8, count)?)
        }
        Alphabet::Ucs2 => {
            let octets = r.take(length.checked_sub(used)?)?;
            let unit = |p: &[u8]| u16::from_be_bytes([p[0], p[1]]);
            Content::Ucs2(octets.chunks_exact(2).map(unit).collect())
        }
        Alphabet::Other => Content::Unsupported,
    };
    Some((concat, content))
}

/// Clause 9.2.3.11: swapped digits of local time, then the zone in quarter hours
/// with its sign in bit 3.
fn timestamp(raw: &[u8]) -> Option<Time> {
    let two = |b: u8| {
        let (tens, units) = (i64::from(b & 15), i64::from(b >> 4));
        (tens < 10 && units < 10).then_some(tens * 10 + units)
    };
    let &[year, month, day, hour, minute, second, zone] = raw else {
        return None;
    };
    let (year, month, day) = (two(year)?, two(month)?, two(day)?);
    let (hour, minute, second) = (two(hour)?, two(minute)?, two(second)?);
    let year = if year < 70 { 2000 } else { 1900 } + year;
    let quarters = two(zone & !8)? * if zone & 8 == 0 { 1 } else { -1 };
    if !(1..=12).contains(&month)
        || !(1..=days_in_month(year, month)).contains(&day)
        || hour > 23
        || minute > 59
        || second > 59
    {
        return None;
    }
    let days = crate::date::days(year, month, day);
    let local = ((days * 24 + hour) * 60 + minute) * 60 + second;
    u64::try_from(local - quarters * 900).ok()
}

fn days_in_month(year: i64, month: i64) -> i64 {
    let (next_year, next) = if month == 12 {
        (year + 1, 1)
    } else {
        (year, month + 1)
    };
    crate::date::days(next_year, next, 1) - crate::date::days(year, month, 1)
}
