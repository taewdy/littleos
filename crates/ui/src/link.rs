//! Requests to services: what is waiting, what is overdue and when to retry.
use alloc::collections::VecDeque;
use alloc::string::String;
use alloc::vec::Vec;

use littleos_proto::{
    DataReply, DataRequest, Fault, LocationReply, LocationRequest, PhoneReply, PhoneRequest,
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Request {
    Data(DataRequest),
    Phone(PhoneRequest),
    Location(LocationRequest),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Reply {
    Data(DataReply),
    Phone(PhoneReply),
    Location(LocationReply),
}

/// The service could not be reached, died, or took too long.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Unreachable;

/// Carry `request` to its service and hand the answer to `App::reply`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Outgoing {
    pub ticket: u32,
    pub request: Request,
    /// How long to wait for the service, in nanoseconds.
    pub timeout: u64,
}

pub const SECOND: u64 = 1_000_000_000;
/// Added to a request's own timeout before it is given up from this side.
pub const GRACE: u64 = 2 * SECOND;
/// Reads can simply be made again, so they do not hold up the screen.
const READ: u64 = 3 * SECOND / 2;
/// Longer than a service waits for the disk, or a call behind a text message.
const ACTION: u64 = 8 * SECOND;
/// The location service may first have to finish a message.
const REVOKE: u64 = 12 * SECOND;

/// Things that are kept up to date from a service.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Topic {
    Settings,
    Counts,
    Phone,
    Sharing,
    Contacts,
    Threads,
    Calls,
    Messages,
    Health,
}

impl Topic {
    pub const ALL: [Topic; 9] = [
        // Calls first: a ringing phone must not wait behind lists.
        Topic::Phone,
        Topic::Settings,
        Topic::Counts,
        Topic::Sharing,
        Topic::Messages,
        Topic::Threads,
        Topic::Calls,
        Topic::Contacts,
        Topic::Health,
    ];
}

/// Why a request was made, so that its answer can be understood.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Purpose {
    Load(Topic),
    SetSettings,
    SaveContact,
    DeleteContact,
    DeleteThread(String),
    MarkRead(String),
    MarkSeen,
    Acknowledge,
    Dial,
    Answer,
    HangUp,
    Dismiss,
    Tone,
    Send { number: String, text: String },
    Retry(u32),
    Configure,
    Revoke,
    ShareNow,
}

/// `Err(None)` is no answer at all.
pub type Outcome = Result<Reply, Option<Fault>>;

/// Sorts faults out of a reply.
pub fn outcome(reply: Result<Reply, Unreachable>) -> Outcome {
    match reply {
        Err(Unreachable) => Err(None),
        Ok(
            Reply::Data(DataReply::Fault(f))
            | Reply::Phone(PhoneReply::Fault(f))
            | Reply::Location(LocationReply::Fault(f)),
        ) => Err(Some(f)),
        Ok(reply) => Ok(reply),
    }
}

#[derive(Debug, Default)]
pub struct Link {
    next: u32,
    queue: VecDeque<Outgoing>,
    waiting: Vec<(u32, Purpose, u64)>,
}

impl Purpose {
    fn timeout(&self) -> u64 {
        match self {
            Purpose::Load(_) => READ,
            Purpose::Revoke => REVOKE,
            _ => ACTION,
        }
    }
}

impl Link {
    pub fn send(&mut self, request: Request, purpose: Purpose, now: u64) -> u32 {
        self.next = self.next.wrapping_add(1);
        let ticket = self.next;
        let timeout = purpose.timeout();
        self.queue.push_back(Outgoing {
            ticket,
            request,
            timeout,
        });
        self.waiting
            .push((ticket, purpose, now.saturating_add(timeout + GRACE)));
        ticket
    }

    /// What a call needs goes first, in the order it was asked for.
    pub fn take(&mut self, now: u64) -> Option<Outgoing> {
        let status = |o: &Outgoing| o.request == Request::Phone(PhoneRequest::Status);
        let first = self.queue.iter().position(|o| self.is_urgent(o.ticket));
        // Then what is known about it.
        let first = first.or_else(|| self.queue.iter().position(status));
        let out = self.queue.remove(first.unwrap_or(0))?;
        if let Some(w) = self.waiting.iter_mut().find(|w| w.0 == out.ticket)
            && w.1 == Purpose::HangUp
        {
            w.2 = now.saturating_add(out.timeout + GRACE);
        }
        Some(out)
    }

