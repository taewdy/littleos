//! The order of messages and calls in lists. See "Order" in
//! `docs/architecture/storage-format.md`.
use littleos_proto::{CallRecord, Id, Message, Time, UNKNOWN_TIME};

/// Where an item belongs. Later is greater, and no two items are equal.
pub type Place = (Time, Id);

pub trait Dated {
    fn id(&self) -> Id;
    fn time(&self) -> Time;
}

impl Dated for Message {
    fn id(&self) -> Id {
        self.id
    }
    fn time(&self) -> Time {
        self.time
    }
}

impl Dated for CallRecord {
    fn id(&self) -> Id {
        self.id
    }
    fn time(&self) -> Time {
        self.time
    }
}

/// Every item with its place. An item without a time counts as being as late as
/// the latest item before it, so `items` must be all of one kind, in ID order.
pub fn places<T: Dated>(items: &[T]) -> impl ExactSizeIterator<Item = (Place, &T)> {
    let mut latest = UNKNOWN_TIME;
    items.iter().map(move |item| {
        let time = match item.time() {
            UNKNOWN_TIME => latest,
            time => time,
        };
        latest = latest.max(time);
        ((time, item.id()), item)
    })
}
