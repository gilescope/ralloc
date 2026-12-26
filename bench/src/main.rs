//! One workload per process: `ralloc-bench <workload>` prints `ns_per_op peak_rss_kib` or RSS figures.
use std::alloc::{Layout, alloc, dealloc, realloc};
use std::collections::{BTreeMap, HashMap};
use std::hint::black_box;
use std::sync::mpsc;
use std::time::{Duration, Instant};

#[cfg(feature = "jemalloc")]
#[global_allocator]
static A: tikv_jemallocator::Jemalloc = tikv_jemallocator::Jemalloc;
#[cfg(feature = "mimalloc")]
#[global_allocator]
static A: mimalloc::MiMalloc = mimalloc::MiMalloc;
#[cfg(feature = "snmalloc")]
#[global_allocator]
static A: snmalloc_rs::SnMalloc = snmalloc_rs::SnMalloc;
#[cfg(feature = "rimalloc")]
#[global_allocator]
static A: rimalloc::Rimalloc = rimalloc::Rimalloc;
#[cfg(feature = "yimalloc")]
#[global_allocator]
static A: yimalloc::Yimalloc = yimalloc::Yimalloc;
#[cfg(feature = "rusty")]
#[global_allocator]
static A: rusty_alloc_api::RustyAlloc = rusty_alloc_api::RustyAlloc;
#[cfg(feature = "psrusty")]
#[global_allocator]
static A: rusty_alloc::RustyAlloc = rusty_alloc::RustyAlloc;
#[cfg(feature = "allox")]
#[global_allocator]
static A: allox::Allox = allox::Allox;
// Microsoft's Rust ports of snmalloc and mimalloc.
#[cfg(feature = "rsn")]
rallocator::rallocator!(backend = snmalloc);
#[cfg(feature = "rmi")]
rallocator::rallocator!(backend = mimalloc);
#[cfg(feature = "sefer")]
#[global_allocator]
static A: sefer_alloc::SeferAlloc = sefer_alloc::SeferAlloc::new();

#[cfg(feature = "ralloc")]
#[global_allocator]
static A: ralloc::RustyAlloc = ralloc::RustyAlloc;

struct Rng(u64);
impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
    fn below(&mut self, n: usize) -> usize {
        ((self.next() as u32 as u64 * n as u64) >> 32) as usize
    }
    /// Log-uniform size in `[2^lo, 2^hi)`, so small sizes dominate.
    fn size(&mut self, lo: u32, hi: u32) -> usize {
        let base = 1usize << (lo + self.below((hi - lo) as usize) as u32);
        base + self.below(base)
    }
}

/// A block that stamps its first and last bytes, and checks them when freed.
struct Block(*mut u8, usize);
unsafe impl Send for Block {}
impl Block {
    #[inline]
    fn new(size: usize) -> Self {
        unsafe {
            let p = alloc(Layout::from_size_align_unchecked(size, 8));
            assert!(!p.is_null() && p.addr() & 7 == 0);
            p.write(size as u8);
            p.add(size - 1).write(size as u8);
            Block(p, size)
        }
    }
}
impl Drop for Block {
    #[inline]
    fn drop(&mut self) {
        unsafe {
            assert!(*self.0 == self.1 as u8 && *self.0.add(self.1 - 1) == self.1 as u8, "corrupt");
            dealloc(self.0, Layout::from_size_align_unchecked(self.1, 8));
        }
    }
}

fn cpu_ns() -> u64 {
    unsafe {
        let mut t: libc::timespec = std::mem::zeroed();
        libc::clock_gettime(libc::CLOCK_PROCESS_CPUTIME_ID, &mut t);
        t.tv_sec as u64 * 1_000_000_000 + t.tv_nsec as u64
    }
}

fn rss_kib() -> u64 {
    let s = std::fs::read_to_string("/proc/self/statm").unwrap();
    s.split(' ').nth(1).unwrap().parse::<u64>().unwrap() * 4
}
/// This process's own high-water mark. `getrusage` would include the parent's from before `exec`.
fn peak_kib() -> u64 {
    let s = std::fs::read_to_string("/proc/self/status").unwrap();
    let line = s.lines().find(|l| l.starts_with("VmHWM")).unwrap();
    line.split_whitespace().nth(1).unwrap().parse().unwrap()
}

fn slots(rng: &mut Rng, n: usize, ops: usize, lo: u32, hi: u32) {
    let mut v: Vec<Option<Block>> = (0..n).map(|_| None).collect();
    for _ in 0..ops {
        let i = rng.below(n);
        v[i] = None;
        v[i] = Some(Block::new(rng.size(lo, hi)));
    }
}

