//! Crash-safe journal over a sector disk. Layout and reasoning are in
//! `docs/architecture/storage-format.md`.
//!
//! Two rules carry the guarantees. A sector holding acknowledged data is never
//! written again while its region is in use. The spare region's header is zero
//! before anything is appended, so an unfinished compaction cannot replace the
//! region that later changes went to.
use crate::record::{MAX_FIXED, MAX_ITEM};
use crate::state::State;
use alloc::vec;
use alloc::vec::Vec;
use littleos_abi::SECTOR;
use littleos_proto::{Fault, Writer};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DiskError;

/// Raw sectors. Buffers are whole sectors, at least one and at most 64 KiB.
/// Writes may reach the medium in any order until `flush` returns.
pub trait Disk {
    fn sectors(&self) -> u64;
    fn read(&mut self, sector: u64, buffer: &mut [u8]) -> Result<(), DiskError>;
    fn write(&mut self, sector: u64, data: &[u8]) -> Result<(), DiskError>;
    fn flush(&mut self) -> Result<(), DiskError>;
}

/// The disk was not written, except that `Storage` may follow a failed format.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OpenError {
    /// A request failed. Trying again may work.
    Storage,
    TooSmall,
    /// Written by a different format version.
    Unsupported,
    /// Not blank, and not a LittleOS disk or a damaged one.
    Corrupt,
}

impl From<DiskError> for OpenError {
    fn from(_: DiskError) -> Self {
        Self::Storage
    }
}

const VERSION: u32 = 1;
const DISK_MAGIC: &[u8; 8] = b"LittleOS";
/// 0xFF never occurs in UTF-8, so stored text cannot imitate a header.
const REGION_MAGIC: &[u8; 8] = b"\xFFREGION1";
const FRAME_MAGIC: &[u8; 4] = b"\xFFLJ1";

const MIN_REGION: u32 = 256;
/// 8 MiB. More would need more memory, not hold more.
const MAX_REGION: u32 = 16_384;
/// 256.5 KiB.
pub const MIN_SECTORS: u64 = 1 + 2 * MIN_REGION as u64;

const HEADER: usize = 28;
/// One disk request, header included.
const MAX_FRAME: usize = 65_536;
const SNAPSHOT_FRAME: usize = 32_768;
const MAX_CONTENT: usize = 4 << 20;

const SNAPSHOT: u8 = 1;
const CHANGE: u8 = 2;

/// Most bytes of live records.
#[derive(Clone, Copy, Debug)]
pub struct Limits {
    /// Contacts and messages.
    pub content: usize,
    pub calls: usize,
}

impl Limits {
    /// A quarter of the region is kept free so that a change always fits after
    /// compaction and compactions stay rare. A snapshot frame is counted without
    /// the space that a record too large for its remainder can waste.
    fn new(region: u32) -> Self {
        let space = (region as usize - 1) * SECTOR;
        let frames = (space - space / 4) / SNAPSHOT_FRAME;
        let total = frames * (SNAPSHOT_FRAME - HEADER - MAX_ITEM) - MAX_FIXED;
        let total = total.min(MAX_CONTENT);
        let calls = (total / 16).min(crate::MAX_CALLS * 100);
        Self {
            content: total - calls,
            calls,
        }
    }
}

const CRC_TABLE: [u32; 256] = {
    let mut table = [0; 256];
    let mut at = 0;
    while at < 256 {
        let mut value = at as u32;
        let mut bit = 0;
        while bit < 8 {
            value = (value >> 1) ^ (0xEDB8_8320 * (value & 1));
            bit += 1;
        }
        table[at] = value;
        at += 1;
    }
    table
};

/// CRC-32 as in IEEE 802.3, over the parts in order.
fn crc(parts: &[&[u8]]) -> u32 {
    let mut value = !0;
    for byte in parts.iter().copied().flatten() {
        value = CRC_TABLE[(value as u8 ^ byte) as usize] ^ (value >> 8);
    }
    !value
}

fn u32_at(bytes: &[u8], at: usize) -> u32 {
    let mut value = [0; 4];
    value.copy_from_slice(&bytes[at..at + 4]);
    u32::from_le_bytes(value)
}
fn u64_at(bytes: &[u8], at: usize) -> u64 {
    u32_at(bytes, at) as u64 | (u32_at(bytes, at + 4) as u64) << 32
}

type Sector = [u8; SECTOR];

