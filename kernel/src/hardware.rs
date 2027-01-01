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
    /// Unix seconds, UTC, if the board has a clock that knows them.
    fn wall_clock(&self) -> Option<u64>;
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
    /// Afterwards the bytes come from `Devices::read_data`.
    Read {
        sector: u64,
        len: usize,
    },
    /// The bytes come from the `fill` callback of `Devices::start`.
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
    /// Collect completions after an interrupt and restart broken devices.
    /// Only call this with no interrupt in progress.
    fn poll(&mut self) -> Events;
    /// Start one operation. `Busy` while an earlier one is in flight on that
    /// device. A write calls `fill(offset, chunk)` until it has every byte.
    fn start(
        &mut self,
        operation: Operation,
        fill: &mut dyn FnMut(usize, &mut [u8]),
    ) -> Result<(), Error>;
    /// Bytes of the read that just completed, until the next `start`.
    fn read_data(&mut self, offset: usize, out: &mut [u8]) -> Result<(), Error>;
    /// The operation in flight took too long. Reset the device or stop using it.
    fn abandon(&mut self, device: Device);
    /// What a newly started owner should look at first.
    fn waiting(&self) -> Events;
    fn display(&self) -> Option<Display>;
    fn sectors(&self) -> Option<u64>;
    fn has_input(&self) -> bool;
    fn input_read(&mut self) -> Result<Option<InputEvent>, Error>;
    fn port_read(&mut self, out: &mut [u8]) -> Result<usize, Error>;
    fn port_write(&mut self, data: &[u8]) -> Result<usize, Error>;
}
