//! virtio-console with multiple ports, exposing the modem port.
use crate::{Barrier, Dma, Error, Mmio};

/// Name of the one port this driver opens.
pub const PORT_NAME: &[u8] = b"littleos.modem";
/// DMA region the kernel supplies, aligned to [`crate::DMA_ALIGN`].
pub const DMA_BYTES: usize = 65536;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Events {
    /// `read` will return bytes.
    pub readable: bool,
    /// Space appeared after `write` had accepted less than it was offered.
    pub writable: bool,
    /// The modem link came up or went away, possibly both.
    pub changed: bool,
}

pub struct Serial<M, D, B> {
    _parts: (M, D, B),
}

impl<M: Mmio, D: Dma, B: Barrier> Serial<M, D, B> {
    pub fn new(_mmio: M, _dma: D, _barrier: B) -> Result<Self, Error> {
        Err(Error::Unsupported)
    }
    pub fn restart(&mut self) -> Result<(), Error> {
        Err(Error::Unsupported)
    }
    pub fn link_up(&self) -> bool {
        false
    }
    pub fn lost_transmit_buffers(&self) -> usize {
        0
    }
    pub fn handle_interrupt(&mut self) -> Result<Events, Error> {
        Err(Error::Unsupported)
    }
    pub fn read(&mut self, _out: &mut [u8]) -> Result<usize, Error> {
        Err(Error::Unsupported)
    }
    pub fn write(&mut self, _bytes: &[u8]) -> Result<usize, Error> {
        Err(Error::Unsupported)
    }
}