fn disk_header(region: u32) -> Sector {
    let mut sector = [0; SECTOR];
    sector[..8].copy_from_slice(DISK_MAGIC);
    sector[8..12].copy_from_slice(&VERSION.to_le_bytes());
    sector[12..16].copy_from_slice(&region.to_le_bytes());
    let sum = crc(&[&sector[..16]]);
    sector[16..20].copy_from_slice(&sum.to_le_bytes());
    sector
}

fn region_header(generation: u64, frames: u32) -> Sector {
    let mut sector = [0; SECTOR];
    sector[..8].copy_from_slice(REGION_MAGIC);
    sector[8..16].copy_from_slice(&generation.to_le_bytes());
    sector[16..20].copy_from_slice(&frames.to_le_bytes());
    let sum = crc(&[&sector[..20]]);
    sector[20..24].copy_from_slice(&sum.to_le_bytes());
    sector
}

/// Generation and snapshot frame count.
fn read_region_header(sector: &Sector) -> Option<(u64, u32)> {
    let (generation, frames) = (u64_at(sector, 8), u32_at(sector, 16));
    let expected = region_header(generation, frames);
    (sector[..24] == expected[..24]).then_some((generation, frames))
}

fn frame_header(kind: u8, generation: u64, sequence: u32, body: &[u8]) -> [u8; HEADER] {
    let mut header = [0; HEADER];
    header[..4].copy_from_slice(FRAME_MAGIC);
    header[4] = kind;
    header[8..16].copy_from_slice(&generation.to_le_bytes());
    header[16..20].copy_from_slice(&sequence.to_le_bytes());
    header[20..24].copy_from_slice(&(body.len() as u32).to_le_bytes());
    let sum = crc(&[&header[..24], body]);
    header[24..].copy_from_slice(&sum.to_le_bytes());
    header
}

fn frame_sectors(body: usize) -> u64 {
    (HEADER + body).div_ceil(SECTOR) as u64
}

/// Sequential reads in large requests.
struct Window {
    start: u64,
    bytes: Vec<u8>,
}

impl Window {
    fn new() -> Self {
        Self {
            start: 0,
            bytes: Vec::new(),
        }
    }

    /// Reads ahead, but not to or past `end`.
    fn sector<D: Disk>(&mut self, disk: &mut D, at: u64, end: u64) -> Result<&Sector, OpenError> {
        let held = (self.bytes.len() / SECTOR) as u64;
        if at < self.start || at >= self.start + held {
            let count = (end - at).clamp(1, (MAX_FRAME / SECTOR) as u64);
            self.bytes.clear();
            self.bytes.resize(count as usize * SECTOR, 0);
            self.start = at;
            if let Err(error) = disk.read(at, &mut self.bytes) {
                self.bytes.clear();
                return Err(error.into());
            }
        }
        let from = (at - self.start) as usize * SECTOR;
        self.bytes[from..].first_chunk().ok_or(OpenError::Storage)
    }

    /// The body of the frame that starts at `at`, if it is whole and as expected.
    fn frame<D: Disk>(
        &mut self,
        disk: &mut D,
        at: u64,
        end: u64,
        expect: impl Fn(u8, u64, u32) -> bool,
    ) -> Result<Option<Vec<u8>>, OpenError> {
        if at >= end {
            return Ok(None);
        }
        let first = self.sector(disk, at, end)?;
        let mut header = [0; HEADER];
        header.copy_from_slice(&first[..HEADER]);
        let (generation, sequence) = (u64_at(&header, 8), u32_at(&header, 16));
        let body = u32_at(&header, 20) as usize;
        if header[..4] != *FRAME_MAGIC
            || !expect(header[4], generation, sequence)
            || body > MAX_FRAME - HEADER
            || frame_sectors(body) > end - at
        {
            return Ok(None);
        }
        let mut bytes = Vec::with_capacity(frame_sectors(body) as usize * SECTOR);
        for sector in at..at + frame_sectors(body) {
            bytes.extend_from_slice(self.sector(disk, sector, end)?);
        }
        bytes.truncate(HEADER + body);
        bytes.drain(..HEADER);
        let whole = header == frame_header(header[4], generation, sequence, &bytes);
        Ok(whole.then_some(bytes))
    }
}

pub struct Journal<D: Disk> {
    disk: D,
    region: u32,
    limits: Limits,
    /// Which region is in use, 0 or 1.
    active: u64,
    generation: u64,
    /// Next frame's number and position on disk.
    sequence: u32,
    next: u64,
    /// The spare region's header may be something other than zero.
    spare_marked: bool,
    /// A failed change may be readable at `next`.
    tail_marked: bool,
}

