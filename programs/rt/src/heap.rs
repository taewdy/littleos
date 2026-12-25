//! First-fit heap over one fixed region, with neighbouring free blocks merged.

use core::alloc::{GlobalAlloc, Layout};
use core::cell::UnsafeCell;
use core::mem::MaybeUninit;
use core::ptr::{NonNull, null_mut};

/// Sizes and addresses are multiples of this, which fits a free block header.
const UNIT: usize = 16;

/// Memory for the heap. Lives in zeroed statics, so it adds nothing to the file.
#[repr(C, align(16))]
pub struct Space<const N: usize>(UnsafeCell<[MaybeUninit<u8>; N]>);

// SAFETY: Only the heap it is supplied to touches the contents.
unsafe impl<const N: usize> Sync for Space<N> {}

impl<const N: usize> Space<N> {
    #[allow(clippy::new_without_default)]
    pub const fn new() -> Self {
        Space(UnsafeCell::new([MaybeUninit::uninit(); N]))
    }
}

/// Header at the start of each free block. The list is in address order.
struct Free {
    size: usize,
    next: *mut Free,
}

pub struct Heap {
    first: *mut Free,
}

impl Default for Heap {
    fn default() -> Self {
        Self::new()
    }
}

impl Heap {
    pub const fn new() -> Self {
        Heap { first: null_mut() }
    }

    /// Give the heap `size` bytes at `start`, or take back an allocation.
    ///
    /// # Safety
    /// The range must be `UNIT` aligned at both ends, writable, unused by
    /// anything else and valid for as long as the heap.
    unsafe fn insert(&mut self, start: *mut u8, size: usize) {
        let block = start.cast::<Free>();
        let mut link: *mut *mut Free = &mut self.first;
        // SAFETY: Every pointer in the list is a live free block owned by this
        // heap, and `block` is ours from here on by the caller's promise.
        unsafe {
            let mut before: *mut Free = null_mut();
            while !(*link).is_null() && *link < block {
                before = *link;
                link = &raw mut (*before).next;
            }
            let after = *link;
            block.write(Free { size, next: after });
            *link = block;
            if !after.is_null() && start.add(size) == after.cast() {
                (*block).size += (*after).size;
                (*block).next = (*after).next;
            }
            if !before.is_null() && before.cast::<u8>().add((*before).size) == start {
                (*before).size += (*block).size;
                (*before).next = (*block).next;
            }
        }
    }

    fn round(size: usize) -> Option<usize> {
        size.max(1).checked_next_multiple_of(UNIT)
    }

    fn allocate(&mut self, layout: Layout) -> *mut u8 {
        let Some(size) = Self::round(layout.size()) else {
            return null_mut();
        };
        let mut link: *mut *mut Free = &mut self.first;
        // SAFETY: The list holds live free blocks owned by this heap. Offsets
        // stay inside the block because `skip + size` was compared to its size.
        unsafe {
            while !(*link).is_null() {
                let block = *link;
                let (space, next) = ((*block).size, (*block).next);
                let start = block.cast::<u8>();
                let skip = (start as usize).wrapping_neg() & (layout.align().max(UNIT) - 1);
                if let Some(used) = skip.checked_add(size)
                    && used <= space
                {
                    let mut rest = next;
                    if space > used {
                        rest = start.add(used).cast();
                        rest.write(Free {
                            size: space - used,
                            next,
                        });
                    }
                    if skip > 0 {
                        (*block).size = skip;
                        (*block).next = rest;
                    } else {
                        *link = rest;
                    }
                    return start.add(skip);
                }
                link = &raw mut (*block).next;
            }
        }
        null_mut()
    }
}

/// The heap behind `alloc`.
pub struct Global(UnsafeCell<Heap>);

// SAFETY: A program has one thread and no signal handlers, and the heap never
// calls code that could allocate again.
unsafe impl Sync for Global {}

