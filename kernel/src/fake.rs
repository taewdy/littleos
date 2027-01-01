//! A host stand-in for RAM and devices.

use crate::frames::{FRAME, Frames, words};
use crate::hardware::*;
use littleos_abi::{Error, InputEvent};
use std::collections::{HashMap, VecDeque};
use std::vec::Vec;

pub const RAM: u64 = 0x4000_0000;

/// Seeded generator (xorshift64*), so failures repeat.
pub struct Random(pub u64);
impl Random {
    pub fn next(&mut self) -> u64 {
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        self.0.wrapping_mul(0x2545_f491_4f6c_dd1d)
    }
    pub fn below(&mut self, n: u64) -> u64 {
        self.next() % n
    }
}

pub fn frames(count: usize) -> Frames<'static> {
    let bitmap = std::vec![0; words(count)].leak();
    Frames::new(RAM, count, bitmap)
}

pub struct Machine {
    pub ram: Vec<u8>,
    pub time: u64,
    pub wall: Option<u64>,
    pub root: u64,
    pub asid: u16,
    /// Address space IDs with a root that may have cached translations.
    pub cached: HashMap<u16, u64>,
    pub log: Vec<u8>,
}

impl Machine {
    pub fn new(count: usize) -> Self {
        // Dirty memory shows up anything handed out without zeroing.
        Machine {
            ram: std::vec![0xa5; count * FRAME as usize],
            time: 0,
            wall: Some(1_800_000_000),
            root: 0,
            asid: 0,
            cached: HashMap::new(),
            log: Vec::new(),
        }
    }
    fn index(&self, address: u64) -> usize {
        address.checked_sub(RAM).expect("address below RAM") as usize
    }
}

#[derive(Default)]
pub struct Phone {
    pub display: Option<Display>,
    pub disk: Option<Vec<u8>>,
    pub buffer: Vec<u8>,
    pub started: Vec<Operation>,
    pub events: Events,
    pub in_flight: [Option<Operation>; 2],
    pub abandoned: Vec<Device>,
    pub input: Option<VecDeque<InputEvent>>,
    pub received: Option<VecDeque<u8>>,
    pub sent: Vec<u8>,
}

impl Phone {
    /// Finish the operation in flight and raise its event.
    pub fn complete(&mut self, device: Device, result: Result<(), Error>) {
        let operation = self.in_flight[device as usize].take().expect("idle");
        if let (Ok(()), Some(disk)) = (result, &mut self.disk) {
            match operation {
                Operation::Read { sector, len } => {
                    let at = sector as usize * 512;
                    self.buffer = disk[at..at + len].to_vec();
                }
                Operation::Write { sector, len } => {
                    let at = sector as usize * 512;
                    disk[at..at + len].copy_from_slice(&self.buffer);
                }
                _ => {}
            }
        }
        match device {
            Device::Block => self.events.block = Some(result),
            Device::Display => self.events.display = Some(result),
        }
    }
}

impl Physical for Machine {
    fn read(&self, address: u64, out: &mut [u8]) {
        let at = self.index(address);
        out.copy_from_slice(&self.ram[at..at + out.len()]);
    }
    fn write(&mut self, address: u64, data: &[u8]) {
        let at = self.index(address);
        self.ram[at..at + data.len()].copy_from_slice(data);
    }
    fn copy(&mut self, from: u64, to: u64, len: usize) {
        let (from, to) = (self.index(from), self.index(to));
        self.ram.copy_within(from..from + len, to);
    }
    fn zero_frame(&mut self, address: u64) {
        assert_eq!(address % FRAME, 0);
        let live = self.cached.values().any(|root| *root == address);
        assert!(!live, "tables reused while still cached");
        let at = self.index(address);
        self.ram[at..at + FRAME as usize].fill(0);
    }
    fn sync_code(&mut self, _: u64) {}
}

impl Hardware for Machine {
    fn now(&self) -> u64 {
        self.time
    }
    fn wall_clock(&self) -> Option<u64> {
        self.wall
    }
    fn log(&mut self, text: &[u8]) {
        self.log.extend_from_slice(text);
    }
    fn activate(&mut self, root: u64, asid: u16) {
        // The processor would use what it cached under this ID before.
        let cached = *self.cached.entry(asid).or_insert(root);
        assert_eq!(cached, root, "stale translations for ID {asid}");
        (self.root, self.asid) = (root, asid);
    }
    fn forget(&mut self, asid: u16) {
        assert_ne!(asid, self.asid, "would be cached again at once");
        self.cached.remove(&asid);
    }
}

impl Devices for Phone {
    fn poll(&mut self) -> Events {
        core::mem::take(&mut self.events)
    }
    fn start(
        &mut self,
        operation: Operation,
        fill: &mut dyn FnMut(usize, &mut [u8]),
    ) -> Result<(), Error> {
        let slot = &mut self.in_flight[operation.device() as usize];
        if slot.is_some() {
            return Err(Error::Busy);
        }
        *slot = Some(operation);
        if let Operation::Write { len, .. } = operation {
            self.buffer = std::vec![0; len];
            for (i, chunk) in self.buffer.chunks_mut(100).enumerate() {
                fill(i * 100, chunk);
            }
        }
        self.started.push(operation);
        Ok(())
    }
    fn abandon(&mut self, device: Device) {
        self.abandoned.push(device);
        match device {
            Device::Block => self.disk = None,
            Device::Display => self.display = None,
        }
    }
    fn display(&self) -> Option<Display> {
        self.display
    }
    fn sectors(&self) -> Option<u64> {
        self.disk.as_ref().map(|d| d.len() as u64 / 512)
    }
    fn read_data(&mut self, offset: usize, out: &mut [u8]) -> Result<(), Error> {
        out.copy_from_slice(&self.buffer[offset..offset + out.len()]);
        Ok(())
    }
    fn waiting(&self) -> Events {
        Events {
            input: self.input.is_some(),
            port_changed: self.received.is_some(),
            ..Events::default()
        }
    }
    fn has_input(&self) -> bool {
        self.input.is_some()
    }
    fn input_read(&mut self) -> Result<Option<InputEvent>, Error> {
        Ok(self.input.as_mut().ok_or(Error::Unavailable)?.pop_front())
    }
    fn port_read(&mut self, out: &mut [u8]) -> Result<usize, Error> {
        let queue = self.received.as_mut().ok_or(Error::Unavailable)?;
        let n = out.len().min(queue.len());
        out.iter_mut()
            .zip(queue.drain(..n))
            .for_each(|(o, b)| *o = b);
        Ok(n)
    }
    fn port_write(&mut self, data: &[u8]) -> Result<usize, Error> {
        self.received.as_ref().ok_or(Error::Unavailable)?;
        // Room for 1000 bytes, then the device is full.
        let n = data.len().min(1000 - self.sent.len());
        self.sent.extend_from_slice(&data[..n]);
        Ok(n)
    }
}
