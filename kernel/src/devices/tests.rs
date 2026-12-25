//! The phone's devices going wrong, with scripted ones behind the real drivers.
use super::*;
use crate::virtio_fake::{Chain, Fake, FakeBarrier, FakeDma, FakeMmio};
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::vec::Vec;

const FRAMEBUFFER: u64 = 0x1_5000_0000;
const SECOND: u64 = 1_000_000_000;
const BLOCK: usize = 3;
const GPU: usize = 5;
const PORT: usize = 7;
const KEYBOARD: usize = 31;

#[derive(Default)]
struct Lines {
    allowed: RefCell<[bool; SLOTS]>,
    time: Cell<u64>,
    /// Slot being discovered.
    slot: Cell<usize>,
}

struct Bench {
    fakes: Vec<Fake>,
    lines: Rc<Lines>,
}

impl Board for Bench {
    type Registers = FakeMmio;
    type Shared = FakeDma;
    type Fence = FakeBarrier;
    fn registers(&self, slot: usize) -> FakeMmio {
        self.lines.slot.set(slot);
        self.fakes[slot].mmio()
    }
    fn fence(&self) -> FakeBarrier {
        self.fakes[self.lines.slot.get()].barrier()
    }
    fn allow(&mut self, slot: usize, allow: bool) {
        self.lines.allowed.borrow_mut()[slot] = allow;
    }
    fn now(&self) -> u64 {
        self.lines.time.get()
    }
}

struct Rig {
    hub: Hub<Bench>,
    fakes: Vec<Fake>,
    lines: Rc<Lines>,
}

fn rig(prepare: impl Fn(&[Fake])) -> Rig {
    let mut fakes: Vec<_> = (0..SLOTS).map(|_| Fake::new(0, 0, 0, &[])).collect();
    fakes[BLOCK] = Fake::new(2, 1 << 9, block::DMA_BYTES, &[(0, 256)]);
    fakes[BLOCK].with(|w| w.config[0] = 200);
    fakes[GPU] = Fake::new(16, 0, gpu::DMA_BYTES, &[(0, 64), (1, 16)]);
    fakes[GPU].with(|w| w.config[8] = 1);
    let queues: Vec<_> = (0..18).map(|queue| (queue, 128)).collect();
    fakes[PORT] = Fake::new(3, 1 << 1, serial::DMA_BYTES, &queues);
    fakes[PORT].with(|w| w.config[4] = 8);
    fakes[KEYBOARD] = Fake::new(18, 0, input::DMA_BYTES, &[(0, 64), (1, 64)]);
    prepare(&fakes);
    let lines = Rc::new(Lines::default());
    let board = Bench {
        fakes: fakes.clone(),
        lines: lines.clone(),
    };
    let hub = Hub::discover(board, |size| {
        let screen = size == gpu::FRAMEBUFFER_BYTES;
        Some(FakeDma {
            base: if screen {
                FRAMEBUFFER
            } else {
                crate::virtio_fake::DMA_BASE
            },
            ..fakes[lines.slot.get()].dma()
        })
    });
    Rig { hub, fakes, lines }
}

fn healthy() -> Rig {
    rig(|_| ())
}

fn nothing(_: usize, _: &mut [u8]) {
    panic!("not a write");
}

const READ: Operation = Operation::Read {
    sector: 1,
    len: 512,
};
const PRESENT: Operation = Operation::Present {
    x: 1,
    y: 2,
    width: 3,
    height: 4,
};

