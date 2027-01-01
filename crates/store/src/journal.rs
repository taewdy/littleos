//! Crash-safe journal over a sector disk. Layout and reasoning are in
//! `docs/architecture/storage-format.md`.
//!
//! Two rules carry the guarantees. A sector holding acknowledged data is never
//! written again while its region is in use. The spare region's header is zero
//! before anything is appended, so an unfinished compaction cannot replace the
//! region that later changes went to.
use crate::pace::Pace;
use crate::record::{MAX_ITEM, Record};
use crate::state::State;
use alloc::vec;
use alloc::vec::Vec;
use littleos_abi::SECTOR;
use littleos_proto::{Fault, Reader, Writer};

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
/// Damage to a disk that is ours is not an error: see `Journal::salvage`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OpenError {
    /// A request failed. Trying again may work.
    Storage,
    TooSmall,
    /// Written by a different format version.
    Unsupported,
    /// Not blank and not recognisable, or sound but with contents unknown to us.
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

/// `MAX_FIXED` before two records were added. The limits must not shrink, or a
/// full disk would no longer open.
const OLD_FIXED: usize = 2_027;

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
        let total = frames * (SNAPSHOT_FRAME - HEADER - MAX_ITEM) - OLD_FIXED;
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

struct Frame {
    kind: u8,
    generation: u64,
    sequence: u32,
    body: Vec<u8>,
}

impl Frame {
    fn sectors(&self) -> u64 {
        frame_sectors(self.body.len())
    }
}

/// Sequential reads in large requests, and the pace of what is done with them.
#[derive(Default)]
struct Window {
    pace: Pace,
    start: u64,
    bytes: Vec<u8>,
}

impl Window {
    /// Reads ahead, but not to or past `end`.
    async fn sector<D: Disk>(
        &mut self,
        disk: &mut D,
        at: u64,
        end: u64,
    ) -> Result<&Sector, OpenError> {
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
            self.pace.spend(self.bytes.len()).await;
        }
        let from = (at - self.start) as usize * SECTOR;
        self.bytes[from..].first_chunk().ok_or(OpenError::Storage)
    }

    /// The frame that starts at `at`, if it is whole and as expected.
    async fn frame<D: Disk>(
        &mut self,
        disk: &mut D,
        at: u64,
        end: u64,
        expect: impl Fn(u8, u64, u32) -> bool,
    ) -> Result<Option<Frame>, OpenError> {
        if at >= end {
            return Ok(None);
        }
        let first = self.sector(disk, at, end).await?;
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
            bytes.extend_from_slice(self.sector(disk, sector, end).await?);
        }
        bytes.truncate(HEADER + body);
        bytes.drain(..HEADER);
        let kind = header[4];
        let whole = header == frame_header(kind, generation, sequence, &bytes);
        self.pace.spend(bytes.len()).await;
        Ok(whole.then_some(Frame {
            kind,
            generation,
            sequence,
            body: bytes,
        }))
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
    /// The spare region's header may be something other than zero, which
    /// compaction does not allow.
    spare_marked: bool,
    /// It may also be valid, which no change allows, unless it is the damaged
    /// region that a recovery left: that one is found damaged again.
    spare_rival: bool,
    /// A failed change may be readable at `next`.
    tail_marked: bool,
    /// Nothing on the disk says yet that the last change is durable.
    unmarked: bool,
    /// The second copy of the last frame, if it could not be written.
    owed: Option<Vec<u8>>,
    /// Recovered from damage, but the disk does not have the result yet.
    unsaved: bool,
    bad_disk_header: bool,
}

