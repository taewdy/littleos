use super::*;
use crate::fake::{Machine, RAM, frames};
use crate::memory::{Map, TABLES};
use std::vec::Vec;

const PAGE: u64 = USER_START + 5 * FRAME;

/// Permission bits written out from Arm ARM DDI 0487 D8.4: AP[2:1] at 7:6,
/// PXN 53, UXN 54.
fn bits(d: u64) -> (u64, bool, bool) {
    (d >> 6 & 3, d >> 53 & 1 == 1, d >> 54 & 1 == 1)
}

#[test]
fn nothing_is_writable_and_executable_and_kernel_pages_exclude_el0() {
    use Access::*;
    use Kind::*;
    for kind in [KernelMemory, Device, User, UserShared] {
        for access in [ReadOnly, ReadWrite, Execute] {
            let d = attributes(kind, access);
            let (ap, pxn, uxn) = bits(d);
            let user = matches!(kind, User | UserShared);
            assert_eq!(ap & 1 == 1, user, "EL0 access {kind:?} {access:?}");
            assert_eq!(ap & 2 == 0, access == ReadWrite, "writable");
            let execute = access == Execute && kind != Device;
            assert_eq!(pxn, !execute || user, "privileged execute");
            assert_eq!(uxn, !execute || !user, "unprivileged execute");
            assert_eq!(d >> 10 & 1, 1, "access flag");
            assert_eq!(d >> 11 & 1 == 1, user, "not global");
            // Attribute index 0 is device memory, 1 is normal memory.
            assert_eq!(d >> 2 & 7, (kind != Device) as u64);
        }
    }
}

fn setup() -> (Machine, Frames<'static>, u64, u64) {
    let mut m = Machine::new(64);
    let mut f = frames(64);
    let kernel = create(&mut m, &mut f).unwrap();
    let block = attributes(Kind::KernelMemory, Access::ReadWrite);
    map_block(&mut m, &mut f, kernel, RAM, RAM, block).unwrap();
    let user = create_user(&mut m, &mut f, kernel).unwrap();
    (m, f, kernel, user)
}

#[test]
fn user_addresses_follow_permissions() {
    let (mut m, mut f, _, root) = setup();
    for (i, access) in [Access::ReadOnly, Access::ReadWrite, Access::Execute]
        .into_iter()
        .enumerate()
    {
        let va = PAGE + i as u64 * FRAME;
        let frame = f.alloc().unwrap();
        map(
            &mut m,
            &mut f,
            root,
            va,
            frame,
            attributes(Kind::User, access),
        )
        .unwrap();
        assert_eq!(user_address(&m, root, va + 9, false), Some(frame + 9));
        let write = (access == Access::ReadWrite).then_some(frame + 4095);
        assert_eq!(user_address(&m, root, va + 4095, true), write);
    }
    for hole in [
        0,
        PAGE - 1,
        PAGE + 3 * FRAME,
        RAM, // kernel block, present in this table
        USER_END - 1,
        USER_END,
        USER_END + PAGE, // would alias if high bits were ignored
        u64::MAX,
    ] {
        assert_eq!(user_address(&m, root, hole, false), None, "{hole:#x}");
    }
}

#[test]
fn buffers_are_checked_end_to_end() {
    let (mut m, mut f, _, root) = setup();
    let rw = attributes(Kind::User, Access::ReadWrite);
    for i in 0..2 {
        let frame = f.alloc().unwrap();
        map(&mut m, &mut f, root, PAGE + i * FRAME, frame, rw).unwrap();
    }
    let ok = |a, n| check(&m, root, a, n, true).is_ok();
    assert!(ok(PAGE, 2 * FRAME) && ok(PAGE + 1, 2 * FRAME - 1));
    assert!(ok(PAGE + 2 * FRAME - 1, 1));
    assert!(!ok(PAGE, 2 * FRAME + 1) && !ok(PAGE - 1, 2));
    assert!(!ok(PAGE, u64::MAX) && !ok(u64::MAX, 2) && !ok(u64::MAX, 1));
    assert!(!ok(PAGE + 5, u64::MAX - PAGE - 4));
    assert!(ok(0, 0) && ok(1, 0));
}