impl Rig {
    fn is_allowed(&self, slot: usize) -> bool {
        self.lines.allowed.borrow()[slot]
    }
    /// Deliver interrupts as the interrupt controller would. How many came?
    fn deliver(&mut self) -> usize {
        for count in 0..1000 {
            let raised = |slot: &usize| {
                self.fakes[*slot].with(|w| w.interrupt != 0) && self.is_allowed(*slot)
            };
            let Some(slot) = (0..SLOTS).find(raised) else {
                return count;
            };
            self.hub.interrupt(slot);
        }
        panic!("the interrupts never end");
    }
    fn resets(&self, slot: usize) -> u32 {
        self.fakes[slot].with(|w| w.resets)
    }
    fn break_down(&mut self, slot: usize) {
        // NEEDS_RESET, with the configuration interrupt that announces it.
        self.fakes[slot].with(|w| (w.status, w.interrupt) = (w.status | 0x40, 2));
        self.deliver();
    }
    fn start(&mut self, operation: Operation) -> Result<(), Error> {
        self.hub.start(operation, &mut nothing)
    }
    /// Answer display commands until none is left, and return them.
    fn draw(&mut self) -> Vec<u32> {
        let mut commands = Vec::new();
        while let Some(chain) = self.fakes[GPU].take(0) {
            commands.push(word(&chain, 0));
            let mut reply = std::vec![0; if word(&chain, 0) == 0x100 { 408 } else { 24 }];
            let kind = if reply.len() > 24 { 0x1101u32 } else { 0x1100 };
            reply[..4].copy_from_slice(&kind.to_le_bytes());
            self.fakes[GPU].finish(0, &chain, &reply);
            self.deliver();
        }
        commands
    }
    fn serve_read(&mut self) {
        let chain = self.fakes[BLOCK].take(0).unwrap();
        let mut reply = std::vec![7; 512];
        reply.push(0);
        self.fakes[BLOCK].finish(0, &chain, &reply);
        self.deliver();
    }
    fn control(&mut self, event: u16, value: u16, text: &[u8]) {
        let chain = self.fakes[PORT].take(2).unwrap();
        let mut message = std::vec![1, 0, 0, 0];
        message.extend(event.to_le_bytes());
        message.extend(value.to_le_bytes());
        message.extend(text);
        self.fakes[PORT].finish(2, &chain, &message);
        self.deliver();
        while let Some(chain) = self.fakes[PORT].take(3) {
            self.fakes[PORT].finish(3, &chain, &[]);
        }
        self.deliver();
    }
    fn connect(&mut self) {
        self.control(1, 1, b"");
        self.control(7, 1, b"littleos.modem");
        self.control(6, 1, b"");
        assert!(self.hub.poll().port_changed);
    }
}

fn word(chain: &Chain, index: usize) -> u32 {
    u32::from_le_bytes(chain.out[index * 4..][..4].try_into().unwrap())
}

const SETUP: [u32; 4] = [0x100, 0x101, 0x106, 0x103];
const FLUSH: [u32; 2] = [0x105, 0x104];

#[test]
fn every_device_is_found_and_only_their_lines_are_open() {
    let mut r = healthy();
    for slot in 0..SLOTS {
        let used = [BLOCK, GPU, PORT, KEYBOARD].contains(&slot);
        assert_eq!(r.is_allowed(slot), used, "slot {slot}");
    }
    assert_eq!(r.hub.sectors(), Some(200));
    assert_eq!(r.hub.display().unwrap().address, FRAMEBUFFER);
    assert!(r.hub.has_input());
    // Requests made before the display is ready wait for it.
    r.start(PRESENT).unwrap();
    assert_eq!(r.draw(), [&SETUP[..], &FLUSH].concat());
    assert_eq!(r.hub.poll().display, Some(Ok(())));
    r.start(READ).unwrap();
    r.serve_read();
    assert_eq!(r.hub.poll().block, Some(Ok(())));
}

#[test]
fn a_disk_with_small_transfers_is_switched_off_before_it_can_interrupt() {
    let mut r = rig(|fakes| {
        fakes[BLOCK].with(|w| {
            w.features |= 1 << 1;
            w.config[8..12].copy_from_slice(&4096u32.to_le_bytes());
        })
    });
    assert_eq!(r.hub.sectors(), None);
    assert_eq!(r.start(READ), Err(Error::Unavailable));
    assert!(!r.is_allowed(BLOCK));
    r.fakes[BLOCK].with(|w| assert_eq!(w.status, 0, "still running"));
}

