//! Which messages belong to one conversation.
//!
//! Numbers are compared exactly, with one exception. A person saved as
//! 0491 570 006 answers as +61491570006, so a national number joins an
//! international one when that has a known country code followed by the national
//! number, with or without its leading 0. This applies only if exactly one
//! international number among the stored messages fits and at least eight digits
//! agree. If a second country fits, the national number is on its own again:
//! splitting a conversation is untidy, but merging two people is a privacy fault.
//! A merged thread is named by its international number, which works from anywhere.
//!
//! Names, withheld senders and anything with `*` or `#` match only themselves.
//! Other prefixes such as 00 and 011 are not interpreted, because the same digits
//! mean different things in different countries.
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;
use littleos_proto::{Message, MessageState};

const MIN_NATIONAL: usize = 8;

/// ITU-T E.164 assigned country codes, position on 15 December 2016 (Annex to
/// Operational Bulletin 1114). Codes not listed have three digits.
const TWO_DIGIT_CODES: [u8; 44] = [
    20, 27, 30, 31, 32, 33, 34, 36, 39, 40, 41, 43, 44, 45, 46, 47, 48, 49, 51, 52, 53, 54, 55, 56,
    57, 58, 60, 61, 62, 63, 64, 65, 66, 81, 82, 84, 86, 90, 91, 92, 93, 94, 95, 98,
];

fn all_digits(text: &str) -> bool {
    text.bytes().all(|b| b.is_ascii_digit())
}

/// The part of an international number after its country code.
fn national_part(number: &str) -> Option<&str> {
    let digits = number.strip_prefix('+').filter(|d| all_digits(d))?;
    let two = digits.get(..2)?.parse().ok()?;
    let code = match two {
        10..=19 | 70..=79 => 1,
        0..=9 => return None,
        _ if TWO_DIGIT_CODES.contains(&two) => 2,
        _ => 3,
    };
    digits.get(code..).filter(|n| n.len() >= MIN_NATIONAL)
}

/// Whether an international number with this national part is what `number`,
/// a national one, stands for.
fn fits(national: &str, number: &str) -> bool {
    number == national || number.strip_prefix('0') == Some(national)
}

fn is_national(number: &str) -> bool {
    number.len() >= MIN_NATIONAL && all_digits(number)
}

/// The messages in the same thread as `number`, in their given order.
pub fn thread<'a>(messages: &'a [Message], number: &str) -> Vec<&'a Message> {
    // The one international number that a national one stands for.
    let full = |number: &str| {
        let mut all = messages.iter().map(|m| m.number.as_str());
        let mut fitting = all.by_ref().filter(|full| {
            is_national(number) && national_part(full).is_some_and(|n| fits(n, number))
        });
        let first = fitting.next()?;
        fitting.all(|other| other == first).then_some(first)
    };
    let key = full(number).unwrap_or(number);
    // At most two national forms can belong to it. Each must stand for it alone.
    let national = national_part(key).unwrap_or("");
    let forms = [String::from(national), format!("0{national}")];
    let joined = forms.each_ref().map(|form| full(form) == Some(key));
    let ours = |n: &str| n == key || (0..2).any(|at| joined[at] && forms[at] == n);
    messages.iter().filter(|m| ours(&m.number)).collect()
}

pub struct Group<'a> {
    pub number: &'a str,
    pub last: &'a Message,
    pub unread: u32,
}

/// One entry per conversation, in no useful order. Uses sorted lists because a
/// map's many small nodes are slow to allocate on a fragmented program heap.
pub fn threads(messages: &[Message]) -> Vec<Group<'_>> {
    // National part and whole of each distinct international number.
    let mut international = Vec::with_capacity(messages.len());
    for number in messages.iter().map(|m| m.number.as_str()) {
        if let Some(national) = national_part(number) {
            international.push((national, number));
        }
    }
    international.sort_unstable();
    international.dedup();
    let matching = |national: &str| {
        let from = international.partition_point(|(n, _)| *n < national);
        let count = international[from..].partition_point(|(n, _)| *n == national);
        &international[from..from + count]
    };
    let key = |number| {
        if !is_national(number) {
            return number;
        }
        let trimmed = number.strip_prefix('0').map_or(&[][..], matching);
        match (matching(number), trimmed) {
            ([(_, only)], []) | ([], [(_, only)]) => only,
            _ => number,
        }
    };
    let mut all = Vec::with_capacity(messages.len());
    all.extend(messages.iter().map(|m| (key(m.number.as_str()), m)));
    all.sort_unstable_by_key(|(number, m)| (*number, m.time, m.id));
    all.chunk_by(|a, b| a.0 == b.0)
        .filter_map(|group| {
            let (number, last) = *group.last()?;
            let unread = |(_, m): &&(&str, &Message)| m.state == MessageState::ReceivedUnread;
            Some(Group {
                number,
                last,
                unread: group.iter().filter(unread).count() as u32,
            })
        })
        .collect()
}
