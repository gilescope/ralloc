//! Workloads for `run.mjs`. With `size`, only `probe`: the usual ways a program calls its allocator.
use std::collections::BTreeMap;
use std::hint::black_box;

#[cfg(feature = "bump")]
mod bump {
    //! Never frees: the least an allocator can weigh.
    use std::alloc::{GlobalAlloc, Layout};
    pub struct Bump;
    static mut NEXT: usize = 0;
    static mut END: usize = 0;
    unsafe impl GlobalAlloc for Bump {
        unsafe fn alloc(&self, l: Layout) -> *mut u8 {
            unsafe {
                let p = (NEXT + l.align() - 1) & !(l.align() - 1);
                if p + l.size() > END {
                    let pages = (l.size() + l.align()).div_ceil(65536);
                    let at = core::arch::wasm32::memory_grow::<0>(pages);
                    if at == usize::MAX {
                        return core::ptr::null_mut();
                    }
                    let p = (at * 65536 + l.align() - 1) & !(l.align() - 1);
                    END = (at + pages) * 65536;
                    NEXT = p + l.size();
                    return p as *mut u8;
                }
                NEXT = p + l.size();
                p as *mut u8
            }
        }
        unsafe fn dealloc(&self, _: *mut u8, _: Layout) {}
    }
    #[global_allocator]
    static A: Bump = Bump;
}
#[cfg(feature = "tiny")]
#[global_allocator]
static A: ralloc_tiny::RallocTiny = ralloc_tiny::RallocTiny::new();
#[cfg(feature = "ralloc")]
#[global_allocator]
static A: ralloc::Ralloc = ralloc::Ralloc;
#[cfg(feature = "talc")]
#[global_allocator]
static A: talc::wasm::WasmDynamicTalc = talc::wasm::new_wasm_dynamic_allocator();
#[cfg(feature = "lol")]
#[global_allocator]
static A: lol_alloc::AssumeSingleThreaded<lol_alloc::FreeListAllocator> =
    unsafe { lol_alloc::AssumeSingleThreaded::new(lol_alloc::FreeListAllocator::new()) };
#[cfg(feature = "wasmalloc")]
#[global_allocator]
static A: wasmalloc::WasmAlloc = wasmalloc::WasmAlloc::new();
#[cfg(feature = "alloc_cat")]
#[global_allocator]
static A: &alloc_cat::AllocCat = &alloc_cat::ALLOCATOR;
#[cfg(feature = "wee")]
#[global_allocator]
static A: wee_alloc::WeeAlloc = wee_alloc::WeeAlloc::INIT;
#[cfg(feature = "rlsf")]
#[global_allocator]
static A: rlsf::SmallGlobalTlsf = rlsf::SmallGlobalTlsf::new();

/// A growing vector, boxes of two sizes, and frees of all of them.
#[unsafe(no_mangle)]
pub extern "C" fn probe(n: u32) -> u32 {
    let mut v: Vec<Box<[u32; 3]>> = Vec::new();
    for i in 0..n {
        v.push(Box::new([i; 3]));
    }
    let zeroed = vec![0u8; n as usize];
    v.iter().map(|b| b[1]).sum::<u32>() + zeroed.len() as u32
}

struct Rng(u64);
impl Rng {
    fn below(&mut self, n: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (((self.0 >> 32) * n as u64) >> 32) as usize
    }
    fn size(&mut self, lo: u32, hi: u32) -> usize {
        let base = 1usize << (lo as usize + self.below((hi - lo) as usize));
        base + self.below(base)
    }
}

/// Live bytes at their most, for the memory a workload needs at least.
#[cfg(not(feature = "size"))]
static mut PEAK: u32 = 0;
#[cfg(not(feature = "size"))]
#[unsafe(no_mangle)]
pub extern "C" fn peak() -> u32 {
    unsafe { PEAK }
}

#[cfg(not(feature = "size"))]
#[unsafe(no_mangle)]
pub extern "C" fn work(kind: u32) -> u32 {
    let mut rng = Rng(0x9E37_79B9_7F4A_7C15);
    let mut replace = |n: usize, ops: usize, lo, hi| {
        let mut slots: Vec<Vec<u8>> = (0..n).map(|_| Vec::new()).collect();
        let (mut live, mut peak) = (0, 0);
        for i in 0..ops {
            let s = &mut slots[rng.below(n)];
            live -= s.capacity();
            *s = Vec::new();
            *s = Vec::with_capacity(rng.size(lo, hi));
            s.push(i as u8);
            live += s.capacity();
            peak = peak.max(live);
        }
        unsafe { PEAK = peak as u32 };
        slots.iter().map(|s| s.len() as u32).sum::<u32>()
    };
    match kind {
        // Small blocks, a mix with larger ones, and mostly large ones.
        0 => replace(20_000, 3_000_000, 3, 8),
        1 => replace(5_000, 1_000_000, 3, 13),
        2 => replace(200, 200_000, 11, 18),
        // Ordinary Rust.
        _ => {
            let mut sum = 0;
            for r in 0..6u32 {
                let mut words: BTreeMap<String, Vec<u32>> = BTreeMap::new();
                for i in 0..40_000u32 {
                    let mut key = String::from("k");
                    let mut x = rng_key(i);
                    while x > 0 {
                        key.push((b'a' + (x % 26) as u8) as char);
                        x /= 26;
                    }
                    words.entry(key).or_default().push(i ^ r);
                }
                sum += black_box(&words).values().map(|v| v.len() as u32).sum::<u32>();
            }
            sum
        }
    }
}
#[cfg(not(feature = "size"))]
fn rng_key(i: u32) -> u32 {
    i.wrapping_mul(2_654_435_761) % 15_000
}
