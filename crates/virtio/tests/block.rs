//! virtio-blk against a scripted device. See the virtio 1.4 block chapter.
mod fake;
use fake::{Chain, DMA_BASE, Fake, FakeBarrier, FakeDma, FakeMmio, Pump, Random};
use littleos_virtio::block::{Block, DMA_BYTES, MAX_TRANSFER, SECTOR, SLOTS, Token};
use littleos_virtio::{DeviceType, Driver as _, Error, probe};

const SIZE_MAX: u64 = 1 << 1;
const RO: u64 = 1 << 5;
const FLUSH: u64 = 1 << 9;
type Driver = Block<FakeMmio, FakeDma, FakeBarrier>;

fn device(features: u64, sectors: u64) -> Fake {
    let fake = Fake::new(2, features, DMA_BYTES, &[(0, 256)]);
    fake.with(|w| w.config[..8].copy_from_slice(&sectors.to_le_bytes()));
    fake
}
fn try_open(fake: &Fake) -> Result<Driver, Error> {
    Block::new(fake.mmio(), fake.dma(), fake.barrier())
}
fn open(features: u64, sectors: u64) -> (Fake, Driver) {
    let fake = device(features, sectors);
    let driver = try_open(&fake).unwrap();
    (fake, driver)
}
fn kind(chain: &Chain) -> u32 {
    u32::from_le_bytes(chain.out[..4].try_into().unwrap())
}
fn sector(chain: &Chain) -> usize {
    u64::from_le_bytes(chain.out[8..16].try_into().unwrap()) as usize
}

/// A correct disk that serves everything waiting.
fn serve(fake: &Fake, disk: &mut [u8]) -> usize {
    let mut count = 0;
    while let Some(chain) = fake.take(0) {
        answer(fake, disk, &chain);
        count += 1;
    }
    count
}
fn answer(fake: &Fake, disk: &mut [u8], chain: &Chain) {
    let at = sector(chain) * SECTOR;
    match kind(chain) {
        0 => {
            let len = chain.capacity() as usize - 1;
            let mut reply = disk[at..at + len].to_vec();
            reply.push(0);
            fake.finish(0, chain, &reply);
        }
        1 => {
            disk[at..at + chain.out.len() - 16].copy_from_slice(&chain.out[16..]);
            fake.finish(0, chain, &[0]);
        }
        4 => {
            assert_eq!((at, chain.out.len()), (0, 16));
            fake.finish(0, chain, &[0]);
        }
        other => panic!("request type {other}"),
    }
}

#[test]
fn probe_identifies_every_device_and_rejects_the_rest() {
    let fake = device(0, 1);
    for (id, expected) in [
        (0, None),
        (2, Some(DeviceType::Block)),
        (3, Some(DeviceType::Serial)),
        (16, Some(DeviceType::Gpu)),
        (18, Some(DeviceType::Input)),
        (1, Some(DeviceType::Other(1))),
    ] {
        fake.with(|w| w.device_id = id);
        assert_eq!(probe(&fake.mmio()), Ok(expected));
    }
    fake.with(|w| w.version = 1);
    assert_eq!(probe(&fake.mmio()), Err(Error::NotFound));
    fake.with(|w| (w.version, w.magic) = (2, 0));
    assert_eq!(probe(&fake.mmio()), Err(Error::NotFound));
}

#[test]
fn initialisation_follows_the_specified_order() {
    let (fake, driver) = open(FLUSH | RO | 1 << 28 | 1 << 40, 64);
    fake.with(|w| {
        assert_eq!(w.status_history, [0, 1, 3, 11, 15]);
        assert_eq!(w.accepted, fake::VERSION_1 | FLUSH | RO);
    });
    assert_eq!(driver.capacity_sectors(), 64);
    assert!(driver.read_only() && driver.can_flush());
    assert_eq!(driver.max_transfer(), MAX_TRANSFER);
}