impl<D: Disk> Journal<D> {
    pub fn open(mut disk: D, state: &mut State) -> Result<Self, OpenError> {
        let sectors = disk.sectors();
        if sectors < MIN_SECTORS {
            return Err(OpenError::TooSmall);
        }
        let mut first = [0; SECTOR];
        disk.read(0, &mut first)?;
        // Version 0 was never used, but is what a torn version 1 header can show.
        if first[..8] == *DISK_MAGIC && !matches!(u32_at(&first, 8), 0 | VERSION) {
            return Err(OpenError::Unsupported);
        }
        let region = u32_at(&first, 12);
        let known = first[..20] == disk_header(region)[..20]
            && (MIN_REGION..=MAX_REGION).contains(&region)
            && 2 * (region as u64) < sectors;
        if !known {
            return Self::format(disk);
        }
        let mut headers = [[0; SECTOR]; 2];
        for (at, header) in headers.iter_mut().enumerate() {
            disk.read(1 + at as u64 * region as u64, header)?;
        }
        let found = [0, 1].map(|at: usize| read_region_header(&headers[at]));
        // `None` sorts below every generation.
        let active = (found[1] > found[0]) as usize;
        let Some((generation, frames)) = found[active] else {
            return Self::format(disk);
        };
        let mut journal = Self {
            disk,
            region,
            limits: Limits::new(region),
            active: active as u64,
            generation,
            sequence: 0,
            next: 0,
            spare_marked: headers[1 - active].iter().any(|b| *b != 0),
            tail_marked: false,
        };
        journal.next = journal.start(journal.active) + 1;
        journal.load(frames, state)?;
        Ok(journal)
    }

    fn load(&mut self, frames: u32, state: &mut State) -> Result<(), OpenError> {
        let end = self.end();
        let generation = self.generation;
        let mut window = Window::new();
        loop {
            let snapshot = self.sequence < frames;
            let kind = if snapshot { SNAPSHOT } else { CHANGE };
            let sequence = self.sequence;
            let body = window.frame(&mut self.disk, self.next, end, |k, g, s| {
                (k, g, s) == (kind, generation, sequence)
            })?;
            let Some(body) = body else {
                if snapshot {
                    return Err(OpenError::Corrupt);
                }
                break;
            };
            state.load(&body, self.limits)?;
            self.next += frame_sectors(body.len());
            self.sequence += 1;
        }
        // An interrupted write is always the last. If a later change is intact,
        // an acknowledged one before it was damaged: refuse, do not forget it.
        for at in self.next..end {
            let later = window.frame(&mut self.disk, at, end, |k, g, s| {
                k == CHANGE && g == generation && s > self.sequence
            })?;
            if later.is_some() {
                return Err(OpenError::Corrupt);
            }
        }
        Ok(())
    }

    /// Prepares a blank disk, or finishes an interrupted format. Any byte that
    /// formatting itself would not have left there means the disk is not ours.
    fn format(mut disk: D) -> Result<Self, OpenError> {
        let sectors = disk.sectors();
        let region = ((sectors - 1) / 2).min(MAX_REGION as u64) as u32;
        let first = [disk_header(region), region_header(1, 0)];
        let mut window = Window::new();
        for at in 0..sectors {
            let sector = window.sector(&mut disk, at, sectors)?;
            let ours = match first.get(at as usize) {
                Some(new) => sector.iter().zip(new).all(|(b, n)| *b == 0 || b == n),
                None => sector.iter().all(|b| *b == 0),
            };
            if !ours {
                return Err(OpenError::Corrupt);
            }
        }
        disk.write(0, first.as_flattened())?;
        disk.flush()?;
        Ok(Self {
            disk,
            region,
            limits: Limits::new(region),
            active: 0,
            generation: 1,
            sequence: 0,
            next: 2,
            spare_marked: false,
            tail_marked: false,
        })
    }

    pub fn limits(&self) -> Limits {
        self.limits
    }

    fn start(&self, region: u64) -> u64 {
        1 + region * self.region as u64
    }

    fn end(&self) -> u64 {
        self.start(self.active + 1)
    }