#[test]
fn mapping_twice_must_agree() {
    let (mut m, mut f, _, root) = setup();
    let rw = attributes(Kind::User, Access::ReadWrite);
    map(&mut m, &mut f, root, PAGE, RAM, rw).unwrap();
    map(&mut m, &mut f, root, PAGE, RAM, rw).unwrap();
    assert!(map(&mut m, &mut f, root, PAGE, RAM + FRAME, rw).is_err());
    // A page cannot be placed inside an existing block.
    assert!(map(&mut m, &mut f, root, RAM, RAM, rw).is_err());
}

#[test]
fn destroying_returns_every_owned_frame_and_no_lent_one() {
    let (mut m, mut f, _, root) = setup();
    let before = f.free_count();
    let lent = f.alloc().unwrap();
    for i in 0..3 {
        // Three separate level 2 and level 3 tables.
        let va = USER_START + i * (1 << 30) + i * BLOCK;
        let frame = f.alloc().unwrap();
        let rw = attributes(Kind::User, Access::ReadWrite);
        map(&mut m, &mut f, root, va, frame, rw).unwrap();
        let shared = attributes(Kind::UserShared, Access::ReadWrite);
        map(&mut m, &mut f, root, va + FRAME, lent, shared).unwrap();
    }
    destroy_user(&mut m, &mut f, root);
    // The root came back as well; only the lent frame is still out.
    assert_eq!(f.free_count(), before + 1 - 1);
    f.free(lent);
}

#[test]
fn exhaustion_is_an_error_and_leaks_nothing() {
    for spare in 0..6 {
        let mut m = Machine::new(64);
        let mut f = frames(spare);
        let Some(root) = create(&mut m, &mut f) else {
            assert_eq!(spare, 0);
            continue;
        };
        let rw = attributes(Kind::User, Access::ReadWrite);
        let result = map(&mut m, &mut f, root, PAGE, RAM + 40 * FRAME, rw);
        assert_eq!(result.is_ok(), spare >= 3);
        if result.is_err() {
            assert_eq!(result, Err(Error::NoMemory));
            destroy_user(&mut m, &mut f, root);
            assert_eq!(f.free_count(), spare);
        }
    }
}

#[test]
fn kernel_half_is_shared_and_survives() {
    let (mut m, mut f, kernel, root) = setup();
    let word = |m: &Machine, a: u64| {
        let mut b = [0; 8];
        m.read(a, &mut b);
        u64::from_le_bytes(b)
    };
    // Entry 1 of the root covers the gibibyte holding RAM.
    assert_eq!(word(&m, root + 8), word(&m, kernel + 8));
    assert_ne!(word(&m, root + 8), 0);
    assert!((256..512).all(|i| word(&m, root + i * 8) == 0));
    destroy_user(&mut m, &mut f, root);
    let table = word(&m, kernel + 8) & 0xffff_ffff_f000;
    // The 2 MiB block at the start of RAM: valid, not a table.
    assert_eq!(word(&m, table) & 3, 1);
    assert_eq!(word(&m, table) & 0xffff_ffe0_0000, RAM);
}

/// Everything mapped below a table, lowest first, with its attributes.
fn mapped(m: &Machine, table: u64, level: u32, base: u64, out: &mut Vec<(u64, u64, u64)>) {
    for index in 0..ENTRIES {
        let found = load(m, table + index * 8);
        let size = FRAME << (9 * (3 - level));
        let at = base + index * size;
        match (found & TABLE, level) {
            (0, _) => {}
            (TABLE, 1 | 2) => mapped(m, found & ADDRESS, level + 1, at, out),
            (TABLE, 3) | (VALID, 2) => {
                assert_eq!(found & ADDRESS, at, "identity");
                out.push((at, at + size, found & !ADDRESS & !TABLE));
            }
            _ => panic!("bad descriptor {found:#x}"),
        }
    }
}