impl<D: Disk> Journal<D> {
    /// Work that grows with the disk or its contents pauses after each slice.
    pub async fn open(mut disk: D, state: &mut State) -> Result<Self, OpenError> {
        let sectors = disk.sectors();
        if sectors < MIN_SECTORS {
            return Err(OpenError::TooSmall);
        }
        let mut first = [0; SECTOR];
        disk.read(0, &mut first)?;
        let version = u32_at(&first, 8);
        // Version 0 was never used, but is what a torn version 1 header can show.
        if first[..8] == *DISK_MAGIC && !matches!(version, 0 | VERSION) {
            return Err(OpenError::Unsupported);
        }
        let mut region = u32_at(&first, 12);
        let known = first[..20] == disk_header(region)[..20]
            && (MIN_REGION..=MAX_REGION).contains(&region)
            && 2 * (region as u64) < sectors;
        if !known {
            region = default_region(sectors);
        }
        let mut headers = [[0; SECTOR]; 2];
        for (at, header) in headers.iter_mut().enumerate() {
            disk.read(1 + at as u64 * region as u64, header)?;
        }
        let found = [0, 1].map(|at: usize| read_region_header(&headers[at]));
        // `None` sorts below every generation.
        let active = (found[1] > found[0]) as usize;
        let current = found[active];
        let mut window = Window::default();
        if !known || current.is_none() {
            if is_blank(&mut disk, sectors, &mut window).await? {
                return Self::format(disk);
            }
            // A bad disk header is only believed to have been ours if nothing in
            // it says otherwise and a region is.
            let ours = known || current.is_some() && (version == VERSION || first == [0; SECTOR]);
            if !ours {
                return Err(OpenError::Corrupt);
            }
        }
        let (generation, frames) = current.unwrap_or((0, 0));
        let mut journal = Self {
            disk,
            region,
            limits: Limits::new(region),
            active: active as u64,
            generation,
            sequence: 0,
            next: 0,
            spare_marked: headers[1 - active].iter().any(|b| *b != 0),
            spare_rival: false,
            tail_marked: false,
            unmarked: false,
            owed: None,
            unsaved: false,
            bad_disk_header: !known,
        };
        journal.next = journal.start(journal.active) + 1;
        // If only this service was restarted, what is read may not be durable yet.
        // A power cut could then remove it from under later changes, which would
        // look like damage.
        journal.disk.flush()?;
        let read = current.is_some() && journal.load(frames, state, &mut window).await?;
        if known && read {
            let spare = found[1 - active];
            journal.spare_rival = spare.is_some_and(|(g, _)| g != state.recovery.damaged);
        } else {
            *state = State::default();
            let damaged = (!read).then_some(current.map(|h| h.0));
            journal.salvage(found, damaged, state, &mut window).await?;
            // The compaction below is one piece.
            window.pace.rest().await;
            // If this fails, reading works and every change tries again.
            let _ = journal.save_recovery(state);
        }
        Ok(journal)
    }

    /// Replays the region in use. False if any of it is damaged.
    async fn load(
        &mut self,
        frames: u32,
        state: &mut State,
        window: &mut Window,
    ) -> Result<bool, OpenError> {
        let end = self.end();
        let generation = self.generation;
        let mut marked = false;
        loop {
            let snapshot = self.sequence < frames;
            let kind = if snapshot { SNAPSHOT } else { CHANGE };
            let sequence = self.sequence;
            let expected = |k, g, s| (k, g, s) == (kind, generation, sequence);
            let frame = window.frame(&mut self.disk, self.next, end, expected);
            let frame = frame.await?;
            let Some(frame) = frame else {
                if snapshot {
                    return Ok(false);
                }
                break;
            };
            let pace = &mut window.pace;
            state.load(&frame.body, self.limits, pace).await?;
            marked = frame.body.is_empty();
            self.next += frame.sectors();
            self.sequence += 1;
        }
        // The next change takes the place of a marker.
        if marked {
            self.next -= frame_sectors(0);
            self.sequence -= 1;
        }
        self.unmarked = !marked && self.sequence > frames;
        // An interrupted write is always the last. If a later change is intact,
        // an acknowledged one before it was damaged.
        for at in self.next..end {
            let next = self.sequence;
            let later = |k, g, s| k == CHANGE && g == generation && s > next;
            let later = window.frame(&mut self.disk, at, end, later);
            if later.await?.is_some() {
                return Ok(false);
            }
        }
        Ok(true)
    }

