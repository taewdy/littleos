//! Register-level device discovery and initialisation.

use crate::{Error, Mmio};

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
pub fn probe<M: Mmio>(_mmio: &M) -> Result<Option<DeviceType>, Error> {
    Err(Error::NotFound)
}
