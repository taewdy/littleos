//! Whether two numbers reach the same line.
//!
//! 0491 570 006 and +61 491 570 006 are the same only in Australia. Elsewhere the
//! first is somebody else, so without the home country nothing is assumed.
//!
//! Country codes: ITU-T E.164 assigned country codes, position on 15 December
//! 2016 (Annex to Operational Bulletin 1114). See `docs/architecture/storage-format.md`.

/// Shortest national number that is matched. Shorter ones may be services.
const MIN_NATIONAL: usize = 8;

const TWO_DIGIT_CODES: [u16; 44] = [
    20, 27, 30, 31, 32, 33, 34, 36, 39, 40, 41, 43, 44, 45, 46, 47, 48, 49, 51, 52, 53, 54, 55, 56,
    57, 58, 60, 61, 62, 63, 64, 65, 66, 81, 82, 84, 86, 90, 91, 92, 93, 94, 95, 98,
];

/// A form in which equal lines compare equal. Costs no allocation.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Line<'a> {
    /// Known from the number itself, or from home for a national number.
    country: Option<u16>,
    /// Without the country code, or the whole text if there is none.
    rest: &'a str,
}

fn digits(text: &str) -> bool {
    text.bytes().all(|b| b.is_ascii_digit())
}

/// How many digits the country code at the start has. No code starts with 0.
fn code_length(digits: &str) -> Option<usize> {
    let two: u16 = digits.get(..2)?.parse().ok()?;
    match two {
        0..=9 => None,
        10..=19 | 70..=79 => Some(1),
        _ if TWO_DIGIT_CODES.contains(&two) => Some(2),
        _ => Some(3),
    }
}

/// Whether this is a complete country calling code, assigned or not.
pub fn is_country_code(code: u16) -> bool {
    match code {
        1 | 7 => true,
        20..=99 => TWO_DIGIT_CODES.contains(&code),
        200..=999 => !matches!(code / 100, 7) && !TWO_DIGIT_CODES.contains(&(code / 10)),
        _ => false,
    }
}

/// Splits `+61491570006` into 61 and `491570006`.
pub fn country(number: &str) -> Option<(u16, &str)> {
    let all = number.strip_prefix('+').filter(|d| digits(d))?;
    let (code, rest) = all.split_at_checked(code_length(all)?)?;
    Some((code.parse().ok()?, rest))
}

/// The national part of a number dialled inside `home`.
fn national(number: &str, home: u16) -> Option<&str> {
    if !digits(number) {
        return None;
    }
    let rest = match home {
        // North America: ten digits, with or without a leading 1.
        1 => {
            let rest = number.strip_prefix('1').unwrap_or(number);
            return (rest.len() == 10 && !rest.starts_with(['0', '1'])).then_some(rest);
        }
        // Italy: the 0 is part of the number.
        39 => number,
        // Without the 0 it could be a local number in some other town.
        _ => number.strip_prefix('0').filter(|n| !n.starts_with('0'))?,
    };
    (rest.len() >= MIN_NATIONAL).then_some(rest)
}

pub fn line(number: &str, home: Option<u16>) -> Line<'_> {
    let found =
        country(number).or_else(|| home.and_then(|home| Some((home, national(number, home)?))));
    match found {
        Some((country, rest)) => Line {
            country: Some(country),
            rest,
        },
        None => Line {
            country: None,
            rest: number,
        },
    }
}

/// Names, withheld senders and service codes match only themselves.
pub fn same(a: &str, b: &str, home: Option<u16>) -> bool {
    line(a, home) == line(b, home)
}
