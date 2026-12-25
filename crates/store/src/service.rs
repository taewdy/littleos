//! The service around the store: every request gets an answer, whatever state
//! the disk is in.
use crate::{Disk, Notice, OpenError, Store};
use alloc::vec::Vec;
use littleos_abi::manifest::Program;
use littleos_proto::{DataReply, DataRequest, Fault, Wire};

pub struct Service<D: Disk, F: FnMut() -> Option<D>> {
    find: F,
    store: Option<Store<D>>,
    /// The disk is too small, foreign or of another version. Left alone.
    refused: bool,
}

impl<D: Disk, F: FnMut() -> Option<D>> Service<D, F> {
    /// `find` returns the disk, or `None` while there is none.
    pub fn new(find: F) -> Self {
        Self {
            find,
            store: None,
            refused: false,
        }
    }

    /// Decodes and carries out one request. Send the reply, then the notices.
    /// Without a disk this answers `Unavailable`, with an unusable one `Storage`.
    pub fn answer(&mut self, sender: Program, body: &[u8]) -> (DataReply, Vec<Notice>) {
        let request = match DataRequest::decode(body) {
            Ok(request) if request.permits(sender) => request,
            Ok(_) => return (DataReply::Fault(Fault::Denied), Vec::new()),
            Err(fault) => return (DataReply::Fault(fault), Vec::new()),
        };
        match self.store() {
            Ok(store) => store.handle(sender, request),
            Err(fault) => (DataReply::Fault(fault), Vec::new()),
        }
    }

    /// Call this when no request is waiting, before waiting for the next. It
    /// does nothing if nothing has changed.
    pub fn idle(&mut self) {
        if let Some(store) = &mut self.store {
            store.idle();
        }
    }

    /// Tries again on each request while there is no disk or it cannot be read.
    fn store(&mut self) -> Result<&mut Store<D>, Fault> {
        if self.store.is_none() && !self.refused {
            let disk = (self.find)().ok_or(Fault::Unavailable)?;
            match Store::open(disk) {
                Ok(store) => self.store = Some(store),
                Err(error) => self.refused = error != OpenError::Storage,
            }
        }
        self.store.as_mut().ok_or(Fault::Storage)
    }
}
