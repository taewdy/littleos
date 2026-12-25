//! virtio-gpu 2D against a scripted device.
mod fake;
use fake::{Chain, Fake, FakeBarrier, FakeDma, FakeMmio, Pump, Random};
use littleos_virtio::Error;
use littleos_virtio::gpu::*;
use std::cell::{Cell, RefCell};

type Driver = Gpu<FakeMmio, FakeDma, FakeBarrier>;
const FRAMEBUFFER: u64 = 0x1_5000_0000;
const FULL: Rect = Rect {
    x: 0,
    y: 0,
    width: WIDTH,
    height: HEIGHT,
};

fn word(bytes: &[u8], index: usize) -> u32 {
    u32::from_le_bytes(bytes[index * 4..index * 4 + 4].try_into().unwrap())
}
fn words(bytes: &[u8]) -> Vec<u32> {
    (0..bytes.len() / 4).map(|i| word(bytes, i)).collect()
}
fn header(kind: u32) -> Vec<u8> {
    let mut bytes = vec![0; 24];
    bytes[..4].copy_from_slice(&kind.to_le_bytes());
    bytes
}
fn device() -> Fake {
    let fake = Fake::new(16, 1 << 1, DMA_BYTES, &[(0, 64), (1, 16)]);
    fake.with(|w| w.config[8] = 1);
    fake
}
fn good_reply(chain: &Chain) -> Vec<u8> {
    if word(&chain.out, 0) != 0x100 {
        return header(0x1100);
    }
    let mut reply = header(0x1101);
    for value in [0u32, 0, 480, 800, 1, 0] {
        reply.extend(value.to_le_bytes());
    }
    reply.resize(408, 0);
    reply
}
fn open_with(
    fake: &Fake,
    mut answer: impl FnMut(&Chain) -> Vec<u8>,
) -> (Result<Driver, Error>, Vec<Vec<u8>>) {
    let log = RefCell::new(vec![]);
    let step = || {
        while let Some(chain) = fake.take(0) {
            log.borrow_mut().push(chain.out.clone());
            let reply = answer(&chain);
            fake.finish(0, &chain, &reply);
        }
    };
    let mut wait = Pump { limit: 20, step };
    let result = Gpu::new(fake.mmio(), fake.dma(), fake.barrier(), FRAMEBUFFER)
        .and_then(|mut gpu| gpu.wait_until_set_up(&mut wait).map(|()| gpu));
    (result, log.into_inner())
}
fn open() -> (Fake, Driver) {
    let fake = device();
    let driver = open_with(&fake, good_reply).0.unwrap();
    (fake, driver)
}

#[test]
fn setup_sends_the_specified_commands() {
    let fake = device();
    let (driver, log) = open_with(&fake, good_reply);
    let info = driver.unwrap().display_info();
    assert_eq!((info.width, info.height, info.enabled), (480, 800, true));
    assert_eq!(fake.with(|w| w.accepted), fake::VERSION_1);
    assert!(
        log.iter().all(|c| words(c)[1..6] == [0; 5]),
        "plain headers"
    );
    let bodies: Vec<_> = log.iter().map(|c| (word(c, 0), words(&c[24..]))).collect();
    assert_eq!(
        bodies,
        [
            (0x100, vec![]),
            (0x101, vec![1, 2, 480, 800]), // B8G8R8X8
            (0x106, vec![1, 1, 0x5000_0000, 1, 1_536_000, 0]),
            (0x103, vec![0, 0, 480, 800, 0, 1]),
        ]
    );
}

