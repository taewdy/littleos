//! virtio-console multiport against a scripted device.
mod fake;
use fake::{Fake, FakeBarrier, FakeDma, FakeMmio, Random};
use littleos_virtio::Error;
use littleos_virtio::serial::*;

type Driver = Serial<FakeMmio, FakeDma, FakeBarrier>;
const CONTROL_RX: u32 = 2;
const CONTROL_TX: u32 = 3;
const ADD: u16 = 1;
const REMOVE: u16 = 2;
const READY: u16 = 3;
const CONSOLE: u16 = 4;
const OPEN: u16 = 6;
const NAME: u16 = 7;

fn rx(port: u32) -> u32 {
    if port == 0 { 0 } else { 2 + 2 * port }
}
fn tx(port: u32) -> u32 {
    rx(port) + 1
}
fn device(ports: u32) -> Fake {
    let queues: Vec<_> = (0..2 * ports.max(1) + 2).map(|q| (q, 128)).collect();
    let fake = Fake::new(3, 1 << 1 | 1 << 2, DMA_BYTES, &queues);
    fake.with(|w| w.config[4..8].copy_from_slice(&ports.to_le_bytes()));
    fake
}
fn try_open(fake: &Fake) -> Result<Driver, Error> {
    Serial::new(fake.mmio(), fake.dma(), fake.barrier())
}
fn open() -> (Fake, Driver) {
    let fake = device(31);
    let driver = try_open(&fake).unwrap();
    (fake, driver)
}
/// Queues a control message, or returns false if the driver has no room.
fn control(fake: &Fake, port: u32, event: u16, value: u16, extra: &[u8]) -> bool {
    let Some(chain) = fake.take(CONTROL_RX) else {
        return false;
    };
    let mut bytes = port.to_le_bytes().to_vec();
    bytes.extend(event.to_le_bytes());
    bytes.extend(value.to_le_bytes());
    bytes.extend(extra);
    fake.finish(CONTROL_RX, &chain, &bytes);
    true
}
/// Takes and completes what the driver said on the control queue.
fn said(fake: &Fake) -> Vec<(u32, u16, u16)> {
    std::iter::from_fn(|| {
        let chain = fake.take(CONTROL_TX)?;
        fake.finish(CONTROL_TX, &chain, &[]);
        let o = &chain.out;
        assert_eq!(o.len(), 8);
        Some((
            u32::from_le_bytes(o[..4].try_into().unwrap()),
            u16::from_le_bytes([o[4], o[5]]),
            u16::from_le_bytes([o[6], o[7]]),
        ))
    })
    .collect()
}
fn connect(fake: &Fake, driver: &mut Driver, port: u32) {
    said(fake);
    control(fake, port, ADD, 1, &[]);
    driver.handle_interrupt().unwrap();
    assert_eq!(said(fake), [(port, READY, 1)]);
    control(fake, port, NAME, 1, b"littleos.modem\0");
    control(fake, port, OPEN, 1, &[]);
    assert!(driver.handle_interrupt().unwrap().changed);
    assert_eq!(said(fake), [(port, OPEN, 1)]);
    assert!(driver.link_up());
}
fn deliver(fake: &Fake, port: u32, bytes: &[u8]) -> bool {
    let Some(chain) = fake.take(rx(port)) else {
        return false;
    };
    fake.finish(rx(port), &chain, bytes);
    true
}
fn read_all(driver: &mut Driver) -> Vec<u8> {
    let mut all = vec![];
    let mut out = [0; 37];
    loop {
        let n = driver.read(&mut out).unwrap();
        all.extend(&out[..n]);
        if n == 0 {
            return all;
        }
    }
}

#[test]
fn the_handshake_finds_the_modem_among_other_ports() {
    let (fake, mut driver) = open();
    assert_eq!(fake.with(|w| w.accepted), fake::VERSION_1 | 1 << 1);
    assert_eq!(said(&fake), [(0, 0, 1)], "DEVICE_READY");
    for port in 0..4 {
        control(&fake, port, ADD, 1, &[]);
    }
    driver.handle_interrupt().unwrap();
    let ready: Vec<_> = (0..4).map(|p| (p, READY, 1)).collect();
    assert_eq!(said(&fake), ready);
    control(&fake, 0, CONSOLE, 1, &[]);
    control(&fake, 1, NAME, 1, b"littleos.modem2");
    control(&fake, 2, NAME, 1, b"littleos.mode");
    control(&fake, 3, NAME, 1, b"littleos.modem"); // no terminator, as specified
    assert!(
        !driver.handle_interrupt().unwrap().changed,
        "host not there yet"
    );
    assert_eq!(said(&fake), [(0, OPEN, 1), (3, OPEN, 1)]);
    assert!(!driver.link_up());
    assert_eq!(driver.write(b"AT"), Ok(0));
    control(&fake, 3, OPEN, 1, &[]);
    assert!(driver.handle_interrupt().unwrap().changed);
    assert!(driver.link_up());
    for port in 0..3 {
        assert_eq!(fake.take(rx(port)), None, "buffers only for the modem");
    }
    assert!(deliver(&fake, 3, b"OK"));
}