#[test]
fn initialisation_failures_set_failed_and_never_start() {
    type Case<'a> = (&'a dyn Fn(&mut fake::World), Error);
    let cases: [Case; 5] = [
        (&|w| w.features = 0, Error::Unsupported),
        (&|w| w.refuse_features = true, Error::Unsupported),
        (
            &|w| w.rings.get_mut(&0).unwrap().max = 0,
            Error::Unsupported,
        ),
        (
            &|w| w.rings.get_mut(&0).unwrap().max = 8,
            Error::Unsupported,
        ),
        (&|w| w.unstable_config = u32::MAX, Error::Failed),
    ];
    for (index, (break_it, expected)) in cases.into_iter().enumerate() {
        let fake = device(FLUSH, 64);
        fake.with(|w| break_it(w));
        assert_eq!(try_open(&fake).err(), Some(expected), "case {index}");
        fake.with(|w| assert_eq!(w.status & 0x84, 0x80, "case {index}"));
    }
    let fake = device(FLUSH, 64);
    fake.with(|w| w.device_id = 3);
    assert_eq!(try_open(&fake).err(), Some(Error::NotFound));
    fake.with(|w| assert!(w.status_history.is_empty(), "touched another device"));

    let fake = device(FLUSH, 64);
    fake.with(|w| (w.reset_stuck, w.status) = (true, 15));
    let before = fake.with(|w| w.memory.clone());
    assert_eq!(try_open(&fake).err(), Some(Error::Failed));
    assert!(
        fake.with(|w| w.memory == before),
        "memory used before reset"
    );
}

#[test]
fn bad_dma_regions_are_refused() {
    let small = Fake::new(2, FLUSH, DMA_BYTES - 1, &[(0, 256)]);
    assert_eq!(try_open(&small).err(), Some(Error::BadMemory));
    for base in [DMA_BASE + 16, 0u64.wrapping_sub(4096)] {
        let fake = device(FLUSH, 64);
        let mut dma = fake.dma();
        dma.base = base;
        let result = Block::new(fake.mmio(), dma, fake.barrier());
        assert_eq!(result.err(), Some(Error::BadMemory));
    }
}

#[test]
fn capacity_is_read_consistently_and_refreshed() {
    let fake = device(FLUSH, 7 << 33);
    fake.with(|w| w.unstable_config = 3);
    let mut driver = try_open(&fake).unwrap();
    assert_eq!(driver.capacity_sectors(), 7 << 33);
    fake.with(|w| w.config[..8].copy_from_slice(&9u64.to_le_bytes()));
    fake.config_change();
    assert_eq!(driver.handle_interrupt(), Ok(false));
    assert_eq!(driver.capacity_sectors(), 9);
    assert_eq!(driver.submit_read(9, 512), Err(Error::OutOfRange));
}

#[test]
fn size_max_limits_a_request() {
    for (limit, expected) in [(511u32, None), (512, Some(512)), (5000, Some(4608))] {
        let fake = device(SIZE_MAX, 64);
        fake.with(|w| w.config[8..12].copy_from_slice(&limit.to_le_bytes()));
        match (try_open(&fake), expected) {
            (Ok(mut d), Some(max)) => {
                assert_eq!(d.max_transfer(), max);
                assert_eq!(d.submit_read(0, max + 512), Err(Error::BadArgument));
                assert!(d.submit_read(0, max).is_ok());
            }
            (result, _) => assert_eq!(result.err(), Some(Error::Unsupported)),
        }
    }
}

#[test]
fn ranges_are_checked_without_overflow() {
    for capacity in [0, 1, 128, u64::MAX] {
        let (fake, mut driver) = open(FLUSH, capacity);
        for (sector, len, expected) in [
            (0, 0, Error::BadArgument),
            (0, 511, Error::BadArgument),
            (0, MAX_TRANSFER + 512, Error::BadArgument),
            (capacity, 512, Error::OutOfRange),
            (u64::MAX, 512, Error::OutOfRange),
            (u64::MAX - 1, 1024, Error::OutOfRange),
        ] {
            assert_eq!(driver.submit_read(sector, len), Err(expected));
            assert_eq!(driver.begin_write(sector, len), Err(expected));
        }
        assert_eq!(fake.take(0), None);
    }
}