#[test]
fn setup_fails_on_any_bad_reply() {
    for step in 0..4 {
        for (reply, expected) in [
            (header(0x1200), Error::Device),
            (header(0x1205), Error::Device),
            (header(0x1100 + (step != 0) as u32), Error::Failed),
            (header(0), Error::Failed),
            (vec![], Error::Failed),
            (header(0x1100)[..23].to_vec(), Error::Failed),
        ] {
            let fake = device();
            let count = Cell::new(0);
            let (result, _) = open_with(&fake, |chain| {
                count.set(count.get() + 1);
                if count.get() == step + 1 {
                    reply.clone()
                } else {
                    good_reply(chain)
                }
            });
            assert_eq!(result.err(), Some(expected), "step {step} {reply:?}");
            assert_ne!(fake.with(|w| w.status & 0x80), 0);
        }
    }
    let fake = device();
    fake.with(|w| w.config[8] = 0);
    assert_eq!(
        open_with(&fake, good_reply).0.err(),
        Some(Error::Unsupported)
    );
    let fake = device();
    let mut silent = Pump {
        limit: 3,
        step: || (),
    };
    let mut gpu = Gpu::new(fake.mmio(), fake.dma(), fake.barrier(), FRAMEBUFFER).unwrap();
    assert_eq!(gpu.wait_until_set_up(&mut silent), Err(Error::TimedOut));
    let result = Gpu::new(fake.mmio(), fake.dma(), fake.barrier(), 4097);
    assert_eq!(result.err(), Some(Error::BadMemory));
}

#[test]
fn a_flush_transfers_then_presents() {
    let (fake, mut driver) = open();
    let rect = Rect {
        x: 7,
        y: 9,
        width: 100,
        height: 50,
    };
    let ticket = driver.request_flush(rect).unwrap();
    assert_eq!(driver.poll_flush(ticket), None);
    let transfer = fake.take(0).unwrap();
    assert_eq!(word(&transfer.out, 0), 0x105);
    let offset = 9 * STRIDE + 7 * 4;
    assert_eq!(words(&transfer.out[24..]), [7, 9, 100, 50, offset, 0, 1, 0]);
    fake.finish(0, &transfer, &header(0x1100));
    assert_eq!(driver.handle_interrupt(), Ok(Events::default()));
    assert_eq!(driver.poll_flush(ticket), None);
    let present = fake.take(0).unwrap();
    assert_eq!(word(&present.out, 0), 0x104);
    assert_eq!(words(&present.out[24..]), [7, 9, 100, 50, 1, 0]);
    fake.finish(0, &present, &header(0x1100));
    assert!(driver.handle_interrupt().unwrap().flushed);
    assert_eq!(driver.poll_flush(ticket), Some(Ok(())));
}

#[test]
fn rectangles_are_checked_at_every_edge() {
    let (fake, mut driver) = open();
    let edges = [0, 1, 479, 480, 481, 799, 800, 801, u32::MAX - 1, u32::MAX];
    let mut accepted = 0;
    for x in edges {
        for y in edges {
            for width in edges {
                for height in edges {
                    let inside = width > 0
                        && height > 0
                        && x as u64 + width as u64 <= 480
                        && y as u64 + height as u64 <= 800;
                    let result = driver.request_flush(Rect {
                        x,
                        y,
                        width,
                        height,
                    });
                    assert_eq!(result.is_ok(), inside);
                    if !inside {
                        assert_eq!(result, Err(Error::BadArgument));
                    }
                    accepted += inside as u32;
                }
            }
        }
    }
    assert!(accepted > 0);
    assert_eq!(
        std::iter::from_fn(|| fake.take(0)).count(),
        1,
        "one at a time"
    );
}

#[test]
fn requests_made_while_busy_are_merged() {
    let (fake, mut driver) = open();
    let first = driver
        .request_flush(Rect {
            x: 0,
            y: 0,
            width: 10,
            height: 10,
        })
        .unwrap();
    let second = driver
        .request_flush(Rect {
            x: 50,
            y: 60,
            width: 5,
            height: 5,
        })
        .unwrap();
    let third = driver
        .request_flush(Rect {
            x: 20,
            y: 90,
            width: 9,
            height: 9,
        })
        .unwrap();
    assert!(first != second && second == third);
    let mut seen = vec![];
    for step in 0..4 {
        let chain = fake.take(0).unwrap();
        seen.push(words(&chain.out[24..40]));
        fake.finish(0, &chain, &header(0x1100));
        driver.handle_interrupt().unwrap();
        assert_eq!(driver.poll_flush(first).is_some(), step >= 1);
        assert_eq!(driver.poll_flush(second).is_some(), step >= 3);
    }
    assert_eq!(seen[1], [0, 0, 10, 10]);
    assert_eq!(seen[3], [20, 60, 35, 39]);
    assert_eq!(fake.take(0), None);
}

