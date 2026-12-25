//! Split virtqueue with fixed request slots.
//!
//! Slot `n` always uses descriptors `n * chain ..`, so there is no free list
//! to corrupt. The driver never reads descriptors back; its own record of
//! which slots the device owns decides whether a completion is legitimate.

use crate::transport::Core;
use crate::{Barrier, Dma, Error, Mmio};

const DESCRIPTOR: usize = 16;
const FLAG_NEXT: u16 = 1;
const FLAG_WRITE: u16 = 2;

/// Bytes of a ring with `size` descriptors, rounded for the next one.
pub(crate) const fn bytes(size: usize) -> usize {
    (used_offset(size) + 6 + 8 * size).next_multiple_of(DESCRIPTOR)
}

const fn used_offset(size: usize) -> usize {
    (DESCRIPTOR * size + 6 + 2 * size).next_multiple_of(4)
}

/// One contiguous part of a request, by offset into the DMA region.
#[derive(Clone, Copy)]
pub(crate) struct Segment {
    pub offset: usize,
    pub len: u32,
    pub device_writes: bool,
}

pub(crate) struct Queue<const SLOTS: usize> {
    index: u16,
    /// Offset of the ring in the DMA region.
    base: usize,
    size: u16,
    chain: u16,
    available: u16,
    used: u16,
    /// Writable bytes of each request the device owns.
    owned: [Option<u32>; SLOTS],
}

impl<const SLOTS: usize> Queue<SLOTS> {
    /// `size` is a power of two of at least `SLOTS * chain` descriptors.
    pub const fn new(index: u16, base: usize, size: u16, chain: u16) -> Self {
        assert!(size.is_power_of_two() && SLOTS * chain as usize <= size as usize);
        Queue {
            index,
            base,
            size,
            chain,
            available: 0,
            used: 0,
            owned: [None; SLOTS],
        }
    }

    pub fn index(&self) -> u16 {
        self.index
    }

    pub fn size(&self) -> u16 {
        self.size
    }

    /// Offsets of the descriptor, driver and device areas.
    pub fn areas(&self) -> [usize; 3] {
        let size = usize::from(self.size);
        [
            self.base,
            self.base + DESCRIPTOR * size,
            self.base + used_offset(size),
        ]
    }

    /// Forgets everything. Only valid after a confirmed device reset.
    pub fn clear<D: Dma>(&mut self, dma: &mut D) -> Result<(), Error> {
        self.available = 0;
        self.used = 0;
        self.owned = [None; SLOTS];
        for offset in (0..bytes(self.size.into())).step_by(DESCRIPTOR) {
            dma.write(self.base + offset, &[0; DESCRIPTOR])?;
        }
        Ok(())
    }

    pub fn is_owned(&self, slot: usize) -> bool {
        self.owned.get(slot).is_some_and(Option::is_some)
    }

    /// A slot the device does not own.
    pub fn free_slot(&self) -> Option<usize> {
        self.owned.iter().position(Option::is_none)
    }

    /// Publishes a request without notifying the device.
    pub fn submit<M: Mmio, D: Dma, B: Barrier>(
        &mut self,
        core: &mut Core<M, D, B>,
        slot: usize,
        segments: &[Segment],
    ) -> Result<(), Error> {
        if slot >= SLOTS
            || self.is_owned(slot)
            || segments.is_empty()
            || segments.len() > self.chain.into()
        {
            return Err(Error::BadArgument);
        }
        let head = slot * usize::from(self.chain);
        let [descriptors, driver, _] = self.areas();
        let mut writable = 0u32;
        for (position, segment) in segments.iter().enumerate() {
            let last = position + 1 == segments.len();
            let mut flags = if last { 0 } else { FLAG_NEXT };
            if segment.device_writes {
                flags |= FLAG_WRITE;
                writable += segment.len;
            }
            let next = if last { 0 } else { head + position + 1 };
            let address = core.dma.physical_address() + segment.offset as u64;
            let mut entry = [0; DESCRIPTOR];
            entry[..8].copy_from_slice(&address.to_le_bytes());
            entry[8..12].copy_from_slice(&segment.len.to_le_bytes());
            entry[12..14].copy_from_slice(&flags.to_le_bytes());
            entry[14..].copy_from_slice(&(next as u16).to_le_bytes());
            core.dma
                .write(descriptors + DESCRIPTOR * (head + position), &entry)?;
        }
        let entry = usize::from(self.available % self.size);
        core.dma.write16(driver + 4 + 2 * entry, head as u16)?;
        core.barrier.release();
        self.available = self.available.wrapping_add(1);
        self.owned[slot] = Some(writable);
        core.dma.write16(driver + 2, self.available)?;
        Ok(())
    }

    /// Takes one completion: the slot and how many bytes the device wrote.
    pub fn complete<M: Mmio, D: Dma, B: Barrier>(
        &mut self,
        core: &mut Core<M, D, B>,
    ) -> Result<Option<(usize, u32)>, Error> {
        let device = self.areas()[2];
        let waiting = core.dma.read16(device + 2)?.wrapping_sub(self.used);
        if waiting == 0 {
            return Ok(None);
        }
        let outstanding = self.owned.iter().flatten().count();
        if usize::from(waiting) > outstanding {
            return Err(Error::Failed);
        }
        core.barrier.acquire();
        let mut entry = [0; 8];
        let position = usize::from(self.used % self.size);
        core.dma.read(device + 4 + 8 * position, &mut entry)?;
        let [a, b, c, d, len @ ..] = entry;
        let id = u32::from_le_bytes([a, b, c, d]);
        let len = u32::from_le_bytes(len);
        let chain = u32::from(self.chain);
        let slot = (id / chain) as usize;
        let writable = self.owned.get(slot).copied().flatten();
        match writable {
            Some(limit) if id.is_multiple_of(chain) && len <= limit => {
                self.owned[slot] = None;
                self.used = self.used.wrapping_add(1);
                core.completions = core.completions.wrapping_add(1);
                Ok(Some((slot, len)))
            }
            _ => Err(Error::Failed),
        }
    }
}