#[test]
fn read_write_and_flush_round_trip() {
    let (fake, mut driver) = open(FLUSH, 256);
    let mut disk = vec![0u8; 256 * SECTOR];
    let data: Vec<u8> = (0..MAX_TRANSFER).map(|i| (i * 7 + i / 512) as u8).collect();
    let write = driver.begin_write(3, data.len()).unwrap();
    for part in data.chunks(4096 - 8) {
        assert_eq!(fake.take(0), None, "started before commit");
        driver.append(write, part).unwrap();
    }
    assert_eq!(driver.append(write, &[1]), Err(Error::BadArgument));
    driver.commit(write).unwrap();
    assert_eq!(driver.append(write, &[]), Err(Error::BadArgument));
    assert_eq!(driver.commit(write), Err(Error::BadArgument));
    assert_eq!(driver.poll(write), None);
    assert_eq!(serve(&fake, &mut disk), 1);
    assert_eq!(driver.handle_interrupt(), Ok(true));
    fake.with(|w| assert_eq!(w.interrupt, 0, "not acknowledged"));
    assert_eq!(driver.poll(write), Some(Ok(())));
    driver.release(write);
    assert_eq!(driver.poll(write), Some(Err(Error::Stale)));
    assert_eq!(&disk[3 * SECTOR..][..data.len()], data);

    let read = driver.submit_read(3, data.len()).unwrap();
    let mut out = vec![0; 5000];
    assert_eq!(driver.copy_out(read, 0, &mut out), Err(Error::BadArgument));
    serve(&fake, &mut disk);
    driver.handle_interrupt().unwrap();
    driver.copy_out(read, 777, &mut out).unwrap();
    assert_eq!(out, data[777..5777]);
    let past = data.len() - 4999;
    assert_eq!(
        driver.copy_out(read, past, &mut out),
        Err(Error::BadArgument)
    );
    assert_eq!(
        driver.copy_out(read, usize::MAX, &mut out),
        Err(Error::BadArgument)
    );

    let mut wait = Pump {
        limit: 9,
        step: || {
            serve(&fake, &mut disk);
        },
    };
    driver.flush_blocking(&mut wait).unwrap();
    driver.write_blocking(9, &[5; 512], &mut wait).unwrap();
    let mut back = [0; 1024];
    driver.read_blocking(9, &mut back, &mut wait).unwrap();
    assert_eq!((back[0], back[511], back[512]), (5, 5, data[7 * 512]));
}

#[test]
fn an_incomplete_write_cannot_be_committed() {
    let (fake, mut driver) = open(FLUSH, 256);
    let token = driver.begin_write(0, 1024).unwrap();
    driver.append(token, &[1; 1023]).unwrap();
    assert_eq!(driver.commit(token), Err(Error::BadArgument));
    assert_eq!(fake.take(0), None);
    driver.release(token);
    assert_eq!(driver.commit(token), Err(Error::Stale));
}

#[test]
fn slots_run_out_and_come_back() {
    let (fake, mut driver) = open(FLUSH, 256);
    let tokens: Vec<Token> = (0..SLOTS)
        .map(|i| driver.submit_read(i as u64, 512).unwrap())
        .collect();
    assert_eq!(driver.submit_read(0, 512), Err(Error::Busy));
    assert_eq!(driver.submit_flush(), Err(Error::Busy));
    // Complete in reverse; each token must see its own data.
    let chains: Vec<Chain> = std::iter::from_fn(|| fake.take(0)).collect();
    for chain in chains.iter().rev() {
        let mut reply = vec![sector(chain) as u8 + 1; 512];
        reply.push(0);
        fake.finish(0, chain, &reply);
    }
    driver.handle_interrupt().unwrap();
    assert_eq!(
        driver.submit_flush(),
        Err(Error::Busy),
        "results still held"
    );
    for (i, token) in tokens.iter().enumerate() {
        let mut out = [0; 512];
        driver.copy_out(*token, 0, &mut out).unwrap();
        assert_eq!(out, [i as u8 + 1; 512]);
        driver.release(*token);
    }
    assert!(driver.submit_flush().is_ok());
}