#[test]
fn an_interrupt_without_an_owner_is_silenced_at_once() {
    let mut r = healthy();
    r.deliver();
    r.lines.allowed.borrow_mut()[9] = true;
    r.fakes[9].with(|w| w.interrupt = 1);
    assert_eq!(r.deliver(), 1);
    assert!(!r.is_allowed(9));
}

/// The kernel once waited for the new display inside the interrupt, which kept
/// out the very interrupts that would have ended the wait.
#[test]
fn a_display_fault_is_only_noted_in_the_interrupt_and_repaired_later() {
    let mut r = healthy();
    r.draw();
    r.start(PRESENT).unwrap();
    let before = r.resets(GPU);
    r.break_down(GPU);
    assert_eq!(r.resets(GPU), before, "reset inside the interrupt");
    assert!(!r.is_allowed(GPU));
    assert_eq!(r.hub.poll().display, Some(Err(Error::Io)));
    assert_eq!(r.resets(GPU), before + 1);
    assert!(r.is_allowed(GPU));
    // The whole picture returns without its owner asking.
    assert_eq!(r.draw(), [&SETUP[..], &FLUSH].concat());
    assert_eq!(r.hub.poll(), Events::default());
    r.start(PRESENT).unwrap();
    assert_eq!(r.draw(), FLUSH);
    assert_eq!(r.hub.poll().display, Some(Ok(())));
}

#[test]
fn a_line_that_never_falls_costs_the_device_not_the_phone() {
    let mut r = healthy();
    r.fakes[BLOCK].with(|w| w.line_stuck = true);
    for round in 0..9 {
        r.start(READ).unwrap();
        let chain = r.fakes[BLOCK].take(0).unwrap();
        r.fakes[BLOCK].push_raw(0, chain.head.into(), 513);
        let count = r.deliver();
        assert!((2..=66).contains(&count), "{count} interrupts");
        assert!(!r.is_allowed(BLOCK));
        assert!(r.hub.poll().block.is_some());
        assert_eq!(r.is_allowed(BLOCK), round < 8);
    }
    assert_eq!(r.hub.sectors(), None);
    assert_eq!(r.start(READ), Err(Error::Unavailable));
    r.fakes[BLOCK].with(|w| assert_eq!(w.status, 0, "still running"));
}

/// A request in flight must not be left waiting when its device is reset.
#[test]
fn a_reset_for_a_stuck_line_ends_the_request_in_flight() {
    let mut r = healthy();
    r.draw();
    r.start(READ).unwrap();
    r.start(PRESENT).unwrap();
    for slot in [BLOCK, GPU] {
        r.fakes[slot].with(|w| (w.line_stuck, w.interrupt) = (true, 2));
        r.deliver();
    }
    let events = r.hub.poll();
    assert_eq!(events.block, Some(Err(Error::Io)));
    assert_eq!(events.display, Some(Err(Error::Io)));
}

#[test]
fn busy_or_slow_lines_are_not_mistaken_for_stuck_ones() {
    let mut r = healthy();
    for _ in 0..1000 {
        r.start(READ).unwrap();
        r.serve_read();
        assert_eq!(r.hub.poll().block, Some(Ok(())));
    }
    for _ in 0..1000 {
        // Sixty needless interrupts a second.
        r.lines.time.set(r.lines.time.get() + SECOND / 60);
        r.hub.interrupt(BLOCK);
    }
    assert_eq!((r.resets(BLOCK), r.is_allowed(BLOCK)), (1, true));
}

#[test]
fn faults_far_apart_are_forgiven_and_a_burst_is_not() {
    for (pause, survives) in [(61 * SECOND, true), (SECOND, false)] {
        let mut r = healthy();
        for fault in 0..100 {
            r.lines.time.set(r.lines.time.get() + pause);
            r.break_down(BLOCK);
            r.hub.poll();
            assert_eq!(r.hub.sectors().is_some(), survives || fault < 8, "{fault}");
        }
    }
    // A burst that stops in time does not count for ever.
    let mut r = healthy();
    for _ in 0..5 {
        for _ in 0..8 {
            r.break_down(BLOCK);
            r.hub.poll();
        }
        r.lines.time.set(r.lines.time.get() + 8 * 60 * SECOND);
    }
    assert!(r.hub.sectors().is_some());
}