#[test]
fn the_modem_works_on_every_supported_port_number() {
    for port in 0..8 {
        let (fake, mut driver) = open();
        connect(&fake, &mut driver, port);
        deliver(&fake, port, b"\r\nRING\r\n");
        assert!(driver.handle_interrupt().unwrap().readable);
        assert_eq!(read_all(&mut driver), b"\r\nRING\r\n");
        assert_eq!(driver.write(b"ATA\r"), Ok(4));
        assert_eq!(fake.take(tx(port)).unwrap().out, b"ATA\r");
    }
}

#[test]
fn ports_beyond_the_supported_range_are_refused() {
    let (fake, mut driver) = open();
    said(&fake);
    for port in [8, 30, 31, 32, 40, u32::MAX] {
        for event in 0..=u8::MAX as u16 {
            assert!(control(&fake, port, event, 1, b"littleos.modem"));
            driver.handle_interrupt().unwrap();
            let expected = event == ADD && port < 31;
            let answer: &[_] = if expected { &[(port, READY, 0)] } else { &[] };
            assert_eq!(said(&fake), answer, "port {port} event {event}");
        }
    }
    assert!(!driver.link_up());
    // A device with two ports: port 2 does not exist.
    let fake = device(2);
    let mut driver = try_open(&fake).unwrap();
    said(&fake);
    control(&fake, 2, ADD, 1, &[]);
    driver.handle_interrupt().unwrap();
    assert!(said(&fake).is_empty());
}

#[test]
fn a_burst_of_announcements_is_answered_despite_a_small_queue() {
    let (fake, mut driver) = open();
    // The device does not take anything from the control queue yet.
    for port in 0..31 {
        assert!(control(&fake, port, ADD, 1, &[]));
    }
    driver.handle_interrupt().unwrap();
    let mut all = vec![];
    for _ in 0..10 {
        all.extend(said(&fake));
        driver.handle_interrupt().unwrap();
    }
    assert_eq!(all.remove(0), (0, 0, 1));
    all.sort();
    let expected: Vec<_> = (0..31).map(|p| (p, READY, (p < 8) as u16)).collect();
    assert_eq!(all, expected);
}

#[test]
fn transmit_fills_drains_and_reports_space() {
    let (fake, mut driver) = open();
    connect(&fake, &mut driver, 1);
    let data: Vec<u8> = (0..9000).map(|i| (i % 251) as u8).collect();
    let mut offered = 0;
    let mut seen: Vec<u8> = vec![];
    while offered < data.len() {
        let n = driver.write(&data[offered..]).unwrap();
        offered += n;
        if offered < data.len() {
            assert_eq!(driver.write(&data[offered..]), Ok(0));
        }
        let chains: Vec<_> = std::iter::from_fn(|| fake.take(tx(1))).collect();
        chains.iter().for_each(|c| seen.extend(&c.out));
        assert!(!driver.handle_interrupt().unwrap().writable);
        for chain in chains {
            fake.finish(tx(1), &chain, &[]);
        }
        let events = driver.handle_interrupt().unwrap();
        assert_eq!(events.writable, offered < data.len() || n == 0);
    }
    assert_eq!(seen, data);
    assert_eq!(driver.write(&[]), Ok(0));
    assert_eq!(fake.take(tx(1)), None);
}

#[test]
fn receive_keeps_order_across_partial_reads_and_empty_buffers() {
    let (fake, mut driver) = open();
    connect(&fake, &mut driver, 1);
    let mut random = Random(0x5e71a1);
    let (mut sent, mut seen) = (0u64, 0u64);
    while seen < 3_000_000 {
        for _ in 0..random.below(10) {
            let len = [0, 1, 7, 255, 256][random.below(5) as usize];
            let bytes: Vec<u8> = (0..len).map(|i| ((sent + i) % 253) as u8).collect();
            if deliver(&fake, 1, &bytes) {
                sent += len;
            }
        }
        let events = driver.handle_interrupt().unwrap();
        assert_eq!(events.readable, sent > seen);
        let mut out = vec![0; random.below(600) as usize];
        let n = driver.read(&mut out).unwrap();
        for byte in &out[..n] {
            assert_eq!(*byte as u64, seen % 253);
            seen += 1;
        }
    }
    read_all(&mut driver);
    let ready = std::iter::from_fn(|| fake.take(rx(1))).count();
    assert_eq!(ready, 8, "every receive buffer is offered again");
}