#[test]
fn an_abandoned_request_keeps_its_slot_until_the_device_returns_it() {
    let (fake, mut driver) = open(FLUSH, 256);
    let mut never = Pump {
        limit: 2,
        step: || (),
    };
    let mut out = [0; 512];
    for _ in 0..SLOTS {
        let result = driver.read_blocking(0, &mut out, &mut never);
        assert_eq!(result, Err(Error::TimedOut));
    }
    assert_eq!(driver.submit_flush(), Err(Error::Busy));
    let chain = fake.take(0).unwrap();
    fake.finish(0, &chain, &[1; 513]);
    assert_eq!(driver.handle_interrupt(), Ok(true));
    assert!(driver.submit_flush().is_ok());
    assert_eq!(driver.submit_flush(), Err(Error::Busy));
}

#[test]
fn features_gate_writes_and_flushes() {
    let (_, mut driver) = open(RO | FLUSH, 256);
    assert_eq!(driver.begin_write(0, 512), Err(Error::ReadOnly));
    assert!(driver.submit_flush().is_ok());
    let (_, mut driver) = open(0, 256);
    assert_eq!(driver.submit_flush(), Err(Error::Unsupported));
    assert!(!driver.can_flush());
}

#[test]
fn every_status_byte_and_boundary_length_is_classified() {
    for status in 0..=255u8 {
        for len in [0u32, 1, 512, 513, 514, u32::MAX] {
            let (fake, mut driver) = open(FLUSH, 256);
            let token = driver.submit_read(0, 512).unwrap();
            let chain = fake.take(0).unwrap();
            let mut reply = vec![7; 512];
            reply.push(status);
            fake.with(|w| {
                w.fill(&chain, &reply);
                w.push(0, chain.head as u32, len);
            });
            let result = driver.handle_interrupt();
            if len > 513 {
                assert_eq!(result, Err(Error::Failed));
                assert_eq!(driver.poll(token), Some(Err(Error::Failed)));
                continue;
            }
            assert_eq!(result, Ok(true));
            let expected = match (status, len) {
                (0, 513) => Ok(()),
                (0, _) => Err(Error::Short),
                _ => Err(Error::Device),
            };
            assert_eq!(driver.poll(token), Some(expected), "{status} {len}");
            let copied = driver.copy_out(token, 0, &mut [0; 1]);
            assert_eq!(copied.is_ok(), expected.is_ok());
            driver.release(token);
            assert!(driver.submit_read(0, 512).is_ok(), "driver still works");
        }
    }
}

#[test]
fn an_unwritten_status_is_not_success() {
    let (fake, mut driver) = open(FLUSH, 256);
    for token in [0, 1].map(|s| {
        let l = 512;
        let t = driver.begin_write(s, l).unwrap();
        driver.append(t, &vec![0; l]).unwrap();
        driver.commit(t).unwrap();
        t
    }) {
        let chain = fake.take(0).unwrap();
        fake.push_raw(0, chain.head as u32, 1);
        driver.handle_interrupt().unwrap();
        assert_eq!(driver.poll(token), Some(Err(Error::Device)));
    }
}

