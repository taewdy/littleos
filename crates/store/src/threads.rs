//! Which messages belong to one conversation: those whose numbers `proto::number`
//! takes for the same line, given the home country. Without it only identical
//! numbers are grouped. Splitting a conversation is untidy, but merging two people
//! is a privacy fault.
use crate::order::{Place, places};
use alloc::vec::Vec;
use littleos_proto::number::{Line, line, same};
use littleos_proto::{Message, MessageState};

/// The messages in the same thread as `number`, in their given order.
pub fn thread<'a>(messages: &'a [Message], number: &str, home: Option<u16>) -> Vec<&'a Message> {
    let all = messages.iter();
    all.filter(|m| same(&m.number, number, home)).collect()
}

pub struct Group<'a> {
    /// The international form if a message has it, which works from anywhere, or
    /// else the form in the latest message.
    pub number: &'a str,
    /// By the order inside the conversation.
    pub last: &'a Message,
    /// Of `last`, among all messages.
    pub place: Place,
    pub unread: u32,
}

/// One entry per conversation, in no useful order. `messages` are all there are, in
/// ID order. Uses a sorted list because a map's many small nodes are slow to
/// allocate on a fragmented program heap.
pub fn threads(messages: &[Message], home: Option<u16>) -> Vec<Group<'_>> {
    let mut all: Vec<(Line, Place, &Message)> = Vec::with_capacity(messages.len());
    all.extend(places(messages).map(|(place, m)| (line(&m.number, home), place, m)));
    all.sort_unstable_by_key(|(line, _, m)| (*line, m.id));
    all.chunk_by(|a, b| a.0 == b.0)
        .filter_map(|group| {
            let inside = places(group.iter().map(|(_, _, m)| *m)).zip(group);
            let ((_, last), (_, place, _)) = inside.max_by_key(|((inside, _), _)| *inside)?;
            let mut numbers = group.iter().map(|(_, _, m)| m.number.as_str());
            let unread = group.iter().map(|(_, _, m)| m.state);
            let unread = unread.filter(|s| *s == MessageState::ReceivedUnread);
            Some(Group {
                number: numbers.find(|n| n.starts_with('+')).unwrap_or(&last.number),
                last,
                place: *place,
                unread: unread.count() as u32,
            })
        })
        .collect()
}
