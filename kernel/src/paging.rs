//! ARMv8-A stage 1 translation tables: 4 KiB granule, 39-bit addresses,
//! three levels. Encodings from Arm ARM DDI 0487, section D8.3.
//!
//! The lower half of the address space is the kernel's identity mapping, shared
//! by every address space and closed to EL0. The upper half belongs to the user.

use crate::frames::{FRAME, Frames};
use crate::hardware::Physical;
use core::ops::Range;
use littleos_abi::Error;

pub const USER_START: u64 = 0x40_0000_0000;
pub const USER_END: u64 = 0x80_0000_0000;
/// Program segments end below this. The framebuffer and stack live above.
pub const PROGRAM_END: u64 = 0x60_0000_0000;
pub const BLOCK: u64 = 2 << 20;

const ENTRIES: u64 = 512;
const ADDRESS: u64 = 0xffff_ffff_f000;
const VALID: u64 = 1;
/// A table at levels 1 and 2, a page at level 3.
const TABLE: u64 = 0b11;
const NORMAL: u64 = 1 << 2;
const UNCACHED: u64 = 2 << 2;
const EL0: u64 = 1 << 6;
const READ_ONLY: u64 = 1 << 7;
const INNER_SHAREABLE: u64 = 0b11 << 8;
const ACCESSED: u64 = 1 << 10;
const NOT_GLOBAL: u64 = 1 << 11;
const NO_PRIVILEGED_EXECUTE: u64 = 1 << 53;
const NO_USER_EXECUTE: u64 = 1 << 54;
/// Ignored by hardware. Marks a frame the address space does not own.
const LENT: u64 = 1 << 55;

/// MAIR_EL1 for the memory types used here: index 0 is device nGnRnE, index 1 is
/// normal write-back, index 2 is normal but not cached.
pub const MEMORY_TYPES: u64 = 0x44_ff00;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Access {
    ReadOnly,
    ReadWrite,
    Execute,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    KernelMemory,
    /// Memory that a device reads without looking into our caches. Kernel only,
    /// never executable. No other mapping of it may exist.
    KernelUncached,
    /// Registers. Kernel only.
    Device,
    /// A frame owned by the address space and freed with it.
    User,
    /// A frame lent to the address space, such as the framebuffer.
    UserShared,
}

/// Descriptor bits other than the address and level.
pub fn attributes(kind: Kind, access: Access) -> u64 {
    let user = matches!(kind, Kind::User | Kind::UserShared);
    let execute = access == Access::Execute && !matches!(kind, Kind::Device | Kind::KernelUncached);
    let mut bits = ACCESSED;
    bits |= match kind {
        Kind::Device => 0,
        Kind::KernelUncached => UNCACHED | INNER_SHAREABLE,
        _ => NORMAL | INNER_SHAREABLE,
    };
    if user {
        bits |= EL0 | NOT_GLOBAL;
    }
    if kind == Kind::UserShared {
        bits |= LENT;
    }
    if access != Access::ReadWrite {
        bits |= READ_ONLY;
    }
    if !execute || user {
        bits |= NO_PRIVILEGED_EXECUTE;
    }
    if !execute || !user {
        bits |= NO_USER_EXECUTE;
    }
    bits
}

fn load(memory: &impl Physical, address: u64) -> u64 {
    let mut bytes = [0; 8];
    memory.read(address, &mut bytes);
    u64::from_le_bytes(bytes)
}

fn store(memory: &mut impl Physical, address: u64, value: u64) {
    memory.write(address, &value.to_le_bytes());
}

/// Address of the descriptor for `address` in a table at `level`.
fn slot(table: u64, address: u64, level: u32) -> u64 {
    table + (address >> (39 - 9 * level) & (ENTRIES - 1)) * 8
}

/// A root with no mappings.
pub fn create(memory: &mut impl Physical, frames: &mut Frames) -> Option<u64> {
    let table = frames.alloc()?;
    memory.zero_frame(table);
    Some(table)
}

/// A root sharing the kernel half of `kernel_root`.
pub fn create_user(
    memory: &mut impl Physical,
    frames: &mut Frames,
    kernel_root: u64,
) -> Option<u64> {
    let root = create(memory, frames)?;
    memory.copy(kernel_root, root, FRAME as usize / 2);
    Some(root)
}