/// Violations that make the ring untrustworthy.
#[test]
fn ring_violations_stop_the_driver_until_reset() {
    let violations: [&dyn Fn(&Fake); 7] = [
        &|f| f.push_raw(0, 1, 1),        // not a chain head
        &|f| f.push_raw(0, 3, 1),        // idle slot
        &|f| f.push_raw(0, 12, 1),       // spare descriptor
        &|f| f.push_raw(0, u32::MAX, 1), // out of range
        &|f| f.push_raw(0, 0x1_0000, 1), // truncates to a valid head
        &|f| f.with(|w| w.set_used_index(0, 2)),
        &|f| f.with(|w| w.set_used_index(0, u16::MAX)),
    ];
    for (index, violate) in violations.iter().enumerate() {
        let (fake, mut driver) = open(FLUSH, 256);
        let token = driver.submit_read(0, 512).unwrap();
        fake.take(0).unwrap();
        violate(&fake);
        assert_eq!(
            driver.handle_interrupt(),
            Err(Error::Failed),
            "case {index}"
        );
        fake.with(|w| {
            assert_ne!(w.status & 0x80, 0);
            assert_eq!(w.interrupt, 0, "interrupt storm");
        });
        assert_eq!(driver.poll(token), Some(Err(Error::Failed)));
        assert_eq!(driver.submit_read(0, 512), Err(Error::Failed));
        assert_eq!(driver.handle_interrupt(), Err(Error::Failed));

        fake.with(|w| w.reset_stuck = true);
        assert_eq!(driver.restart(), Err(Error::Failed));
        assert_eq!(driver.submit_read(0, 512), Err(Error::Failed));
        fake.with(|w| w.reset_stuck = false);
        driver.restart().unwrap();
        assert_eq!(driver.poll(token), Some(Err(Error::Stale)));
        let mut disk = vec![3; 256 * SECTOR];
        let mut wait = Pump {
            limit: 3,
            step: || {
                serve(&fake, &mut disk);
            },
        };
        let mut out = [0; 512];
        driver.read_blocking(1, &mut out, &mut wait).unwrap();
        assert_eq!(out, [3; 512]);
    }
}

#[test]
fn a_duplicate_completion_is_a_violation() {
    let (fake, mut driver) = open(FLUSH, 256);
    driver.submit_read(0, 512).unwrap();
    driver.submit_read(1, 512).unwrap();
    let chain = fake.take(0).unwrap();
    fake.finish(0, &chain, &[0; 513]);
    fake.push_raw(0, chain.head as u32, 513);
    assert_eq!(driver.handle_interrupt(), Err(Error::Failed));
}

#[test]
fn a_device_asking_for_reset_is_noticed() {
    let (fake, mut driver) = open(FLUSH, 256);
    fake.with(|w| (w.status, w.interrupt) = (w.status | 0x40, 2));
    assert_eq!(driver.handle_interrupt(), Err(Error::Failed));
    driver.restart().unwrap();
    assert_eq!(driver.handle_interrupt(), Ok(false));
}