/// The regions of the Pixel 3a that both of its device trees agree on, and some
/// ends that lie inside a block. Not one byte of a hole may be mapped.
#[test]
fn holes_are_never_mapped_not_even_inside_a_block() {
    let mut map = Map::default();
    map.add_bank(0x8000_0000, 0x4000_0000).unwrap();
    map.add_bank(0x1_0000_0000, 0x7fff_f000).unwrap();
    for (start, end) in [
        (0x8570_0000, 0x85f0_0000),
        (0x85fc_0000, 0x88f0_0000),
        (0x9c00_0000, 0x9e40_0000),
        (0x9e40_0000, 0x9f80_0000),
        (0xa000_1000, 0xa000_2000),
        (0xa01f_f000, 0xa040_1000),
    ] {
        map.reserve(start, end - start).unwrap();
    }
    let mut m = Machine::new(300);
    let mut f = frames(300);
    let root = create(&mut m, &mut f).unwrap();
    let bits = attributes(Kind::KernelMemory, Access::ReadWrite);
    for range in map.usable() {
        map_range(&mut m, &mut f, root, range, bits).unwrap();
    }
    let mut found = Vec::new();
    mapped(&m, root, 1, 0, &mut found);
    assert!(found.iter().all(|&(_, _, attributes)| attributes == bits));
    // Join neighbours, then compare with what may be used.
    let mut joined: Vec<(u64, u64)> = Vec::new();
    for (start, end, _) in found {
        match joined.last_mut() {
            Some(last) if last.1 == start => last.1 = end,
            _ => joined.push((start, end)),
        }
    }
    let wanted: Vec<_> = map.usable().map(|r| (r.start, r.end)).collect();
    assert_eq!(joined, wanted);
    assert!((300 - f.free_count()) as u64 * FRAME < TABLES);
}

/// The most holes there can be, each with both ends in a block of its own.
#[test]
fn the_reserved_tables_are_enough_for_every_map() {
    let mut map = Map::default();
    for bank in 0..16 {
        // 16 GiB each, as far as addresses go, with odd ends.
        map.add_bank((bank << 34) + FRAME, (1 << 34) - 2 * FRAME)
            .unwrap();
    }
    for hole in 0..64 {
        map.reserve((hole << 32) + 5 * BLOCK + FRAME, BLOCK)
            .unwrap();
    }
    let mut m = Machine::new(600);
    let mut f = frames(600);
    let root = create(&mut m, &mut f).unwrap();
    let bits = attributes(Kind::KernelMemory, Access::ReadWrite);
    for range in map.usable() {
        map_range(&mut m, &mut f, root, range, bits).unwrap();
    }
    // The image and the registers need a few more.
    let used = 600 - f.free_count();
    assert!(used > 400, "{used} is not the worst case");
    assert!(used + 32 <= (TABLES / FRAME) as usize, "{used}");
}

#[test]
fn a_range_of_one_block_is_one_block() {
    let (mut m, mut f, _, _) = setup();
    let root = create(&mut m, &mut f).unwrap();
    let before = f.free_count();
    let bits = attributes(Kind::KernelMemory, Access::ReadWrite);
    map_range(&mut m, &mut f, root, RAM..RAM + BLOCK, bits).unwrap();
    assert_eq!(before - f.free_count(), 1, "the table of blocks alone");
}

#[test]
#[should_panic(expected = "is_multiple_of(FRAME)")]
fn a_page_must_be_aligned() {
    let (mut m, mut f, _, root) = setup();
    let _ = map(&mut m, &mut f, root, PAGE, RAM + 8, 0);
}

#[test]
#[should_panic(expected = "is_multiple_of(BLOCK)")]
fn a_block_must_be_aligned() {
    let (mut m, mut f, _, root) = setup();
    let _ = map_block(&mut m, &mut f, root, RAM + BLOCK, RAM + FRAME, 0);
}

#[test]
fn uncached_memory_is_the_kernels_alone() {
    for access in [Access::ReadOnly, Access::ReadWrite, Access::Execute] {
        let d = attributes(Kind::KernelUncached, access);
        let (ap, pxn, uxn) = bits(d);
        assert_eq!((ap & 1, pxn, uxn), (0, true, true));
        // Attribute 2 of MAIR_EL1 is normal memory, inner and outer uncached.
        assert_eq!(d >> 2 & 7, 2);
        assert_eq!(MEMORY_TYPES >> 16 & 0xff, 0x44);
    }
}
