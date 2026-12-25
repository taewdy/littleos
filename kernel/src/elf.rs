//! Validating reader for the static ARM64 ELF files embedded in the image.

use crate::frames::FRAME;
use crate::paging::{Access, PROGRAM_END, USER_START};

const MAX_SEGMENTS: usize = 8;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Segment<'a> {
    /// Page aligned.
    pub address: u64,
    /// Bytes in memory. Those past `data` are zero.
    pub size: u64,
    pub data: &'a [u8],
    pub access: Access,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Image<'a> {
    pub entry: u64,
    segments: [Option<Segment<'a>>; MAX_SEGMENTS],
}

impl<'a> Image<'a> {
    pub fn segments(&self) -> impl Iterator<Item = &Segment<'a>> {
        self.segments.iter().flatten()
    }
}

fn field<const N: usize>(file: &[u8], at: usize) -> Option<[u8; N]> {
    file.get(at..at.checked_add(N)?)?.try_into().ok()
}
fn half(file: &[u8], at: usize) -> Option<u16> {
    field(file, at).map(u16::from_le_bytes)
}
fn word(file: &[u8], at: usize) -> Option<u32> {
    field(file, at).map(u32::from_le_bytes)
}
fn long(file: &[u8], at: usize) -> Option<u64> {
    field(file, at).map(u64::from_le_bytes)
}

/// Accepts only segments inside the user program area, page aligned, ascending,
/// not sharing a page, never both writable and executable, with an entry point
/// in executable file data.
pub fn parse(file: &[u8]) -> Option<Image<'_>> {
    const HEADER: usize = 64;
    const PROGRAM_HEADER: usize = 56;
    const LOAD: u32 = 1;
    // 64-bit, little endian, current version, then a static ARM64 executable.
    if !file.starts_with(b"\x7fELF\x02\x01\x01")
        || half(file, 16)? != 2
        || half(file, 18)? != 183
        || usize::from(half(file, 54)?) != PROGRAM_HEADER
    {
        return None;
    }
    let entry = long(file, 24)?;
    let table = usize::try_from(long(file, 32)?).ok()?;
    if table < HEADER {
        return None;
    }
    let mut segments = [None; MAX_SEGMENTS];
    let mut count = 0;
    let mut lowest = USER_START;
    let mut entry_found = false;
    for index in 0..usize::from(half(file, 56)?) {
        let start = table.checked_add(index * PROGRAM_HEADER)?;
        let header = file.get(start..start.checked_add(PROGRAM_HEADER)?)?;
        let size = long(header, 40)?;
        if word(header, 0)? != LOAD || size == 0 {
            continue;
        }
        let access = match word(header, 4)? {
            4 => Access::ReadOnly,
            5 => Access::Execute,
            6 => Access::ReadWrite,
            _ => return None,
        };
        let offset = usize::try_from(long(header, 8)?).ok()?;
        let len = usize::try_from(long(header, 32)?).ok()?;
        let data = file.get(offset..offset.checked_add(len)?)?;
        let address = long(header, 16)?;
        let end = address.checked_add(size)?;
        if address < lowest || end > PROGRAM_END || address % FRAME != 0 || len as u64 > size {
            return None;
        }
        lowest = end.checked_next_multiple_of(FRAME)?;
        entry_found |= access == Access::Execute
            && entry.is_multiple_of(4)
            && entry
                .checked_sub(address)
                .is_some_and(|o| o + 4 <= len as u64);
        *segments.get_mut(count)? = Some(Segment {
            address,
            size,
            data,
            access,
        });
        count += 1;
    }
    entry_found.then_some(Image { entry, segments })
}

#[cfg(test)]
pub(crate) mod tests;