/// Returns the number of operations it did.
fn run(name: &str) -> usize {
    let mut rng = Rng(0x9E37_79B9_7F4A_7C15);
    match name {
        // Allocate and free one block at a time.
        "churn" => {
            let n = 40_000_000;
            for _ in 0..n {
                drop(black_box(Block::new(black_box(64))));
            }
            n
        }
        // Random replacement in a working set that fits L2, and in one that doesn't.
        "slots_hot" => {
            slots(&mut rng, 1_000, 15_000_000, 4, 10);
            15_000_000
        }
        "slots_cold" => {
            slots(&mut rng, 200_000, 6_000_000, 4, 11);
            6_000_000
        }
        "medium" => {
            slots(&mut rng, 500, 2_000_000, 12, 16);
            2_000_000
        }
        "large" => {
            slots(&mut rng, 32, 200_000, 16, 21);
            200_000
        }
        // Fill, then free in random order.
        "burst" => {
            let n = 300_000;
            for _ in 0..12 {
                let mut v: Vec<Block> = (0..n).map(|_| Block::new(rng.size(4, 8))).collect();
                for i in (1..n).rev() {
                    v.swap(i, rng.below(i + 1));
                }
                drop(v);
            }
            n * 12
        }
        "vec_grow" => {
            let n = 1_500;
            for _ in 0..n {
                let mut many: Vec<Vec<u64>> = (0..8).map(|_| Vec::new()).collect();
                for i in 0..4_000u64 {
                    for v in &mut many {
                        v.push(i);
                    }
                }
                black_box(&many);
            }
            n * 8 * 11
        }
        "realloc_big" => {
            let n = 400;
            for _ in 0..n {
                unsafe {
                    let mut size = 4096;
                    let mut p = alloc(Layout::from_size_align_unchecked(size, 8));
                    while size < 16 << 20 {
                        p = realloc(p, Layout::from_size_align_unchecked(size, 8), size * 2);
                        p.add(size).write(1);
                        size *= 2;
                    }
                    dealloc(p, Layout::from_size_align_unchecked(size, 8));
                }
            }
            n * 12
        }
        // Ordinary Rust: strings, maps, boxes.
        "app" => {
            let rounds = 14;
            for r in 0..rounds {
                let mut words: HashMap<String, Vec<u32>> = HashMap::new();
                let mut tree: BTreeMap<u64, Box<[u8]>> = BTreeMap::new();
                for i in 0..60_000u32 {
                    words.entry(format!("key-{}", rng.below(20_000))).or_default().push(i);
                    tree.insert(rng.next() % 50_000, vec![r as u8; 8 + rng.below(120)].into());
                    if i % 3 == 0 {
                        tree.remove(&(rng.next() % 50_000));
                    }
                }
                black_box((&words, &tree));
            }
            rounds * 60_000
        }
        // One thread allocates, another frees.
        "prodcons" => {
            // Big batches, so that thread hand-offs cost nothing next to the frees.
            let (n, batch) = (400, 20_000);
            let (tx, rx) = mpsc::sync_channel::<Vec<Block>>(2);
            let t = std::thread::spawn(move || rx.into_iter().for_each(drop));
            for _ in 0..n {
                tx.send((0..batch).map(|_| Block::new(rng.size(4, 9))).collect()).unwrap();
            }
            drop(tx);
            t.join().unwrap();
            n * batch
        }
        // Two threads replace blocks at random, and swap whole sets between rounds.
        "larson" => {
            let (rounds, ops) = (60, 60_000);
            let mut sets: Vec<Vec<Block>> =
                (0..2).map(|_| (0..5_000).map(|_| Block::new(rng.size(4, 10))).collect()).collect();
            for r in 0..rounds {
                std::thread::scope(|s| {
                    for (k, set) in sets.iter_mut().enumerate() {
                        s.spawn(move || {
                            let mut rng = Rng(r as u64 * 2 + k as u64 + 77);
                            for _ in 0..ops {
                                let i = rng.below(set.len());
                                set[i] = Block::new(rng.size(4, 10));
                            }
                        });
                    }
                });
                sets.swap(0, 1);
            }
            rounds * ops * 2
        }
        // Short threads that do a little work each.
        "threads" => {
            let n = 4_000;
            for _ in 0..n {
                std::thread::scope(|s| {
                    for k in 0..2 {
                        s.spawn(move || slots(&mut Rng(k + 5), 100, 1_000, 4, 10));
                    }
                });
            }
            n * 2_000
        }
        _ => panic!("unknown workload {name}"),
    }
}

/// RSS in KiB at rest: before, live, right after freeing, and 1.5 s later with a trickle of work or none.
fn memory(name: &str) {
    let mut rng = Rng(42);
    let base = rss_kib();
    let mut v: Vec<Option<Block>> = Vec::with_capacity(400_000);
    for _ in 0..400_000 {
        let b = Block::new(rng.size(5, 11));
        unsafe { b.0.add(1).write_bytes(0xA5, b.1 - 2) };
        v.push(Some(b));
    }
    let live = rss_kib();
    let mut kept = 0;
    let keep_one_in = if name == "rss_all" || name == "rss_idle" { usize::MAX } else { 20 };
    for slot in &mut v {
        if keep_one_in == usize::MAX || rng.below(keep_one_in) != 0 {
            *slot = None;
        } else {
            kept += slot.as_ref().unwrap().1 / 1024;
        }
    }
    let freed = rss_kib();
    let end = Instant::now() + Duration::from_millis(1500);
    while Instant::now() < end {
        if name == "rss_idle" {
            std::thread::sleep(end - Instant::now());
        } else {
            for _ in 0..200 {
                drop(Block::new(rng.size(5, 11)));
            }
            std::thread::sleep(Duration::from_millis(5));
        }
    }
    println!("{} {} {} {} {}", base, live, freed, rss_kib(), kept);
}

fn main() {
    let name = std::env::args().nth(1).expect("workload");
    if name.starts_with("rss") {
        return memory(&name);
    }
    // CPU time over all threads, since wall time on a small shared machine mostly measures its neighbours.
    let start = cpu_ns();
    let ops = run(&name);
    let ns = (cpu_ns() - start) as f64 / ops as f64;
    println!("{ns:.3} {}", peak_kib());
}
