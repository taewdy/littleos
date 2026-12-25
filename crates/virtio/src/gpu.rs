//! virtio-gpu, 2D only: one 480 x 800 output backed by one framebuffer.
//!
//! Commands go one at a time. A flush is a transfer followed by a present;
//! flushes requested meanwhile are merged into the next one, so presenting
//! never blocks and never queues without bound.

use crate::queue::{self, Queue, Segment};
use crate::transport::{CONFIG, CONFIG_CHANGED, Core};
use crate::{Barrier, DMA_ALIGN, DeviceType, Dma, Error, Mmio, Wait};

pub const WIDTH: u32 = 480;
pub const HEIGHT: u32 = 800;
/// Bytes per row.
pub const STRIDE: u32 = WIDTH * 4;
/// Framebuffer the kernel supplies: physically contiguous, page aligned.
/// Pixels are little-endian `0x00RRGGBB`.
pub const FRAMEBUFFER_BYTES: usize = (STRIDE * HEIGHT) as usize;
/// DMA region for commands, aligned to [`crate::DMA_ALIGN`].
pub const DMA_BYTES: usize = 4096;

const RING_SIZE: usize = 2;
const REQUEST: usize = queue::bytes(RING_SIZE);
const REQUEST_BYTES: usize = 64;
const RESPONSE: usize = REQUEST + REQUEST_BYTES;
const HEADER: usize = 24;
/// Header and 16 display modes of 24 bytes.
const RESPONSE_BYTES: usize = HEADER + 16 * 24;

const GET_DISPLAY_INFO: u32 = 0x100;
const RESOURCE_CREATE_2D: u32 = 0x101;
const SET_SCANOUT: u32 = 0x103;
const RESOURCE_FLUSH: u32 = 0x104;
const TRANSFER_TO_HOST_2D: u32 = 0x105;
const RESOURCE_ATTACH_BACKING: u32 = 0x106;
const OK_NO_DATA: u32 = 0x1100;
const OK_DISPLAY_INFO: u32 = 0x1101;
const ERRORS: core::ops::Range<u32> = 0x1200..0x1300;

const FORMAT_B8G8R8X8: u32 = 2;
const RESOURCE: u32 = 1;
const EVENT_DISPLAY: u32 = 1;
/// Finished flushes whose result is remembered.
const HISTORY: u64 = 64;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Rect {
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
}

impl Rect {
    const FULL: Rect = Rect {
        x: 0,
        y: 0,
        width: WIDTH,
        height: HEIGHT,
    };

    fn is_inside(self) -> bool {
        let fits = |start: u32, len: u32, limit: u32| {
            len > 0 && start.checked_add(len).is_some_and(|end| end <= limit)
        };
        fits(self.x, self.width, WIDTH) && fits(self.y, self.height, HEIGHT)
    }

    /// Smallest rectangle covering both. Both must be inside the display.
    fn union(self, other: Rect) -> Rect {
        let x = self.x.min(other.x);
        let y = self.y.min(other.y);
        Rect {
            x,
            y,
            width: (self.x + self.width).max(other.x + other.width) - x,
            height: (self.y + self.height).max(other.y + other.height) - y,
        }
    }
}

/// What the device says about its first output. Untrusted, informational.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DisplayInfo {
    pub width: u32,
    pub height: u32,
    pub enabled: bool,
}

/// Names one flush request.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Ticket(u64);

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Events {
    /// At least one flush finished, successfully or not.
    pub flushed: bool,
    /// The host changed its display settings, such as the window size.
    pub display_changed: bool,
}

#[derive(Clone, Copy)]
struct Flush {
    rect: Rect,
    presenting: bool,
}

pub struct Gpu<M, D, B> {
    core: Core<M, D, B>,
    queue: Queue<1>,
    framebuffer: u64,
    display: DisplayInfo,
    active: Option<Flush>,
    waiting: Option<Rect>,
    /// Flushes finished so far. The active one is `finished + 1`.
    finished: u64,
    /// Bit `n` is set if flush `finished - n` failed.
    failures: u64,
}

