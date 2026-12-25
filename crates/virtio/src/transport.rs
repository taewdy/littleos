//! Register-level discovery, initialisation and failure handling.

use crate::queue::Queue;
use crate::{Barrier, DMA_ALIGN, Dma, Error, Mmio};

const MAGIC: usize = 0x000;
const VERSION: usize = 0x004;
const DEVICE_ID: usize = 0x008;
const DEVICE_FEATURES: usize = 0x010;
const DEVICE_FEATURES_SELECT: usize = 0x014;
const DRIVER_FEATURES: usize = 0x020;
const DRIVER_FEATURES_SELECT: usize = 0x024;
const QUEUE_SELECT: usize = 0x030;
const QUEUE_SIZE_MAX: usize = 0x034;
const QUEUE_SIZE: usize = 0x038;
const QUEUE_READY: usize = 0x044;
const QUEUE_NOTIFY: usize = 0x050;
const INTERRUPT_STATUS: usize = 0x060;
const INTERRUPT_ACK: usize = 0x064;
const STATUS: usize = 0x070;
const QUEUE_DESCRIPTORS: usize = 0x080;
const QUEUE_DRIVER: usize = 0x090;
const QUEUE_DEVICE: usize = 0x0a0;
const CONFIG_GENERATION: usize = 0x0fc;
/// Start of device-specific configuration.
pub(crate) const CONFIG: usize = 0x100;

const ACKNOWLEDGE: u32 = 1;
const DRIVER: u32 = 2;
const DRIVER_OK: u32 = 4;
const FEATURES_OK: u32 = 8;
const NEEDS_RESET: u32 = 64;
const FAILED: u32 = 128;

const FEATURE_VERSION_1: u64 = 1 << 32;
/// Interrupt bit for a configuration change.
pub(crate) const CONFIG_CHANGED: u32 = 2;

const RESET_POLLS: u32 = 100_000;
const CONFIG_RETRIES: u32 = 16;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DeviceType {
    Block,
    Serial,
    Gpu,
    Input,
    /// A device this library does not drive, by virtio device ID.
    Other(u32),
}

/// Identifies the device behind a transport. `Ok(None)` is an empty slot.
/// Only reads the identification registers, so it is safe on any transport.
pub fn probe<M: Mmio>(mmio: &M) -> Result<Option<DeviceType>, Error> {
    if mmio.read32(MAGIC) != 0x7472_6976 || mmio.read32(VERSION) != 2 {
        return Err(Error::NotFound);
    }
    Ok(match mmio.read32(DEVICE_ID) {
        0 => None,
        2 => Some(DeviceType::Block),
        3 => Some(DeviceType::Serial),
        16 => Some(DeviceType::Gpu),
        18 => Some(DeviceType::Input),
        other => Some(DeviceType::Other(other)),
    })
}

/// The hardware handles of one device and whether it can be trusted.
pub(crate) struct Core<M, D, B> {
    pub mmio: M,
    pub dma: D,
    pub barrier: B,
    failed: bool,
    /// Requests the device has completed, wrapping.
    pub completions: u32,
}

impl<M: Mmio, D: Dma, B: Barrier> Core<M, D, B> {
    pub fn new(
        mmio: M,
        dma: D,
        barrier: B,
        kind: DeviceType,
        dma_bytes: usize,
    ) -> Result<Self, Error> {
        if probe(&mmio)? != Some(kind) {
            return Err(Error::NotFound);
        }
        let base = dma.physical_address();
        if dma.size() < dma_bytes
            || !base.is_multiple_of(DMA_ALIGN as u64)
            || base.checked_add(dma_bytes as u64).is_none()
        {
            return Err(Error::BadMemory);
        }
        Ok(Core {
            mmio,
            dma,
            barrier,
            failed: true,
            completions: 0,
        })
    }

    /// Takes all memory back from the device. Until this succeeds the DMA
    /// region must not be touched.
    pub fn reset(&mut self) -> Result<(), Error> {
        self.failed = true;
        self.barrier.full();
        self.mmio.write32(STATUS, 0);
        for _ in 0..RESET_POLLS {
            if self.mmio.read32(STATUS) == 0 {
                self.barrier.full();
                return Ok(());
            }
        }
        Err(Error::Failed)
    }

