use super::*;
use crate::fake::Random;
use std::vec::Vec;

const MIB: u64 = 1 << 20;

fn map(banks: &[(u64, u64)], holes: &[(u64, u64)]) -> Map {
    let mut map = Map::default();
    for &(base, end) in banks {
        map.add_bank(base, end - base).unwrap();
    }
    for &(base, end) in holes {
        map.reserve(base, end - base).unwrap();
    }
    map
}

fn usable(map: &Map) -> Vec<(u64, u64)> {
    map.usable().map(|r| (r.start, r.end)).collect()
}

#[test]
fn holes_may_touch_overlap_and_come_in_any_order() {
    let banks = [
        (0x10_0000, 0x20_0000),
        (0x4000, 0x8000),
        (0x20_0000, 0x21_0000),
    ];
    assert_eq!(
        usable(&map(&banks, &[])),
        [
            (0x4000, 0x8000),
            (0x10_0000, 0x20_0000),
            (0x20_0000, 0x21_0000)
        ]
    );
    let holes = [
        (0x18_0000, 0x19_0000),
        (0x18_8000, 0x1a_0000), // overlaps
        (0x1a_0000, 0x1b_0000), // touches
        (0x0f_0000, 0x10_1000), // begins before the bank
        (0x1f_f000, 0x20_1000), // across two banks
        (0x4000, 0x8000),       // a whole bank
        (0x9000, 0xa000),       // no RAM there
    ];
    let wanted = [
        (0x10_1000, 0x18_0000),
        (0x1b_0000, 0x1f_f000),
        (0x20_1000, 0x21_0000),
    ];
    assert_eq!(usable(&map(&banks, &holes)), wanted);
    let mut back = holes;
    back.reverse();
    assert_eq!(usable(&map(&banks, &back)), wanted);
}

#[test]
fn partial_frames_are_never_used() {
    let banks = [(0x1001, 0x4fff), (0x9001, 0x9fff)];
    assert_eq!(usable(&map(&banks, &[])), [(0x2000, 0x4000)]);
    assert_eq!(
        usable(&map(&[(0, 0x5000)], &[(0x1fff, 0x2001)])),
        [(0, 0x1000), (0x3000, 0x5000)]
    );
}

#[test]
fn every_limit_is_refused_not_ignored() {
    let mut map = Map::default();
    for n in 0..16 {
        map.add_bank(n * MIB, 0x1000).unwrap();
    }
    assert_eq!(
        map.add_bank(1 << 30, 0),
        Ok(()),
        "an empty one needs no room"
    );
    assert_eq!(map.add_bank(1 << 30, MIB), Err(Problem::TooManyBanks));
    for n in 0..64 {
        map.reserve(n * MIB, 1).unwrap();
    }
    assert_eq!(map.reserve(1 << 30, 0), Ok(()));
    assert_eq!(map.reserve(1 << 30, 1), Err(Problem::TooManyReservations));

    let mut map = Map::default();
    assert_eq!(
        map.add_bank(0x1000, u64::MAX),
        Err(Problem::Overflow(0x1000))
    );
    assert_eq!(
        map.add_bank(USER_START, 0x1000),
        Err(Problem::TooHigh(USER_START))
    );
    assert_eq!(map.add_bank(USER_START - 0x1000, 0x1000), Ok(()));
    // The end fits, but not once it is rounded up.
    assert_eq!(
        map.reserve(u64::MAX - 5, 3),
        Err(Problem::Overflow(u64::MAX - 5))
    );
    assert_eq!(map.reserve(1, u64::MAX), Err(Problem::Overflow(1)));
    assert_eq!(map.reserve(USER_START, 1 << 60), Ok(()));
}

