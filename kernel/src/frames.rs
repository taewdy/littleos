//! Physical page allocator. One bit per 4 KiB frame, set while in use.

pub const FRAME: u64 = 4096;

/// How a stretch of RAM, holes included, is managed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Layout {
    pub frames: usize,
    /// Bytes of the allocator's bitmap.
    pub bitmap: u64,
}

/// `None` if there is no room for the bitmap and programs. Both addresses are
/// multiples of [`FRAME`].
pub fn layout(start: u64, end: u64) -> Option<Layout> {
    let room = end.checked_sub(start)?;
    let frames = usize::try_from(room / FRAME).ok()?;
    let bitmap = (words(frames) * 8) as u64;
    (bitmap < room).then_some(Layout { frames, bitmap })
}

pub struct Frames<'a> {
    base: u64,
    count: usize,
    used: &'a mut [u64],
    free: usize,
    next: usize,
}

/// Bitmap words needed for `count` frames.
pub const fn words(count: usize) -> usize {
    count.div_ceil(64)
}

impl<'a> Frames<'a> {
    /// All `count` frames from `base` start free. `used` needs `words(count)` entries.
    pub fn new(base: u64, count: usize, used: &'a mut [u64]) -> Self {
        assert!(base.is_multiple_of(FRAME) && used.len() >= words(count));
        used.fill(0);
        Frames {
            base,
            count,
            used,
            free: count,
            next: 0,
        }
    }

    /// As `new`, but no frame is free until [`add`](Self::add) says so. For RAM
    /// with holes.
    pub fn none(base: u64, count: usize, used: &'a mut [u64]) -> Self {
        let mut frames = Frames::new(base, count, used);
        frames.used.fill(u64::MAX);
        frames.free = 0;
        frames
    }

    /// Free the frames that lie wholly in this range and are in use. By words:
    /// before the MMU is on, every access goes to memory.
    pub fn add(&mut self, start: u64, end: u64) {
        let first = start.saturating_sub(self.base).div_ceil(FRAME);
        let last = (end.saturating_sub(self.base) / FRAME).min(self.count as u64);
        let mut index = first;
        while index < last {
            let next = (index / 64 + 1) * 64;
            let until = next.min(last);
            let bits = (u64::MAX >> (64 - (until - index))) << (index % 64);
            let word = &mut self.used[index as usize / 64];
            self.free += (*word & bits).count_ones() as usize;
            *word &= !bits;
            index = until;
        }
    }

    /// Take every frame touching this byte range out of use for good.
    pub fn reserve(&mut self, start: u64, end: u64) {
        if start >= end {
            return;
        }
        let limit = self.count as u64;
        let first = (start.saturating_sub(self.base) / FRAME).min(limit);
        let last = end.saturating_sub(self.base).div_ceil(FRAME).min(limit);
        for index in first as usize..last as usize {
            if !self.is_used(index) {
                self.set(index);
            }
        }
    }

    pub fn free_count(&self) -> usize {
        self.free
    }

    pub fn alloc(&mut self) -> Option<u64> {
        if self.free == 0 {
            return None;
        }
        // Start from the word that last had space, wrapping once.
        let words = words(self.count);
        for step in 0..words {
            let word = (self.next / 64 + step) % words;
            let index = word * 64 + self.used[word].trailing_ones() as usize;
            if self.used[word] != u64::MAX && index < self.count {
                self.next = index;
                self.set(index);
                return Some(self.address(index));
            }
        }
        None
    }

    /// Physically adjacent frames, for DMA.
    pub fn alloc_contiguous(&mut self, frames: usize) -> Option<u64> {
        if frames == 0 {
            return None;
        }
        let mut run = 0;
        for index in 0..self.count {
            run = if self.is_used(index) { 0 } else { run + 1 };
            if run == frames {
                let first = index + 1 - frames;
                (first..=index).for_each(|i| self.set(i));
                return Some(self.address(first));
            }
        }
        None
    }

    /// Panics on a frame that is not allocated: that is a kernel bug.
    pub fn free(&mut self, address: u64) {
        let index = address
            .checked_sub(self.base)
            .filter(|offset| offset.is_multiple_of(FRAME))
            .map(|offset| (offset / FRAME) as usize)
            .filter(|&index| index < self.count && self.is_used(index))
            .expect("frame not allocated");
        self.used[index / 64] &= !(1 << (index % 64));
        self.free += 1;
    }

    fn is_used(&self, index: usize) -> bool {
        self.used[index / 64] >> (index % 64) & 1 == 1
    }

    fn set(&mut self, index: usize) {
        self.used[index / 64] |= 1 << (index % 64);
        self.free -= 1;
    }

    fn address(&self, index: usize) -> u64 {
        self.base + index as u64 * FRAME
    }
}

#[cfg(test)]
mod tests;
