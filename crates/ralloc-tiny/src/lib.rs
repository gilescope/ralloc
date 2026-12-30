//! A global allocator for WebAssembly, made small first.
//!
//! ```ignore
//! #[global_allocator]
//! static ALLOC: ralloc_tiny::RallocTiny = ralloc_tiny::RallocTiny::new();
//! ```
//!
//! Rust passes a block's size back when it frees it, so blocks carry no header.
//!
//! - **Blocks up to 32 KiB** have a free list for each size class, four classes
//!   to a doubling. Small ones are carved a run at a time, in address order.
//! - **Everything else**, runs included, comes first fit from one list of free
//!   extents in address order, which merges neighbours.
//!
//! Linear memory cannot shrink, so nothing goes back to the host, and a run
//! stays with its size.
#![no_std]

use core::alloc::{GlobalAlloc, Layout};
use core::cell::UnsafeCell;
use core::ptr::with_exposed_provenance_mut as at;

/// A free extent. A free small block uses `next` alone.
struct Node {
    next: usize,
    size: usize,
}

/// The smallest block, and the alignment that blocks of a class have.
const UNIT: usize = size_of::<Node>();
/// The largest size that has a class.
const MAX: usize = 32768;
/// The number of classes: the class of `MAX`.
const CLASSES: usize = 4 * (MAX.ilog2() - UNIT.ilog2() - 1) as usize;
/// Bytes carved into blocks at a time, if a block is smaller.
const RUN: usize = 1024;
/// What memory grows by.
const PAGE: usize = 65536;

struct Heap {
    /// `lists[class]` heads the free blocks of a class, and `lists[0]` the free
    /// extents. Zero ends a list.
    lists: [usize; CLASSES + 1],
}

/// The allocator. Make it the `#[global_allocator]`; there must be only one.
pub struct RallocTiny(UnsafeCell<Heap>);

// SAFETY: every entry point goes through `with`, which lets in one thread at
// a time, and on wasm without atomics there is only one.
unsafe impl Sync for RallocTiny {}

impl RallocTiny {
    /// An allocator with no memory yet.
    #[allow(clippy::new_without_default)]
    pub const fn new() -> Self {
        Self(UnsafeCell::new(Heap {
            lists: [0; CLASSES + 1],
        }))
    }

    #[inline(always)]
    fn with<R>(&self, f: impl FnOnce(&mut Heap) -> R) -> R {
        #[cfg(any(not(target_family = "wasm"), target_feature = "atomics"))]
        let _guard = lock::Guard::new();
        // SAFETY: the only reference, by the guard or for want of threads.
        // Nothing below allocates or unwinds.
        f(unsafe { &mut *self.0.get() })
    }
}

/// The distance between classes around `size`, as a shift.
#[inline(always)]
fn step(size: usize) -> u32 {
    ((size - 1) | (4 * UNIT)).ilog2() - 2
}

/// The class of a rounded size, or 0 if it is served as an extent.
#[inline(always)]
fn class(size: usize, align: usize) -> usize {
    if size > MAX || align > UNIT {
        return 0;
    }
    let step = step(size);
    (size >> step) + 4 * (step - UNIT.ilog2()) as usize
}

/// The size of the blocks that serve `size`.
#[inline(always)]
fn round(size: usize) -> usize {
    // No overflow: a `Layout` size is at most `isize::MAX`.
    let step = 1 << if size > MAX { UNIT.ilog2() } else { step(size) };
    (size + step - 1) & !(step - 1)
}

impl Heap {
    /// The head of a class's list. Not an index, since the bounds check's
    /// message would weigh more than the allocator.
    ///
    /// # Safety
    /// `class` came from [`class`], which gives at most `CLASSES`.
    #[inline(always)]
    unsafe fn list(&mut self, class: usize) -> *mut usize {
        debug_assert!(class <= CLASSES);
        // SAFETY: in bounds, per contract.
        unsafe { self.lists.as_mut_ptr().add(class) }
    }