    /// Removes a hang-up that waited so long for its turn that it could meet
    /// another call.
    pub fn drop_stale(&mut self, now: u64) -> bool {
        let sent = |w: &(u32, Purpose, u64)| w.2.saturating_sub(ACTION + GRACE);
        let stale = |o: &Outgoing| {
            let mut waiting = self.waiting.iter();
            waiting.any(|w| {
                w.0 == o.ticket && w.1 == Purpose::HangUp && sent(w).saturating_add(SECOND) < now
            })
        };
        let stale = self.queue.iter().any(stale);
        if stale {
            self.withdraw(&Purpose::HangUp);
        }
        stale
    }

    /// Takes back what has not been collected yet.
    pub fn withdraw(&mut self, purpose: &Purpose) {
        let queue = &mut self.queue;
        self.waiting.retain(|w| {
            let queued = queue.iter().position(|o| o.ticket == w.0);
            match queued.filter(|_| w.1 == *purpose) {
                Some(at) => {
                    queue.remove(at);
                    false
                }
                None => true,
            }
        });
    }

    fn is_urgent(&self, ticket: u32) -> bool {
        let urgent = |p: &Purpose| matches!(p, Purpose::Dial | Purpose::Answer | Purpose::HangUp);
        self.waiting.iter().any(|w| w.0 == ticket && urgent(&w.1))
    }

    /// Ending a call is still wanted however long it had to wait its turn.
    fn never_given_up(&self, (ticket, purpose, _): &(u32, Purpose, u64)) -> bool {
        *purpose == Purpose::HangUp && self.queue.iter().any(|o| o.ticket == *ticket)
    }

    pub fn settle(&mut self, ticket: u32) -> Option<Purpose> {
        let at = self.waiting.iter().position(|w| w.0 == ticket)?;
        Some(self.waiting.remove(at).1)
    }

    pub fn is_waiting(&self, test: impl Fn(&Purpose) -> bool) -> bool {
        self.waiting.iter().any(|w| test(&w.1))
    }

    pub fn deadline(&self) -> Option<u64> {
        let given_up = self.waiting.iter().filter(|w| !self.never_given_up(w));
        given_up.map(|w| w.2).min()
    }

    /// A request nobody answered. It is withdrawn if it was never collected,
    /// so that a call or text is not made long after the user gave up on it.
    pub fn overdue(&mut self, now: u64) -> Option<u32> {
        let late = |w: &&(u32, Purpose, u64)| w.2 <= now && !self.never_given_up(w);
        let ticket = self.waiting.iter().find(late)?.0;
        self.queue.retain(|o| o.ticket != ticket);
        Some(ticket)
    }
}

/// Loading state of one topic.
#[derive(Clone, Copy, Debug, Default)]
pub struct Feed {
    pub wanted: bool,
    pub ticket: Option<u32>,
    pub failed: bool,
    pub loaded: bool,
    /// What is held no longer matches the service.
    pub stale: bool,
    /// Part way through a list.
    pub partial: bool,
    retry_at: u64,
    failures: u32,
}

impl Feed {
    pub fn due(&self, now: u64) -> bool {
        self.wanted && self.ticket.is_none() && self.retry_at <= now
    }

    /// Something changed: load at once, whatever happened before.
    pub fn refresh(&mut self) {
        self.wanted = true;
        self.stale = true;
        self.retry_at = 0;
    }

    pub fn succeed(&mut self) {
        self.failed = false;
        self.failures = 0;
        self.loaded = true;
        self.partial = false;
        self.wanted = self.stale;
    }

    /// Failed for longer than a service takes to start.
    pub fn is_down(&self) -> bool {
        self.failures >= 3
    }

    /// Tries again after 1/4, 1/2, 1, 2, 4, 8 and then every 15 seconds.
    pub fn fail(&mut self, now: u64) {
        self.wanted = true;
        self.failed = true;
        self.stale = true;
        self.partial = false;
        let wait = ((SECOND / 4) << self.failures.min(6)).min(15 * SECOND);
        self.failures += 1;
        self.retry_at = now.saturating_add(wait);
    }