#[test]
fn a_refused_flush_fails_only_its_own_ticket() {
    for failing in 0..2 {
        let (fake, mut driver) = open();
        let bad = driver.request_flush(FULL).unwrap();
        let good = driver.request_flush(FULL).unwrap();
        for step in 0..=failing {
            let chain = fake.take(0).unwrap();
            let reply = if step == failing { 0x1205 } else { 0x1100 };
            fake.finish(0, &chain, &header(reply));
            driver.handle_interrupt().unwrap();
        }
        assert_eq!(driver.poll_flush(bad), Some(Err(Error::Device)));
        for _ in 0..2 {
            let chain = fake.take(0).unwrap();
            fake.finish(0, &chain, &header(0x1100));
            driver.handle_interrupt().unwrap();
        }
        assert_eq!(driver.poll_flush(good), Some(Ok(())));
        assert_eq!(driver.poll_flush(bad), Some(Err(Error::Device)));
    }
}

#[test]
fn old_tickets_go_stale_and_the_index_wraps() {
    let (fake, mut driver) = open();
    let step = || {
        while let Some(chain) = fake.take(0) {
            fake.finish(0, &chain, &header(0x1100));
        }
    };
    let mut wait = Pump {
        limit: 1_000_000,
        step,
    };
    let old = driver.request_flush(FULL).unwrap();
    for i in 0..70_000 {
        let rect = Rect {
            x: i % 480,
            y: i % 800,
            width: 1,
            height: 1,
        };
        driver.flush_blocking(rect, &mut wait).unwrap();
    }
    assert_eq!(driver.poll_flush(old), Some(Err(Error::Stale)));
}

#[test]
fn a_nonsense_reply_or_ring_stops_the_driver_and_restart_recovers() {
    type Answer<'a> = &'a dyn Fn(&Fake, &Chain);
    let bad: [Answer; 5] = [
        &|f, c| f.finish(0, c, &header(0x1101)),
        &|f, c| f.push_raw(0, c.head as u32, 24), // reply never written
        &|f, c| f.push_raw(0, c.head as u32, 5000),
        &|f, _| f.push_raw(0, 1, 24),
        &|f, _| f.with(|w| w.set_used_index(0, 40_000)),
    ];
    for (index, answer) in bad.iter().enumerate() {
        let (fake, mut driver) = open();
        let active = driver.request_flush(FULL).unwrap();
        let queued = driver.request_flush(FULL).unwrap();
        let chain = fake.take(0).unwrap();
        answer(&fake, &chain);
        assert_eq!(
            driver.handle_interrupt(),
            Err(Error::Failed),
            "case {index}"
        );
        assert_eq!(driver.poll_flush(active), Some(Err(Error::Failed)));
        assert_eq!(driver.poll_flush(queued), Some(Err(Error::Failed)));
        assert_eq!(driver.request_flush(FULL), Err(Error::Failed));
        let step = || {
            while let Some(chain) = fake.take(0) {
                fake.finish(0, &chain, &good_reply(&chain));
            }
        };
        let mut wait = Pump { limit: 20, step };
        driver.restart().unwrap();
        assert!(matches!(driver.poll_flush(active), Some(Err(_))));
        assert!(matches!(driver.poll_flush(queued), Some(Err(_))));
        driver.flush_blocking(FULL, &mut wait).unwrap();
    }
}

