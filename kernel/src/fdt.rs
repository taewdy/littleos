//! Finds the RAM bank in a flattened device tree. The blob is untrusted.
//! Layout from Devicetree Specification v0.4, chapter 5.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Bank {
    pub base: u64,
    pub size: u64,
}

/// Largest blob the board leaves room for below the kernel.
pub const MAX_SIZE: usize = 2 << 20;

const MAGIC: u32 = 0xd00d_feed;
const HEADER: usize = 40;

fn word(bytes: &[u8], at: usize) -> Option<u32> {
    let end = at.checked_add(4)?;
    Some(u32::from_be_bytes(bytes.get(at..end)?.try_into().ok()?))
}

/// Size claimed by a blob header, if it is one and fits.
pub fn total_size(header: &[u8]) -> Option<usize> {
    let size = word(header, 4)? as usize;
    (word(header, 0)? == MAGIC && (HEADER..=MAX_SIZE).contains(&size)).then_some(size)
}

/// A property value made of `cells` 32-bit words, most significant first.
fn number(cells: &[u8]) -> u64 {
    cells.chunks_exact(4).fold(0, |n, c| {
        n << 32 | u64::from(u32::from_be_bytes([c[0], c[1], c[2], c[3]]))
    })
}

fn bank_in(reg: &[u8], cells: (usize, usize), address: u64) -> Option<Bank> {
    let (base_len, size_len) = (cells.0 * 4, cells.1 * 4);
    reg.chunks_exact(base_len + size_len)
        .map(|entry| Bank {
            base: number(&entry[..base_len]),
            size: number(&entry[base_len..]),
        })
        .find(|bank| {
            bank.base.checked_add(bank.size).is_some()
                && address
                    .checked_sub(bank.base)
                    .is_some_and(|o| o < bank.size)
        })
}

/// The memory bank that contains `address`.
pub fn bank_containing(blob: &[u8], address: u64) -> Option<Bank> {
    let blob = blob.get(..total_size(blob)?)?;
    let strings = blob.get(word(blob, 12)? as usize..)?;
    let mut at = word(blob, 8)? as usize;
    let mut depth = 0_u32;
    // Cell counts from the root, then what the current top-level node says.
    let mut cells = (2, 1);
    let (mut is_memory, mut reg) = (false, None);
    loop {
        let token = word(blob, at)?;
        at += 4;
        match token {
            1 => {
                let name = blob.get(at..)?.iter().position(|&b| b == 0)?;
                at = (at + name + 1).next_multiple_of(4);
                depth += 1;
                if depth == 2 {
                    (is_memory, reg) = (false, None);
                }
            }
            2 => {
                if depth == 2
                    && is_memory
                    && let Some(bank) = reg.and_then(|r| bank_in(r, cells, address))
                {
                    return Some(bank);
                }
                depth = depth.checked_sub(1)?;
            }
            3 => {
                let len = word(blob, at)? as usize;
                let name = strings.get(word(blob, at + 4)? as usize..)?;
                let name = &name[..name.iter().position(|&b| b == 0)?];
                let value = blob.get(at + 8..(at + 8).checked_add(len)?)?;
                at = (at + 8 + len).next_multiple_of(4);
                match (depth, name) {
                    (1, b"#address-cells" | b"#size-cells") => {
                        let count = word(value, 0)? as usize;
                        if !(1..=2).contains(&count) {
                            return None;
                        }
                        if name == b"#size-cells" {
                            cells.1 = count;
                        } else {
                            cells.0 = count;
                        }
                    }
                    (2, b"device_type") => is_memory = value == b"memory\0",
                    (2, b"reg") => reg = Some(value),
                    _ => {}
                }
            }
            4 => {}
            _ => return None,
        }
    }
}

#[cfg(test)]
mod tests;