/// More than two full turns of the 16-bit ring index, out of order, with a
/// model of the disk contents.
#[test]
fn long_random_run_wraps_the_ring_index() {
    let (fake, mut driver) = open(FLUSH, 32);
    let mut random = Random(0x11771e05);
    let mut disk = vec![0u8; 32 * SECTOR];
    let mut model = disk.clone();
    let mut live: Vec<(Token, Option<Vec<u8>>)> = vec![];
    let mut held: Vec<Chain> = vec![];
    let mut busy: Vec<(usize, usize)> = vec![];
    for round in 0..150_000u64 {
        while live.len() < SLOTS && random.below(4) != 0 {
            let first = random.below(31) as usize;
            let count = 1 + random.below(2) as usize;
            if busy
                .iter()
                .any(|&(s, n)| first < s + n && s < first + count)
            {
                break;
            }
            let range = first * SECTOR..(first + count) * SECTOR;
            let entry = match random.below(5) {
                0 => (driver.submit_flush().unwrap(), None),
                1 | 2 => {
                    let t = driver.begin_write(first as u64, range.len()).unwrap();
                    let bytes = vec![round as u8 ^ first as u8; range.len()];
                    driver.append(t, &bytes).unwrap();
                    driver.commit(t).unwrap();
                    model[range].copy_from_slice(&bytes);
                    (t, None)
                }
                _ => {
                    let t = driver.submit_read(first as u64, range.len()).unwrap();
                    (t, Some(model[range].to_vec()))
                }
            };
            busy.push((first, count));
            live.push(entry);
        }
        held.extend(std::iter::from_fn(|| fake.take(0)));
        while !held.is_empty() && random.below(3) != 0 {
            let chain = held.swap_remove(random.below(held.len() as u64) as usize);
            answer(&fake, &mut disk, &chain);
        }
        driver.handle_interrupt().unwrap();
        let mut index = 0;
        while index < live.len() {
            let Some(result) = driver.poll(live[index].0) else {
                index += 1;
                continue;
            };
            result.unwrap();
            let (token, expected) = live.remove(index);
            busy.remove(index);
            if let Some(expected) = expected {
                let mut out = vec![0; expected.len()];
                driver.copy_out(token, 0, &mut out).unwrap();
                assert_eq!(out, expected);
            }
            driver.release(token);
        }
    }
    assert!(fake.with(|w| w.total[&0]) > 2 * 65536);
}

#[test]
fn hostile_used_rings_never_panic() {
    let mut random = Random(0xbad_d15c);
    for _ in 0..20_000 {
        let (fake, mut driver) = open(FLUSH, 256);
        let tokens: Vec<_> = (0..1 + random.below(4))
            .map(|i| driver.submit_read(i, 512).unwrap())
            .collect();
        while fake.take(0).is_some() {}
        fake.with(|w| {
            let used = (w.rings[&0].used - DMA_BASE) as usize;
            for byte in &mut w.memory[used..used + 134] {
                *byte = [0, 3, 6, 9, 1, 2, 255, random.next() as u8][random.below(8) as usize];
            }
            w.interrupt = random.next() as u32;
        });
        let _ = driver.handle_interrupt();
        for token in tokens {
            let _ = driver.poll(token);
            let _ = driver.copy_out(token, 0, &mut [0; 600]);
            driver.release(token);
        }
        let _ = driver.submit_flush();
        assert!(driver.restart().is_ok() && driver.submit_flush().is_ok());
    }
}

/// The line stays high until every bit is acknowledged, known or not.
#[test]
fn unknown_interrupt_bits_are_acknowledged_and_ignored() {
    let (fake, mut driver) = open(FLUSH, 64);
    for bits in [4, 1 << 31, 0xffff_fff9] {
        fake.with(|w| w.interrupt = bits);
        assert_eq!(driver.handle_interrupt(), Ok(false));
        fake.with(|w| assert_eq!(w.interrupt, 0, "line still high"));
    }
}

/// Lets the kernel tell a line that fires for nothing from a busy device.
#[test]
fn completions_count_only_real_work() {
    let (fake, mut driver) = open(FLUSH, 64);
    let before = driver.completions();
    fake.config_change();
    driver.handle_interrupt().unwrap();
    driver.handle_interrupt().unwrap();
    assert_eq!(driver.completions(), before);
    driver.submit_flush().unwrap();
    driver.submit_flush().unwrap();
    serve(&fake, &mut []);
    driver.handle_interrupt().unwrap();
    assert_eq!(driver.completions(), before + 2);
}

#[test]
fn a_stopped_disk_is_reset_and_refuses_work_until_restarted() {
    let (fake, mut driver) = open(FLUSH, 64);
    let resets = fake.with(|w| w.resets);
    driver.stop();
    fake.with(|w| assert_eq!((w.status, w.resets), (0, resets + 1)));
    assert_eq!(driver.submit_flush(), Err(Error::Failed));
    driver.restart().unwrap();
    driver.submit_flush().unwrap();
}