    /// Makes `body` durable as one unit. `state` is everything before it.
    pub fn append(&mut self, body: &[u8], state: &State) -> Result<(), Fault> {
        if HEADER + body.len() > MAX_FRAME {
            return Err(Fault::Full);
        }
        if self.next + frame_sectors(body.len()) > self.end() {
            self.compact(state)?;
            if self.next + frame_sectors(body.len()) > self.end() {
                return Err(Fault::Full);
            }
        }
        self.clear_spare().map_err(|_| Fault::Storage)?;
        let header = frame_header(CHANGE, self.generation, self.sequence, body);
        self.tail_marked = true;
        let written = write_frame(&mut self.disk, self.next, &header, body);
        if written.and_then(|()| self.disk.flush()).is_err() {
            self.cancel_failed();
            return Err(Fault::Storage);
        }
        self.tail_marked = false;
        self.next += frame_sectors(body.len());
        self.sequence += 1;
        Ok(())
    }

    /// Erases a change that was reported as failed, so that a restart cannot
    /// bring it back. Tried again on each request until the disk accepts it.
    pub fn cancel_failed(&mut self) {
        if self.tail_marked {
            let erased = self.disk.write(self.next, &[0; SECTOR]);
            self.tail_marked = erased.and_then(|()| self.disk.flush()).is_err();
        }
    }

    fn clear_spare(&mut self) -> Result<(), DiskError> {
        if self.spare_marked {
            let header = self.start(1 - self.active);
            self.disk.write(header, &[0; SECTOR])?;
            self.disk.flush()?;
            self.spare_marked = false;
        }
        Ok(())
    }

    /// Writes `state` to the spare region and switches to it. Until its header is
    /// durable the old region is untouched and in use.
    fn compact(&mut self, state: &State) -> Result<(), Fault> {
        let storage = |_: DiskError| Fault::Storage;
        self.clear_spare().map_err(storage)?;
        let spare = 1 - self.active;
        let generation = self.generation + 1;
        let end = self.start(spare + 1);
        let mut at = self.start(spare) + 1;
        let mut frames = 0;
        let mut entries = state.snapshot().peekable();
        while entries.peek().is_some() {
            let mut body = Writer::with_capacity(SNAPSHOT_FRAME);
            while let Some(entry) =
                entries.next_if(|e| HEADER + body.len() + e.size() <= SNAPSHOT_FRAME)
            {
                entry.put(&mut body);
            }
            let body = body.finish()?;
            // Neither can happen within the limits. Better an error than a loop
            // or a snapshot that runs into the other region.
            if body.is_empty() || at + frame_sectors(body.len()) > end {
                return Err(Fault::Full);
            }
            let header = frame_header(SNAPSHOT, generation, frames, &body);
            write_frame(&mut self.disk, at, &header, &body).map_err(storage)?;
            at += frame_sectors(body.len());
            frames += 1;
        }
        self.disk.flush().map_err(storage)?;
        self.spare_marked = true;
        let header = region_header(generation, frames);
        self.disk
            .write(self.start(spare), &header)
            .and_then(|()| self.disk.flush())
            .map_err(storage)?;
        self.active = spare;
        self.generation = generation;
        self.sequence = frames;
        self.next = at;
        self.tail_marked = false;
        Ok(())
    }
}

fn write_frame<D: Disk>(
    disk: &mut D,
    at: u64,
    header: &[u8],
    body: &[u8],
) -> Result<(), DiskError> {
    let mut bytes = vec![0; frame_sectors(body.len()) as usize * SECTOR];
    bytes[..HEADER].copy_from_slice(header);
    bytes[HEADER..][..body.len()].copy_from_slice(body);
    disk.write(at, &bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// For every region size: the largest snapshot leaves room for the largest
    /// change, which names every message that fits.
    #[test]
    fn a_change_always_fits_after_compaction() {
        for region in MIN_REGION..=MAX_REGION {
            let limits = Limits::new(region);
            let live = limits.content + limits.calls + MAX_FIXED;
            let frames = live.div_ceil(SNAPSHOT_FRAME - HEADER - MAX_ITEM);
            let snapshot = (frames * SNAPSHOT_FRAME / SECTOR) as u64;
            let messages = (limits.content / 17).min(crate::MAX_MESSAGES);
            let lists = HEADER + 4 + messages * 4;
            let largest = lists.max(HEADER + 5 + MAX_FIXED).max(HEADER + MAX_ITEM);
            assert!(largest <= MAX_FRAME);
            assert!(1 + snapshot + frame_sectors(largest - HEADER) <= region as u64);
            assert!(limits.calls >= 100);
        }
    }

    /// The standard check value for this CRC.
    #[test]
    fn checksum() {
        assert_eq!(crc(&[b"1234", b"56789"]), 0xCBF4_3926);
    }
}