    pub fn deadline(&self) -> Option<u64> {
        (self.wanted && self.ticket.is_none()).then_some(self.retry_at)
    }
}

pub trait Entry {
    fn same(&self, other: &Self) -> bool;
}

/// A list fetched a page at a time. The old list stays until the new is whole.
#[derive(Clone, Debug)]
pub struct Paged<T> {
    pub items: Vec<T>,
    /// How many there are in all, as the service last said.
    pub total: usize,
    fresh: Vec<T>,
    offset: u32,
    goal: usize,
}

impl<T> Default for Paged<T> {
    fn default() -> Self {
        Self {
            items: Vec::new(),
            total: 0,
            fresh: Vec::new(),
            offset: 0,
            goal: 0,
        }
    }
}

pub const PAGE: usize = 16;
/// Entries of a history kept in memory at once. Texts can be 600 characters.
pub const HISTORY: usize = 300;

impl<T: Entry + Clone> Paged<T> {
    /// Starts over, to end with at least `goal` entries if there are as many.
    pub fn restart(&mut self, goal: usize) {
        self.fresh.clear();
        self.offset = 0;
        self.goal = goal.max(self.items.len()).max(PAGE);
    }

    /// Continues past what is already held.
    pub fn extend(&mut self) {
        self.fresh = self.items.clone();
        self.offset = self.items.len() as u32;
        self.goal = self.items.len() + PAGE;
    }

    pub fn offset(&self) -> u32 {
        self.offset
    }

    pub fn has_more(&self) -> bool {
        self.items.len() < self.total && self.items.len() < HISTORY
    }

    /// Whether some entries exist but will not be fetched.
    pub fn is_cut(&self) -> bool {
        self.items.len() < self.total && self.items.len() >= HISTORY
    }

    /// Adds a page. True when the list is complete enough to show.
    pub fn add(&mut self, total: u32, page: Vec<T>) -> bool {
        let empty = page.is_empty();
        self.offset = self.offset.saturating_add(page.len() as u32);
        for item in page {
            // Entries can shift between pages when something new arrives.
            if !self.fresh.iter().any(|f| f.same(&item)) {
                self.fresh.push(item);
            }
        }
        let done = empty || self.offset >= total || self.fresh.len() >= self.goal;
        if done {
            self.items = core::mem::take(&mut self.fresh);
            self.total = if empty || self.offset >= total {
                self.items.len()
            } else {
                total as usize
            };
        }
        done
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    impl Entry for u32 {
        fn same(&self, other: &Self) -> bool {
            self == other
        }
    }

    #[test]
    fn pages_join_until_the_goal_or_the_end() {
        for total in 0..70u32 {
            for size in 1..=16 {
                let mut list = Paged::<u32>::default();
                list.restart(40);
                let mut rounds = 0;
                loop {
                    let from = list.offset();
                    let page = (from..total.min(from + size)).collect();
                    rounds += 1;
                    assert!(rounds < 100);
                    if list.add(total, page) {
                        break;
                    }
                }
                assert!(list.items.len() >= 40.min(total as usize));
                assert_eq!(list.has_more(), list.items.len() < total as usize);
                assert!(list.items.iter().copied().eq(0..list.items.len() as u32));
            }
        }
    }

    #[test]
    fn a_lying_total_cannot_loop() {
        let mut list = Paged::<u32>::default();
        list.restart(500);
        assert!(!list.add(u32::MAX, (0..16).collect()));
        assert!(list.add(u32::MAX, Vec::new()));
        assert!(!list.has_more());
    }

    #[test]
    fn overdue_requests_are_withdrawn() {
        let mut link = Link::default();
        let ticket = link.send(Request::Phone(PhoneRequest::Answer), Purpose::Answer, 5);
        assert_eq!(link.overdue(5 + ACTION + GRACE - 1), None);
        assert_eq!(link.overdue(5 + ACTION + GRACE), Some(ticket));
        assert_eq!(link.take(0), None);
        assert_eq!(link.settle(ticket), Some(Purpose::Answer));
        assert_eq!(link.overdue(u64::MAX), None);
    }
}