#[test]
fn a_disk_that_changes_its_mind_at_a_reset_is_switched_off() {
    let mut r = healthy();
    r.fakes[BLOCK].with(|w| w.features |= 1 << 1);
    r.break_down(BLOCK);
    r.hub.poll();
    assert_eq!((r.hub.sectors(), r.is_allowed(BLOCK)), (None, false));
}

#[test]
fn an_abandoned_request_leaves_no_event_for_the_next_one() {
    let mut r = healthy();
    r.draw();
    r.start(READ).unwrap();
    r.start(PRESENT).unwrap();
    r.hub.abandon(Device::Block);
    r.hub.abandon(Device::Display);
    assert_eq!(r.hub.poll(), Events::default());
    r.start(READ).unwrap();
    r.serve_read();
    r.start(PRESENT).unwrap();
    r.draw();
    let events = r.hub.poll();
    assert_eq!((events.block, events.display), (Some(Ok(())), Some(Ok(()))));
}

/// Hanging up with output pending costs QEMU's half-sent buffer. Getting it
/// back takes a reset, which must wait for the last received bytes.
#[test]
fn bytes_received_before_a_hang_up_survive_a_stuck_transmit_buffer() {
    let mut r = healthy();
    r.connect();
    assert_eq!(r.hub.port_write(b"AT\r"), Ok(3));
    r.fakes[PORT].take(5).unwrap();
    let chain = r.fakes[PORT].take(4).unwrap();
    r.fakes[PORT].finish(4, &chain, b"NO CARRIER");
    r.control(6, 0, b"");
    let before = r.resets(PORT);
    let events = r.hub.poll();
    assert!(events.port_changed && events.port_readable);
    let mut out = [0; 6];
    assert_eq!(r.hub.port_read(&mut out), Ok(6));
    assert_eq!(&out, b"NO CAR");
    r.hub.poll();
    assert_eq!(r.hub.port_read(&mut out), Ok(4));
    assert_eq!(&out[..4], b"RIER");
    assert_eq!(r.resets(PORT), before);
    r.hub.poll();
    assert_eq!(r.resets(PORT), before + 1);
    assert_eq!(r.hub.port_read(&mut out), Err(Error::Unavailable));
    // This is routine, so it never uses up the resets for faults.
    for _ in 0..20 {
        r.connect();
        r.hub.port_write(b"AT\r").unwrap();
        r.fakes[PORT].take(5).unwrap();
        r.control(6, 0, b"");
        r.hub.poll();
    }
    r.connect();
    assert_eq!(r.hub.port_write(b"AT\r"), Ok(3));
}

#[test]
fn input_and_modem_come_back_after_a_fault() {
    let mut r = healthy();
    r.connect();
    r.break_down(PORT);
    r.break_down(KEYBOARD);
    assert_eq!(r.hub.port_read(&mut [0; 4]), Err(Error::Unavailable));
    assert!(r.hub.poll().port_changed);
    r.connect();
    let chain = r.fakes[KEYBOARD].take(0).unwrap();
    r.fakes[KEYBOARD].finish(0, &chain, &[1, 0, 30, 0, 1, 0, 0, 0]);
    r.deliver();
    assert!(r.hub.poll().input);
    let event = r.hub.input_read().unwrap().unwrap();
    assert_eq!((event.kind, event.code, event.value), (1, 30, 1));
}

#[test]
fn unread_input_is_announced_again_at_the_next_interrupt() {
    let mut r = healthy();
    let chain = r.fakes[KEYBOARD].take(0).unwrap();
    r.fakes[KEYBOARD].finish(0, &chain, &[1, 0, 30, 0, 1, 0, 0, 0]);
    r.deliver();
    assert!(r.hub.poll().input);
    assert!(!r.hub.poll().input);
    r.hub.interrupt(BLOCK);
    assert!(r.hub.poll().input);
    r.hub.input_read().unwrap().unwrap();
    r.hub.interrupt(BLOCK);
    assert!(!r.hub.poll().input);
}
