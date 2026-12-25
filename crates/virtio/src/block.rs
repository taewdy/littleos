//! virtio-blk.
use crate::{Barrier, Dma, Error, Mmio, Wait};

pub const SECTOR: usize = 512;
/// Requests that can be outstanding at once.
pub const SLOTS: usize = 4;
/// Largest single request in bytes.
pub const MAX_TRANSFER: usize = 65536;
/// DMA region the kernel supplies, aligned to [`crate::DMA_ALIGN`].
pub const DMA_BYTES: usize = 4096 + SLOTS * MAX_TRANSFER;

/// Names one request. Release it when finished with it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Token {
    slot: u8,
    generation: u32,
}

pub struct Block<M, D, B> {
    _parts: (M, D, B),
}

impl<M: Mmio, D: Dma, B: Barrier> Block<M, D, B> {
    pub fn new(_mmio: M, _dma: D, _barrier: B) -> Result<Self, Error> {
        Err(Error::Unsupported)
    }
    pub fn restart(&mut self) -> Result<(), Error> {
        Err(Error::Unsupported)
    }
    pub fn capacity_sectors(&self) -> u64 {
        0
    }
    pub fn read_only(&self) -> bool {
        false
    }
    pub fn max_transfer(&self) -> usize {
        0
    }
    pub fn can_flush(&self) -> bool {
        false
    }
    pub fn submit_read(&mut self, _sector: u64, _len: usize) -> Result<Token, Error> {
        Err(Error::Unsupported)
    }
    pub fn begin_write(&mut self, _sector: u64, _len: usize) -> Result<Token, Error> {
        Err(Error::Unsupported)
    }
    pub fn append(&mut self, _token: Token, _bytes: &[u8]) -> Result<(), Error> {
        Err(Error::Unsupported)
    }
    pub fn commit(&mut self, _token: Token) -> Result<(), Error> {
        Err(Error::Unsupported)
    }
    pub fn submit_flush(&mut self) -> Result<Token, Error> {
        Err(Error::Unsupported)
    }
    pub fn handle_interrupt(&mut self) -> Result<bool, Error> {
        Err(Error::Unsupported)
    }
    pub fn poll(&self, _token: Token) -> Option<Result<(), Error>> {
        Some(Err(Error::Unsupported))
    }
    pub fn copy_out(&self, _token: Token, _offset: usize, _out: &mut [u8]) -> Result<(), Error> {
        Err(Error::Unsupported)
    }
    pub fn release(&mut self, _token: Token) {}
    pub fn read_blocking<W: Wait>(
        &mut self,
        _sector: u64,
        _out: &mut [u8],
        _wait: &mut W,
    ) -> Result<(), Error> {
        Err(Error::Unsupported)
    }
    pub fn write_blocking<W: Wait>(
        &mut self,
        _sector: u64,
        _bytes: &[u8],
        _wait: &mut W,
    ) -> Result<(), Error> {
        Err(Error::Unsupported)
    }
    pub fn flush_blocking<W: Wait>(&mut self, _wait: &mut W) -> Result<(), Error> {
        Err(Error::Unsupported)
    }
}