#[cfg_attr(target_os = "none", global_allocator)]
pub static GLOBAL: Global = Global(UnsafeCell::new(Heap::new()));

impl Global {
    /// Called once per space, by `program!`.
    #[doc(hidden)]
    pub fn supply<const N: usize>(&self, space: &'static Space<N>) {
        if N >= UNIT
            && let Some(start) = NonNull::new(space.0.get().cast::<u8>())
        {
            // SAFETY: The space is 16-byte aligned, static, and reserved for
            // the heap by its type. Its size is rounded down.
            unsafe { (*self.0.get()).insert(start.as_ptr(), N / UNIT * UNIT) };
        }
    }
}

// SAFETY: Blocks come from `Heap::allocate`, which returns disjoint ranges with
// the requested size and alignment, and return with the same layout.
unsafe impl GlobalAlloc for Global {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        // SAFETY: See `Sync`.
        unsafe { (*self.0.get()).allocate(layout) }
    }
    unsafe fn dealloc(&self, block: *mut u8, layout: Layout) {
        if let Some(size) = Heap::round(layout.size()) {
            // SAFETY: The block was allocated with this rounded size.
            unsafe { (*self.0.get()).insert(block, size) };
        }
    }
}

#[cfg(test)]
mod tests {
    extern crate std;
    use super::*;
    use std::vec::Vec;

    const SIZE: usize = 1 << 16;

    fn heap() -> (Heap, usize) {
        let space = std::boxed::Box::leak(std::boxed::Box::new(Space::<SIZE>::new()));
        let start = space.0.get() as usize;
        let mut heap = Heap::new();
        // SAFETY: Leaked, aligned and otherwise unused.
        unsafe { heap.insert(start as *mut u8, SIZE) };
        (heap, start)
    }

    fn layout(size: usize, align: usize) -> Layout {
        Layout::from_size_align(size, align).unwrap()
    }

    #[test]
    fn random_use_keeps_blocks_apart_and_merges_back() {
        let (mut heap, start) = heap();
        let mut seed = 1_u64;
        let mut random = |n: usize| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            seed as usize % n
        };
        let mut held: Vec<(*mut u8, Layout, u8)> = Vec::new();
        let mut refused = 0;
        for round in 0..100_000 {
            if random(5) < 3 {
                let l = layout(random(1500), 1 << random(8));
                let p = heap.allocate(l);
                if p.is_null() {
                    refused += 1;
                    continue;
                }
                assert_eq!(p as usize % l.align(), 0);
                assert!(p as usize >= start && p as usize + l.size() <= start + SIZE);
                // SAFETY: The block was just handed to us.
                unsafe { p.write_bytes(round as u8, l.size()) };
                held.push((p, l, round as u8));
            } else if !held.is_empty() {
                let (p, l, fill) = held.swap_remove(random(held.len()));
                // SAFETY: Still ours until inserted back.
                unsafe {
                    let bytes = core::slice::from_raw_parts(p, l.size());
                    assert!(bytes.iter().all(|b| *b == fill), "overwritten");
                    heap.insert(p, Heap::round(l.size()).unwrap());
                }
            }
        }
        assert!(refused > 0, "never exhausted");
        for (p, l, _) in held {
            // SAFETY: As above.
            unsafe { heap.insert(p, Heap::round(l.size()).unwrap()) };
        }
        // One block again: the whole region can be allocated.
        assert_eq!(heap.allocate(layout(SIZE, 16)) as usize, start);
        assert!(heap.allocate(layout(1, 1)).is_null());
    }

    #[test]
    fn impossible_sizes_are_refused() {
        let (mut heap, _) = heap();
        assert!(heap.allocate(layout(SIZE + 1, 1)).is_null());
        assert!(heap.allocate(layout(isize::MAX as usize, 1)).is_null());
        assert!(Heap::new().allocate(layout(1, 1)).is_null());
    }
}
