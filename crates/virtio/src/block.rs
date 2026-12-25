//! virtio-blk: up to [`SLOTS`] outstanding reads, writes and flushes.
//!
//! Each request lives in a slot with its own bounce buffer in the DMA region.
//! A slot is reused only after the device has returned it and the caller has
//! released its [`Token`].

use crate::queue::{self, Queue, Segment};
use crate::transport::{CONFIG, CONFIG_CHANGED, Core};
use crate::{Barrier, DeviceType, Dma, Error, Mmio, Wait};

pub const SECTOR: usize = 512;
/// Requests that can be outstanding at once.
pub const SLOTS: usize = 4;
/// Largest single request in bytes.
pub const MAX_TRANSFER: usize = 65536;
/// DMA region the kernel supplies, aligned to [`crate::DMA_ALIGN`].
pub const DMA_BYTES: usize = DATA + SLOTS * MAX_TRANSFER;

const RING_SIZE: usize = 16;
const HEADERS: usize = queue::bytes(RING_SIZE);
const HEADER: usize = 16;
const STATUSES: usize = HEADERS + SLOTS * HEADER;
const DATA: usize = 4096;

const FEATURE_SIZE_MAX: u64 = 1 << 1;
const FEATURE_READ_ONLY: u64 = 1 << 5;
const FEATURE_FLUSH: u64 = 1 << 9;

const STATUS_OK: u8 = 0;
/// Not a defined status, so a device that writes nothing is noticed.
const STATUS_UNWRITTEN: u8 = 0xff;

