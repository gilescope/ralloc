//! OS pages given back from inside live small pages (`page::page_punch_holes`).
#![cfg(all(target_os = "linux", not(miri)))]
#![allow(clippy::undocumented_unsafe_blocks)] // Every block here is allocated, checked and freed by the test itself.
use rusty_alloc::alloc::{collect, free, malloc};

struct Rng(u64);
impl Rng {
    fn next(&mut self) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 >> 11) as usize
    }
}

unsafe fn stamp(p: *mut u8, size: usize, tag: u8) {
    unsafe { p.write_bytes(tag, size) }
}
unsafe fn check(p: *mut u8, size: usize, tag: u8) {
    let s = unsafe { std::slice::from_raw_parts(p, size) };
    assert!(
        s.iter().all(|&b| b == tag),
        "block of {size} at {p:p} lost its contents"
    );
}

/// Live blocks keep every byte while their neighbours' pages come and go, and no address is live twice.
#[test]
fn live_blocks_survive_punching() {
    unsafe {
        let mut rng = Rng(0x1234_5678_9ABC_DEF1);
        for size in [
            8, 16, 24, 48, 80, 112, 320, 640, 1000, 1792, 3000, 4096, 5000, 7000,
        ] {
            let n = (3 << 20) / size;
            let mut live: Vec<(*mut u8, u8)> = Vec::new();
            for round in 0..6 {
                while live.len() < n {
                    let tag = rng.next() as u8;
                    let p = malloc(size);
                    assert!(!p.is_null());
                    stamp(p, size, tag);
                    live.push((p, tag));
                }
                let mut at: Vec<usize> = live.iter().map(|b| b.0.addr()).collect();
                at.sort_unstable();
                assert!(
                    at.windows(2).all(|w| w[1] - w[0] >= size),
                    "overlap at size {size}"
                );
                // Keep few, then some, so that holes open and close around live blocks.
                let keep = [40, 3, 200, 2, 15, 7][round];
                live.retain(|&(p, tag)| {
                    let stay = rng.next().is_multiple_of(keep);
                    if !stay {
                        check(p, size, tag);
                        free(p);
                    }
                    stay
                });
                collect(true);
                live.iter().for_each(|&(p, tag)| check(p, size, tag));
            }
            for (p, tag) in live {
                check(p, size, tag);
                free(p);
            }
        }
    }
}

/// Blocks freed by another thread, into pages that have holes.
#[test]
fn remote_frees_meet_holes() {
    unsafe {
        for _ in 0..20 {
            let blocks: Vec<usize> = (0..40_000)
                .map(|_| {
                    let p = malloc(200);
                    stamp(p, 200, 9);
                    p.expose_provenance()
                })
                .collect();
            let (theirs, ours): (Vec<_>, Vec<_>) = blocks
                .into_iter()
                .enumerate()
                .partition(|(i, _)| i % 37 == 0);
            let t = std::thread::spawn(move || {
                for (_, a) in theirs {
                    let p = std::ptr::with_exposed_provenance_mut::<u8>(a);
                    check(p, 200, 9);
                    free(p);
                }
            });
            for (i, (_, a)) in ours.into_iter().enumerate() {
                free(std::ptr::with_exposed_provenance_mut(a));
                if i % 8_000 == 0 {
                    collect(true)
                }
            }
            t.join().unwrap();
            collect(true);
        }
    }
}
