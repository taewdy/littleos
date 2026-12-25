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
use alloc::collections::BTreeMap;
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

pub struct Group<'a> {
    pub number: &'a str,
    pub last: &'a Message,
    pub unread: u32,
}

pub struct Grouping<'a> {
    messages: &'a [Message],
    /// National part to the international number, or `None` if several share it.
    international: BTreeMap<&'a str, Option<&'a str>>,
}

impl<'a> Grouping<'a> {
    pub fn new(messages: &'a [Message]) -> Self {
        let mut international = BTreeMap::new();
        for message in messages {
            let number = message.number.as_str();
            if let Some(national) = national_part(number) {
                international
                    .entry(national)
                    .and_modify(|known| {
                        if *known != Some(number) {
                            *known = None;
                        }
                    })
                    .or_insert(Some(number));
            }
        }
        Self {
            messages,
            international,
        }
    }

    /// The number that names the thread `number` belongs to.
    pub fn key<'b>(&self, number: &'b str) -> &'b str
    where
        'a: 'b,
    {
        if number.len() < MIN_NATIONAL || !all_digits(number) {
            return number;
        }
        let whole = self.international.get(number);
        let trimmed = number
            .strip_prefix('0')
            .and_then(|n| self.international.get(n));
        match (whole, trimmed) {
            (Some(Some(only)), None) | (None, Some(Some(only))) => only,
            _ => number,
        }
    }

    /// One entry per conversation, in no useful order.
    pub fn threads(&self) -> Vec<Group<'a>> {
        let mut groups: BTreeMap<&'a str, Group<'a>> = BTreeMap::new();
        for message in self.messages {
            let number = self.key(&message.number);
            let group = groups.entry(number).or_insert(Group {
                number,
                last: message,
                unread: 0,
            });
            if (message.time, message.id) > (group.last.time, group.last.id) {
                group.last = message;
            }
            group.unread += (message.state == MessageState::ReceivedUnread) as u32;
        }
        groups.into_values().collect()
    }
}
