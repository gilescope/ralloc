//! A global allocator that is fast and gives memory back.
//!
//! ```
//! #[global_allocator]
//! static ALLOC: ralloc::Ralloc = ralloc::Ralloc;
//! # fn main() { let _ = vec![1]; }
//! ```
//!
//! For WebAssembly, the `z` feature puts code size first: under the same name
//! it installs `ralloc-tiny`, which is under a kilobyte. The general allocator
//! gives up nothing for it, and is not built into the program.
#![cfg_attr(not(test), no_std)]
#![deny(missing_docs)]

#[cfg(not(feature = "z"))]
mod full;
#[cfg(not(feature = "z"))]
pub use full::*;

#[cfg(all(feature = "z", not(target_family = "wasm")))]
compile_error!(
    "the `z` feature of ralloc is for WebAssembly only; enable it for that target, as in \
     [target.'cfg(target_family = \"wasm\")'.dependencies]"
);

#[cfg(all(feature = "z", target_family = "wasm"))]
mod small {
    use core::alloc::{GlobalAlloc, Layout};
    use ralloc_tiny::RallocTiny;

    static HEAP: RallocTiny = RallocTiny::new();

    /// The allocator. Make it the `#[global_allocator]`.
    pub struct Ralloc;

    // SAFETY: forwards every call to the one heap.
    unsafe impl GlobalAlloc for Ralloc {
        #[inline]
        unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
            // SAFETY: forwarded contract.
            unsafe { HEAP.alloc(layout) }
        }
        #[inline]
        unsafe fn dealloc(&self, p: *mut u8, layout: Layout) {
            // SAFETY: forwarded contract.
            unsafe { HEAP.dealloc(p, layout) }
        }
        #[inline]
        unsafe fn realloc(&self, p: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
            // SAFETY: forwarded contract.
            unsafe { HEAP.realloc(p, layout, new_size) }
        }
    }
}
#[cfg(all(feature = "z", target_family = "wasm"))]
pub use small::Ralloc;
