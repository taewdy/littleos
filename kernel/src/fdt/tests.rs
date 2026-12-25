use super::*;
use crate::fake::Random;
use std::vec::Vec;

/// Builds blobs independently of the parser.
#[derive(Default)]
struct Blob {
    structure: Vec<u8>,
    strings: Vec<u8>,
}

impl Blob {
    fn word(&mut self, v: u32) -> &mut Self {
        self.structure.extend(v.to_be_bytes());
        self
    }
    fn pad(&mut self) {
        while !self.structure.len().is_multiple_of(4) {
            self.structure.push(0);
        }
    }
    fn begin(&mut self, name: &str) -> &mut Self {
        self.word(1);
        self.structure.extend(name.bytes());
        self.structure.push(0);
        self.pad();
        self
    }
    fn end(&mut self) -> &mut Self {
        self.word(2)
    }
    fn prop(&mut self, name: &str, value: &[u8]) -> &mut Self {
        let at = self.strings.len() as u32;
        self.strings.extend(name.bytes());
        self.strings.push(0);
        self.word(3).word(value.len() as u32).word(at);
        self.structure.extend(value);
        self.pad();
        self
    }
    fn cells(&mut self, address: u32, size: u32) -> &mut Self {
        self.prop("#address-cells", &address.to_be_bytes())
            .prop("#size-cells", &size.to_be_bytes())
    }
    fn finish(&mut self) -> Vec<u8> {
        self.word(9);
        let (s, t) = (self.structure.len() as u32, self.strings.len() as u32);
        let header = [0xd00d_feed, 56 + s + t, 56, 56 + s, 40, 17, 16, 0, t, s];
        let mut out: Vec<u8> = header.iter().flat_map(|w: &u32| w.to_be_bytes()).collect();
        out.extend([0; 16]);
        out.extend(&self.structure);
        out.extend(&self.strings);
        out
    }
}

fn wide(values: &[u64]) -> Vec<u8> {
    values.iter().flat_map(|v| v.to_be_bytes()).collect()
}

const BASE: u64 = 0x4000_0000;

fn simple(size: u64) -> Vec<u8> {
    let mut b = Blob::default();
    b.begin("").cells(2, 2);
    b.begin("chosen").prop("reg", &wide(&[BASE, 4096])).end();
    b.begin("memory@40000000")
        .prop("reg", &wide(&[BASE, size]))
        .prop("device_type", b"memory\0")
        .end();
    b.end().finish()
}

#[test]
fn finds_the_bank_for_many_sizes() {
    for mib in [128u64, 256, 512, 1024, 3000, 8192, 200_000] {
        let blob = simple(mib << 20);
        assert_eq!(total_size(&blob), Some(blob.len()));
        let bank = Bank {
            base: BASE,
            size: mib << 20,
        };
        assert_eq!(bank_containing(&blob, BASE), Some(bank));
        assert_eq!(bank_containing(&blob, BASE + (mib << 20) - 1), Some(bank));
        assert_eq!(bank_containing(&blob, BASE + (mib << 20)), None);
        assert_eq!(bank_containing(&blob, BASE - 1), None);
    }
}

#[test]
fn narrow_cells_and_later_entries() {
    let mut b = Blob::default();
    b.begin("").cells(1, 1);
    let reg: Vec<u8> = [0u32, 0x1000, 0x4000_0000, 0x800_0000]
        .iter()
        .flat_map(|w| w.to_be_bytes())
        .collect();
    b.begin("memory")
        .prop("device_type", b"memory\0")
        .prop("reg", &reg)
        .end();
    let blob = b.end().finish();
    let bank = Bank {
        base: BASE,
        size: 0x800_0000,
    };
    assert_eq!(bank_containing(&blob, BASE + 5), Some(bank));
}

#[test]
fn only_top_level_memory_nodes_count() {
    let mut b = Blob::default();
    b.begin("").cells(2, 2);
    b.begin("soc");
    b.begin("memory@40000000")
        .prop("device_type", b"memory\0")
        .prop("reg", &wide(&[BASE, 1 << 30]))
        .end();
    b.end();
    b.begin("other")
        .prop("device_type", b"memoryX\0")
        .prop("reg", &wide(&[BASE, 1 << 30]))
        .end();
    assert_eq!(bank_containing(&b.end().finish(), BASE), None);
}

#[test]
fn overflowing_bank_is_refused() {
    let mut b = Blob::default();
    b.begin("").cells(2, 2);
    b.begin("memory")
        .prop("device_type", b"memory\0")
        .prop("reg", &wide(&[BASE, u64::MAX]))
        .end();
    assert_eq!(bank_containing(&b.end().finish(), BASE), None);
}

#[test]
fn header_size_is_bounded() {
    let mut blob = simple(1 << 27);
    assert_eq!(total_size(&blob[..7]), None);
    blob[4..8].copy_from_slice(&(MAX_SIZE as u32 + 1).to_be_bytes());
    assert_eq!(total_size(&blob), None);
    blob[4..8].copy_from_slice(&39u32.to_be_bytes());
    assert_eq!(total_size(&blob), None);
    blob[0] = 0;
    assert_eq!(total_size(&blob), None);
}

/// Every truncation, every single-byte change to three values, and random
/// noise: no panic, and any answer still contains the address asked about.
#[test]
fn hostile_blobs_never_panic() {
    let good = simple(1 << 27);
    let sane = |blob: &[u8]| {
        total_size(blob);
        if let Some(b) = bank_containing(blob, BASE) {
            assert!(b.base <= BASE && BASE - b.base < b.size);
            assert!(b.base.checked_add(b.size).is_some());
        }
    };
    for n in 0..good.len() {
        sane(&good[..n]);
        for v in [0, 0x7f, 0xff] {
            let mut bad = good.clone();
            bad[n] = v;
            sane(&bad);
        }
    }
    let mut rng = Random(11);
    for _ in 0..50_000 {
        let mut bad = good.clone();
        for _ in 0..1 + rng.below(6) {
            let at = rng.below(bad.len() as u64) as usize;
            bad[at] = rng.next() as u8;
        }
        sane(&bad);
    }
}
