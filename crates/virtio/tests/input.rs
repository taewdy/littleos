//! virtio-input against a scripted device.
mod fake;
use fake::{Fake, FakeBarrier, FakeDma, FakeMmio, Random};
use littleos_virtio::Error;
use littleos_virtio::input::*;

type Driver = Input<FakeMmio, FakeDma, FakeBarrier>;
const RING: usize = 64;

fn bits(codes: &[usize]) -> Vec<u8> {
    let mut map = vec![0; codes.iter().max().unwrap() / 8 + 1];
    codes.iter().for_each(|c| map[c / 8] |= 1 << (c % 8));
    map
}
fn axis(min: i32, max: i32) -> Vec<u8> {
    [min, max, 0, 0, 0]
        .iter()
        .flat_map(|v: &i32| v.to_le_bytes())
        .collect()
}
fn device(config: &[((u8, u8), Vec<u8>)]) -> Fake {
    let fake = Fake::new(18, 0, DMA_BYTES, &[(0, 64), (1, 64)]);
    fake.with(|w| w.input_config.extend(config.iter().cloned()));
    fake
}
fn keyboard() -> Fake {
    device(&[
        ((1, 0), b"Fictional Keyboard".to_vec()),
        ((3, 0), vec![6, 0, 0x27, 6, 1, 0, 2, 0]),
        ((0x11, 1), bits(&[1, 2, 28, 63])),
    ])
}
fn tablet(x: (i32, i32), y: (i32, i32)) -> Fake {
    device(&[
        ((0x11, 1), bits(&[0x110])),
        ((0x11, 3), bits(&[0, 1])),
        ((0x12, 0), axis(x.0, x.1)),
        ((0x12, 1), axis(y.0, y.1)),
    ])
}
fn open(fake: &Fake) -> Driver {
    Input::new(fake.mmio(), fake.dma(), fake.barrier(), 480, 800).unwrap()
}
fn send(fake: &Fake, kind: u16, code: u16, value: i32) -> bool {
    let Some(chain) = fake.take(0) else {
        return false;
    };
    let mut bytes = kind.to_le_bytes().to_vec();
    bytes.extend(code.to_le_bytes());
    bytes.extend(value.to_le_bytes());
    fake.finish(0, &chain, &bytes);
    true
}
fn drain(driver: &mut Driver) -> Vec<(u16, u16, i32)> {
    let mut out = [Event::default(); 7];
    let mut all = vec![];
    loop {
        let n = driver.read(&mut out).unwrap();
        all.extend(out[..n].iter().map(|e| (e.kind, e.code, e.value)));
        if n == 0 {
            return all;
        }
    }
}

#[test]
fn a_keyboard_is_identified_and_delivers_keys() {
    let fake = keyboard();
    let mut driver = open(&fake);
    assert_eq!(driver.kind(), Kind::Keyboard);
    assert_eq!(driver.name(), b"Fictional Keyboard");
    let expected = Identity {
        bus: 6,
        vendor: 0x627,
        product: 1,
        version: 2,
    };
    assert_eq!(driver.identity(), expected);
    assert_eq!(driver.axes(), None);
    assert_eq!(driver.handle_interrupt(), Ok(false));
    for event in [(1, 28, 1), (0, 0, 0), (1, 28, 2), (1, 28, 0), (0, 0, 0)] {
        assert!(send(&fake, event.0, event.1, event.2));
    }
    assert_eq!(driver.handle_interrupt(), Ok(true));
    assert_eq!(
        drain(&mut driver),
        [(1, 28, 1), (0, 0, 0), (1, 28, 2), (1, 28, 0), (0, 0, 0)]
    );
}

#[test]
fn a_tablet_scales_to_pixels() {
    let fake = tablet((0, 0x7fff), (-1000, 1000));
    let mut driver = open(&fake);
    assert_eq!(driver.kind(), Kind::Tablet);
    let ranges = (
        AxisRange {
            min: 0,
            max: 0x7fff,
        },
        AxisRange {
            min: -1000,
            max: 1000,
        },
    );
    assert_eq!(driver.axes(), Some(ranges));
    let mut last = -1;
    for raw in 0..=0x7fff {
        assert!(send(&fake, 3, 0, raw));
        let got = drain(&mut driver);
        let (_, _, pixel) = got[0];
        let exact = raw as f64 * 479.0 / 32767.0;
        assert!(
            (pixel as f64 - exact).abs() <= 0.5 + 1e-9,
            "{raw} -> {pixel}"
        );
        assert!(pixel == last || pixel == last + 1);
        last = pixel;
    }
    assert_eq!(last, 479);
    for (code, raw, pixel) in [
        (0, i32::MIN, 0),
        (0, i32::MAX, 479),
        (1, -1000, 0),
        (1, 0, 400),
        (1, 1000, 799),
        (1, i32::MIN, 0),
        (1, i32::MAX, 799),
    ] {
        send(&fake, 3, code, raw);
        assert_eq!(drain(&mut driver), [(3, code, pixel)]);
    }
    send(&fake, 1, 0x110, 1);
    assert_eq!(drain(&mut driver), [(1, 0x110, 1)]);
}

#[test]
fn the_widest_axis_does_not_overflow() {
    let fake = tablet((i32::MIN, i32::MAX), (i32::MAX - 1, i32::MAX));
    let mut driver = open(&fake);
    for (code, raw, pixel) in [
        (0, i32::MIN, 0),
        (0, i32::MAX, 479),
        (1, i32::MAX - 1, 0),
        (1, i32::MAX, 799),
    ] {
        send(&fake, 3, code, raw);
        assert_eq!(drain(&mut driver), [(3, code, pixel)]);
    }
}