impl<M: Mmio, D: Dma, B: Barrier> Gpu<M, D, B> {
    /// Starts the display showing `framebuffer`, the physical address of
    /// [`FRAMEBUFFER_BYTES`] of memory that stays reserved for good. Nothing
    /// is visible until the first flush.
    pub fn new<W: Wait>(
        mmio: M,
        dma: D,
        barrier: B,
        framebuffer: u64,
        wait: &mut W,
    ) -> Result<Self, Error> {
        if !framebuffer.is_multiple_of(DMA_ALIGN as u64)
            || framebuffer.checked_add(FRAMEBUFFER_BYTES as u64).is_none()
        {
            return Err(Error::BadMemory);
        }
        let mut gpu = Gpu {
            core: Core::new(mmio, dma, barrier, DeviceType::Gpu, DMA_BYTES)?,
            queue: Queue::new(0, 0, RING_SIZE as u16, 2),
            framebuffer,
            display: DisplayInfo::default(),
            active: None,
            waiting: None,
            finished: 0,
            failures: 0,
        };
        gpu.restart(wait)?;
        Ok(gpu)
    }

    /// Resets the device and sets the display up again. Unfinished flushes
    /// fail. Flush the whole display afterwards.
    pub fn restart<W: Wait>(&mut self, wait: &mut W) -> Result<(), Error> {
        self.core.reset()?;
        if self.active.take().is_some() {
            self.record(false);
        }
        if self.waiting.take().is_some() {
            self.record(false);
        }
        self.start(wait).inspect_err(|_| self.core.fail())
    }

    fn start<W: Wait>(&mut self, wait: &mut W) -> Result<(), Error> {
        self.core.negotiate(0)?;
        if self.core.read_config(|m| m.read32(CONFIG + 8))? == 0 {
            return Err(Error::Unsupported);
        }
        self.core.configure(&mut self.queue)?;
        self.core.start();

        let written = self.run(GET_DISPLAY_INFO, &[], OK_DISPLAY_INFO, wait)?;
        let mut mode = [0; 24];
        if written < HEADER + mode.len() {
            return Err(Error::Failed);
        }
        self.core.dma.read(RESPONSE + HEADER, &mut mode)?;
        self.display = DisplayInfo {
            width: word(&mode, 2),
            height: word(&mode, 3),
            enabled: word(&mode, 4) != 0,
        };

        let create = [RESOURCE, FORMAT_B8G8R8X8, WIDTH, HEIGHT];
        self.run(RESOURCE_CREATE_2D, &create, OK_NO_DATA, wait)?;
        let attach = [
            RESOURCE,
            1, // one contiguous piece
            self.framebuffer as u32,
            (self.framebuffer >> 32) as u32,
            FRAMEBUFFER_BYTES as u32,
            0,
        ];
        self.run(RESOURCE_ATTACH_BACKING, &attach, OK_NO_DATA, wait)?;
        let Rect {
            x,
            y,
            width,
            height,
        } = Rect::FULL;
        let scanout = [x, y, width, height, 0, RESOURCE];
        self.run(SET_SCANOUT, &scanout, OK_NO_DATA, wait)?;
        Ok(())
    }

    /// Sends one setup command and waits for its answer.
    fn run<W: Wait>(
        &mut self,
        command: u32,
        body: &[u32],
        expected: u32,
        wait: &mut W,
    ) -> Result<usize, Error> {
        self.send(command, body)?;
        loop {
            self.core.interrupt()?;
            if let Some((_, written)) = self.queue.complete(&self.core)? {
                self.check_response(written, expected)?;
                return Ok(written as usize);
            }
            if !wait.wait() {
                return Err(Error::TimedOut);
            }
        }
    }

    pub fn display_info(&self) -> DisplayInfo {
        self.display
    }

    /// Presents a rectangle without waiting. Requests made while an earlier
    /// flush is running share one ticket and one merged rectangle.
    pub fn request_flush(&mut self, rect: Rect) -> Result<Ticket, Error> {
        self.core.ready()?;
        if !rect.is_inside() {
            return Err(Error::BadArgument);
        }
        if self.active.is_some() {
            self.waiting = Some(self.waiting.map_or(rect, |w| w.union(rect)));
            return Ok(Ticket(self.finished + 2));
        }
        let result = self.begin(rect);
        self.core.guard(result)?;
        Ok(Ticket(self.finished + 1))
    }

    /// `None` while pending. Results are kept for the last 64 flushes.
    pub fn poll_flush(&self, ticket: Ticket) -> Option<Result<(), Error>> {
        if ticket.0 > self.finished {
            return self.core.failed().then_some(Err(Error::Failed));
        }
        let age = self.finished - ticket.0;
        Some(if age >= HISTORY {
            Err(Error::Stale)
        } else if self.failures >> age & 1 != 0 {
            Err(Error::Device)
        } else {
            Ok(())
        })
    }