fn insert(
    memory: &mut impl Physical,
    frames: &mut Frames,
    root: u64,
    address: u64,
    last_level: u32,
    descriptor: u64,
) -> Result<(), Error> {
    let mut table = root;
    for level in 1..last_level {
        let entry = slot(table, address, level);
        let found = load(memory, entry);
        table = match found & TABLE {
            TABLE => found & ADDRESS,
            VALID => return Err(Error::BadArgument),
            _ => {
                let new = create(memory, frames).ok_or(Error::NoMemory)?;
                store(memory, entry, new | TABLE);
                new
            }
        };
    }
    let entry = slot(table, address, last_level);
    let found = load(memory, entry);
    if found & VALID != 0 && found != descriptor {
        return Err(Error::BadArgument);
    }
    store(memory, entry, descriptor);
    Ok(())
}

/// Map one page. Repeating an identical mapping is allowed, changing one is not.
pub fn map(
    memory: &mut impl Physical,
    frames: &mut Frames,
    root: u64,
    address: u64,
    frame: u64,
    attributes: u64,
) -> Result<(), Error> {
    debug_assert!((address | frame).is_multiple_of(FRAME));
    insert(memory, frames, root, address, 3, frame | attributes | TABLE)
}

/// Map one 2 MiB block, aligned at both ends.
pub fn map_block(
    memory: &mut impl Physical,
    frames: &mut Frames,
    root: u64,
    address: u64,
    frame: u64,
    attributes: u64,
) -> Result<(), Error> {
    debug_assert!((address | frame).is_multiple_of(BLOCK));
    insert(memory, frames, root, address, 2, frame | attributes | VALID)
}

/// Map a range of whole frames to itself, in blocks where they fit. Nothing
/// outside the range is mapped.
pub fn map_range(
    memory: &mut impl Physical,
    frames: &mut Frames,
    root: u64,
    range: Range<u64>,
    attributes: u64,
) -> Result<(), Error> {
    let mut at = range.start;
    while at < range.end {
        if at.is_multiple_of(BLOCK) && range.end - at >= BLOCK {
            map_block(memory, frames, root, at, at, attributes)?;
            at += BLOCK;
        } else {
            map(memory, frames, root, at, at, attributes)?;
            at += FRAME;
        }
    }
    Ok(())
}

/// Physical address behind a user address, if EL0 itself may read (or write) it.
pub fn user_address(memory: &impl Physical, root: u64, address: u64, write: bool) -> Option<u64> {
    if !(USER_START..USER_END).contains(&address) {
        return None;
    }
    let mut table = root;
    for level in 1..=3 {
        let found = load(memory, slot(table, address, level));
        if found & TABLE != TABLE {
            return None;
        }
        if level == 3 && (found & EL0 == 0 || write && found & READ_ONLY != 0) {
            return None;
        }
        table = found & ADDRESS;
    }
    Some(table + address % FRAME)
}

/// Check a whole user buffer. An empty buffer is valid at any address.
pub fn check(
    memory: &impl Physical,
    root: u64,
    address: u64,
    len: u64,
    write: bool,
) -> Result<(), Error> {
    if len == 0 {
        return Ok(());
    }
    let end = address.checked_add(len).ok_or(Error::BadPointer)?;
    // Stops at the first unmapped page, so the walk is bounded by what is mapped.
    let mut page = address - address % FRAME;
    while page < end {
        user_address(memory, root, page, write).ok_or(Error::BadPointer)?;
        page += FRAME;
    }
    Ok(())
}

/// Free the user half: owned frames, its tables and the root. Lent frames stay.
/// The root must no longer be in use by the CPU.
pub fn destroy_user(memory: &mut impl Physical, frames: &mut Frames, root: u64) {
    release(memory, frames, root, ENTRIES / 2, 1);
}

fn release(memory: &mut impl Physical, frames: &mut Frames, table: u64, first: u64, level: u32) {
    for index in first..ENTRIES {
        let found = load(memory, table + index * 8);
        if found & VALID == 0 {
            continue;
        }
        if level < 3 {
            release(memory, frames, found & ADDRESS, 0, level + 1);
        } else if found & LENT == 0 {
            frames.free(found & ADDRESS);
        }
    }
    frames.free(table);
}

#[cfg(test)]
mod tests;
