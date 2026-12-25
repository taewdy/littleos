//! virtio-input keyboards and absolute pointers.
use crate::{Barrier, Dma, Error, Mmio};

/// DMA region the kernel supplies, aligned to [`crate::DMA_ALIGN`].
pub const DMA_BYTES: usize = 4096;
/// Longest device name in bytes.
pub const NAME_BYTES: usize = 128;

pub const KIND_SYNC: u16 = 0;
pub const KIND_KEY: u16 = 1;
pub const KIND_ABSOLUTE: u16 = 3;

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

pub struct Input<M, D, B> {
    _parts: (M, D, B),
}

impl<M: Mmio, D: Dma, B: Barrier> Input<M, D, B> {
    pub fn new(_mmio: M, _dma: D, _barrier: B, _width: u32, _height: u32) -> Result<Self, Error> {
        Err(Error::Unsupported)
    }
    pub fn restart(&mut self) -> Result<(), Error> {
        Err(Error::Unsupported)
    }
    pub fn kind(&self) -> Kind {
        Kind::Other
    }
    pub fn name(&self) -> &[u8] {
        &[]
    }
    pub fn identity(&self) -> Identity {
        Identity::default()
    }
    pub fn axes(&self) -> Option<(AxisRange, AxisRange)> {
        None
    }
    pub fn handle_interrupt(&mut self) -> Result<bool, Error> {
        Err(Error::Unsupported)
    }
    pub fn read(&mut self, _out: &mut [Event]) -> Result<usize, Error> {
        Err(Error::Unsupported)
    }
}
