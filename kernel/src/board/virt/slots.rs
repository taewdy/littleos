//! Hardware access for the virtio library: registers, shared memory, barriers.

use super::{VIRTIO, VIRTIO_INTERRUPT, VIRTIO_STRIDE};
use crate::{gic, timer};
use core::arch::asm;
use core::ptr::{read_volatile, write_volatile};
use littleos_kernel::devices::{Board, SLOTS};
use littleos_kernel::frames::{FRAME, Frames};
use littleos_kernel::hardware::Physical;
use littleos_virtio::{Barrier, Dma, Mmio, OutOfBounds};

/// The registers of one virtio-mmio slot.
pub(crate) struct Slot(usize);

impl Slot {
    /// Each slot must have at most one owner that writes to it.
    pub(super) fn new(index: usize) -> Self {
        assert!(index < SLOTS);
        Slot(VIRTIO + index * VIRTIO_STRIDE)
    }
    fn at<T>(&self, offset: usize) -> *mut T {
        assert!(offset + size_of::<T>() <= VIRTIO_STRIDE);
        assert!(offset.is_multiple_of(size_of::<T>()));
        (self.0 + offset) as *mut T
    }
    #[cfg(feature = "fault-devices")]
    fn index(&self) -> usize {
        (self.0 - VIRTIO) / VIRTIO_STRIDE
    }
    #[cfg(feature = "fault-devices")]
    fn device_type(&self) -> u32 {
        // SAFETY: As for every access below.
        u32::from_le(unsafe { read_volatile(self.at(8)) })
    }
}

// Every access below: `at` returns an aligned address inside this slot's
// registers, which are mapped as device memory and are not Rust objects.
impl Mmio for Slot {
    fn read32(&self, offset: usize) -> u32 {
        // SAFETY: See above.
        let value = u32::from_le(unsafe { read_volatile(self.at(offset)) });
        #[cfg(feature = "fault-devices")]
        let value = super::faults::read(self.device_type(), offset, value);
        value
    }
    fn write32(&mut self, offset: usize, value: u32) {
        #[cfg(feature = "fault-devices")]
        if !super::faults::write(self.index(), self.device_type(), offset, value) {
            return;
        }
        // SAFETY: See above.
        unsafe { write_volatile(self.at(offset), value.to_le()) };
    }
    fn read16(&self, offset: usize) -> u16 {
        // SAFETY: See above.
        u16::from_le(unsafe { read_volatile(self.at(offset)) })
    }
    fn read8(&self, offset: usize) -> u8 {
        // SAFETY: See above.
        unsafe { read_volatile(self.at(offset)) }
    }
    fn write8(&mut self, offset: usize, value: u8) {
        // SAFETY: See above.
        unsafe { write_volatile(self.at(offset), value) };
    }
}

/// Memory a device may read and write at any time. Never freed.
pub(crate) struct Shared {
    address: u64,
    size: usize,
}

impl Shared {
    /// Zeroed, page aligned and physically contiguous.
    pub(super) fn new(
        memory: &mut impl Physical,
        frames: &mut Frames,
        size: usize,
    ) -> Option<Self> {
        let count = size.div_ceil(FRAME as usize);
        let address = frames.alloc_contiguous(count)?;
        for index in 0..count as u64 {
            memory.zero_frame(address + index * FRAME);
        }
        Some(Shared { address, size })
    }
    fn at(&self, offset: usize, len: usize) -> Result<*mut u8, OutOfBounds> {
        let end = offset.checked_add(len).ok_or(OutOfBounds)?;
        (end <= self.size)
            .then_some((self.address as usize + offset) as *mut u8)
            .ok_or(OutOfBounds)
    }
}

// The memory is identity mapped, owned by this value for good and never seen as
// a Rust reference. The device may change it, hence volatile accesses. It is
// coherent with the caches on this emulated board; real hardware may not be.
impl Dma for Shared {
    fn physical_address(&self) -> u64 {
        self.address
    }
    fn size(&self) -> usize {
        self.size
    }
    fn read(&self, offset: usize, bytes: &mut [u8]) -> Result<(), OutOfBounds> {
        let from = self.at(offset, bytes.len())?;
        // SAFETY: Whole range checked; see above.
        let (head, words, tail) = unsafe { bytes.align_to_mut::<u64>() };
        let mut done = 0;
        if (from as usize + head.len()).is_multiple_of(8) {
            for byte in head.iter_mut() {
                // SAFETY: Below the checked length.
                *byte = unsafe { read_volatile(from.add(done)) };
                done += 1;
            }
            for word in words {
                // SAFETY: Below the checked length and aligned, as tested.
                *word = unsafe { read_volatile(from.add(done).cast()) };
                done += 8;
            }
            for byte in tail {
                // SAFETY: Below the checked length.
                *byte = unsafe { read_volatile(from.add(done)) };
                done += 1;
            }
        } else {
            for (index, byte) in bytes.iter_mut().enumerate() {
                // SAFETY: Below the checked length.
                *byte = unsafe { read_volatile(from.add(index)) };
            }
        }
        Ok(())
    }
    fn write(&mut self, offset: usize, bytes: &[u8]) -> Result<(), OutOfBounds> {
        let to = self.at(offset, bytes.len())?;
        let mut done = 0;
        while done < bytes.len() {
            // SAFETY: Below the checked length.
            let next = unsafe { to.add(done) };
            if let Some(word) = bytes[done..].first_chunk::<8>()
                && next.cast::<u64>().is_aligned()
            {
                // SAFETY: Eight bytes remain and the address is aligned.
                unsafe { write_volatile(next.cast(), u64::from_ne_bytes(*word)) };
                done += 8;
            } else {
                // SAFETY: At least one byte remains.
                unsafe { write_volatile(next, bytes[done]) };
                done += 1;
            }
        }
        Ok(())
    }
    fn read16(&self, offset: usize) -> Result<u16, OutOfBounds> {
        let from = self.at(offset, 2)?.cast::<u16>();
        assert!(from.is_aligned());
        // SAFETY: Checked and aligned; see above.
        Ok(u16::from_le(unsafe { read_volatile(from) }))
    }
    fn write16(&mut self, offset: usize, value: u16) -> Result<(), OutOfBounds> {
        let to = self.at(offset, 2)?.cast::<u16>();
        assert!(to.is_aligned());
        // SAFETY: Checked and aligned; see above.
        unsafe { write_volatile(to, value.to_le()) };
        Ok(())
    }
}

pub(crate) struct Fence;

// SAFETY for each: barriers only order accesses.
impl Barrier for Fence {
    fn release(&self) {
        // SAFETY: See above.
        unsafe { asm!("dmb oshst", options(nostack, preserves_flags)) };
    }
    fn acquire(&self) {
        // SAFETY: See above.
        unsafe { asm!("dmb oshld", options(nostack, preserves_flags)) };
    }
    fn full(&self) {
        // SAFETY: See above.
        unsafe { asm!("dsb osh", options(nostack, preserves_flags)) };
    }
}

/// The phone's device slots, for the driver logic.
pub(crate) struct Slots;

impl Board for Slots {
    type Registers = Slot;
    type Shared = Shared;
    type Fence = Fence;
    fn registers(&self, slot: usize) -> Slot {
        Slot::new(slot)
    }
    fn fence(&self) -> Fence {
        Fence
    }
    fn allow(&mut self, slot: usize, allow: bool) {
        gic::allow(VIRTIO_INTERRUPT + slot as u32, allow);
    }
    fn now(&self) -> u64 {
        timer::now()
    }
}
