use super::*;
use crate::fake::Random;
use crate::paging::{PROGRAM_END, USER_START};
use std::vec::Vec;

pub const R: u32 = 4;
pub const W: u32 = 2;
pub const X: u32 = 1;

/// (address, flags, file bytes, bytes in memory)
pub type Part<'a> = (u64, u32, &'a [u8], u64);

pub fn build(entry: u64, parts: &[Part]) -> Vec<u8> {
    let mut f = Vec::new();
    f.extend(b"\x7fELF\x02\x01\x01\0\0\0\0\0\0\0\0\0");
    f.extend(2u16.to_le_bytes());
    f.extend(183u16.to_le_bytes());
    f.extend(1u32.to_le_bytes());
    f.extend(entry.to_le_bytes());
    f.extend(64u64.to_le_bytes());
    f.extend(0u64.to_le_bytes());
    f.extend(0u32.to_le_bytes());
    for v in [64u16, 56, parts.len() as u16, 0, 0, 0] {
        f.extend(v.to_le_bytes());
    }
    let mut at = 64 + 56 * parts.len() as u64;
    for (address, flags, data, size) in parts {
        f.extend(1u32.to_le_bytes());
        f.extend(flags.to_le_bytes());
        for v in [at, *address, *address, data.len() as u64, *size, 4096] {
            f.extend(v.to_le_bytes());
        }
        at += data.len() as u64;
    }
    for (_, _, data, _) in parts {
        f.extend(*data);
    }
    f
}

const CODE: Part = (USER_START, R | X, &[1, 2, 3, 4, 5, 6, 7, 8], 8);

#[test]
fn reads_segments() {
    let file = build(
        USER_START + 4,
        &[
            CODE,
            (USER_START + 0x1000, R, &[9], 1),
            (USER_START + 0x2000, R | W, &[7, 7], 9000),
        ],
    );
    let image = parse(&file).unwrap();
    assert_eq!(image.entry, USER_START + 4);
    let s: Vec<_> = image.segments().copied().collect();
    assert_eq!(s.len(), 3);
    assert_eq!(
        (s[0].access, s[0].data),
        (Access::Execute, &[1, 2, 3, 4, 5, 6, 7, 8][..])
    );
    assert_eq!((s[1].access, s[1].size), (Access::ReadOnly, 1));
    assert_eq!((s[2].access, s[2].size), (Access::ReadWrite, 9000));
}

#[test]
fn every_permission_combination() {
    for flags in 0..8 {
        let file = build(USER_START, &[CODE, (USER_START + 0x1000, flags, &[0], 1)]);
        let expected = match flags {
            R => Some(Access::ReadOnly),
            6 => Some(Access::ReadWrite),
            5 => Some(Access::Execute),
            _ => None, // unreadable, or writable and executable
        };
        let got = parse(&file).map(|i| i.segments().nth(1).unwrap().access);
        assert_eq!(got, expected, "flags {flags}");
    }
}

#[test]
fn refuses_bad_layouts() {
    let page = USER_START + 0x1000;
    let bad: &[(&str, u64, &[Part])] = &[
        ("no segments", USER_START, &[]),
        (
            "below user",
            0x4020_0000,
            &[(0x4020_0000, R | X, &[0; 4], 4)],
        ),
        ("null", 0, &[(0, R | X, &[0; 4], 4)]),
        (
            "past end",
            USER_START,
            &[CODE, (PROGRAM_END - 4096, R, &[], 4097)],
        ),
        ("wraps", USER_START, &[CODE, (page, R, &[], u64::MAX)]),
        ("unaligned", USER_START, &[CODE, (page + 8, R, &[], 1)]),
        (
            "shared page",
            USER_START,
            &[CODE, (USER_START, R | W, &[], 1)],
        ),
        (
            "overlap",
            USER_START,
            &[(USER_START, R | X, &[0; 4], 4097), (page, R, &[], 1)],
        ),
        ("file larger", USER_START, &[CODE, (page, R, &[1, 2], 1)]),
        ("entry in data", page, &[CODE, (page, R, &[0; 8], 8)]),
        ("entry past code", USER_START + 8, &[CODE]),
        ("entry misaligned", USER_START + 2, &[CODE]),
        (
            "entry in zeros",
            page,
            &[(USER_START, R | X, &[0; 4], 8192)],
        ),
    ];
    for (why, entry, parts) in bad {
        assert_eq!(parse(&build(*entry, parts)), None, "{why}");
    }
}

#[test]
fn refuses_wrong_headers() {
    let good = build(USER_START, &[CODE]);
    assert!(parse(&good).is_some());
    // Magic, class, byte order, version, type, machine, program header size.
    for at in [0, 1, 2, 3, 4, 5, 6, 16, 18, 54] {
        for v in 0..=255u8 {
            let mut f = good.clone();
            if f[at] != v {
                f[at] = v;
                assert_eq!(parse(&f), None, "byte {at} = {v}");
            }
        }
    }
}

#[test]
fn damaged_files_never_panic_or_escape() {
    let good = build(
        USER_START,
        &[CODE, (USER_START + 0x1000, R | W, &[7; 20], 9000)],
    );
    for n in 0..good.len() {
        assert_eq!(parse(&good[..n]), None);
    }
    let mut rng = Random(3);
    for _ in 0..200_000 {
        let mut f = good.clone();
        for _ in 0..1 + rng.below(4) {
            let at = rng.below(176) as usize;
            f[at] = rng.next() as u8;
        }
        if let Some(image) = parse(&f) {
            for s in image.segments() {
                assert!(s.address >= USER_START && s.address + s.size <= PROGRAM_END);
                assert!(s.data.len() as u64 <= s.size);
            }
        }
    }
}