#[test]
fn long_run_wraps_every_data_ring() {
    let (fake, mut driver) = open();
    connect(&fake, &mut driver, 1);
    for i in 0..140_000u32 {
        assert_eq!(driver.write(&i.to_le_bytes()), Ok(4));
        let chain = fake.take(tx(1)).unwrap();
        assert!(deliver(&fake, 1, &chain.out));
        fake.finish(tx(1), &chain, &[]);
        assert!(driver.handle_interrupt().unwrap().readable);
        assert_eq!(read_all(&mut driver), i.to_le_bytes());
    }
    for i in 0..70_000u32 {
        control(&fake, 1, OPEN, (i % 2) as u16, &[]);
        assert!(driver.handle_interrupt().unwrap().changed);
        assert_eq!(driver.link_up(), i % 2 == 1);
    }
}

#[test]
fn host_close_and_reopen_are_reported_even_together() {
    let (fake, mut driver) = open();
    connect(&fake, &mut driver, 1);
    deliver(&fake, 1, b"last words");
    control(&fake, 1, OPEN, 0, &[]);
    let events = driver.handle_interrupt().unwrap();
    assert!(events.changed && events.readable && !driver.link_up());
    assert_eq!(driver.write(b"AT\r"), Ok(0));
    assert_eq!(read_all(&mut driver), b"last words");
    control(&fake, 1, OPEN, 1, &[]);
    assert!(driver.handle_interrupt().unwrap().changed && driver.link_up());
    control(&fake, 1, OPEN, 0, &[]);
    control(&fake, 1, OPEN, 1, &[]);
    assert!(driver.handle_interrupt().unwrap().changed && driver.link_up());
    control(&fake, 1, OPEN, 1, &[]);
    assert!(
        !driver.handle_interrupt().unwrap().changed,
        "nothing changed"
    );
}

/// QEMU drops a half-sent buffer without returning it when the host closes.
#[test]
fn buffers_lost_at_close_are_counted_and_restart_recovers_them() {
    let (fake, mut driver) = open();
    connect(&fake, &mut driver, 1);
    driver.write(&[1; 700]).unwrap();
    let chains: Vec<_> = std::iter::from_fn(|| fake.take(tx(1))).collect();
    assert_eq!(driver.lost_transmit_buffers(), 0, "merely busy");
    fake.finish(tx(1), &chains[1], &[]);
    fake.finish(tx(1), &chains[2], &[]);
    control(&fake, 1, OPEN, 0, &[]);
    driver.handle_interrupt().unwrap();
    assert_eq!(driver.lost_transmit_buffers(), 1);
    control(&fake, 1, OPEN, 1, &[]);
    driver.handle_interrupt().unwrap();
    driver.write(&[2; 100]).unwrap();
    assert_eq!(driver.lost_transmit_buffers(), 1, "only the old one");
    driver.restart().unwrap();
    assert!(!driver.link_up());
    connect(&fake, &mut driver, 1);
    assert_eq!(driver.lost_transmit_buffers(), 0);
    assert_eq!(driver.write(&[3; 4096]), Ok(2048));
}

#[test]
fn a_late_completion_is_no_longer_lost() {
    let (fake, mut driver) = open();
    connect(&fake, &mut driver, 1);
    driver.write(b"AT\r").unwrap();
    let chain = fake.take(tx(1)).unwrap();
    control(&fake, 1, OPEN, 0, &[]);
    driver.handle_interrupt().unwrap();
    assert_eq!(driver.lost_transmit_buffers(), 1);
    fake.finish(tx(1), &chain, &[]);
    driver.handle_interrupt().unwrap();
    assert_eq!(driver.lost_transmit_buffers(), 0);
}

#[test]
fn unplugging_ends_the_link_and_replugging_restores_it() {
    let (fake, mut driver) = open();
    connect(&fake, &mut driver, 1);
    deliver(&fake, 1, b"stale");
    control(&fake, 1, REMOVE, 1, &[]);
    assert!(driver.handle_interrupt().unwrap().changed);
    assert!(!driver.link_up());
    assert_eq!(driver.read(&mut [0; 9]), Ok(0));
    connect(&fake, &mut driver, 1);
    deliver(&fake, 1, b"fresh");
    driver.handle_interrupt().unwrap();
    assert_eq!(read_all(&mut driver), b"fresh");
    control(&fake, 1, REMOVE, 1, &[]);
    driver.handle_interrupt().unwrap();
    connect(&fake, &mut driver, 5);
    deliver(&fake, 5, b"moved");
    driver.handle_interrupt().unwrap();
    assert_eq!(read_all(&mut driver), b"moved");
}

