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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Bank {
    base: u64,
    size: u64,
}

fn bank_containing(blob: &[u8], address: u64) -> Option<Bank> {
    let tree = read(blob).ok()?;
    let bank = tree.memory.banks().find(|bank| bank.contains(&address))?;
    Some(Bank {
        base: bank.start,
        size: bank.end - bank.start,
    })
}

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

/// What the tests of the memory map need of a tree.
fn usable(tree: &Tree) -> Vec<(u64, u64)> {
    tree.memory.usable().map(|r| (r.start, r.end)).collect()
}

fn memory(b: &mut Blob, reg: &[u64]) {
    b.begin("memory@0")
        .prop("device_type", b"memory\0")
        .prop("reg", &wide(reg))
        .end();
}

/// A tree of the Pixel's kind: two banks in one node, the size of the first one
/// split from the second, holes with and without `no-map`, the controller one
/// level down and the picture under `chosen`.
fn phone() -> Vec<u8> {
    let mut b = Blob::default();
    b.begin("").cells(2, 2);
    b.begin("chosen").cells(2, 2).prop("ranges", b"");
    b.begin("framebuffer@9c000000")
        .prop("compatible", b"simple-framebuffer\0")
        .prop("width", &1080u32.to_be_bytes())
        .prop("height", &2220u32.to_be_bytes())
        .prop("stride", &4320u32.to_be_bytes())
        .prop("format", b"a8r8g8b8\0")
        .end()
        .end();
    memory(
        &mut b,
        &[0x8000_0000, 0x4000_0000, 0x1_0000_0000, 0x7000_0000],
    );
    b.begin("reserved-memory").cells(2, 2).prop("ranges", b"");
    b.begin("hyp@85700000")
        .prop("reg", &wide(&[0x8570_0000, 0x60_0000]))
        .prop("no-map", b"")
        .end();
    b.begin("splash")
        .prop("reg", &wide(&[0x9c00_0000, 0x240_0000]))
        .end();
    // Only a wish, without an address.
    b.begin("dump").prop("size", &wide(&[0x240_0000])).end();
    b.end();
    b.begin("soc@0")
        .cells(2, 2)
        .prop("ranges", &wide(&[0, 0, 1 << 36]));
    b.begin("interrupt-controller@17a00000")
        .prop("compatible", b"arm,gic-v3\0")
        .prop(
            "reg",
            &wide(&[0x17a0_0000, 0x1_0000, 0x17a6_0000, 0x10_0000]),
        )
        .end()
        .end();
    b.end().finish()
}

#[test]
fn a_phone_tree_gives_banks_holes_controller_and_picture() {
    let tree = read(&phone()).unwrap();
    let wanted = [
        (0x8000_0000, 0x8570_0000),
        (0x85d0_0000, 0x9c00_0000),
        (0x9e40_0000, 0xc000_0000),
        (0x1_0000_0000, 0x1_7000_0000),
    ];
    assert_eq!(usable(&tree), wanted);
    let controller = Controller {
        version: Version::V3,
        bases: [0x17a0_0000, 0x17a6_0000],
    };
    assert_eq!(tree.controller, Some(controller));
    let picture = Picture {
        width: 1080,
        height: 2220,
        stride: 4320,
        words: true,
    };
    assert_eq!(tree.picture, Some(picture));
}

#[test]
fn only_a_framebuffer_node_describes_the_picture_and_the_first_one_counts() {
    let picture = |others: &[(&[u8], u32)]| {
        let mut b = Blob::default();
        b.begin("").cells(2, 2);
        for (compatible, width) in others {
            b.begin("a")
                .prop("compatible", compatible)
                .prop("width", &width.to_be_bytes())
                .end();
        }
        read(&b.end().finish()).unwrap().picture.map(|p| p.width)
    };
    let (this, other): (&[u8], &[u8]) = (b"simple-framebuffer\0", b"panel\0");
    assert_eq!(picture(&[(other, 1)]), None);
    assert_eq!(picture(&[(other, 1), (this, 2), (other, 3)]), Some(2));
    assert_eq!(picture(&[(this, 2), (this, 3)]), Some(2));
}

