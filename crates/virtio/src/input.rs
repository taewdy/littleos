//! virtio-input keyboards and absolute pointers.
//!
//! Events are validated, scaled and kept in a small buffer until read. When
//! that is full they stay in the ring, and when the ring is full the device
//! discards whole reports, so read promptly.

use crate::queue::{self, Queue, Segment};
use crate::transport::{CONFIG, Core};
use crate::{Barrier, DeviceType, Dma, Error, Mmio};

/// DMA region the kernel supplies, aligned to [`crate::DMA_ALIGN`].
pub const DMA_BYTES: usize = 4096;
/// Longest device name in bytes.
pub const NAME_BYTES: usize = 128;

pub const KIND_SYNC: u16 = 0;
pub const KIND_KEY: u16 = 1;
pub const KIND_ABSOLUTE: u16 = 3;

const RING_SIZE: usize = 64;
const EVENTS: usize = queue::bytes(RING_SIZE);
const EVENT_BYTES: usize = 8;
const BUFFERED: usize = 128;
/// Linux evdev codes end at KEY_MAX, 0x2ff.
const KEY_CODES: u16 = 0x300;
const KEY_ENTER: usize = 28;

const SELECT_NAME: u8 = 0x01;
const SELECT_IDENTITY: u8 = 0x03;
const SELECT_EVENT_BITS: u8 = 0x11;
const SELECT_AXIS: u8 = 0x12;
const CONFIG_DATA: usize = CONFIG + 8;

