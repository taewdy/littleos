//! Modern (version 2) virtio-mmio drivers for the LittleOS virtual phone.
//!
//! No allocation and no unsafe code. The kernel implements [`Mmio`], [`Dma`]
//! and [`Barrier`] and calls each driver's `handle_interrupt`. See the README
//! for the integration contract.
//!
//! Everything a device writes is untrusted. A violation of the ring protocol
//! stops the driver with [`Error::Failed`] until `restart` confirms a reset.
#![no_std]
#![forbid(unsafe_code)]

pub mod block;
pub mod gpu;
pub mod input;
pub mod serial;

mod queue;
mod transport;

pub use transport::{DeviceType, probe};

/// Alignment, in bytes, of every DMA region the kernel supplies.
pub const DMA_ALIGN: usize = 4096;

/// Register window of one virtio-mmio transport. Offsets are in bytes, always
/// naturally aligned and below 0x200. Values are little-endian on the bus.
///
/// Control registers are only accessed with 32-bit operations. The narrower
/// ones exist because the specification requires them for narrow fields in
/// device configuration space.
pub trait Mmio {
    fn read32(&self, offset: usize) -> u32;
    fn write32(&mut self, offset: usize, value: u32);
    fn read16(&self, offset: usize) -> u16;
    fn read8(&self, offset: usize) -> u8;
    fn write8(&mut self, offset: usize, value: u8);
}

/// An access that does not fit in the DMA region.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct OutOfBounds;

/// One physically contiguous region shared with a device.
///
/// Accesses are volatile and must be bounds-checked by the implementation.
/// The 16-bit accesses are always 2-byte aligned and must be single copies.
/// The memory must stay reserved for as long as the device might use it, which
/// is until a driver built on it has confirmed a reset. In practice: forever.
pub trait Dma {
    /// Address the device uses for offset 0.
    fn physical_address(&self) -> u64;
    /// Region length in bytes.
    fn size(&self) -> usize;
    fn read(&self, offset: usize, bytes: &mut [u8]) -> Result<(), OutOfBounds>;
    fn write(&mut self, offset: usize, bytes: &[u8]) -> Result<(), OutOfBounds>;
    fn read16(&self, offset: usize) -> Result<u16, OutOfBounds>;
    fn write16(&mut self, offset: usize, value: u16) -> Result<(), OutOfBounds>;
}

/// Memory ordering between this CPU and the device.
pub trait Barrier {
    /// Earlier memory writes are visible before later memory writes
    /// (Arm: `dmb oshst`).
    fn release(&self);
    /// Earlier memory reads complete before later memory accesses
    /// (Arm: `dmb oshld`).
    fn acquire(&self);
    /// Earlier memory accesses complete before later register accesses, and
    /// the reverse (Arm: `dsb osh`).
    fn full(&self);
}

/// Lets a synchronous helper pause until the device might have progressed.
pub trait Wait {
    /// Returns true to look at the device again, or false to give up. The
    /// implementation supplies the bound, such as a timer deadline.
    fn wait(&mut self) -> bool;
}

/// What recovery needs from any driver.
pub trait Driver {
    /// Resets the device and starts again. Polls briefly for the reset but
    /// never waits for the answer to a request.
    fn restart(&mut self) -> Result<(), Error>;
    /// Resets the device and leaves it off, so that it interrupts no more. A
    /// device that ignores even this is still marked as failed.
    fn stop(&mut self);
    /// Requests the device has completed so far, wrapping. An interrupt that
    /// leaves this unchanged did not come from finished work.
    fn completions(&self) -> u32;
}

macro_rules! drivers {
    ($($driver:ty),*) => {$(
        impl<M: Mmio, D: Dma, B: Barrier> Driver for $driver {
            fn restart(&mut self) -> Result<(), Error> {
                <$driver>::restart(self)
            }
            fn stop(&mut self) {
                let _ = self.core.reset();
            }
            fn completions(&self) -> u32 {
                self.core.completions
            }
        }
    )*};
}

drivers!(block::Block<M, D, B>, gpu::Gpu<M, D, B>, input::Input<M, D, B>, serial::Serial<M, D, B>);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    /// No usable modern virtio device of the expected type at this address.
    NotFound,
    /// The device lacks a feature, queue or size this driver needs, or the
    /// operation needs a feature that was not offered.
    Unsupported,
    /// The DMA region is too small, misaligned or refused an access.
    BadMemory,
    /// The caller's argument is invalid, or a token is used in the wrong state.
    BadArgument,
    /// Past the end of the disk.
    OutOfRange,
    ReadOnly,
    /// Every request slot is in use. Try again after a completion.
    Busy,
    /// The wait hook gave up. The device may still own the request.
    TimedOut,
    /// The device answered this request with an error. The driver still works.
    Device,
    /// The device reported success but transferred too little.
    Short,
    /// A token or ticket from a finished request.
    Stale,
    /// The device broke the protocol, asked for a reset or was not started.
    /// Nothing works until `restart` succeeds.
    Failed,
}

impl From<OutOfBounds> for Error {
    fn from(_: OutOfBounds) -> Error {
        Error::BadMemory
    }
}