/// Names one request. Release it when finished with it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Token {
    slot: u8,
    generation: u32,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Operation {
    Read = 0,
    Write = 1,
    Flush = 4,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum State {
    Free,
    /// A write being filled in, with this many bytes so far.
    Filling(usize),
    InFlight {
        abandoned: bool,
    },
    Done(Result<(), Error>),
}

#[derive(Clone, Copy)]
struct Slot {
    generation: u32,
    state: State,
    operation: Operation,
    sector: u64,
    len: usize,
}

impl Slot {
    const EMPTY: Slot = Slot {
        generation: 0,
        state: State::Free,
        operation: Operation::Flush,
        sector: 0,
        len: 0,
    };

    fn free(&mut self) {
        self.state = State::Free;
        self.generation = self.generation.wrapping_add(1);
    }
}

pub struct Block<M, D, B> {
    pub(crate) core: Core<M, D, B>,
    queue: Queue<SLOTS>,
    slots: [Slot; SLOTS],
    capacity: u64,
    max_transfer: usize,
    read_only: bool,
    can_flush: bool,
}

impl<M: Mmio, D: Dma, B: Barrier> Block<M, D, B> {
    /// Resets and starts the disk. Does not wait for interrupts.
    pub fn new(mmio: M, dma: D, barrier: B) -> Result<Self, Error> {
        let mut block = Block {
            core: Core::new(mmio, dma, barrier, DeviceType::Block, DMA_BYTES)?,
            queue: Queue::new(0, 0, RING_SIZE as u16, 3),
            slots: [Slot::EMPTY; SLOTS],
            capacity: 0,
            max_transfer: 0,
            read_only: false,
            can_flush: false,
        };
        block.restart()?;
        Ok(block)
    }

    /// Resets the device and starts again. Every earlier token becomes stale;
    /// whether its write reached the disk is unknown.
    pub fn restart(&mut self) -> Result<(), Error> {
        self.core.reset()?;
        self.slots.iter_mut().for_each(Slot::free);
        self.start().inspect_err(|_| self.core.fail())
    }

    fn start(&mut self) -> Result<(), Error> {
        let wanted = FEATURE_SIZE_MAX | FEATURE_READ_ONLY | FEATURE_FLUSH;
        let offered = self.core.negotiate(wanted)?;
        self.read_only = offered & FEATURE_READ_ONLY != 0;
        self.can_flush = offered & FEATURE_FLUSH != 0;
        self.max_transfer = MAX_TRANSFER;
        if offered & FEATURE_SIZE_MAX != 0 {
            let limit = self.core.read_config(|m| m.read32(CONFIG + 8))? as usize;
            self.max_transfer = limit.min(MAX_TRANSFER) / SECTOR * SECTOR;
            if self.max_transfer == 0 {
                return Err(Error::Unsupported);
            }
        }
        self.read_capacity()?;
        self.core.configure(&mut self.queue)?;
        self.core.start();
        Ok(())
    }

    fn read_capacity(&mut self) -> Result<(), Error> {
        self.capacity = self
            .core
            .read_config(|m| u64::from(m.read32(CONFIG)) | u64::from(m.read32(CONFIG + 4)) << 32)?;
        Ok(())
    }

    /// Disk size in sectors, as claimed by the device. It can change when the
    /// host resizes the disk.
    pub fn capacity_sectors(&self) -> u64 {
        self.capacity
    }

    pub fn read_only(&self) -> bool {
        self.read_only
    }

    /// Largest request the device accepts, at most [`MAX_TRANSFER`].
    pub fn max_transfer(&self) -> usize {
        self.max_transfer
    }

    /// False if the device cannot promise that data reaches storage.
    pub fn can_flush(&self) -> bool {
        self.can_flush
    }

    /// Starts reading `len` bytes, a non-zero multiple of [`SECTOR`].
    pub fn submit_read(&mut self, sector: u64, len: usize) -> Result<Token, Error> {
        self.core.ready()?;
        self.check_range(sector, len)?;
        let token = self.allocate(Operation::Read, sector, len)?;
        self.start_request(token)
    }

    /// Reserves a write. Supply all `len` bytes with [`Self::append`], then
    /// start it with [`Self::commit`], or drop it with [`Self::release`].
    pub fn begin_write(&mut self, sector: u64, len: usize) -> Result<Token, Error> {
        self.core.ready()?;
        if self.read_only {
            return Err(Error::ReadOnly);
        }
        self.check_range(sector, len)?;
        self.allocate(Operation::Write, sector, len)
    }

    pub fn append(&mut self, token: Token, bytes: &[u8]) -> Result<(), Error> {
        self.core.ready()?;
        let index = self.find(token)?;
        let slot = &mut self.slots[index];
        let State::Filling(filled) = slot.state else {
            return Err(Error::BadArgument);
        };
        if bytes.len() > slot.len - filled {
            return Err(Error::BadArgument);
        }
        self.core.dma.write(data(index) + filled, bytes)?;
        slot.state = State::Filling(filled + bytes.len());
        Ok(())
    }

    pub fn commit(&mut self, token: Token) -> Result<(), Error> {
        self.core.ready()?;
        let slot = &self.slots[self.find(token)?];
        if slot.state != State::Filling(slot.len) {
            return Err(Error::BadArgument);
        }
        self.start_request(token).map(|_| ())
    }

    /// Makes every write that has already completed durable. Writes still in
    /// flight are not covered.
    pub fn submit_flush(&mut self) -> Result<Token, Error> {
        self.core.ready()?;
        if !self.can_flush {
            return Err(Error::Unsupported);
        }
        let token = self.allocate(Operation::Flush, 0, 0)?;
        self.start_request(token)
    }

    /// Acknowledges the interrupt and collects completions. Returns true if
    /// any request finished. Harmless to call without an interrupt.
    pub fn handle_interrupt(&mut self) -> Result<bool, Error> {
        let bits = self.core.interrupt()?;
        let result = self.collect(bits);
        self.core.guard(result)
    }

    fn collect(&mut self, bits: u32) -> Result<bool, Error> {
        if bits & CONFIG_CHANGED != 0 {
            self.read_capacity()?;
        }
        let mut finished = false;
        // Nothing is submitted here, so this ends after at most SLOTS turns.
        while let Some((index, written)) = self.queue.complete(&mut self.core)? {
            finished = true;
            let slot = &mut self.slots[index];
            let State::InFlight { abandoned } = slot.state else {
                return Err(Error::Failed);
            };
            if abandoned {
                slot.free();
                continue;
            }
            let mut status = [STATUS_UNWRITTEN];
            self.core.dma.read(STATUSES + index, &mut status)?;
            let expected = match slot.operation {
                Operation::Read => slot.len + 1,
                _ => 1,
            };
            slot.state = State::Done(if status[0] != STATUS_OK {
                Err(Error::Device)
            } else if (written as usize) < expected {
                Err(Error::Short)
            } else {
                Ok(())
            });
        }
        Ok(finished)
    }

    /// `None` while the request is still being prepared or in flight.
    pub fn poll(&self, token: Token) -> Option<Result<(), Error>> {
        match self.find(token) {
            Err(error) => Some(Err(error)),
            Ok(index) => match self.slots[index].state {
                State::Done(result) => Some(result),
                _ if self.core.failed() => Some(Err(Error::Failed)),
                _ => None,
            },
        }
    }

    /// Copies from a successful read, starting `offset` bytes into it.
    pub fn copy_out(&self, token: Token, offset: usize, out: &mut [u8]) -> Result<(), Error> {
        let index = self.find(token)?;
        let slot = &self.slots[index];
        let end = offset.checked_add(out.len()).ok_or(Error::BadArgument)?;
        if slot.operation != Operation::Read || slot.state != State::Done(Ok(())) || end > slot.len
        {
            return Err(Error::BadArgument);
        }
        self.core.dma.read(data(index) + offset, out)?;
        Ok(())
    }

    /// Gives a request up. If the device still owns it, the slot stays
    /// reserved until the device returns it; a write may still happen.
    pub fn release(&mut self, token: Token) {
        let Ok(index) = self.find(token) else { return };
        let slot = &mut self.slots[index];
        match slot.state {
            State::InFlight { .. } => slot.state = State::InFlight { abandoned: true },
            _ => slot.free(),
        }
    }

    /// Reads and waits. `out` is limited like [`Self::submit_read`].
    pub fn read_blocking<W: Wait>(
        &mut self,
        sector: u64,
        out: &mut [u8],
        wait: &mut W,
    ) -> Result<(), Error> {
        let token = self.submit_read(sector, out.len())?;
        let result = self
            .finish(token, wait)
            .and_then(|()| self.copy_out(token, 0, out));
        self.release(token);
        result
    }

    /// Writes and waits. Durable only after a later flush. After `TimedOut`
    /// the write may still reach the disk.
    pub fn write_blocking<W: Wait>(
        &mut self,
        sector: u64,
        bytes: &[u8],
        wait: &mut W,
    ) -> Result<(), Error> {
        let token = self.begin_write(sector, bytes.len())?;
        let result = self
            .append(token, bytes)
            .and_then(|()| self.commit(token))
            .and_then(|()| self.finish(token, wait));
        self.release(token);
        result
    }

    pub fn flush_blocking<W: Wait>(&mut self, wait: &mut W) -> Result<(), Error> {
        let token = self.submit_flush()?;
        let result = self.finish(token, wait);
        self.release(token);
        result
    }

    fn finish<W: Wait>(&mut self, token: Token, wait: &mut W) -> Result<(), Error> {
        loop {
            self.handle_interrupt()?;
            if let Some(result) = self.poll(token) {
                return result;
            }
            if !wait.wait() {
                return Err(Error::TimedOut);
            }
        }
    }

    fn check_range(&self, sector: u64, len: usize) -> Result<(), Error> {
        if len == 0 || !len.is_multiple_of(SECTOR) || len > self.max_transfer {
            return Err(Error::BadArgument);
        }
        match sector.checked_add((len / SECTOR) as u64) {
            Some(end) if end <= self.capacity => Ok(()),
            _ => Err(Error::OutOfRange),
        }
    }

    fn allocate(&mut self, operation: Operation, sector: u64, len: usize) -> Result<Token, Error> {
        let index = self
            .slots
            .iter()
            .position(|s| s.state == State::Free)
            .ok_or(Error::Busy)?;
        let slot = &mut self.slots[index];
        slot.state = State::Filling(0);
        slot.operation = operation;
        slot.sector = sector;
        slot.len = len;
        Ok(Token {
            slot: index as u8,
            generation: slot.generation,
        })
    }

    fn find(&self, token: Token) -> Result<usize, Error> {
        let index = usize::from(token.slot);
        match self.slots.get(index) {
            Some(s) if s.generation == token.generation && s.state != State::Free => Ok(index),
            _ => Err(Error::Stale),
        }
    }

    fn start_request(&mut self, token: Token) -> Result<Token, Error> {
        let result = self.publish(usize::from(token.slot));
        self.core.guard(result)?;
        self.core.notify(self.queue.index());
        Ok(token)
    }

    fn publish(&mut self, index: usize) -> Result<(), Error> {
        let slot = &mut self.slots[index];
        let mut header = [0; HEADER];
        header[..4].copy_from_slice(&(slot.operation as u32).to_le_bytes());
        header[8..].copy_from_slice(&slot.sector.to_le_bytes());
        self.core.dma.write(HEADERS + index * HEADER, &header)?;
        self.core.dma.write(STATUSES + index, &[STATUS_UNWRITTEN])?;
        let request = Segment {
            offset: HEADERS + index * HEADER,
            len: HEADER as u32,
            device_writes: false,
        };
        let payload = Segment {
            offset: data(index),
            len: slot.len as u32,
            device_writes: slot.operation == Operation::Read,
        };
        let status = Segment {
            offset: STATUSES + index,
            len: 1,
            device_writes: true,
        };
        slot.state = State::InFlight { abandoned: false };
        if slot.operation == Operation::Flush {
            self.queue.submit(&mut self.core, index, &[request, status])
        } else {
            self.queue
                .submit(&mut self.core, index, &[request, payload, status])
        }
    }
}

const fn data(slot: usize) -> usize {
    DATA + slot * MAX_TRANSFER
}