/// Same meaning and field order as `abi::InputEvent`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Event {
    pub kind: u16,
    pub code: u16,
    pub value: i32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Keyboard,
    /// Absolute X and Y with valid ranges.
    Tablet,
    Other,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Identity {
    pub bus: u16,
    pub vendor: u16,
    pub product: u16,
    pub version: u16,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AxisRange {
    pub min: i32,
    pub max: i32,
}

impl AxisRange {
    /// Maps the range onto `0..pixels`, rounding to the nearest pixel.
    fn scale(self, value: i32, pixels: u32) -> i32 {
        let span = i64::from(self.max) - i64::from(self.min);
        let distance = i64::from(value.clamp(self.min, self.max)) - i64::from(self.min);
        // Below 2^32 * 2^16, and span is positive.
        ((distance * i64::from(pixels - 1) + span / 2) / span) as i32
    }
}

pub struct Input<M, D, B> {
    pub(crate) core: Core<M, D, B>,
    queue: Queue<RING_SIZE>,
    size: [u32; 2],
    kind: Kind,
    name: [u8; NAME_BYTES],
    name_len: usize,
    identity: Identity,
    axes: Option<(AxisRange, AxisRange)>,
    buffer: [Event; BUFFERED],
    first: usize,
    count: usize,
}

impl<M: Mmio, D: Dma, B: Barrier> Input<M, D, B> {
    /// Starts the device. Absolute axes are scaled to `width` x `height`
    /// pixels, each from 1 to 65536.
    pub fn new(mmio: M, dma: D, barrier: B, width: u32, height: u32) -> Result<Self, Error> {
        if !(1..=65536).contains(&width) || !(1..=65536).contains(&height) {
            return Err(Error::BadArgument);
        }
        let mut input = Input {
            core: Core::new(mmio, dma, barrier, DeviceType::Input, DMA_BYTES)?,
            queue: Queue::new(0, 0, RING_SIZE as u16, 1),
            size: [width, height],
            kind: Kind::Other,
            name: [0; NAME_BYTES],
            name_len: 0,
            identity: Identity::default(),
            axes: None,
            buffer: [Event::default(); BUFFERED],
            first: 0,
            count: 0,
        };
        input.restart()?;
        Ok(input)
    }

    /// Resets the device and discards unread events. A key held down at this
    /// point may never report its release.
    pub fn restart(&mut self) -> Result<(), Error> {
        self.core.reset()?;
        self.count = 0;
        self.start().inspect_err(|_| self.core.fail())
    }

    fn start(&mut self) -> Result<(), Error> {
        self.core.negotiate(0)?;
        self.identify();
        self.core.configure(&mut self.queue)?;
        for slot in 0..RING_SIZE {
            self.offer(slot)?;
        }
        self.core.start();
        self.core.notify(self.queue.index());
        Ok(())
    }

    fn identify(&mut self) {
        self.name_len = self.select(SELECT_NAME, 0).min(NAME_BYTES);
        for (index, byte) in self.name[..self.name_len].iter_mut().enumerate() {
            *byte = self.core.mmio.read8(CONFIG_DATA + index);
        }
        // QEMU counts a terminating NUL.
        if self.name().last() == Some(&0) {
            self.name_len -= 1;
        }
        self.identity = Identity::default();
        if self.select(SELECT_IDENTITY, 0) >= 8 {
            let field = |index: usize| self.core.mmio.read16(CONFIG_DATA + 2 * index);
            self.identity = Identity {
                bus: field(0),
                vendor: field(1),
                product: field(2),
                version: field(3),
            };
        }
        self.axes = None;
        let absolute = KIND_ABSOLUTE as u8;
        if self.has_code(absolute, 0)
            && self.has_code(absolute, 1)
            && let (Some(x), Some(y)) = (self.axis(0), self.axis(1))
        {
            self.axes = Some((x, y));
        }
        self.kind = if self.axes.is_some() {
            Kind::Tablet
        } else if self.has_code(KIND_KEY as u8, KEY_ENTER) {
            Kind::Keyboard
        } else {
            Kind::Other
        };
    }

    /// Points the configuration window at one item and returns its size.
    fn select(&mut self, select: u8, subselect: u8) -> usize {
        self.core.mmio.write8(CONFIG, select);
        self.core.mmio.write8(CONFIG + 1, subselect);
        self.core.barrier.full();
        self.core.mmio.read8(CONFIG + 2).into()
    }

    fn has_code(&mut self, kind: u8, code: usize) -> bool {
        self.select(SELECT_EVENT_BITS, kind) > code / 8
            && self.core.mmio.read8(CONFIG_DATA + code / 8) >> (code % 8) & 1 != 0
    }

    fn axis(&mut self, code: u8) -> Option<AxisRange> {
        if self.select(SELECT_AXIS, code) < 8 {
            return None;
        }
        let min = self.core.mmio.read32(CONFIG_DATA) as i32;
        let max = self.core.mmio.read32(CONFIG_DATA + 4) as i32;
        (min < max).then_some(AxisRange { min, max })
    }

    pub fn kind(&self) -> Kind {
        self.kind
    }

    /// Name reported by the device. Untrusted bytes, not necessarily UTF-8.
    pub fn name(&self) -> &[u8] {
        &self.name[..self.name_len]
    }

    pub fn identity(&self) -> Identity {
        self.identity
    }

    /// Raw X and Y ranges of a tablet.
    pub fn axes(&self) -> Option<(AxisRange, AxisRange)> {
        self.axes
    }

    /// Acknowledges the interrupt. Returns true if there are events to read.
    pub fn handle_interrupt(&mut self) -> Result<bool, Error> {
        self.core.interrupt()?;
        self.pull()?;
        Ok(self.count > 0)
    }

    /// Copies events out, oldest first, and returns how many. Fewer than
    /// `out.len()` means everything available has been read.
    pub fn read(&mut self, out: &mut [Event]) -> Result<usize, Error> {
        self.core.ready()?;
        let mut copied = 0;
        // The bound only matters if a device floods us with rejected events;
        // those arrive with a fresh interrupt.
        for _ in 0..out.len() + 2 {
            while copied < out.len() && self.count > 0 {
                out[copied] = self.buffer[self.first];
                self.first = (self.first + 1) % BUFFERED;
                self.count -= 1;
                copied += 1;
            }
            if copied == out.len() || !self.pull()? {
                break;
            }
        }
        Ok(copied)
    }

    /// Moves events from the ring to the buffer. Returns true if any moved.
    fn pull(&mut self) -> Result<bool, Error> {
        let result = self.pull_ring();
        self.core.guard(result)
    }

    fn pull_ring(&mut self) -> Result<bool, Error> {
        let mut returned = [0; RING_SIZE];
        let mut count = 0;
        // Buffers are offered again only afterwards, so this is bounded.
        while self.count < BUFFERED {
            let Some((slot, written)) = self.queue.complete(&mut self.core)? else {
                break;
            };
            returned[count] = slot;
            count += 1;
            if written as usize != EVENT_BYTES {
                continue;
            }
            let mut raw = [0; EVENT_BYTES];
            self.core.dma.read(EVENTS + slot * EVENT_BYTES, &mut raw)?;
            let [k0, k1, c0, c1, value @ ..] = raw;
            let event = Event {
                kind: u16::from_le_bytes([k0, k1]),
                code: u16::from_le_bytes([c0, c1]),
                value: i32::from_le_bytes(value),
            };
            if let Some(event) = self.accept(event) {
                self.buffer[(self.first + self.count) % BUFFERED] = event;
                self.count += 1;
            }
        }
        for slot in &returned[..count] {
            self.offer(*slot)?;
        }
        if count > 0 {
            self.core.notify(self.queue.index());
        }
        Ok(count > 0)
    }

    fn accept(&self, event: Event) -> Option<Event> {
        match (event.kind, event.code) {
            (KIND_SYNC, 0) => Some(Event { value: 0, ..event }),
            (KIND_KEY, 0..KEY_CODES) if (0..=2).contains(&event.value) => Some(event),
            (KIND_ABSOLUTE, 0 | 1) => {
                let (x, y) = self.axes?;
                let axis = if event.code == 0 { x } else { y };
                let value = axis.scale(event.value, self.size[usize::from(event.code)]);
                Some(Event { value, ..event })
            }
            _ => None,
        }
    }

    fn offer(&mut self, slot: usize) -> Result<(), Error> {
        let buffer = Segment {
            offset: EVENTS + slot * EVENT_BYTES,
            len: EVENT_BYTES as u32,
            device_writes: true,
        };
        self.queue.submit(&mut self.core, slot, &[buffer])
    }
}