    /// Rebuilds `state` from every frame of the region in use that has a correct
    /// checksum. `damaged` is the generation that failed to load, if
    /// one did, which is unknown without a header.
    ///
    /// The region in use is the one with the newest change. A newer snapshot
    /// without changes is an unfinished compaction, or adds nothing to the other.
    async fn salvage(
        &mut self,
        headers: [Option<(u64, u32)>; 2],
        damaged: Option<Option<u64>>,
        state: &mut State,
        window: &mut Window,
    ) -> Result<(), OpenError> {
        let mut newest = headers.iter().flatten().map(|h| h.0).max().unwrap_or(0);
        let mut best = (false, 0, 0);
        let mut highest_id = 0;
        for region in 0..2 {
            let mut at = self.start(region) + 1;
            while let Some(frame) = self.next_frame(region, &mut at, window).await? {
                newest = newest.max(frame.generation);
                best = best.max((frame.kind == CHANGE, frame.generation, region));
                let mut r = Reader::new(&frame.body);
                while let Ok(record) = Record::decode(&mut r) {
                    highest_id = highest_id.max(record.highest_id());
                }
            }
        }
        let (_, generation, region) = best;
        // Known unless the header is what was damaged.
        let count = headers[region as usize].filter(|h| h.0 == generation);
        let mut changes = false;
        let limits = self.limits;
        let mut at = self.start(region) + 1;
        while let Some(frame) = self.next_frame(region, &mut at, window).await? {
            // Older changes, and snapshot frames of a compaction that was
            // abandoned before a shorter one took its place.
            let stale = frame.kind == SNAPSHOT
                && (changes || count.is_some_and(|(_, frames)| frame.sequence >= frames));
            if frame.generation != generation || stale {
                continue;
            }
            changes |= frame.kind == CHANGE;
            let pace = &mut window.pace;
            state.salvage(&frame.body, limits, pace).await?;
        }
        state.apply(Record::NextId(highest_id.saturating_add(1)));
        let keep = damaged.is_some_and(|known| known.is_none_or(|g| g == generation));
        state.recovered(if keep { generation } else { 0 });
        self.active = region;
        self.generation = newest;
        self.spare_marked = true;
        self.unsaved = true;
        Ok(())
    }

    /// The first frame of the region from `at` on with a correct checksum. Moves
    /// `at` past it.
    async fn next_frame(
        &mut self,
        region: u64,
        at: &mut u64,
        window: &mut Window,
    ) -> Result<Option<Frame>, OpenError> {
        let end = self.start(region + 1);
        let any = |k, _, _| matches!(k, SNAPSHOT | CHANGE);
        while *at < end {
            let frame = window.frame(&mut self.disk, *at, end, any).await?;
            *at += frame.as_ref().map_or(1, Frame::sectors);
            if frame.is_some() {
                return Ok(frame);
            }
        }
        Ok(None)
    }

    /// Writes what was recovered to the other region.
    fn save_recovery(&mut self, state: &State) -> Result<(), Fault> {
        if self.unsaved {
            self.compact(state)?;
            // The next change removes a valid header, unless the region behind it
            // is known to be damaged.
            self.spare_rival = state.recovery.damaged == 0;
            self.unsaved = false;
        }
        if self.bad_disk_header {
            let header = disk_header(self.region);
            let written = self.disk.write(0, &header);
            let written = written.and_then(|()| self.disk.flush());
            written.map_err(|_| Fault::Storage)?;
            self.bad_disk_header = false;
        }
        Ok(())
    }

