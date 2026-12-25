//! Reassembly of long messages, 3GPP TS 23.040 v18.0.0 clause 9.2.3.24.1.
//! Every part is stored as soon as it arrives, inside a message that grows in
//! place, so forgetting an entry here never loses text.
use crate::gsm7;
use crate::pdu::{Content, Deliver};
use alloc::string::String;
use alloc::vec::Vec;
use alloc::{format, vec};
use littleos_proto::{Id, MAX_TEXT_CHARS, Time};

const MAX_ENTRIES: usize = 8;
/// A longer message is stored as separate numbered parts.
const MAX_PARTS: u8 = 16;
const LIFETIME: u64 = 24 * 60 * 60 * crate::at::SECOND;
/// Stands where a part has not arrived.
pub const MISSING: char = '…';
pub const UNSUPPORTED: &str = "[Unsupported message]";

/// A message that has arrived at least in part.
pub struct Entry {
    pub sender: String,
    pub time: Time,
    reference: u16,
    parts: Vec<Option<Content>>,
    /// Written before the text, for a part stored alone.
    label: String,
    /// Stored records, each holding up to `MAX_TEXT_CHARS` of the text.
    pub records: Vec<Record>,
    expires: u64,
}

#[derive(Clone, Default)]
pub struct Record {
    /// 0 until stored.
    pub id: Id,
    pub text: String,
}

#[derive(Default)]
pub struct Inbox {
    entries: Vec<Entry>,
}

impl Inbox {
    /// Moves out the entry this part belongs to, with the part added, and the
    /// part's index. None if exactly this part is already there.
    pub fn offer(&mut self, d: Deliver, time: Time, now: u64) -> Option<(Entry, usize)> {
        let concat = d.concat.filter(|c| c.total > 1 && c.total <= MAX_PARTS);
        let label = match (d.concat, concat) {
            (Some(c), None) if c.total > 1 => format!("({}/{}) ", c.part, c.total),
            _ => String::new(),
        };
        let (reference, total, index) = match concat {
            Some(c) => (c.reference, c.total.into(), usize::from(c.part) - 1),
            None => (0, 1, 0),
        };
        let found = self.entries.iter().position(|e| {
            total > 1 && e.reference == reference && e.parts.len() == total && e.sender == d.sender
        });
        let mut entry = found.map(|i| self.entries.remove(i));
        if let Some(old) = &entry
            && let Some(have) = &old.parts[index]
        {
            if *have == d.content {
                self.entries.extend(entry);
                return None;
            }
            // The reference has been reused for a new message.
            entry = None;
        }
        let mut entry = entry.unwrap_or_else(|| Entry {
            sender: d.sender,
            time,
            reference,
            parts: vec![None; total],
            label,
            records: Vec::new(),
            expires: now.saturating_add(LIFETIME),
        });
        entry.parts[index] = Some(d.content);
        Some((entry, index))
    }

    /// Takes back an entry after its part was stored.
    pub fn stored(&mut self, entry: Entry) {
        if entry.parts.contains(&None) {
            self.keep(entry);
        }
    }

    /// Takes back an entry whose part could not be stored. It will come again.
    pub fn not_stored(&mut self, mut entry: Entry, index: usize) {
        entry.parts[index] = None;
        if entry.records.iter().any(|r| r.id != 0) {
            self.keep(entry);
        }
    }

    fn keep(&mut self, entry: Entry) {
        if self.entries.len() == MAX_ENTRIES {
            self.entries.remove(0);
        }
        self.entries.push(entry);
    }

    pub fn expire(&mut self, now: u64) {
        self.entries.retain(|e| e.expires > now);
    }

    pub fn deadline(&self) -> Option<u64> {
        self.entries.iter().map(|e| e.expires).min()
    }
}

impl Entry {
    /// The text so far, in pieces that each fit one stored message.
    pub fn pieces(&self) -> Vec<String> {
        let text = self.label.clone() + &self.text();
        let chars: Vec<char> = text.chars().collect();
        if chars.is_empty() {
            return vec![String::new()];
        }
        let pieces = chars.chunks(MAX_TEXT_CHARS);
        pieces.map(|p| p.iter().collect()).collect()
    }

    /// Joins neighbouring parts before decoding, because a sender may split a
    /// surrogate pair or an escape sequence between them.
    fn text(&self) -> String {
        let mut out = String::new();
        let mut rest = self.parts.as_slice();
        while let Some(first) = rest.first() {
            let same = |p: &&Option<Content>| {
                p.as_ref().map(core::mem::discriminant)
                    == first.as_ref().map(core::mem::discriminant)
            };
            let (run, after) = rest.split_at(rest.iter().take_while(same).count());
            rest = after;
            match first {
                None => out.push(MISSING),
                Some(Content::Unsupported) => out.push_str(UNSUPPORTED),
                Some(Content::Gsm(_)) => {
                    let septets = run.iter().flatten().flat_map(|c| match c {
                        Content::Gsm(s) => s.as_slice(),
                        _ => &[],
                    });
                    out += &gsm7::decode(&septets.copied().collect::<Vec<u8>>());
                }
                Some(Content::Ucs2(_)) => {
                    let units = run.iter().flatten().flat_map(|c| match c {
                        Content::Ucs2(u) => u.as_slice(),
                        _ => &[],
                    });
                    let decoded = char::decode_utf16(units.copied());
                    out.extend(decoded.map(|c| c.unwrap_or(char::REPLACEMENT_CHARACTER)));
                }
            }
        }
        let lines = out.replace("\r\n", "\n").replace('\r', "\n");
        lines
            .chars()
            .filter(|c| *c == '\n' || !c.is_control())
            .collect()
    }
}
