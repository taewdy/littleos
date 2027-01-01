//! The service around the store: every request gets an answer, whatever state
//! the disk is in, and no single call into this does more than bounded work.
use crate::pace::Sliced;
use crate::{Disk, Notice, OpenError, Store, all_notices};
use alloc::vec::Vec;
use littleos_abi::manifest::Program;
use littleos_proto::{DataReply, DataRequest, Fault, Wire};

/// In nanoseconds, how long requests may wait for the disk, counted from when
/// opening it began. Shorter than any client waits. The interface has the shortest
/// limit, 1.5 s.
const PATIENCE: u64 = 1_000_000_000;

/// More than there are programs, each of which can wait for one answer.
const MAX_WAITING: usize = 8;

/// `T` is whatever a reply is addressed with.
pub struct Service<D: Disk + 'static, F: FnMut() -> Option<D>, T> {
    find: F,
    store: Option<Store<D>>,
    opening: Option<Opening<D>>,
    waiting: Vec<(T, Program, DataRequest)>,
    /// The disk is too small, foreign or of another version. Left alone.
    refused: bool,
    /// Somebody was told that nothing can be read.
    turned_away: bool,
}

struct Opening<D: Disk + 'static> {
    work: Sliced<'static, Result<Store<D>, OpenError>>,
    /// Nobody waits beyond this time.
    until: u64,
}

/// Send the replies, then the notices.
pub struct Answers<T> {
    pub replies: Vec<(T, DataReply)>,
    pub notices: Vec<Notice>,
}

impl<T> Default for Answers<T> {
    fn default() -> Self {
        Self {
            replies: Vec::new(),
            notices: Vec::new(),
        }
    }
}

impl<D: Disk, F: FnMut() -> Option<D>, T> Service<D, F, T> {
    /// `find` returns the disk, or `None` while there is none.
    pub fn new(find: F) -> Self {
        Self {
            find,
            store: None,
            opening: None,
            waiting: Vec::new(),
            refused: false,
            turned_away: false,
        }
    }

    /// Takes one request. `now` is any clock in nanoseconds that does not go back.
    /// If the disk has to be opened first, the answer comes from a later `step`.
    /// Without a disk, or while opening takes long, it is `Unavailable`; with an
    /// unusable disk, `Storage`.
    pub fn request(&mut self, now: u64, sender: Program, token: T, body: &[u8]) -> Answers<T> {
        let mut answers = Answers::default();
        let request = match DataRequest::decode(body) {
            Ok(request) if request.permits(sender) => request,
            Ok(_) => return fault(token, Fault::Denied),
            Err(reason) => return fault(token, reason),
        };
        if self.store.is_none() && self.opening.is_none() && !self.refused {
            // Tried again on each request while there is no disk or it cannot be read.
            self.opening = (self.find)().map(|disk| Opening {
                work: Store::opening(disk),
                until: now.saturating_add(PATIENCE),
            });
        }
        if let Some(opening) = &self.opening
            && now < opening.until
            && self.waiting.len() < MAX_WAITING
        {
            self.waiting.push((token, sender, request));
            return answers;
        }
        let otherwise = if self.refused {
            Fault::Storage
        } else {
            Fault::Unavailable
        };
        self.carry_out(token, sender, request, otherwise, &mut answers);
        answers
    }

    /// While this is true, call `step` again and again, but let other programs
    /// run in between.
    pub fn is_opening(&self) -> bool {
        self.opening.is_some()
    }

    /// Does the next slice of opening the disk.
    pub fn step(&mut self, now: u64) -> Answers<T> {
        let mut answers = Answers::default();
        let Some(opening) = &mut self.opening else {
            return answers;
        };
        let until = opening.until;
        let mut otherwise = Fault::Storage;
        match opening.work.step() {
            None if now < until => return answers,
            None => otherwise = Fault::Unavailable,
            Some(result) => {
                self.opening = None;
                match result {
                    Ok(store) => self.store = Some(store),
                    Err(error) => self.refused = error != OpenError::Storage,
                }
            }
        }
        for (token, sender, request) in core::mem::take(&mut self.waiting) {
            self.carry_out(token, sender, request, otherwise, &mut answers);
        }
        if self.store.is_some() && core::mem::take(&mut self.turned_away) {
            answers.notices.extend(all_notices());
        }
        answers
    }

    /// Call this when no request is waiting, before waiting for the next. It
    /// does nothing if nothing has changed.
    pub fn idle(&mut self) {
        if let Some(store) = &mut self.store {
            store.idle();
        }
    }

    fn carry_out(
        &mut self,
        token: T,
        sender: Program,
        request: DataRequest,
        otherwise: Fault,
        answers: &mut Answers<T>,
    ) {
        let reply = match &mut self.store {
            Some(store) => {
                let (reply, notices) = store.handle(sender, request);
                answers.notices.extend(notices);
                reply
            }
            None => {
                self.turned_away = true;
                DataReply::Fault(otherwise)
            }
        };
        answers.replies.push((token, reply));
    }
}

fn fault<T>(token: T, fault: Fault) -> Answers<T> {
    Answers {
        replies: [(token, DataReply::Fault(fault))].into(),
        notices: Vec::new(),
    }
}