#[test]
fn the_kernel_needs_free_ram_and_the_tree_does_not() {
    let banks = [(0x8000_0000, 0x9000_0000)];
    let image = 0x8008_0000..0x8060_0000;
    let after = 0x8100_0000..0x8110_0000;
    let claim =
        |holes: &[(u64, u64)], tree: Range<u64>| map(&banks, holes).claim(image.clone(), tree);
    assert_eq!(claim(&[], after.clone()), Ok(()));
    // A loader may list the tree itself, or put it outside the RAM we know of.
    assert_eq!(claim(&[(0x8100_0000, 0x8110_0000)], after.clone()), Ok(()));
    assert_eq!(claim(&[(0x8000_0000, 0x8008_0000)], after.clone()), Ok(()));
    assert_eq!(claim(&[], 0x100_0000..0x100_1000), Ok(()));
    // Exactly the tree goes, in whole frames.
    let mut exact = map(&banks, &[]);
    exact
        .claim(image.clone(), 0x8100_0010..0x8100_1010)
        .unwrap();
    let wanted = [
        (0x8000_0000, 0x8008_0000),
        (0x8060_0000, 0x8100_0000),
        (0x8100_2000, 0x9000_0000),
    ];
    assert_eq!(usable(&exact), wanted);
    // Neighbours may touch: a region after the kernel, a tree on either side, and
    // the end of its bank.
    assert_eq!(claim(&[(0x8060_0000, 0x8070_0000)], after.clone()), Ok(()));
    assert_eq!(claim(&[], 0x8060_0000..0x8060_1000), Ok(()));
    assert_eq!(claim(&[], 0x8007_f000..0x8008_0000), Ok(()));
    let mut full = map(&[(0x8008_0000, 0x8060_0000)], &[]);
    assert_eq!(full.claim(image.clone(), after.clone()), Ok(()));
    for bad in [
        (0x805f_f000, 0x8070_0000),
        (0x8020_0000, 0x8020_0001),
        (0x8000_0000, 0x8008_0001),
    ] {
        assert_eq!(
            claim(&[bad], after.clone()),
            Err(Problem::Kernel),
            "{bad:x?}"
        );
    }
    for tree in [0x805f_ffff..0x8070_0000, 0x8000_0000..0x8008_0001] {
        assert_eq!(claim(&[], tree), Err(Problem::Kernel));
    }
    let mut outside = map(&[(0x8000_0000, 0x8030_0000)], &[]);
    assert_eq!(
        outside.claim(image.clone(), after.clone()),
        Err(Problem::Kernel)
    );
    // Two banks that adjoin are one piece of memory.
    let mut two = map(
        &[(0x8000_0000, 0x8030_0000), (0x8030_0000, 0x9000_0000)],
        &[],
    );
    assert_eq!(two.claim(image.clone(), after), Ok(()));
    assert_eq!(two.next(0x8008_0000).unwrap().start, image.end);
    let free: Vec<_> = two.usable().filter(|r| r.contains(&0x8100_0000)).collect();
    assert!(free.is_empty());
}

#[test]
fn the_allocator_starts_in_the_first_stretch_with_room() {
    // 512 KiB, too small. Then 256 MiB, and a second bank far above.
    let banks = [(0x8000_0000, 0x9000_0000), (0x1_0000_0000, 0x1_8000_0000)];
    let start = map(&banks, &[(0x8008_0000, 0x8070_0000)]).start().unwrap();
    assert_eq!(start.base, 0x8000_0000);
    assert_eq!(start.frames as u64, 0x1_0000_0000 / FRAME);
    assert_eq!(start.bitmap, 0x8070_0000..0x8072_0000);
    assert_eq!(start.tables, 0x8072_0000..0x8092_0000);
    assert_eq!(Map::default().start(), Err(Problem::TooLittle));
    // Exactly the bitmap and tables, with nothing left for programs.
    let exact = 0x1000 + TABLES;
    assert_eq!(map(&[(0, exact)], &[]).start(), Err(Problem::TooLittle));
    assert!(map(&[(0, exact + FRAME)], &[]).start().is_ok());
}

/// Compared with asking for each frame alone.
#[test]
fn random_maps_agree_with_a_simple_model() {
    let mut rng = Random(5);
    for _ in 0..3_000 {
        let mut pick = |n: u64| -> Vec<(u64, u64)> {
            (0..rng.below(n))
                .map(|_| {
                    let base = rng.below(200 * 64) * 64;
                    (base, base + rng.below(60 * 64) * 64)
                })
                .collect()
        };
        let (banks, holes) = (pick(6), pick(10));
        let map = map(&banks, &holes);
        let mut model = Vec::new();
        for n in 0..300 {
            let frame = n * FRAME..(n + 1) * FRAME;
            let ram = banks.iter().any(|b| b.0 <= frame.start && frame.end <= b.1);
            let hole = holes
                .iter()
                .any(|h| h.0 < frame.end && frame.start < h.1 && h.0 < h.1);
            if ram && !hole {
                model.push(frame.start);
            }
        }
        let mut found: Vec<u64> = map
            .usable()
            .flat_map(|r| r.step_by(FRAME as usize))
            .collect();
        found.dedup();
        // Overlapping banks are one bank to us, but the model has whole frames
        // only within one, so it may miss none and we may not add any.
        assert_eq!(found, model, "{banks:x?} {holes:x?}");
    }
}
