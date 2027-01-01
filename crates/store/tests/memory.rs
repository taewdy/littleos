//! Measures the heap the store needs at its limits.
mod common;
use common::*;
use littleos_proto::*;
use littleos_store::{MAX_MESSAGES, Store};
use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};

struct Counting;
static NOW: AtomicUsize = AtomicUsize::new(0);
static PEAK: AtomicUsize = AtomicUsize::new(0);

// SAFETY: every call is passed unchanged to `System`; the counters do not affect it.
unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        // 16 bytes stands in for allocator overhead.
        let now = NOW.fetch_add(layout.size() + 16, Relaxed) + layout.size() + 16;
        PEAK.fetch_max(now, Relaxed);
        // SAFETY: the caller upholds the contract of `alloc`.
        unsafe { System.alloc(layout) }
    }
    unsafe fn dealloc(&self, at: *mut u8, layout: Layout) {
        NOW.fetch_sub(layout.size() + 16, Relaxed);
        // SAFETY: the caller upholds the contract of `dealloc`.
        unsafe { System.dealloc(at, layout) }
    }
}
#[global_allocator]
static HEAP: Counting = Counting;

/// Keeps the simulated medium out of the measurement: no write cache or log.
struct Flat(Vec<u8>);
impl littleos_store::Disk for &mut Flat {
    fn sectors(&self) -> u64 {
        self.0.len() as u64 / 512
    }
    fn read(&mut self, at: u64, to: &mut [u8]) -> Result<(), littleos_store::DiskError> {
        to.copy_from_slice(&self.0[at as usize * 512..][..to.len()]);
        Ok(())
    }
    fn write(&mut self, at: u64, from: &[u8]) -> Result<(), littleos_store::DiskError> {
        self.0[at as usize * 512..][..from.len()].copy_from_slice(from);
        Ok(())
    }
    fn flush(&mut self) -> Result<(), littleos_store::DiskError> {
        Ok(())
    }
}

#[test]
fn peak_heap_at_every_limit() {
    let mut disk = Flat(vec![0; 64 << 20]);
    let base = NOW.load(Relaxed);
    PEAK.store(base, Relaxed);
    let mut store = Store::open(&mut disk).unwrap();
    let mut count = 0;
    loop {
        // Every sender differs, which is the worst case for grouping.
        let message = Message {
            id: 0,
            number: format!("+614{count:08}"),
            text: "a".repeat(384),
            time: KNOWN + count as u64,
            state: MessageState::ReceivedUnread,
        };
        match ask(&mut store, DataRequest::SaveMessage { message }) {
            DataReply::Id(_) => count += 1,
            reply => break assert_eq!(reply, DataReply::Fault(Fault::Full)),
        }
    }
    assert!(count > MAX_MESSAGES * 99 / 100, "{count}");
    ask(&mut store, DataRequest::ListThreads { offset: 0 });
    let running = PEAK.load(Relaxed) - base;
    drop(store);
    PEAK.store(base, Relaxed);
    let mut store = Store::open(&mut disk).unwrap();
    ask(&mut store, DataRequest::ListThreads { offset: 0 });
    let opening = PEAK.load(Relaxed) - base;
    drop(store);
    // Damage in both regions' first frames, so whichever is in use recovers.
    for region in [1, 1 + 16_384] {
        disk.0[(region + 1) * 512 + 100] ^= 1;
    }
    PEAK.store(base, Relaxed);
    let mut store = Store::open(&mut disk).unwrap();
    assert!(health(&mut store).0);
    let threads = ask(&mut store, DataRequest::ListThreads { offset: 0 });
    let DataReply::Threads { total, .. } = threads else {
        panic!()
    };
    assert!(total as usize > count * 9 / 10);
    let recovering = PEAK.load(Relaxed) - base;
    println!(
        "{count} messages, peak heap running {running}, after restart {opening}, \
         recovering {recovering}"
    );
    assert!(running.max(opening).max(recovering) < 7 << 20);
}