#[test]
fn the_way_to_the_firmware_is_a_node_of_the_root() {
    let tree = |inside: bool, status: &[u8]| {
        let mut b = Blob::default();
        b.begin("").cells(2, 2);
        if inside {
            b.begin("soc");
        }
        b.begin("psci")
            .prop("method", b"smc\0")
            .prop("compatible", b"arm,psci-1.0\0")
            .prop("status", status)
            .end();
        if inside {
            b.end();
        }
        read(&b.end().finish()).unwrap().firmware
    };
    assert_eq!(tree(false, b"okay\0"), Some(restart::Conduit::Secure));
    assert_eq!(tree(false, b"disabled\0"), None);
    assert_eq!(tree(true, b"okay\0"), None);
    assert_eq!(read(&phone()).unwrap().firmware, None);
}

#[test]
fn an_older_controller_is_told_apart() {
    let mut b = Blob::default();
    b.begin("").cells(2, 2);
    b.begin("intc@8000000")
        .prop("compatible", b"arm,cortex-a15-gic\0")
        .prop("reg", &wide(&[0x800_0000, 0x1_0000, 0x801_0000, 0x1_0000]));
    b.begin("v2m@8020000")
        .prop("compatible", b"arm,gic-v2m-frame\0")
        .end()
        .end();
    let controller = Controller {
        version: Version::V2,
        bases: [0x800_0000, 0x801_0000],
    };
    assert_eq!(
        read(&b.end().finish()).unwrap().controller,
        Some(controller)
    );
}

#[test]
fn the_list_before_the_tree_is_reserved_too() {
    let mut blob = simple(1 << 27);
    // Put the list at the end of the blob, with two entries.
    let at = blob.len() as u32;
    blob.extend(wide(&[BASE + 0x1000, 1, BASE + 0x10_0000, 0x2000, 0, 0]));
    let size = blob.len() as u32;
    blob[4..8].copy_from_slice(&size.to_be_bytes());
    blob[16..20].copy_from_slice(&at.to_be_bytes());
    let wanted = [
        (BASE, BASE + 0x1000),
        (BASE + 0x2000, BASE + 0x10_0000),
        (BASE + 0x10_2000, BASE + (1 << 27)),
    ];
    assert_eq!(usable(&read(&blob).unwrap()), wanted);
    // Without its end it is damaged.
    let short = blob.len() - 16;
    blob.truncate(short);
    blob[4..8].copy_from_slice(&(short as u32).to_be_bytes());
    assert_eq!(read(&blob).unwrap_err(), Problem::Malformed);
}

/// A tree with one hole in reserved memory described by these properties.
fn hole(cells: (u32, u32), ranges: Option<&[u8]>, reg: &[u8]) -> Result<Tree, Problem> {
    let mut b = Blob::default();
    b.begin("").cells(2, 2);
    b.begin("reserved-memory").cells(cells.0, cells.1);
    if let Some(ranges) = ranges {
        b.prop("ranges", ranges);
    }
    b.begin("a").prop("reg", reg).end().end();
    memory(&mut b, &[BASE, 0x10_0000]);
    read(&b.end().finish())
}