    /// Accepts `wanted` as far as offered and returns what was offered.
    pub fn negotiate(&mut self, wanted: u64) -> Result<u64, Error> {
        self.add_status(ACKNOWLEDGE);
        self.add_status(DRIVER);
        self.mmio.write32(DEVICE_FEATURES_SELECT, 0);
        let low = self.mmio.read32(DEVICE_FEATURES);
        self.mmio.write32(DEVICE_FEATURES_SELECT, 1);
        let high = self.mmio.read32(DEVICE_FEATURES);
        let offered = u64::from(low) | u64::from(high) << 32;
        if offered & FEATURE_VERSION_1 == 0 {
            return Err(Error::Unsupported);
        }
        let accepted = offered & (wanted | FEATURE_VERSION_1);
        self.mmio.write32(DRIVER_FEATURES_SELECT, 0);
        self.mmio.write32(DRIVER_FEATURES, accepted as u32);
        self.mmio.write32(DRIVER_FEATURES_SELECT, 1);
        self.mmio.write32(DRIVER_FEATURES, (accepted >> 32) as u32);
        self.add_status(FEATURES_OK);
        if self.mmio.read32(STATUS) & FEATURES_OK == 0 {
            return Err(Error::Unsupported);
        }
        Ok(offered)
    }

    /// Clears a queue and hands it to the device. Only between `negotiate`
    /// and `start`.
    pub fn configure<const SLOTS: usize>(&mut self, queue: &mut Queue<SLOTS>) -> Result<(), Error> {
        self.mmio.write32(QUEUE_SELECT, queue.index().into());
        if self.mmio.read32(QUEUE_READY) != 0 {
            return Err(Error::Failed);
        }
        if self.mmio.read32(QUEUE_SIZE_MAX) < queue.size().into() {
            return Err(Error::Unsupported);
        }
        queue.clear(&mut self.dma)?;
        self.mmio.write32(QUEUE_SIZE, queue.size().into());
        let base = self.dma.physical_address();
        let [descriptors, driver, device] = queue.areas();
        for (register, offset) in [
            (QUEUE_DESCRIPTORS, descriptors),
            (QUEUE_DRIVER, driver),
            (QUEUE_DEVICE, device),
        ] {
            let address = base + offset as u64;
            self.mmio.write32(register, address as u32);
            self.mmio.write32(register + 4, (address >> 32) as u32);
        }
        self.barrier.full();
        self.mmio.write32(QUEUE_READY, 1);
        Ok(())
    }

    /// Makes the device live. Requests may be published before or after.
    pub fn start(&mut self) {
        self.barrier.full();
        self.add_status(DRIVER_OK);
        self.failed = false;
    }

    pub fn notify(&mut self, queue: u16) {
        self.barrier.full();
        self.mmio.write32(QUEUE_NOTIFY, queue.into());
    }

    /// Stops trusting the device. Its memory stays off limits until `reset`.
    pub fn fail(&mut self) {
        self.failed = true;
        self.add_status(FAILED);
    }

    pub fn failed(&self) -> bool {
        self.failed
    }

    pub fn ready(&self) -> Result<(), Error> {
        if self.failed {
            Err(Error::Failed)
        } else {
            Ok(())
        }
    }

    /// Any error inside ring handling means the device cannot be trusted.
    pub fn guard<T>(&mut self, result: Result<T, Error>) -> Result<T, Error> {
        result.map_err(|_| {
            self.fail();
            Error::Failed
        })
    }

    /// Reads and acknowledges the interrupt. Acknowledging before the rings
    /// are examined means a later completion always raises a new one. Bits
    /// without a meaning are acknowledged too, or the line would stay high.
    pub fn interrupt(&mut self) -> Result<u32, Error> {
        let bits = self.mmio.read32(INTERRUPT_STATUS);
        if bits != 0 {
            self.mmio.write32(INTERRUPT_ACK, bits);
            self.barrier.full();
        }
        self.ready()?;
        if self.mmio.read32(STATUS) & NEEDS_RESET != 0 {
            self.fail();
            return Err(Error::Failed);
        }
        Ok(bits)
    }

    /// Reads configuration that must be consistent as a whole.
    pub fn read_config<T>(&self, read: impl Fn(&M) -> T) -> Result<T, Error> {
        for _ in 0..CONFIG_RETRIES {
            let before = self.mmio.read32(CONFIG_GENERATION);
            let value = read(&self.mmio);
            if self.mmio.read32(CONFIG_GENERATION) == before {
                return Ok(value);
            }
        }
        Err(Error::Failed)
    }

    fn add_status(&mut self, bit: u32) {
        let status = self.mmio.read32(STATUS);
        self.mmio.write32(STATUS, status | bit);
    }
}
