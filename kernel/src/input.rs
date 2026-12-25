//! Input events waiting for their reader.

use littleos_abi::InputEvent;

/// More than one release for every key, so a catch-up always fits.
pub const CAPACITY: usize = 1024;

/// Keeps events in order. If the reader falls too far behind, events are
/// dropped, and once it has read the rest it gets a report that catches it up:
/// the current touch position, and a release for each key it saw go down that
/// has since come up. No key stays stuck.
pub struct Queue {
    events: [InputEvent; CAPACITY],
    first: usize,
    count: usize,
    /// Events were dropped since the reader last caught up.
    behind: bool,
    /// Keys down on the device, and keys the reader has been told are down.
    held: Keys,
    told: Keys,
    /// Latest absolute X and Y.
    position: [Option<i32>; 2],
}

/// Evdev codes below KEY_CNT, one bit each.
const CODES: usize = 768;
type Keys = [u64; CODES / 64];

const SYNC: InputEvent = InputEvent {
    kind: 0,
    code: 0,
    value: 0,
};
const KEY: u16 = 1;
const ABSOLUTE: u16 = 3;

fn track(keys: &mut Keys, event: &InputEvent) {
    let code = usize::from(event.code);
    if event.kind == KEY && code < CODES {
        let bit = 1 << (code % 64);
        if event.value == 0 {
            keys[code / 64] &= !bit;
        } else {
            keys[code / 64] |= bit;
        }
    }
}

impl Queue {
    #[allow(clippy::new_without_default)]
    pub const fn new() -> Self {
        Queue {
            events: [SYNC; CAPACITY],
            first: 0,
            count: 0,
            behind: false,
            held: [0; CODES / 64],
            told: [0; CODES / 64],
            position: [None; 2],
        }
    }

    pub fn is_empty(&self) -> bool {
        self.count == 0 && !self.behind
    }

    pub fn push(&mut self, event: InputEvent) {
        track(&mut self.held, &event);
        if event.kind == ABSOLUTE
            && let Some(axis) = self.position.get_mut(usize::from(event.code))
        {
            *axis = Some(event.value);
        }
        // Once behind, drop everything until the reader has read the rest.
        if self.behind || self.count == CAPACITY {
            self.behind = true;
        } else {
            self.append(event);
        }
    }

    pub fn pop(&mut self) -> Option<InputEvent> {
        if self.count == 0 && self.behind {
            self.catch_up();
        }
        self.count = self.count.checked_sub(1)?;
        let event = self.events[self.first];
        self.first = (self.first + 1) % CAPACITY;
        track(&mut self.told, &event);
        Some(event)
    }

    fn append(&mut self, event: InputEvent) {
        self.events[(self.first + self.count) % CAPACITY] = event;
        self.count += 1;
    }

    /// The queue is empty, and two axes, every key and a sync fit in it.
    fn catch_up(&mut self) {
        const { assert!(CODES + 3 <= CAPACITY) };
        self.behind = false;
        for (code, value) in (0..).zip(self.position) {
            if let Some(value) = value {
                self.append(InputEvent {
                    kind: ABSOLUTE,
                    code,
                    value,
                });
            }
        }
        for code in 0..CODES {
            let stuck = self.told[code / 64] & !self.held[code / 64];
            if stuck >> (code % 64) & 1 == 1 {
                self.append(InputEvent {
                    kind: KEY,
                    code: code as u16,
                    value: 0,
                });
            }
        }
        self.append(SYNC);
    }
}

#[cfg(test)]
mod tests;
