//! Dividing long work into slices, so that no turn of the service depends on the
//! size of the disk or on what is on it. The work is a future that is only ever
//! polled by hand: it pauses itself and needs no waking.
use alloc::boxed::Box;
use core::future::{Future, poll_fn};
use core::pin::Pin;
use core::task::{Context, Poll, Waker};

/// Work in one slice: bytes read or checksummed, and about as much for the rest.
const SLICE: usize = 1 << 20;

#[derive(Default)]
pub struct Pace {
    done: usize,
}

impl Pace {
    /// Call this after each piece of work. Ends the slice if it is used up.
    pub async fn spend(&mut self, work: usize) {
        self.done = self.done.saturating_add(work);
        if self.done >= SLICE {
            self.rest().await;
        }
    }

    /// Ends the slice.
    pub async fn rest(&mut self) {
        self.done = 0;
        let mut paused = false;
        poll_fn(|_| {
            if paused {
                return Poll::Ready(());
            }
            paused = true;
            Poll::Pending
        })
        .await;
    }
}

pub struct Sliced<'a, T>(Pin<Box<dyn Future<Output = T> + 'a>>);

impl<'a, T> Sliced<'a, T> {
    pub fn new(work: impl Future<Output = T> + 'a) -> Self {
        Self(Box::pin(work))
    }

    /// Does one slice. Not to be called again after the result.
    pub fn step(&mut self) -> Option<T> {
        match self
            .0
            .as_mut()
            .poll(&mut Context::from_waker(Waker::noop()))
        {
            Poll::Ready(result) => Some(result),
            Poll::Pending => None,
        }
    }
}
