use super::*;
use crate::fake::Random;
use std::collections::BTreeSet;
use std::vec::Vec;

fn event(kind: u16, code: u16, value: i32) -> InputEvent {
    InputEvent { kind, code, value }
}

fn drain(q: &mut Queue) -> Vec<InputEvent> {
    core::iter::from_fn(|| q.pop()).collect()
}

const SYNC: InputEvent = InputEvent {
    kind: 0,
    code: 0,
    value: 0,
};

#[test]
fn passes_events_through_unchanged() {
    let mut q = Queue::new();
    assert!(q.is_empty() && q.pop().is_none());
    // Several times round the ring, never full.
    for round in 0..50 {
        let sent: Vec<_> = (0..100).map(|i| event(i % 4, i, round)).collect();
        sent.iter().for_each(|e| q.push(*e));
        assert!(!q.is_empty());
        assert_eq!(drain(&mut q), sent);
    }
    let full: Vec<_> = (0..CAPACITY as i32).map(|i| event(3, 0, i)).collect();
    full.iter().for_each(|e| q.push(*e));
    assert_eq!(drain(&mut q), full);
}

#[test]
fn overflow_ends_with_position_and_missing_releases() {
    let mut q = Queue::new();
    q.push(event(1, 28, 1));
    q.push(event(1, 272, 1));
    q.push(event(1, 30, 1));
    (3..CAPACITY).for_each(|_| q.push(SYNC));
    // All dropped: two releases, a full tap, a press that stays down, a move.
    for e in [(1, 28, 0), (1, 272, 0), (1, 50, 1), (1, 50, 0), (1, 40, 1)] {
        q.push(event(e.0, e.1, e.2));
    }
    q.push(event(3, 0, 77));
    q.push(event(3, 1, 88));
    let got = drain(&mut q);
    let tail = [
        event(3, 0, 77),
        event(3, 1, 88),
        event(1, 28, 0),
        event(1, 272, 0),
        SYNC,
    ];
    assert_eq!(got[CAPACITY..], tail);
    // Back to normal, with key 30 still down until it really comes up.
    q.push(event(1, 30, 0));
    assert_eq!(drain(&mut q), [event(1, 30, 0)]);
}

#[test]
fn every_key_held_at_once_still_catches_up() {
    let mut q = Queue::new();
    (0..768).for_each(|code| q.push(event(1, code, 1)));
    (768..CAPACITY).for_each(|_| q.push(SYNC));
    (0..768).for_each(|code| q.push(event(1, code, 0)));
    let got = drain(&mut q);
    assert_eq!(got.len(), CAPACITY + 768 + 1);
}

/// Whatever is lost, a reader that catches up never believes in a key the
/// device has released, and knows the latest position.
#[test]
fn reader_state_always_converges() {
    let mut rng = Random(21);
    let mut q = Queue::new();
    let (mut really, mut believed) = (BTreeSet::new(), BTreeSet::new());
    let (mut place, mut seen) = ([0; 2], [0; 2]);
    let mut follow = |q: &mut Queue, limit: usize, believed: &mut BTreeSet<u16>| {
        for _ in 0..limit {
            let Some(e) = q.pop() else { return seen };
            match (e.kind, e.value) {
                (1, 0) => drop(believed.remove(&e.code)),
                (1, _) => drop(believed.insert(e.code)),
                (3, v) => seen[e.code as usize] = v,
                _ => {}
            }
        }
        seen
    };
    for _ in 0..2_000 {
        for _ in 0..rng.below(3000) {
            let code = rng.below(1000) as u16;
            let e = match rng.below(4) {
                0 => event(0, 0, 0),
                1 => event(3, code % 2, rng.below(800) as i32),
                2 => event(1, code, 1),
                _ => event(1, code, 0),
            };
            match (e.kind, e.value) {
                (1, 0) => drop(really.remove(&e.code)),
                (1, _) => drop(really.insert(e.code)),
                (3, v) => place[e.code as usize] = v,
                _ => {}
            }
            q.push(e);
        }
        // Sometimes only partly read.
        if rng.below(2) == 0 {
            follow(&mut q, rng.below(900) as usize, &mut believed);
            continue;
        }
        let seen = follow(&mut q, usize::MAX, &mut believed);
        assert!(q.is_empty());
        // Codes past the last real key are passed on but not tracked.
        assert!(believed.iter().all(|k| *k >= 768 || really.contains(k)));
        assert_eq!(seen, place);
    }
}