#[test]
fn messages_out_of_order_or_too_short_are_ignored() {
    let (fake, mut driver) = open();
    said(&fake);
    control(&fake, 1, NAME, 1, b"littleos.modem"); // never added
    control(&fake, 1, OPEN, 1, &[]);
    control(&fake, 1, REMOVE, 1, &[]);
    for len in 0..8 {
        let chain = fake.take(CONTROL_RX).unwrap();
        fake.finish(CONTROL_RX, &chain, &[1, 0, 0, 0, 1, 0, 1][..len.min(7)]);
    }
    assert_eq!(driver.handle_interrupt(), Ok(Events::default()));
    assert!(said(&fake).is_empty());
    assert!(!driver.link_up());
}

#[test]
fn a_device_without_ports_is_unsupported() {
    let fake = device(0);
    assert_eq!(try_open(&fake).err(), Some(Error::Unsupported));
    let fake = device(31);
    fake.with(|w| w.features = fake::VERSION_1);
    assert_eq!(try_open(&fake).err(), Some(Error::Unsupported));
}

#[test]
fn ring_violations_on_any_queue_stop_the_driver() {
    for queue in [CONTROL_RX, CONTROL_TX, rx(1), tx(1)] {
        for (id, len) in [(200, 0), (u32::MAX, 0), (0, 5000)] {
            let (fake, mut driver) = open();
            connect(&fake, &mut driver, 1);
            driver.write(b"AT\r").unwrap();
            fake.push_raw(queue, id, len);
            assert_eq!(driver.handle_interrupt(), Err(Error::Failed));
            assert_eq!(driver.read(&mut [0; 4]), Err(Error::Failed));
            assert_eq!(driver.write(b"AT\r"), Err(Error::Failed));
            assert!(!driver.link_up());
            driver.restart().unwrap();
            connect(&fake, &mut driver, 1);
        }
    }
}

#[test]
fn hostile_control_streams_never_panic_or_break_the_handshake() {
    let mut random = Random(0xc0_4701);
    for _ in 0..300 {
        let (fake, mut driver) = open();
        for _ in 0..200 {
            let port = [0, 1, 2, 7, 8, 31, u32::MAX][random.below(7) as usize];
            let event = random.below(9) as u16;
            let extra: &[u8] = if random.below(2) == 0 {
                b"littleos.modem\0"
            } else {
                &[255; 100]
            };
            control(&fake, port, event, random.below(3) as u16, extra);
            if random.below(3) == 0 {
                driver.handle_interrupt().unwrap();
                said(&fake);
            }
            let _ = driver.write(&[0; 300]).unwrap();
            while let Some(chain) = fake.take(tx(1)) {
                fake.finish(tx(1), &chain, &[]);
            }
            deliver(&fake, 1, b"x");
            driver.read(&mut [0; 3]).unwrap();
        }
        for _ in 0..3 {
            driver.handle_interrupt().unwrap();
            said(&fake);
        }
        for port in 0..8 {
            control(&fake, port, REMOVE, 0, &[]);
        }
        driver.handle_interrupt().unwrap();
        connect(&fake, &mut driver, 1);
    }
}

/// A restart discards what was received, so the owner must read it first.
#[test]
fn a_restart_for_lost_buffers_waits_until_everything_is_read() {
    let (fake, mut driver) = open();
    connect(&fake, &mut driver, 1);
    driver.write(b"AT\r").unwrap();
    fake.take(tx(1)).unwrap();
    assert!(!driver.needs_restart(), "merely busy");
    deliver(&fake, 1, b"last ");
    deliver(&fake, 1, b"words");
    control(&fake, 1, OPEN, 0, &[]);
    driver.handle_interrupt().unwrap();
    assert_eq!(driver.lost_transmit_buffers(), 1);
    assert!(!driver.needs_restart(), "unread bytes");
    let mut out = [0; 7];
    assert_eq!(driver.read(&mut out), Ok(7));
    assert!(!driver.needs_restart(), "still unread bytes");
    assert_eq!(driver.read(&mut out), Ok(3));
    assert!(driver.needs_restart());
    // With the link back, seven buffers are enough to go on with.
    control(&fake, 1, OPEN, 1, &[]);
    driver.handle_interrupt().unwrap();
    assert!(!driver.needs_restart());
    for expected in 2..=8 {
        driver.write(b"AT\r").unwrap();
        fake.take(tx(1)).unwrap();
        control(&fake, 1, OPEN, 0, &[]);
        control(&fake, 1, OPEN, 1, &[]);
        driver.handle_interrupt().unwrap();
        assert_eq!(driver.lost_transmit_buffers(), expected);
        assert_eq!(driver.needs_restart(), expected == 8);
    }
    driver.restart().unwrap();
    assert!(!driver.needs_restart());
}
