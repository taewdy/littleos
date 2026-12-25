//! virtio-gpu, 2D only.
use crate::{Barrier, Dma, Error, Mmio, Wait};

pub const WIDTH: u32 = 480;
pub const HEIGHT: u32 = 800;
/// Bytes per row.
pub const STRIDE: u32 = WIDTH * 4;
/// Framebuffer the kernel supplies: physically contiguous, page aligned.
pub const FRAMEBUFFER_BYTES: usize = (STRIDE * HEIGHT) as usize;
/// DMA region for commands, aligned to [`crate::DMA_ALIGN`].
pub const DMA_BYTES: usize = 4096;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Rect {
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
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

pub struct Gpu<M, D, B> {
    _parts: (M, D, B),
}

impl<M: Mmio, D: Dma, B: Barrier> Gpu<M, D, B> {
    pub fn new<W: Wait>(
        _mmio: M,
        _dma: D,
        _barrier: B,
        _framebuffer: u64,
        _wait: &mut W,
    ) -> Result<Self, Error> {
        Err(Error::Unsupported)
    }
    pub fn restart<W: Wait>(&mut self, _wait: &mut W) -> Result<(), Error> {
        Err(Error::Unsupported)
    }
    pub fn display_info(&self) -> DisplayInfo {
        DisplayInfo::default()
    }
    pub fn request_flush(&mut self, _rect: Rect) -> Result<Ticket, Error> {
        Err(Error::Unsupported)
    }
    pub fn poll_flush(&self, _ticket: Ticket) -> Option<Result<(), Error>> {
        Some(Err(Error::Unsupported))
    }
    pub fn handle_interrupt(&mut self) -> Result<Events, Error> {
        Err(Error::Unsupported)
    }
    pub fn flush_blocking<W: Wait>(&mut self, _rect: Rect, _wait: &mut W) -> Result<(), Error> {
        Err(Error::Unsupported)
    }
}