#[test]
fn reserved_memory_has_its_own_number_widths() {
    let narrow: Vec<u8> = [BASE as u32, 0x1000]
        .iter()
        .flat_map(|w| w.to_be_bytes())
        .collect();
    let rest = [(BASE + 0x1000, BASE + 0x10_0000)];
    assert_eq!(usable(&hole((1, 1), Some(b""), &narrow).unwrap()), rest);
    let both = wide(&[BASE, 0x1000]);
    assert_eq!(usable(&hole((2, 2), Some(b""), &both).unwrap()), rest);
    let fail = |cells, ranges, reg| hole(cells, ranges, reg).unwrap_err();
    assert_eq!(fail((3, 2), Some(b""), &both), Problem::Cells);
    assert_eq!(fail((2, 0), Some(b""), &both), Problem::Cells);
    assert_eq!(fail((2, 2), Some(b""), &both[..12]), Problem::Malformed);
    assert_eq!(fail((2, 2), None, &both), Problem::Translated);
    assert_eq!(fail((2, 2), Some(&both), &both), Problem::Translated);
    let far = wide(&[u64::MAX - 5, 0x1000]);
    assert_eq!(
        fail((2, 2), Some(b""), &far),
        Problem::Overflow(u64::MAX - 5)
    );
}

#[test]
fn a_disabled_bank_is_not_ram_but_a_disabled_hole_is_a_hole() {
    let mut b = Blob::default();
    b.begin("").cells(2, 2);
    memory(&mut b, &[BASE, 0x10_0000]);
    b.begin("memory@1")
        .prop("device_type", b"memory\0")
        .prop("reg", &wide(&[BASE + 0x100_0000, 0x10_0000]))
        .prop("status", b"disabled\0")
        .end();
    b.begin("reserved-memory").cells(2, 2).prop("ranges", b"");
    b.begin("a")
        .prop("reg", &wide(&[BASE, 0x1000]))
        .prop("status", b"disabled\0")
        .end()
        .end();
    let tree = read(&b.end().finish()).unwrap();
    assert_eq!(usable(&tree), [(BASE + 0x1000, BASE + 0x10_0000)]);
}

#[test]
fn a_property_after_a_child_or_a_second_root_is_refused() {
    let mut b = Blob::default();
    b.begin("").begin("a").end().cells(2, 2).end();
    assert_eq!(read(&b.finish()).unwrap_err(), Problem::Malformed);
    let mut b = Blob::default();
    b.begin("").end().begin("").end();
    assert_eq!(read(&b.finish()).unwrap_err(), Problem::Malformed);
    let mut b = Blob::default();
    b.begin("");
    assert_eq!(read(&b.finish()).unwrap_err(), Problem::Malformed);
    assert_eq!(
        read(&Blob::default().finish()).unwrap_err(),
        Problem::Malformed
    );
}

#[test]
fn deep_nodes_are_skipped() {
    let mut b = Blob::default();
    b.begin("").cells(2, 2);
    for _ in 0..5000 {
        b.begin("x").prop("reg", b"odd");
    }
    for _ in 0..5000 {
        b.end();
    }
    memory(&mut b, &[BASE, 0x10_0000]);
    assert_eq!(
        usable(&read(&b.end().finish()).unwrap()),
        [(BASE, BASE + 0x10_0000)]
    );
}

/// As `hostile_blobs_never_panic`, for a tree with every part we read. A cut
/// tree is never accepted, and whatever is accepted stays consistent.
#[test]
fn hostile_phone_trees_never_panic() {
    let good = phone();
    let sane = |blob: &[u8]| {
        let Ok(tree) = read(blob) else { return };
        let mut last = 0;
        for range in tree.memory.usable() {
            assert!(range.start >= last && range.start < range.end);
            assert!(
                tree.memory
                    .banks()
                    .any(|b| b.start <= range.start && range.end <= b.end)
            );
            last = range.end;
        }
    };
    for n in 0..good.len() {
        assert!(read(&good[..n]).is_err());
        for v in [0, 1, 0x7f, 0xff] {
            let mut bad = good.clone();
            bad[n] = v;
            sane(&bad);
        }
    }
    let mut rng = Random(12);
    for _ in 0..50_000 {
        let mut bad = good.clone();
        for _ in 0..1 + rng.below(6) {
            let at = rng.below(bad.len() as u64) as usize;
            bad[at] = rng.next() as u8;
        }
        sane(&bad);
    }
}
