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
static A: ralloc::Ralloc = ralloc::Ralloc;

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
        // Random replacement of page-aligned blocks of 16, 32 and 64 KiB.
        "paged" => {
            let layout = |k| Layout::from_size_align(1usize << (14 + k), 4096).unwrap();
            let mut v = vec![(std::ptr::null_mut::<u8>(), layout(0)); 200];
            for _ in 0..3_000_000 {
                let (p, l) = &mut v[rng.below(200)];
                unsafe {
                    if !p.is_null() {
                        dealloc(*p, *l);
                    }
                    *l = layout(rng.below(3));
                    *p = alloc(*l);
                    for o in (0..l.size()).step_by(4096) {
                        p.add(o).write(1);
                    }
                }
            }
            3_000_000
        }
        // Take and drop 96 MiB of 1 MiB buffers, again and again, writing every page.
        "frames" => {
            for _ in 0..60 {
                let v: Vec<Block> = (0..96).map(|_| Block::new(1 << 20)).collect();
                for b in &v {
                    for o in (0..b.1 - 1).step_by(4096) {
                        unsafe { b.0.add(o).write(b.1 as u8) };
                    }
                }
            }
            60 * 96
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
/// Then the KiB still in use, and the longest single free in microseconds.
fn memory(name: &str) {
    let mut rng = Rng(42);
    let base = rss_kib();
    // `rss_big_*`: blocks of 64 KiB to 2 MiB.
    // `rss_busy`: 16 MiB of them, and then bursts of some 2 MiB of small blocks.
    let busy = name.ends_with("_busy");
    let (n, lo, hi) = if name.contains("_big") {
        (400, 16, 21)
    } else if busy {
        (28, 16, 21)
    } else {
        (400_000, 5, 11)
    };
    let mut v: Vec<Option<Block>> = Vec::with_capacity(n);
    for _ in 0..n {
        let b = Block::new(rng.size(lo, hi));
        unsafe { b.0.add(1).write_bytes(0xA5, b.1 - 2) };
        v.push(Some(b));
    }
    let live = rss_kib();
    let (mut kept, mut worst) = (0, 0);
    let keep_one_in = if name.ends_with("_all") || name.ends_with("_idle") || busy { usize::MAX } else { 20 };
    for slot in &mut v {
        if keep_one_in == usize::MAX || rng.below(keep_one_in) != 0 {
            let t = Instant::now();
            *slot = None;
            worst = worst.max(t.elapsed().as_micros());
        } else {
            kept += slot.as_ref().unwrap().1 / 1024;
        }
    }
    let freed = rss_kib();
    let wait = std::env::args().nth(2).map_or(1500, |ms| ms.parse().unwrap());
    let end = Instant::now() + Duration::from_millis(wait);
    while Instant::now() < end {
        if name.ends_with("_idle") {
            std::thread::sleep(end - Instant::now());
        } else if busy {
            let burst: Vec<Block> = (0..700).map(|_| Block::new(rng.size(10, 13))).collect();
            drop(burst);
            std::thread::sleep(Duration::from_micros(500));
        } else {
            for _ in 0..200 {
                drop(Block::new(rng.size(5, 11)));
            }
            std::thread::sleep(Duration::from_millis(5));
        }
    }
    println!("{base} {live} {freed} {} {kept} {worst}", rss_kib());
}

/// Locality: what the allocator's placement costs the program afterwards.
///
/// Prints `walk_ns build_ns same_page near far_pages`: CPU time per node to walk the structure and to
/// build it, the percentage of steps that stay on one 4 KiB page, the percentage that move 1 to 256
/// bytes forward (what a prefetcher follows), and distinct pages touched per 1000 nodes.
fn locality(name: &str) {
    const N: usize = 400_000;
    let mut rng = Rng(0xD1B5_4A32_D192_ED03);
    // Age the heap: churn a mixed population, then free most of it in random order.
    let mut old: Vec<Option<Block>> = Vec::new();
    // `_aged` mixes all small sizes, so few gaps fit the nodes; `_frag` is mostly gaps that do.
    let (lo, hi) = if name.ends_with("_frag") { (5, 6) } else { (4, 10) };
    if !name.ends_with("_fresh") {
        old = (0..600_000).map(|_| Some(Block::new(rng.size(lo, hi)))).collect();
        for _ in 0..2_000_000 {
            let i = rng.below(old.len());
            old[i] = None;
            old[i] = Some(Block::new(rng.size(lo, hi)));
        }
        for i in 0..old.len() {
            let j = rng.below(old.len());
            old.swap(i, j);
        }
        for b in &mut old {
            if rng.below(10) < 7 {
                *b = None;
            }
        }
    }
    let mut steps: Vec<usize> = Vec::with_capacity(4 * N);
    let start = cpu_ns();
    let (walk, build);
    if name.starts_with("loc_list") {
        struct Node {
            next: Option<Box<Node>>,
            v: [u64; 5],
        }
        let mut head = None;
        for i in 0..N {
            head = Some(Box::new(Node { next: head, v: [i as u64; 5] }));
        }
        build = cpu_ns() - start;
        let t = cpu_ns();
        for _ in 0..20 {
            let (mut sum, mut p) = (0u64, &head);
            while let Some(n) = p {
                sum = sum.wrapping_add(n.v[4]);
                p = &n.next;
            }
            black_box(sum);
        }
        walk = (cpu_ns() - t) / 20;
        let mut p = &head;
        while let Some(n) = p {
            steps.push(&raw const **n as usize);
            p = &n.next;
        }
        steps.reverse();
        // Dropped by hand: the recursive drop would overflow the stack.
        while let Some(mut n) = head {
            head = n.next.take();
        }
    } else if name.starts_with("loc_record") {
        // A record of three boxes of different sizes, used together.
        struct Rec {
            key: Box<[u8]>,
            body: Box<[u64; 12]>,
            tag: Box<u64>,
        }
        let recs: Vec<Rec> = (0..N / 2)
            .map(|i| Rec {
                key: vec![i as u8; 20 + i % 12].into(),
                body: Box::new([i as u64; 12]),
                tag: Box::new(i as u64),
            })
            .collect();
        build = cpu_ns() - start;
        let t = cpu_ns();
        for _ in 0..20 {
            let mut sum = 0u64;
            for r in &recs {
                sum = sum.wrapping_add(r.key[0] as u64 + r.body[3] + *r.tag);
            }
            black_box(sum);
        }
        walk = (cpu_ns() - t) / 20;
        for r in &recs {
            steps.extend([r.key.as_ptr() as usize, r.body.as_ptr() as usize, &raw const *r.tag as usize]);
        }
    } else {
        let mut map = BTreeMap::new();
        for _ in 0..N {
            map.insert(rng.next(), rng.next());
        }
        build = cpu_ns() - start;
        let t = cpu_ns();
        for _ in 0..20 {
            black_box(map.values().fold(0u64, |a, b| a.wrapping_add(*b)));
        }
        walk = (cpu_ns() - t) / 20;
        steps.extend(map.keys().map(|k| k as *const u64 as usize));
    }
    let pairs = (steps.len() - 1) as f64;
    let share = |f: &dyn Fn(usize, usize) -> bool| {
        100.0 * steps.windows(2).filter(|w| f(w[0], w[1])).count() as f64 / pairs
    };
    let same = share(&|a, b| a >> 12 == b >> 12);
    let near = share(&|a, b| b > a && b - a <= 256);
    let mut pages: Vec<usize> = steps.iter().map(|a| a >> 12).collect();
    pages.sort_unstable();
    pages.dedup();
    let n = steps.len() as f64;
    println!(
        "{:.3} {:.3} {same:.1} {near:.1} {:.1}",
        walk as f64 / n,
        build as f64 / n,
        1000.0 * pages.len() as f64 / n
    );
    black_box(&old);
}

/// How long single calls take, in thread CPU time: `max_us p99.99_us over20us` for each phase.
///
/// The phases: fill 128 MiB, random replacement on a heap that is 60% empty, free everything, and
/// light work afterwards, which is when allocators tidy up.
fn pauses() {
    let now = || unsafe {
        let mut t: libc::timespec = std::mem::zeroed();
        libc::clock_gettime(libc::CLOCK_THREAD_CPUTIME_ID, &mut t);
        t.tv_sec as u64 * 1_000_000_000 + t.tv_nsec as u64
    };
    let mut took: Vec<u32> = Vec::with_capacity(4_000_000);
    let report = |what: &str, took: &mut Vec<u32>| {
        took.sort_unstable();
        let n = took.len();
        let us = |i: usize| took[i] as f64 / 1000.0;
        let over = took.iter().filter(|&&t| t > 20_000).count();
        print!("{what} {:.0} {:.1} {over}  ", us(n - 1), us(n - 1 - n / 10_000));
        took.clear();
    };
    let mut rng = Rng(7);
    let n = 1_000_000;
    let mut v: Vec<Option<Block>> = (0..n).map(|_| None).collect();
    for slot in &mut v {
        let size = rng.size(4, 9);
        let t = now();
        *slot = Some(Block::new(size));
        took.push((now() - t) as u32);
    }
    report("fill", &mut took);
    for b in &mut v {
        if rng.below(10) < 6 {
            *b = None;
        }
    }
    for _ in 0..3_000_000 {
        let (i, size) = (rng.below(n), rng.size(4, 9));
        let was = v[i].take();
        let full = was.is_some() || rng.below(10) < 4;
        let t = now();
        drop(was);
        if full {
            v[i] = Some(Block::new(size));
        }
        took.push((now() - t) as u32);
    }
    report("sparse", &mut took);
    for b in &mut v {
        let b = b.take();
        let t = now();
        drop(b);
        took.push((now() - t) as u32);
    }
    report("free", &mut took);
    for i in 0..300_000 {
        let size = rng.size(4, 9);
        let t = now();
        drop(Block::new(size));
        took.push((now() - t) as u32);
        if i % 1000 == 0 {
            std::thread::sleep(Duration::from_millis(3));
        }
    }
    report("after", &mut took);
    println!();
}

fn main() {
    let name = std::env::args().nth(1).expect("workload");
    if name == "pauses" {
        return pauses();
    }
    if name.starts_with("loc") {
        return locality(&name);
    }
    if name.starts_with("rss") {
        return memory(&name);
    }
    // CPU time over all threads, since wall time on a small shared machine mostly measures its neighbours.
    let start = cpu_ns();
    let ops = run(&name);
    let ns = (cpu_ns() - start) as f64 / ops as f64;
    println!("{ns:.3} {}", peak_kib());
}