#[test]
fn a_display_change_is_acknowledged() {
    let (fake, mut driver) = open();
    fake.with(|w| w.config[0] = 1);
    fake.config_change();
    assert!(driver.handle_interrupt().unwrap().display_changed);
    assert_eq!(fake.with(|w| w.config[4]), 1, "events_clear");
    fake.with(|w| w.config[0] = 0);
    fake.config_change();
    assert!(!driver.handle_interrupt().unwrap().display_changed);
}

#[test]
fn hostile_replies_never_panic() {
    let mut random = Random(0x6b0);
    for _ in 0..20_000 {
        let fake = device();
        let (result, _) = open_with(&fake, |chain| {
            let mut reply = good_reply(chain);
            for _ in 0..random.below(3) {
                let at = random.below(reply.len() as u64) as usize;
                reply[at] = random.next() as u8;
            }
            reply.truncate(random.below(4000) as usize);
            reply
        });
        if let Ok(mut driver) = result {
            driver.request_flush(FULL).unwrap();
            fake.take(0).unwrap();
            fake.push_raw(0, random.below(5) as u32, random.below(500) as u32);
            let _ = driver.handle_interrupt();
        }
    }
}

fn serve_one(fake: &Fake, driver: &mut Driver) -> u32 {
    let chain = fake.take(0).expect("a command");
    fake.finish(0, &chain, &good_reply(&chain));
    driver.handle_interrupt().unwrap();
    assert!(fake.owned() == 0);
    word(&chain.out, 0)
}

/// A restart happens while other programs wait for the CPU.
#[test]
fn restart_returns_at_once_and_interrupts_finish_the_setup() {
    let (fake, mut driver) = open();
    let old = driver.request_flush(FULL).unwrap();
    driver.restart().unwrap();
    assert!(matches!(driver.poll_flush(old), Some(Err(_))));
    let small = Rect {
        x: 3,
        y: 4,
        width: 5,
        height: 6,
    };
    let early = driver.request_flush(small).unwrap();
    assert_eq!(serve_one(&fake, &mut driver), 0x100);
    assert_eq!(driver.request_flush(FULL), Ok(early), "merged");
    for expected in [0x101, 0x106, 0x103] {
        assert_eq!(driver.poll_flush(early), None);
        assert_eq!(serve_one(&fake, &mut driver), expected);
    }
    let transfer = fake.take(0).unwrap();
    assert_eq!(word(&transfer.out, 0), 0x105);
    assert_eq!(words(&transfer.out[24..40]), [0, 0, 480, 800]);
    let next = driver.request_flush(small).unwrap();
    assert_ne!(next, early, "the first one is already on its way");
    fake.finish(0, &transfer, &header(0x1100));
    driver.handle_interrupt().unwrap();
    assert_eq!(driver.poll_flush(early), None);
    assert_eq!(serve_one(&fake, &mut driver), 0x104);
    assert_eq!(driver.poll_flush(early), Some(Ok(())));
    assert_eq!(driver.poll_flush(next), None);
    assert_eq!(serve_one(&fake, &mut driver), 0x105);
    assert_eq!(serve_one(&fake, &mut driver), 0x104);
    assert_eq!(driver.poll_flush(next), Some(Ok(())));
}

#[test]
fn a_failed_setup_fails_the_flush_that_waits_for_it() {
    for step in 0..4 {
        let (fake, mut driver) = open();
        driver.restart().unwrap();
        let ticket = driver.request_flush(FULL).unwrap();
        for _ in 0..step {
            serve_one(&fake, &mut driver);
        }
        let chain = fake.take(0).unwrap();
        fake.finish(0, &chain, &header(0x1200));
        assert_eq!(driver.handle_interrupt(), Err(Error::Failed));
        assert_eq!(driver.poll_flush(ticket), Some(Err(Error::Failed)));
        driver.restart().unwrap();
        assert!(matches!(driver.poll_flush(ticket), Some(Err(_))));
    }
}
