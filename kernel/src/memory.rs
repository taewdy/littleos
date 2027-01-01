//! Which physical memory may be used: the banks a device tree names, less
//! everything reserved. The numbers are untrusted. Anything doubtful is refused
//! as a whole, because a reservation that is missed can break the firmware.

use crate::frames::{FRAME, Layout, layout};
use crate::paging::USER_START;
use core::fmt;
use core::ops::Range;

/// Why the memory cannot be used.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Problem {
    /// Not a device tree, or larger than 2 MiB.
    NotATree,
    /// It ends early or breaks its own format.
    Malformed,
    /// Numbers of a width we do not know.
    Cells,
    /// Reserved memory in an address space other than the CPU's.
    Translated,
    TooManyBanks,
    TooManyReservations,
    /// The end is beyond what 64 bits can hold.
    Overflow(u64),
    /// RAM where programs have their addresses.
    TooHigh(u64),
    /// The kernel is not in RAM, or in a reserved part of it.
    Kernel,
    /// No stretch of free RAM is large enough to start with.
    TooLittle,
}

impl fmt::Display for Problem {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        match self {
            Problem::NotATree => f.write_str("no device tree"),
            Problem::Malformed => f.write_str("damaged device tree"),
            Problem::Cells => f.write_str("unknown number width in the device tree"),
            Problem::Translated => f.write_str("reserved memory is translated"),
            Problem::TooManyBanks => f.write_str("too many RAM banks"),
            Problem::TooManyReservations => f.write_str("too many reserved regions"),
            Problem::Overflow(base) => write!(f, "region at {base:#x} is too large"),
            Problem::TooHigh(base) => write!(f, "RAM bank at {base:#x} ends too high"),
            Problem::Kernel => f.write_str("the kernel is not in free RAM"),
            Problem::TooLittle => f.write_str("not enough memory"),
        }
    }
}

/// Up to `N` address ranges.
#[derive(Clone, Copy, Debug)]
struct Ranges<const N: usize> {
    items: [(u64, u64); N],
    len: usize,
}

impl<const N: usize> Ranges<N> {
    const EMPTY: Self = Ranges {
        items: [(0, 0); N],
        len: 0,
    };
    /// False if there is no room.
    fn push(&mut self, range: Range<u64>) -> bool {
        let room = self.len < N;
        if room {
            self.items[self.len] = (range.start, range.end);
            self.len += 1;
        }
        room
    }
    fn iter(&self) -> impl Iterator<Item = Range<u64>> + '_ {
        self.items[..self.len]
            .iter()
            .map(|&(start, end)| start..end)
    }
}

/// Room for the kernel's translation tables, enough for every map: 256 tables of
/// blocks, one for each GiB below the programs, two tables of pages for the ends
/// of each of 16 banks and 64 holes, the root, and some for the image and registers.
pub const TABLES: u64 = 2 << 20;

/// Where the allocator starts.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Start {
    /// First address and number of frames the allocator describes. It includes
    /// holes, which are never free.
    pub base: u64,
    pub frames: usize,
    pub bitmap: Range<u64>,
    pub tables: Range<u64>,
}

#[derive(Clone, Copy, Debug)]
pub struct Map {
    banks: Ranges<16>,
    reserved: Ranges<64>,
}

impl Default for Map {
    fn default() -> Self {
        Map {
            banks: Ranges::EMPTY,
            reserved: Ranges::EMPTY,
        }
    }
}

impl Map {
    /// Add RAM. Only whole frames count.
    pub fn add_bank(&mut self, base: u64, size: u64) -> Result<(), Problem> {
        let end = base.checked_add(size).ok_or(Problem::Overflow(base))?;
        if end > USER_START {
            return Err(Problem::TooHigh(base));
        }
        let range = base.next_multiple_of(FRAME)..end - end % FRAME;
        if range.is_empty() || self.banks.push(range) {
            Ok(())
        } else {
            Err(Problem::TooManyBanks)
        }
    }

    /// Never use any frame that touches this range.
    pub fn reserve(&mut self, base: u64, size: u64) -> Result<(), Problem> {
        let end = base
            .checked_add(size)
            .and_then(|end| end.checked_next_multiple_of(FRAME))
            .ok_or(Problem::Overflow(base))?;
        let range = base - base % FRAME..end;
        if size == 0 || self.reserved.push(range) {
            Ok(())
        } else {
            Err(Problem::TooManyReservations)
        }
    }

    pub fn banks(&self) -> impl Iterator<Item = Range<u64>> + '_ {
        self.banks.iter()
    }

    /// The first stretch of usable memory at or after `from`, up to the next
    /// reservation or the end of its bank. Adjoining banks give two.
    pub fn next(&self, from: u64) -> Option<Range<u64>> {
        let mut start = from;
        loop {
            // Each turn moves up to the start of a bank or the end of a
            // reservation, so this ends.
            let bank = self
                .banks
                .iter()
                .filter(|bank| bank.end > start)
                .min_by_key(|bank| bank.start.max(start))?;
            start = start.max(bank.start);
            if let Some(hole) = self.reserved.iter().find(|r| r.contains(&start)) {
                start = hole.end;
                continue;
            }
            let hole = self.reserved.iter().map(|r| r.start);
            let end = hole.filter(|&at| at > start).min();
            return Some(start..end.unwrap_or(u64::MAX).min(bank.end));
        }
    }

    /// Every stretch of usable memory, lowest first.
    pub fn usable(&self) -> impl Iterator<Item = Range<u64>> + '_ {
        let mut from = 0;
        core::iter::from_fn(move || {
            let range = self.next(from)?;
            from = range.end;
            Some(range)
        })
    }

    /// Set the kernel image, in whole frames, and the device tree aside. The
    /// tree may lie in a reservation: a loader may list it there, and it is
    /// neither allocated nor mapped. The kernel must not.
    pub fn claim(&mut self, image: Range<u64>, tree: Range<u64>) -> Result<(), Problem> {
        let overlaps = image.start < tree.end && tree.start < image.end;
        let mut at = image.start;
        while at < image.end {
            let free = self.next(at).filter(|free| free.start == at);
            at = free.ok_or(Problem::Kernel)?.end;
        }
        if overlaps {
            return Err(Problem::Kernel);
        }
        self.reserve(image.start, image.end - image.start)?;
        self.reserve(tree.start, tree.end - tree.start)
    }

    /// Place the allocator's bitmap and the kernel's tables.
    pub fn start(&self) -> Result<Start, Problem> {
        let base = self.next(0).ok_or(Problem::TooLittle)?.start;
        let end = self.usable().last().ok_or(Problem::TooLittle)?.end;
        let Layout { frames, bitmap } = layout(base, end).ok_or(Problem::TooLittle)?;
        let bitmap = bitmap.next_multiple_of(FRAME);
        let place = self
            .usable()
            // Something must be left for programs.
            .find(|range| range.end - range.start > bitmap + TABLES)
            .ok_or(Problem::TooLittle)?;
        let tables = place.start + bitmap;
        Ok(Start {
            base,
            frames,
            bitmap: place.start..tables,
            tables: tables..tables + TABLES,
        })
    }
}

#[cfg(test)]
mod tests;
