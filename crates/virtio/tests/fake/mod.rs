//! Device side of virtio-mmio, written from the virtio 1.4 specification.
//! Tests decide when and how the device answers, including wrongly.
#![allow(dead_code, unused_imports)]

use littleos_virtio::{Barrier, Dma, Mmio, OutOfBounds, Wait};
use std::cell::RefCell;
use std::collections::{BTreeMap, HashMap};
use std::rc::Rc;
// The kernel's `no_std` tests include this file too.
use std::{panic, vec, vec::Vec};

pub const DMA_BASE: u64 = 0x1_4000_0000;
pub const VERSION_1: u64 = 1 << 32;

#[derive(Default, Clone, Debug)]
pub struct Ring {
    pub max: u32,
    pub size: u32,
    pub ready: bool,
    pub desc: u64,
    pub avail: u64,
    pub used: u64,
    pub taken: u16,
    pub given: u16,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Chain {
    pub head: u16,
    /// Bytes of the device-readable part.
    pub out: Vec<u8>,
    /// Device-writable segments: address, length.
    pub space: Vec<(u64, u32)>,
}

impl Chain {
    pub fn capacity(&self) -> u32 {
        self.space.iter().map(|s| s.1).sum()
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Order {
    Dirty,
    Released,
}

pub struct World {
    pub memory: Vec<u8>,
    pub device_id: u32,
    pub magic: u32,
    pub version: u32,
    pub features: u64,
    pub accepted: u64,
    pub refuse_features: bool,
    pub status: u32,
    pub status_history: Vec<u32>,
    pub reset_stuck: bool,
    /// Acknowledging an interrupt has no effect.
    pub line_stuck: bool,
    pub resets: u32,
    pub interrupt: u32,
    pub generation: u32,
    /// When set, capacity changes under the reader this many times.
    pub unstable_config: u32,
    pub config: Vec<u8>,
    pub input_config: HashMap<(u8, u8), Vec<u8>>,
    pub rings: BTreeMap<u32, Ring>,
    pub notified: Vec<u32>,
    /// Requests taken from each queue over the whole test.
    pub total: HashMap<u32, u64>,
    selected: u32,
    device_select: u32,
    driver_select: u32,
    /// Ranges a popped chain may touch, by (queue, head).
    owned: HashMap<(u32, u16), Vec<(u64, u32)>>,
    order: Order,
    unflushed: bool,
}

#[derive(Clone)]
pub struct Fake(pub Rc<RefCell<World>>);

impl Fake {
    pub fn new(device_id: u32, features: u64, dma: usize, queues: &[(u32, u32)]) -> Fake {
        Fake(Rc::new(RefCell::new(World {
            // Junk, so that a driver relying on zeroed memory is caught.
            memory: vec![0xa5; dma],
            device_id,
            magic: 0x7472_6976,
            version: 2,
            features: features | VERSION_1,
            accepted: 0,
            refuse_features: false,
            status: 0,
            status_history: vec![],
            reset_stuck: false,
            line_stuck: false,
            resets: 0,
            interrupt: 0,
            generation: 0,
            unstable_config: 0,
            config: vec![0; 256],
            input_config: HashMap::new(),
            rings: queues
                .iter()
                .map(|&(index, max)| {
                    (
                        index,
                        Ring {
                            max,
                            ..Ring::default()
                        },
                    )
                })
                .collect(),
            notified: vec![],
            total: HashMap::new(),
            selected: 0,
            device_select: 0,
            driver_select: 0,
            owned: HashMap::new(),
            order: Order::Dirty,
            unflushed: false,
        })))
    }

    pub fn with<T>(&self, f: impl FnOnce(&mut World) -> T) -> T {
        f(&mut self.0.borrow_mut())
    }

    /// Takes the next request, checking the driver's half of the protocol.
    pub fn take(&self, queue: u32) -> Option<Chain> {
        self.with(|w| w.take(queue))
    }

    pub fn finish(&self, queue: u32, chain: &Chain, data: &[u8]) {
        self.with(|w| {
            w.fill(chain, data);
            w.push(queue, chain.head as u32, data.len() as u32);
        })
    }

    pub fn push_raw(&self, queue: u32, id: u32, len: u32) {
        self.with(|w| w.push(queue, id, len));
    }

    pub fn config_change(&self) {
        self.with(|w| w.interrupt |= 2);
    }

    pub fn owned(&self) -> usize {
        self.with(|w| w.owned.len())
    }
}

impl World {
    fn at(&self, address: u64, len: usize) -> usize {
        let offset = address.checked_sub(DMA_BASE).expect("address below DMA") as usize;
        assert!(offset + len <= self.memory.len(), "address beyond DMA");
        offset
    }
    fn u16_at(&self, address: u64) -> u16 {
        let o = self.at(address, 2);
        u16::from_le_bytes(self.memory[o..o + 2].try_into().unwrap())
    }
    fn u32_at(&self, address: u64) -> u32 {
        let o = self.at(address, 4);
        u32::from_le_bytes(self.memory[o..o + 4].try_into().unwrap())
    }
    fn u64_at(&self, address: u64) -> u64 {
        self.u32_at(address) as u64 | (self.u32_at(address + 4) as u64) << 32
    }

    fn take(&mut self, queue: u32) -> Option<Chain> {
        let ring = self.rings[&queue].clone();
        if !ring.ready || self.status & 4 == 0 {
            return None;
        }
        let published = self.u16_at(ring.avail + 2);
        let waiting = published.wrapping_sub(ring.taken);
        assert!(waiting as u32 <= ring.size, "available ring overrun");
        assert_eq!(self.u16_at(ring.avail), 0, "interrupts must stay enabled");
        if waiting == 0 {
            return None;
        }
        let entry = ring.avail + 4 + 2 * (ring.taken as u64 % ring.size as u64);
        let head = self.u16_at(entry);
        self.rings.get_mut(&queue).unwrap().taken = ring.taken.wrapping_add(1);
        assert!(
            !self.owned.contains_key(&(queue, head)),
            "request {head} offered twice"
        );

        *self.total.entry(queue).or_default() += 1;
        let mut chain = Chain {
            head,
            out: vec![],
            space: vec![],
        };
        let mut ranges = vec![];
        let mut index = head;
        for hop in 0.. {
            assert!(hop < ring.size, "descriptor loop");
            assert!((index as u32) < ring.size, "descriptor index");
            let d = ring.desc + 16 * index as u64;
            let (address, len) = (self.u64_at(d), self.u32_at(d + 8));
            let (flags, next) = (self.u16_at(d + 12), self.u16_at(d + 14));
            assert!(len > 0 && flags & !3 == 0);
            let offset = self.at(address, len as usize);
            ranges.push((address, len));
            ranges.push((d, 16));
            if flags & 2 != 0 {
                chain.space.push((address, len));
            } else {
                assert!(chain.space.is_empty(), "readable after writable");
                chain
                    .out
                    .extend(&self.memory[offset..offset + len as usize]);
            }
            if flags & 1 == 0 {
                break;
            }
            index = next;
        }
        for (address, len) in &ranges {
            for (other, size) in self.owned.values().flatten() {
                assert!(
                    address + *len as u64 <= *other || other + *size as u64 <= *address,
                    "memory shared by two requests"
                );
            }
        }
        self.owned.insert((queue, head), ranges);
        Some(chain)
    }

    pub fn fill(&mut self, chain: &Chain, mut data: &[u8]) {
        for &(address, len) in &chain.space {
            let n = data.len().min(len as usize);
            let offset = self.at(address, n);
            self.memory[offset..offset + n].copy_from_slice(&data[..n]);
            data = &data[n..];
        }
        assert!(data.is_empty(), "test wrote past the buffer");
    }

    pub fn push(&mut self, queue: u32, id: u32, len: u32) {
        let ring = self.rings[&queue].clone();
        let entry = ring.used + 4 + 8 * (ring.given as u64 % ring.size as u64);
        let o = self.at(entry, 8);
        self.memory[o..o + 4].copy_from_slice(&id.to_le_bytes());
        self.memory[o + 4..o + 8].copy_from_slice(&len.to_le_bytes());
        self.set_used_index(queue, ring.given.wrapping_add(1));
        self.owned.remove(&(queue, id as u16));
    }

    pub fn set_used_index(&mut self, queue: u32, index: u16) {
        let ring = self.rings.get_mut(&queue).unwrap();
        ring.given = index;
        let o = (ring.used + 2 - DMA_BASE) as usize;
        self.memory[o..o + 2].copy_from_slice(&index.to_le_bytes());
        self.interrupt |= 1;
    }

    fn reset(&mut self) {
        self.resets += 1;
        self.status = 0;
        self.interrupt = 0;
        self.accepted = 0;
        self.owned.clear();
        self.notified.clear();
        for ring in self.rings.values_mut() {
            *ring = Ring {
                max: ring.max,
                ..Ring::default()
            };
        }
    }

    fn written(&mut self, offset: usize, len: usize) {
        let (from, to) = (DMA_BASE + offset as u64, DMA_BASE + (offset + len) as u64);
        for (address, size) in self.owned.values().flatten() {
            assert!(
                to <= *address || address + *size as u64 <= from,
                "driver wrote memory the device owns"
            );
        }
        let index_write = self
            .rings
            .values()
            .any(|r| r.ready && r.avail + 2 == from && len == 2);
        if index_write {
            assert!(
                self.order == Order::Released,
                "available index published without a release barrier"
            );
            self.unflushed = true;
        } else {
            self.order = Order::Dirty;
        }
    }
}

pub struct FakeMmio(pub Fake);
pub struct FakeDma {
    pub fake: Fake,
    pub base: u64,
}
pub struct FakeBarrier(pub Fake);

impl Fake {
    pub fn mmio(&self) -> FakeMmio {
        FakeMmio(self.clone())
    }
    pub fn dma(&self) -> FakeDma {
        FakeDma {
            fake: self.clone(),
            base: DMA_BASE,
        }
    }
    pub fn barrier(&self) -> FakeBarrier {
        FakeBarrier(self.clone())
    }
}

impl Mmio for FakeMmio {
    fn read32(&self, offset: usize) -> u32 {
        if offset >= 0x100 {
            assert_eq!(offset % 4, 0);
            return self.read16(offset) as u32 | (self.read16(offset + 2) as u32) << 16;
        }
        self.0.with(|w| match offset {
            0x000 => w.magic,
            0x004 => w.version,
            0x008 => w.device_id,
            0x010 => (w.features >> (32 * w.device_select)) as u32,
            0x034 => w.rings.get(&w.selected).map_or(0, |r| r.max),
            0x044 => w.rings.get(&w.selected).is_some_and(|r| r.ready) as u32,
            0x060 => w.interrupt,
            0x070 => w.status,
            0x0fc => {
                if w.unstable_config > 0 {
                    w.unstable_config -= 1;
                    w.generation += 1;
                }
                w.generation
            }
            _ => panic!("read of register {offset:#x}"),
        })
    }

    fn write32(&mut self, offset: usize, value: u32) {
        self.0.with(|w| {
            let selected = w.selected;
            let running = w.status & 4 != 0;
            let mut ring = |f: &dyn Fn(&mut Ring)| {
                let r = w.rings.get_mut(&selected).expect("no such queue");
                assert!(!r.ready && !running, "live queue reconfigured");
                f(r);
            };
            let low = |v: &mut u64| *v = *v & !0xffff_ffff | value as u64;
            let high = |v: &mut u64| *v = *v & 0xffff_ffff | (value as u64) << 32;
            match offset {
                0x014 => w.device_select = value,
                0x020 => {
                    assert_eq!(w.status & 8, 0, "features written too late");
                    let shift = 32 * w.driver_select;
                    w.accepted = w.accepted & !(0xffff_ffff << shift) | (value as u64) << shift;
                }
                0x024 => w.driver_select = value,
                0x030 => w.selected = value,
                0x038 => ring(&|r| {
                    assert!(value.is_power_of_two() && value <= r.max);
                    r.size = value;
                }),
                0x044 => ring(&|r| {
                    assert!(value == 1 && r.size > 0);
                    assert!(r.desc % 16 == 0 && r.avail % 2 == 0 && r.used % 4 == 0);
                    r.ready = true;
                }),
                0x050 => {
                    assert!(running, "notified before DRIVER_OK");
                    assert!(!w.unflushed, "notified without a full barrier");
                    w.notified.push(value);
                }
                0x064 => {
                    assert_eq!(value & !w.interrupt, 0, "acknowledged what was not raised");
                    if !w.line_stuck {
                        w.interrupt &= !value;
                    }
                }
                0x070 => {
                    w.status_history.push(value);
                    if value == 0 {
                        if !w.reset_stuck {
                            w.reset();
                        }
                    } else {
                        assert_eq!(value & w.status, w.status, "status bit cleared");
                        assert_eq!(w.accepted & !w.features, 0);
                        w.status = value;
                        if value & 8 != 0 && w.refuse_features {
                            w.status &= !8;
                        }
                    }
                }
                0x080 => ring(&|r| low(&mut r.desc)),
                0x084 => ring(&|r| high(&mut r.desc)),
                0x090 => ring(&|r| low(&mut r.avail)),
                0x094 => ring(&|r| high(&mut r.avail)),
                0x0a0 => ring(&|r| low(&mut r.used)),
                0x0a4 => ring(&|r| high(&mut r.used)),
                o if o >= 0x100 => {
                    let o = o - 0x100;
                    w.config[o..o + 4].copy_from_slice(&value.to_le_bytes());
                }
                _ => panic!("write of register {offset:#x}"),
            }
        })
    }

    fn read16(&self, offset: usize) -> u16 {
        assert!(offset >= 0x100 && offset.is_multiple_of(2));
        u16::from_le_bytes([self.read8(offset), self.read8(offset + 1)])
    }

    fn read8(&self, offset: usize) -> u8 {
        let o = offset.checked_sub(0x100).expect("narrow control access");
        self.0.with(|w| {
            if w.device_id != 18 {
                return w.config[o];
            }
            let found = w.input_config.get(&(w.config[0], w.config[1]));
            match o {
                2 => found.map_or(0, |b| b.len() as u8),
                8.. => found.and_then(|b| b.get(o - 8)).copied().unwrap_or(0),
                _ => w.config[o],
            }
        })
    }

    fn write8(&mut self, offset: usize, value: u8) {
        let o = offset.checked_sub(0x100).expect("narrow control access");
        self.0.with(|w| {
            assert!(w.device_id == 18 && o < 2, "read-only config field");
            w.config[o] = value;
            w.interrupt |= 2; // QEMU does this too.
        })
    }
}

impl Dma for FakeDma {
    fn physical_address(&self) -> u64 {
        self.base
    }
    fn size(&self) -> usize {
        self.fake.with(|w| w.memory.len())
    }
    fn read(&self, offset: usize, bytes: &mut [u8]) -> Result<(), OutOfBounds> {
        self.fake.with(|w| {
            let end = offset.checked_add(bytes.len()).ok_or(OutOfBounds)?;
            bytes.copy_from_slice(w.memory.get(offset..end).ok_or(OutOfBounds)?);
            Ok(())
        })
    }
    fn write(&mut self, offset: usize, bytes: &[u8]) -> Result<(), OutOfBounds> {
        self.fake.with(|w| {
            let end = offset.checked_add(bytes.len()).ok_or(OutOfBounds)?;
            w.memory
                .get_mut(offset..end)
                .ok_or(OutOfBounds)?
                .copy_from_slice(bytes);
            w.written(offset, bytes.len());
            Ok(())
        })
    }
    fn read16(&self, offset: usize) -> Result<u16, OutOfBounds> {
        assert_eq!(offset % 2, 0);
        let mut b = [0; 2];
        self.read(offset, &mut b)?;
        Ok(u16::from_le_bytes(b))
    }
    fn write16(&mut self, offset: usize, value: u16) -> Result<(), OutOfBounds> {
        assert_eq!(offset % 2, 0);
        self.write(offset, &value.to_le_bytes())
    }
}

impl Barrier for FakeBarrier {
    fn release(&self) {
        self.0.with(|w| w.order = Order::Released);
    }
    fn acquire(&self) {}
    fn full(&self) {
        self.0.with(|w| {
            w.order = Order::Released;
            w.unflushed = false;
        });
    }
}

/// Runs the device model each time the driver waits, up to `limit` times.
pub struct Pump<F: FnMut()> {
    pub limit: u32,
    pub step: F,
}

impl<F: FnMut()> Wait for Pump<F> {
    fn wait(&mut self) -> bool {
        if self.limit == 0 {
            return false;
        }
        self.limit -= 1;
        (self.step)();
        true
    }
}

/// xorshift64*, so that generated cases are reproducible.
pub struct Random(pub u64);

impl Random {
    pub fn next(&mut self) -> u64 {
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        self.0.wrapping_mul(0x2545_f491_4f6c_dd1d)
    }
    pub fn below(&mut self, limit: u64) -> u64 {
        self.next() % limit
    }
}