    /// A block of `size` bytes, a rounded size, or 0.
    ///
    /// # Safety
    /// The lists hold only free memory of this heap. So for all below.
    #[inline(never)]
    unsafe fn alloc(&mut self, size: usize, align: usize) -> usize {
        let class = class(size, align);
        if class == 0 {
            // SAFETY: per contract.
            return unsafe { self.take(size, align) };
        }
        // SAFETY: per contract. A run is a free extent, so its blocks are free
        // and distinct.
        unsafe {
            let list = self.list(class);
            let mut head = *list;
            if head == 0 {
                // No layout of a class has size 0, and the check would weigh.
                core::hint::assert_unchecked(size != 0);
                let len = size.max(RUN) / size * size;
                let run = self.take(len, UNIT);
                if run == 0 {
                    return 0;
                }
                // Back to front, so that the list runs in address order.
                let mut block = run + len;
                while block != run {
                    block -= size;
                    (*at::<Node>(block)).next = head;
                    head = block;
                }
            }
            *self.list(class) = (*at::<Node>(head)).next;
            head
        }
    }

    /// # Safety
    /// `p` came from [`Heap::alloc`] with this size and alignment.
    #[inline(never)]
    unsafe fn free(&mut self, p: usize, size: usize, align: usize) {
        let class = class(size, align);
        if class == 0 {
            // SAFETY: per contract.
            return unsafe { self.give(p, size) };
        }
        // SAFETY: a block has room for a link.
        unsafe {
            let list = self.list(class);
            (*at::<Node>(p)).next = *list;
            *list = p;
        }
    }

    /// Cut `size` bytes out of the first extent that has them, growing memory
    /// if none does.
    ///
    /// # Safety
    /// As [`Heap::alloc`].
    #[inline(never)]
    unsafe fn take(&mut self, size: usize, align: usize) -> usize {
        loop {
            let mut link: *mut usize = &raw mut self.lists[0];
            // SAFETY: links lead from extent to extent, and what is written
            // lies inside the one found.
            unsafe {
                while *link != 0 {
                    let start = *link;
                    let node = at::<Node>(start);
                    // As differences, so that nothing overflows at the end of
                    // the address space.
                    let pad = start.wrapping_neg() & (align - 1);
                    let have = (*node).size;
                    if have >= pad && have - pad >= size {
                        let block = start + pad;
                        let rest = have - pad - size;
                        let mut next = (*node).next;
                        if rest != 0 {
                            let tail = block + size;
                            at::<Node>(tail).write(Node { next, size: rest });
                            next = tail;
                        }
                        if pad != 0 {
                            (*node).size = pad;
                            link = &raw mut (*node).next;
                        }
                        *link = next;
                        return block;
                    }
                    link = &raw mut (*node).next;
                }
                // Enough for the padding too: the new memory may start anywhere.
                let pages = (size + align).div_ceil(PAGE);
                let start = grow(pages);
                if start == 0 {
                    return 0;
                }
                self.give(start, pages * PAGE);
            }
        }
    }

    /// Put an extent on the list, merged with its neighbours.
    ///
    /// # Safety
    /// The extent is free memory of this heap, on no list.
    #[inline(never)]
    unsafe fn give(&mut self, start: usize, mut size: usize) {
        let mut before = 0;
        let mut next = self.lists[0];
        // SAFETY: links lead from extent to extent.
        unsafe {
            while next != 0 && next < start {
                before = next;
                next = (*at::<Node>(next)).next;
            }
            if next != 0 && start + size == next {
                size += (*at::<Node>(next)).size;
                next = (*at::<Node>(next)).next;
            }
            if before == 0 {
                self.lists[0] = start;
            } else {
                let node = at::<Node>(before);
                if before + (*node).size == start {
                    (*node).size += size;
                    (*node).next = next;
                    return;
                }
                (*node).next = start;
            }
            at::<Node>(start).write(Node { next, size });
        }
    }
}

