//! Limits and grammar shared by every service. Each returns `Fault::Invalid`.
use crate::{
    CallKind, CallRecord, Fault, MAX_CONTACTS, MAX_NAME_CHARS, MAX_NUMBER_CHARS, MAX_TEXT_CHARS,
    Settings, Sharing,
};

fn ensure(good: bool) -> Result<(), Fault> {
    if good { Ok(()) } else { Err(Fault::Invalid) }
}

pub(crate) fn within(value: &str, max_chars: usize) -> bool {
    value.len() <= max_chars * 4 && value.chars().count() <= max_chars
}

/// A contact name: not blank, no control characters.
pub fn name(value: &str) -> Result<(), Fault> {
    ensure(
        within(value, MAX_NAME_CHARS)
            && !value.trim().is_empty()
            && !value.chars().any(char::is_control),
    )
}

/// Something that can be dialled or sent to.
pub fn number(value: &str) -> Result<(), Fault> {
    let rest = value.strip_prefix('+').unwrap_or(value);
    ensure(
        value.len() <= MAX_NUMBER_CHARS
            && !rest.is_empty()
            && rest.bytes().all(|b| matches!(b, b'0'..=b'9' | b'*' | b'#')),
    )
}

/// The origin of a received message or call. Networks also use names such as
/// "LittleBank", and withhold numbers, so this may be empty or not dialable.
/// Bidirectional controls are refused because they can disguise a sender. The
/// phone service replaces them so that the message is not lost.
pub fn sender(value: &str) -> Result<(), Fault> {
    let hidden =
        |c: char| c.is_control() || matches!(c, '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}');
    ensure(within(value, MAX_NUMBER_CHARS) && !value.chars().any(hidden))
}

/// A call-log entry. An outgoing number may be unknown after a restart, but if
/// there is one it was dialled.
pub fn call(value: &CallRecord) -> Result<(), Fault> {
    if value.kind == CallKind::Outgoing && !value.number.is_empty() {
        number(&value.number)?;
    }
    sender(&value.number)?;
    ensure(!value.unseen || value.kind == CallKind::Missed)
}

/// Text to send.
pub fn text(value: &str) -> Result<(), Fault> {
    ensure(!value.is_empty())?;
    received_text(value)
}

/// Received text may be empty.
pub fn received_text(value: &str) -> Result<(), Fault> {
    ensure(within(value, MAX_TEXT_CHARS))
}

pub fn settings(value: &Settings) -> Result<(), Fault> {
    ensure((-720..=840).contains(&value.utc_offset_minutes))
}

/// Also refuses duplicate recipients, and sharing that is on with nobody listed.
pub fn sharing(value: &Sharing) -> Result<(), Fault> {
    let ids = &value.recipients;
    ensure(
        (15..=1440).contains(&value.interval_minutes)
            && ids.len() <= MAX_CONTACTS
            && !(value.enabled && ids.is_empty())
            && ids
                .iter()
                .enumerate()
                .all(|(at, id)| !ids[..at].contains(id)),
    )
}