    /// Prepares a blank disk, or finishes an interrupted format.
    fn format(mut disk: D) -> Result<Self, OpenError> {
        let region = default_region(disk.sectors());
        let first = [disk_header(region), region_header(1, 0)];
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
            spare_rival: false,
            tail_marked: false,
            unmarked: false,
            owed: None,
            unsaved: false,
            bad_disk_header: false,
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

    /// Makes `body` durable as one unit. `state` is everything before it. With
    /// `twice` it also survives damage to any one sector.
    pub fn append(&mut self, body: &[u8], twice: bool, state: &State) -> Result<(), Fault> {
        if HEADER + body.len() > MAX_FRAME {
            return Err(Fault::Full);
        }
        self.save_recovery(state)?;
        // The last one is for the marker.
        let sectors = frame_sectors(body.len()) * (1 + twice as u64) + frame_sectors(0);
        if self.next + sectors > self.end() {
            self.compact(state)?;
            if self.next + sectors > self.end() {
                return Err(Fault::Full);
            }
        }
        if self.spare_rival {
            self.clear_spare().map_err(|_| Fault::Storage)?;
        }
        if self.write_change(body).is_err() {
            self.settle();
            return Err(Fault::Storage);
        }
        // Whatever follows a frame protects it as a second copy does.
        self.owed = None;
        self.unmarked = !twice;
        // Flushed on its own, so that an interrupted write is still the last one.
        // The change is durable already, so a failure here is not the client's.
        if twice && self.write_change(body).is_err() {
            self.owed = Some(body.into());
        }
        Ok(())
    }

    fn write_change(&mut self, body: &[u8]) -> Result<(), DiskError> {
        let header = frame_header(CHANGE, self.generation, self.sequence, body);
        self.tail_marked = true;
        write_frame(&mut self.disk, self.next, &header, body)?;
        self.disk.flush()?;
        self.tail_marked = false;
        self.next += frame_sectors(body.len());
        self.sequence += 1;
        Ok(())
    }

    /// Finishes what a failing disk prevented. Erases a change that was reported
    /// as failed, so that a restart cannot bring it back, and writes a missing
    /// second copy. Tried again on each request until the disk accepts it.
    pub fn settle(&mut self) {
        if self.tail_marked {
            let erased = self.disk.write(self.next, &[0; SECTOR]);
            self.tail_marked = erased.and_then(|()| self.disk.flush()).is_err();
            // The marker was there.
            self.unmarked = self.owed.is_none() && self.sequence > 0;
        }
        if !self.tail_marked
            && let Some(body) = self.owed.take()
            && self.write_change(&body).is_err()
        {
            self.owed = Some(body);
        }
    }

    /// Marks the last change as durable by an empty change after it, which the
    /// next change overwrites. If the last change is damaged later, the marker
    /// shows that this was not an interrupted write. A marker that is missing or
    /// damaged itself only means that this would go unnoticed.
    pub fn mark(&mut self) {
        self.settle();
        let waiting = self.unmarked && !self.tail_marked && self.owed.is_none() && !self.unsaved;
        if !waiting || self.next >= self.end() {
            return;
        }
        // Everything before it is flushed, so nothing it claims can be untrue.
        let header = frame_header(CHANGE, self.generation, self.sequence, &[]);
        let written = write_frame(&mut self.disk, self.next, &header, &[]);
        self.unmarked = written.and_then(|()| self.disk.flush()).is_err();
    }

    fn clear_spare(&mut self) -> Result<(), DiskError> {
        if self.spare_marked {
            let header = self.start(1 - self.active);
            self.disk.write(header, &[0; SECTOR])?;
            self.disk.flush()?;
            self.spare_marked = false;
        }
        self.spare_rival = false;
        Ok(())
    }

    /// Writes `state` to the spare region and switches to it. Until its header is
    /// durable the old region is untouched and in use.
    fn compact(&mut self, state: &State) -> Result<(), Fault> {
        let storage = |_: DiskError| Fault::Storage;
        self.clear_spare().map_err(storage)?;
        let spare = 1 - self.active;
        let generation = self.generation.checked_add(1).ok_or(Fault::Full)?;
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
        self.spare_rival = true;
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
        self.unmarked = false;
        self.owed = None;
        Ok(())
    }
}

fn default_region(sectors: u64) -> u32 {
    ((sectors - 1) / 2).min(MAX_REGION as u64) as u32
}

/// Whether every byte is zero or what formatting would have put there. Any other
/// means that the disk holds something. Looks at every sector, also those that this
/// version does not use: they can hold the only trace of somebody's data.
async fn is_blank<D: Disk>(
    disk: &mut D,
    sectors: u64,
    window: &mut Window,
) -> Result<bool, OpenError> {
    let first = [disk_header(default_region(sectors)), region_header(1, 0)];
    for at in 0..sectors {
        let sector = window.sector(disk, at, sectors).await?;
        let blank = match first.get(at as usize) {
            Some(new) => sector.iter().zip(new).all(|(b, n)| *b == 0 || b == n),
            None => *sector == [0; SECTOR],
        };
        if !blank {
            return Ok(false);
        }
    }
    Ok(true)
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
    use crate::record::MAX_FIXED;

    /// For every region size: the largest snapshot leaves room for the largest
    /// change, which names every message that fits.
    #[test]
    fn a_change_always_fits_after_compaction() {
        for region in MIN_REGION..=MAX_REGION {
            let limits = Limits::new(region);
            let live = limits.content + limits.calls + MAX_FIXED;
            // Every frame but the last holds more than this, whatever the sizes.
            let least = SNAPSHOT_FRAME - HEADER - MAX_ITEM;
            let full = (live / least * SNAPSHOT_FRAME / SECTOR) as u64;
            let snapshot = full + frame_sectors(live % least);
            let messages = (limits.content / 17).min(crate::MAX_MESSAGES);
            let lists = HEADER + 4 + messages * 4;
            let largest = lists.max(HEADER + 5 + MAX_FIXED).max(HEADER + MAX_ITEM);
            assert!(largest <= MAX_FRAME);
            let twice = 2 * frame_sectors(MAX_FIXED + MAX_ITEM);
            let sectors = frame_sectors(largest - HEADER).max(twice) + frame_sectors(0);
            assert!(1 + snapshot + sectors <= region as u64);
            assert!(limits.calls >= 100);
        }
    }

    /// The standard check value for this CRC.
    #[test]
    fn checksum() {
        assert_eq!(crc(&[b"1234", b"56789"]), 0xCBF4_3926);
    }
}
