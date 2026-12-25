//! What the kernel logic needs from the machine. The binary implements these
//! with MMIO and raw memory, host tests with ordinary arrays.

use littleos_abi::{Error, InputEvent};

/// RAM by physical address. The kernel passes only addresses inside frames it
/// allocated, table frames or device buffers, never a user-supplied address.
pub trait Physical {
    fn read(&self, address: u64, out: &mut [u8]);
    fn write(&mut self, address: u64, data: &[u8]);
    fn copy(&mut self, from: u64, to: u64, len: usize);
    fn zero_frame(&mut self, address: u64);
    /// Make instructions just written to this frame visible to execution.
    fn sync_code(&mut self, address: u64);
}

pub trait Hardware: Physical {
    /// Nanoseconds since boot.
    fn now(&self) -> u64;
    /// Unix seconds, UTC.
    fn wall_clock(&self) -> u64;
    /// Debug text. Discarded unless this is a trace build.
    fn log(&mut self, text: &[u8]);
    /// Use this translation root and address space ID from now on.
    fn activate(&mut self, root: u64, asid: u16);
    /// Drop cached translations for an address space ID.
    fn forget(&mut self, asid: u16);
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Display {
    /// Page-aligned physical address of `stride * height` bytes.
    pub address: u64,
    pub width: u32,
    pub height: u32,
    pub stride: u32,
}

/// A device request that ends with a later interrupt.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Operation {
    /// Fill the block buffer from disk.
    Read {
        sector: u64,
        len: usize,
    },
    /// Write the block buffer to disk.
    Write {
        sector: u64,
        len: usize,
    },
    Flush,
    Present {
        x: u32,
        y: u32,
        width: u32,
        height: u32,
    },
}

impl Operation {
    pub fn device(&self) -> Device {
        match self {
            Operation::Present { .. } => Device::Display,
            _ => Device::Block,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Device {
    Block,
    Display,
}

/// What happened since the last poll.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Events {
    pub block: Option<Result<(), Error>>,
    pub display: Option<Result<(), Error>>,
    pub input: bool,
    pub port_readable: bool,
    pub port_writable: bool,
    pub port_changed: bool,
}

/// Phone devices. Any of them may be absent.
pub trait Devices {
    /// Collect completions after an interrupt.
    fn poll(&mut self) -> Events;
    /// Start one operation. `Busy` while an earlier one is in flight on that device.
    fn start(&mut self, operation: Operation) -> Result<(), Error>;
    /// The operation in flight took too long. Stop using the device for good.
    fn abandon(&mut self, device: Device);
    fn display(&self) -> Option<Display>;
    fn sectors(&self) -> Option<u64>;
    /// Physical address of the 64 KiB transfer buffer.
    fn block_buffer(&self) -> u64;
    fn input_read(&mut self) -> Result<Option<InputEvent>, Error>;
    fn port_read(&mut self, out: &mut [u8]) -> Result<usize, Error>;
    fn port_write(&mut self, data: &[u8]) -> Result<usize, Error>;
}
