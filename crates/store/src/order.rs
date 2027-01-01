//! The order of messages and calls in lists. See "Order" in
//! `docs/architecture/storage-format.md`.
use littleos_proto::{CallRecord, Id, Message, Time, UNKNOWN_TIME, is_known};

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
/// the latest known time before it, so the order is only right among these items,
/// which must be in ID order.
pub fn places<'a, T: Dated + 'a>(
    items: impl IntoIterator<Item = &'a T>,
) -> impl Iterator<Item = (Place, &'a T)> {
    let mut latest = UNKNOWN_TIME;
    items.into_iter().map(move |item| {
        let time = if is_known(item.time()) {
            item.time()
        } else {
            latest
        };
        latest = latest.max(time);
        ((time, item.id()), item)
    })
}