// SAFETY: blocks are disjoint pieces of memory this heap owns, aligned to
// `UNIT` in runs and to `align` by the padding in `take`.
unsafe impl GlobalAlloc for RallocTiny {
    #[inline]
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        // SAFETY: `lists` starts empty and only `free` and `give` add to it.
        at(self.with(|h| unsafe { h.alloc(round(layout.size()), layout.align()) }))
    }

    #[inline]
    unsafe fn dealloc(&self, p: *mut u8, layout: Layout) {
        // SAFETY: the caller frees a block of ours, with its layout.
        self.with(|h| unsafe {
            h.free(p.expose_provenance(), round(layout.size()), layout.align())
        });
    }

    #[inline]
    unsafe fn realloc(&self, p: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        if round(layout.size()) == round(new_size) {
            return p;
        }
        // SAFETY: forwarded contract; the blocks are distinct.
        unsafe {
            let new = Layout::from_size_align_unchecked(new_size, layout.align());
            let q = self.alloc(new);
            if !q.is_null() {
                q.copy_from_nonoverlapping(p, layout.size().min(new_size));
                self.dealloc(p, layout);
            }
            q
        }
    }
}

/// Grow memory by `pages`: where the new memory starts, or 0.
#[cfg(target_family = "wasm")]
#[inline(always)]
fn grow(pages: usize) -> usize {
    let old = core::arch::wasm32::memory_grow::<0>(pages);
    // `usize::MAX` is refusal. Page 0 always exists, so no start is 0.
    if old == usize::MAX { 0 } else { old * PAGE }
}

/// A stand-in for linear memory, so that the allocator can be tested on a host.
#[cfg(not(target_family = "wasm"))]
fn grow(pages: usize) -> usize {
    use core::sync::atomic::{AtomicUsize, Ordering};
    // Miri keeps track of every byte.
    const PAGES: usize = if cfg!(miri) { 64 } else { 4096 };
    #[repr(align(65536))]
    struct Memory(UnsafeCell<[u8; PAGES * PAGE]>);
    // SAFETY: each part is handed out once.
    unsafe impl Sync for Memory {}
    static MEMORY: Memory = Memory(UnsafeCell::new([0; PAGES * PAGE]));
    static USED: AtomicUsize = AtomicUsize::new(0);
    let old = USED.load(Ordering::Relaxed);
    if pages > PAGES - old {
        return 0;
    }
    USED.store(old + pages, Ordering::Relaxed);
    MEMORY.0.get().expose_provenance() + old * PAGE
}

#[cfg(any(not(target_family = "wasm"), target_feature = "atomics"))]
mod lock {
    use core::sync::atomic::{AtomicBool, Ordering};
    static HELD: AtomicBool = AtomicBool::new(false);
    /// Holds a spin lock: a browser's main thread may not block.
    pub struct Guard;
    impl Guard {
        pub fn new() -> Self {
            while HELD.swap(true, Ordering::Acquire) {
                core::hint::spin_loop();
            }
            Self
        }
    }
    impl Drop for Guard {
        fn drop(&mut self) {
            HELD.store(false, Ordering::Release);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classes_are_in_order_and_in_bounds() {
        let mut last = (0, 0);
        for size in 1..=MAX {
            let got = round(size);
            let class = class(got, UNIT);
            assert!(got >= size && got.is_multiple_of(UNIT) && round(got) == got);
            assert!((1..=CLASSES).contains(&class), "{size} is class {class}");
            // Waste is under a unit or a fifth.
            assert!(
                got - size < UNIT || (got - size) * 5 <= got,
                "{size} got {got}"
            );
            assert!(class == last.0 && got == last.1 || class == last.0 + 1 && got > last.1);
            last = (class, got);
        }
        assert_eq!(last, (CLASSES, MAX));
        assert_eq!(super::class(round(MAX + 1), UNIT), 0);
    }
}
