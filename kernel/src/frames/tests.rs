use super::*;
use crate::fake::{RAM, Random, frames};
use std::vec::Vec;

#[test]
fn hands_out_every_frame_once_then_none() {
    for count in 1..200 {
        let mut f = frames(count);
        assert_eq!(f.free_count(), count);
        let mut got: Vec<u64> = core::iter::from_fn(|| f.alloc()).collect();
        got.sort();
        let all: Vec<u64> = (0..count as u64).map(|i| RAM + i * FRAME).collect();
        assert_eq!(got, all);
        assert_eq!(f.free_count(), 0);
        f.free(RAM);
        assert_eq!(f.alloc(), Some(RAM));
    }
}

#[test]
fn reserve_covers_partial_frames_and_clips_to_the_bank() {
    let mut f = frames(8);
    f.reserve(RAM + FRAME - 1, RAM + 2 * FRAME + 1);
    f.reserve(0, RAM);
    f.reserve(RAM + 8 * FRAME, u64::MAX);
    // Overlapping and empty reservations count once.
    f.reserve(RAM, RAM + 10);
    f.reserve(RAM + 5 * FRAME, RAM + 5 * FRAME);
    let got: Vec<u64> = core::iter::from_fn(|| f.alloc()).collect();
    assert_eq!(got, (3..8).map(|i| RAM + i * FRAME).collect::<Vec<_>>());
}

#[test]
fn a_used_bitmap_is_cleared_first() {
    let mut bitmap = [u64::MAX; 2];
    let mut f = Frames::new(RAM, 70, &mut bitmap);
    assert!((0..70).all(|i| f.alloc() == Some(RAM + i * FRAME)));
}

#[test]
#[should_panic]
fn a_bank_must_start_with_a_whole_frame() {
    Frames::new(RAM + 1, 1, &mut [0; 1]);
}

/// In a bitmap for RAM with holes the bits past the end say "in use".
#[test]
#[should_panic(expected = "frame not allocated")]
fn a_frame_past_the_end_cannot_be_freed() {
    Frames::none(RAM, 70, &mut [0; 2]).free(RAM + 70 * FRAME);
}

#[test]
fn contiguous_run_needs_adjacent_free_frames() {
    let mut f = frames(130);
    f.reserve(RAM + 63 * FRAME, RAM + 64 * FRAME);
    assert_eq!(f.alloc_contiguous(67), None);
    assert_eq!(f.alloc_contiguous(66), Some(RAM + 64 * FRAME));
    assert_eq!(f.alloc_contiguous(0), None);
    assert_eq!(f.alloc_contiguous(63), Some(RAM));
    assert_eq!(f.free_count(), 0);
}

#[test]
#[should_panic(expected = "frame not allocated")]
fn double_free_is_caught() {
    let mut f = frames(4);
    let a = f.alloc().unwrap();
    f.free(a);
    f.free(a);
}

#[test]
#[should_panic(expected = "frame not allocated")]
fn foreign_address_is_caught() {
    frames(4).free(RAM + 4 * FRAME);
}

#[test]
fn random_use_never_overlaps_or_leaks() {
    let mut rng = Random(7);
    let mut f = frames(300);
    let mut held: Vec<u64> = Vec::new();
    for _ in 0..20_000 {
        match rng.below(5) {
            0 | 1 => held.extend(f.alloc()),
            2 => {
                let n = 1 + rng.below(9);
                if let Some(a) = f.alloc_contiguous(n as usize) {
                    held.extend((0..n).map(|i| a + i * FRAME));
                }
            }
            _ if !held.is_empty() => {
                let i = rng.below(held.len() as u64) as usize;
                f.free(held.swap_remove(i));
            }
            _ => {}
        }
        assert_eq!(f.free_count(), 300 - held.len());
    }
    held.sort();
    let n = held.len();
    held.dedup();
    assert_eq!(held.len(), n);
}

#[test]
fn ram_that_ends_before_the_image_or_right_after_it_is_refused() {
    let end = 0x4050_0000;
    assert_eq!(layout(end, end - FRAME), None);
    assert_eq!(layout(end, 0), None);
    assert_eq!(layout(end, end), None);
    for count in [1, 63, 64, 65, 40_000] {
        let made = layout(end, end + count * FRAME).unwrap();
        assert_eq!(made.frames as u64, count);
        assert_eq!(made.bitmap, count.div_ceil(64) * 8);
    }
}

#[test]
fn only_what_is_added_is_free() {
    let mut rng = Random(3);
    for _ in 0..3_000 {
        let count = 1 + rng.below(200);
        let mut f = Frames::none(RAM, count as usize, std::vec![0; 4].leak());
        assert_eq!((f.free_count(), f.alloc()), (0, None));
        let mut model = std::vec![false; count as usize];
        for _ in 0..rng.below(5) {
            // From before the first frame to beyond the last, also inside one.
            let start = RAM - 8 * FRAME + rng.below(216 * 16) * 256;
            let end = start + rng.below(100 * 16) * 256;
            f.add(start, end);
            for (index, free) in model.iter_mut().enumerate() {
                let frame = RAM + index as u64 * FRAME;
                *free |= start <= frame && frame + FRAME <= end;
            }
        }
        let wanted: Vec<u64> = (0..count).filter(|&i| model[i as usize]).collect();
        assert_eq!(f.free_count(), wanted.len());
        let mut got: Vec<u64> = core::iter::from_fn(|| f.alloc()).collect();
        got.sort();
        assert_eq!(
            got,
            wanted.iter().map(|i| RAM + i * FRAME).collect::<Vec<_>>()
        );
    }
}