#[test]
fn an_unusable_axis_range_is_not_a_tablet() {
    for range in [(0, 0), (5, 4), (i32::MAX, i32::MIN)] {
        let mut driver = open(&tablet(range, (0, 9)));
        assert_eq!((driver.kind(), driver.axes()), (Kind::Other, None));
        assert_eq!(driver.handle_interrupt(), Ok(false));
        assert_eq!(open(&tablet((0, 9), range)).kind(), Kind::Other);
    }
    assert_eq!(open(&device(&[])).kind(), Kind::Other);
    let short = device(&[
        ((0x11, 3), bits(&[0, 1])),
        ((0x12, 0), vec![0; 7]),
        ((0x12, 1), axis(0, 9)),
    ]);
    assert_eq!(open(&short).kind(), Kind::Other);
}

#[test]
fn overlong_config_is_clamped() {
    let fake = device(&[((1, 0), vec![b'n'; 255]), ((0x11, 1), vec![255; 255])]);
    let driver = open(&fake);
    assert_eq!(driver.name(), [b'n'; NAME_BYTES]);
    assert_eq!(driver.kind(), Kind::Keyboard);
}

#[test]
fn a_terminator_is_not_part_of_the_name() {
    for (raw, name) in [("Pad\0", "Pad"), ("\0", ""), ("", ""), ("Pad", "Pad")] {
        let fake = device(&[((1, 0), raw.as_bytes().to_vec())]);
        assert_eq!(open(&fake).name(), name.as_bytes());
    }
}

#[test]
fn unknown_or_malformed_events_are_dropped() {
    let fake = keyboard();
    let mut driver = open(&fake);
    for (kind, code, value) in [
        (2, 8, 1),  // wheel
        (4, 4, 9),  // scan code
        (0, 3, 0),  // SYN_DROPPED
        (1, 28, 3), // no such key state
        (1, 28, -1),
        (1, 0x300, 1), // past KEY_MAX
        (3, 0, 5),     // no axes on a keyboard
        (u16::MAX, 0, 0),
    ] {
        send(&fake, kind, code, value);
    }
    assert_eq!(driver.handle_interrupt(), Ok(false));
    for len in 0..8 {
        let chain = fake.take(0).unwrap();
        // A valid key press in memory, but not all of it claimed as written.
        fake.with(|w| w.fill(&chain, &[1, 0, 28, 0, 1, 0, 0, 0]));
        fake.push_raw(0, chain.head as u32, len);
    }
    assert_eq!(driver.handle_interrupt(), Ok(false));
    let fake = tablet((0, 9), (0, 9));
    let mut driver = open(&fake);
    send(&fake, 3, 2, 5);
    assert!(drain(&mut driver).is_empty());
}

#[test]
fn a_slow_reader_loses_nothing_the_device_could_deliver() {
    let fake = keyboard();
    let mut driver = open(&fake);
    let mut sent = 0;
    loop {
        let mut any = false;
        while send(&fake, 1, 1 + (sent % 100) as u16, 1) {
            sent += 1;
            any = true;
        }
        assert_eq!(driver.handle_interrupt(), Ok(true));
        if !any {
            break;
        }
    }
    assert!(sent >= 2 * RING, "buffered {sent}");
    let got = drain(&mut driver);
    let expected: Vec<_> = (0..sent).map(|i| (1, 1 + (i % 100) as u16, 1)).collect();
    assert_eq!(got, expected);
    let ready = std::iter::from_fn(|| fake.take(0)).count();
    assert_eq!(ready, RING, "every buffer is offered again");
}

#[test]
fn long_random_run_wraps_the_ring_index() {
    let fake = keyboard();
    let mut driver = open(&fake);
    let mut random = Random(0x1e4);
    let (mut sent, mut seen) = (0u32, 0u32);
    while seen < 200_000 {
        for _ in 0..random.below(70) {
            if send(&fake, 1, 1 + (sent % 700) as u16, (sent % 3) as i32) {
                sent += 1;
            }
        }
        if random.below(2) == 0 {
            driver.handle_interrupt().unwrap();
        }
        let mut out = vec![Event::default(); random.below(90) as usize];
        let n = driver.read(&mut out).unwrap();
        for e in &out[..n] {
            assert_eq!(
                (e.code, e.value),
                (1 + (seen % 700) as u16, (seen % 3) as i32)
            );
            seen += 1;
        }
    }
}

#[test]
fn ring_violations_stop_the_driver_until_reset() {
    for (id, len) in [(64, 8), (u32::MAX, 8), (0x1_0000, 8), (0, 9)] {
        let fake = keyboard();
        let mut driver = open(&fake);
        fake.take(0).unwrap();
        fake.push_raw(0, id, len);
        assert_eq!(driver.handle_interrupt(), Err(Error::Failed));
        assert_eq!(driver.read(&mut [Event::default()]), Err(Error::Failed));
        driver.restart().unwrap();
        assert!(send(&fake, 1, 28, 1));
        assert_eq!(drain(&mut driver), [(1, 28, 1)]);
    }
    let fake = keyboard();
    let mut driver = open(&fake);
    fake.with(|w| w.set_used_index(0, 65));
    assert_eq!(driver.handle_interrupt(), Err(Error::Failed));
}

#[test]
fn arguments_and_queue_size_are_checked() {
    for (width, height) in [(0, 800), (480, 0), (u32::MAX, 800)] {
        let f = keyboard();
        let result = Input::new(f.mmio(), f.dma(), f.barrier(), width, height);
        assert_eq!(result.err(), Some(Error::BadArgument));
    }
    let f = Fake::new(18, 0, DMA_BYTES, &[(0, 32)]);
    let result = Input::new(f.mmio(), f.dma(), f.barrier(), 480, 800);
    assert_eq!(result.err(), Some(Error::Unsupported));
}