    /// Acknowledges the interrupt and moves the current flush along.
    pub fn handle_interrupt(&mut self) -> Result<Events, Error> {
        let bits = self.core.interrupt()?;
        let result = self.advance(bits);
        self.core.guard(result)
    }

    fn advance(&mut self, bits: u32) -> Result<Events, Error> {
        let mut events = Events::default();
        if bits & CONFIG_CHANGED != 0 {
            let pending = self.core.mmio.read32(CONFIG);
            if pending & EVENT_DISPLAY != 0 {
                self.core.mmio.write32(CONFIG + 4, EVENT_DISPLAY);
                events.display_changed = true;
            }
        }
        // One completion at most: only one command is ever outstanding, and
        // the next one raises its own interrupt.
        let Some((_, written)) = self.queue.complete(&self.core)? else {
            return Ok(events);
        };
        let flush = self.active.ok_or(Error::Failed)?;
        let accepted = match self.check_response(written, OK_NO_DATA) {
            Ok(()) => true,
            Err(Error::Device) => false,
            Err(error) => return Err(error),
        };
        if accepted && !flush.presenting {
            self.active = Some(Flush {
                presenting: true,
                ..flush
            });
            let Rect {
                x,
                y,
                width,
                height,
            } = flush.rect;
            self.send(RESOURCE_FLUSH, &[x, y, width, height, RESOURCE, 0])?;
            return Ok(events);
        }
        self.active = None;
        self.record(accepted);
        events.flushed = true;
        if let Some(rect) = self.waiting.take() {
            self.begin(rect)?;
        }
        Ok(events)
    }

    pub fn flush_blocking<W: Wait>(&mut self, rect: Rect, wait: &mut W) -> Result<(), Error> {
        let ticket = self.request_flush(rect)?;
        loop {
            self.handle_interrupt()?;
            if let Some(result) = self.poll_flush(ticket) {
                return result;
            }
            if !wait.wait() {
                return Err(Error::TimedOut);
            }
        }
    }

    fn record(&mut self, succeeded: bool) {
        self.finished += 1;
        self.failures = self.failures << 1 | u64::from(!succeeded);
    }

    fn begin(&mut self, rect: Rect) -> Result<(), Error> {
        self.active = Some(Flush {
            rect,
            presenting: false,
        });
        let Rect {
            x,
            y,
            width,
            height,
        } = rect;
        let offset = y * STRIDE + x * 4;
        let body = [x, y, width, height, offset, 0, RESOURCE, 0];
        self.send(TRANSFER_TO_HOST_2D, &body)
    }

    fn send(&mut self, command: u32, body: &[u32]) -> Result<(), Error> {
        let mut request = [0; REQUEST_BYTES];
        let len = HEADER + body.len() * 4;
        request[..4].copy_from_slice(&command.to_le_bytes());
        for (bytes, value) in request[HEADER..].chunks_exact_mut(4).zip(body) {
            bytes.copy_from_slice(&value.to_le_bytes());
        }
        self.core.dma.write(REQUEST, &request)?;
        // A reply the device never wrote must not look like an old one.
        self.core.dma.write(RESPONSE, &[0; HEADER])?;
        let segments = [
            Segment {
                offset: REQUEST,
                len: len as u32,
                device_writes: false,
            },
            Segment {
                offset: RESPONSE,
                len: RESPONSE_BYTES as u32,
                device_writes: true,
            },
        ];
        self.queue.submit(&mut self.core, 0, &segments)?;
        self.core.notify(self.queue.index());
        Ok(())
    }

    fn check_response(&self, written: u32, expected: u32) -> Result<(), Error> {
        if (written as usize) < HEADER {
            return Err(Error::Failed);
        }
        let mut kind = [0; 4];
        self.core.dma.read(RESPONSE, &mut kind)?;
        match u32::from_le_bytes(kind) {
            kind if kind == expected => Ok(()),
            kind if ERRORS.contains(&kind) => Err(Error::Device),
            _ => Err(Error::Failed),
        }
    }
}

fn word(bytes: &[u8; 24], index: usize) -> u32 {
    let at = index * 4;
    u32::from_le_bytes([bytes[at], bytes[at + 1], bytes[at + 2], bytes[at + 3]])
}
