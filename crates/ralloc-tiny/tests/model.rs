//! Random work checked against a model: contents, alignment, no overlap, and all memory whole again at the end.
#![allow(clippy::undocumented_unsafe_blocks)] // Every block here is allocated, checked and freed by the test itself.
use ralloc_tiny::RallocTiny;
use std::alloc::{GlobalAlloc, Layout};
use std::collections::BTreeMap;

static A: RallocTiny = RallocTiny::new();

struct Rng(u64);
impl Rng {
    fn below(&mut self, n: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        ((self.0 >> 20) % n as u64) as usize
    }
}

fn check(p: usize, len: usize, tag: u8) {
    let s = unsafe { std::slice::from_raw_parts(std::ptr::with_exposed_provenance::<u8>(p), len) };
    let step = if cfg!(miri) { 127 } else { 1 };
    assert!(
        s.iter().step_by(step).chain(s.last()).all(|&b| b == tag),
        "{len} bytes at {p:#x} changed"
    );
}

#[test]
fn model() {
    let mut rng = Rng(0x9E37_79B9_7F4A_7C15);
    let mut live: BTreeMap<usize, (Layout, u8)> = BTreeMap::new();
    let claim = |live: &BTreeMap<usize, (Layout, u8)>, p: usize, l: Layout| {
        assert!(p != 0 && p.is_multiple_of(l.align()));
        if let Some((q, (m, _))) = live.range(..p + l.size()).next_back() {
            assert!(q + m.size() <= p, "overlap");
        }
    };
    // Miri is some thousand times slower.
    let steps = if cfg!(miri) { 1_500 } else { 400_000 };
    for step in 0..steps {
        let grow_phase = (step / (steps / 10)) % 2 == 0;
        let key = live
            .range(rng.below(usize::MAX >> 1)..)
            .next()
            .or(live.iter().next())
            .map(|(k, _)| *k);
        match rng.below(10) {
            0..=1 if key.is_some() => {
                let p = key.unwrap();
                let (l, tag) = live.remove(&p).unwrap();
                let most = [64, 600, 40_000][rng.below(3)];
                let size = 1 + rng.below(most);
                let q = unsafe { A.realloc(std::ptr::with_exposed_provenance_mut(p), l, size) }
                    .expose_provenance();
                if q == 0 {
                    check(p, l.size(), tag); // Refused, so the old block stays.
                    live.insert(p, (l, tag));
                    continue;
                }
                let m = Layout::from_size_align(size, l.align()).unwrap();
                claim(&live, q, m);
                check(q, l.size().min(size), tag);
                unsafe { std::ptr::with_exposed_provenance_mut::<u8>(q).write_bytes(tag, size) };
                live.insert(q, (m, tag));
            }
            n if (n < if grow_phase { 7 } else { 4 }) || key.is_none() => {
                let most = [32, 300, 3_000, 90_000][rng.below(4)];
                let size = 1 + rng.below(most);
                let align = 1 << [0, 2, 3, 3, 4, 6, 12][rng.below(7)];
                let l = Layout::from_size_align(size, align).unwrap();
                let p = unsafe { A.alloc(l) }.expose_provenance();
                if p == 0 {
                    continue; // The stand-in memory is full.
                }
                claim(&live, p, l);
                let tag = step as u8;
                unsafe { std::ptr::with_exposed_provenance_mut::<u8>(p).write_bytes(tag, size) };
                live.insert(p, (l, tag));
            }
            _ => {
                let p = key.unwrap();
                let (l, tag) = live.remove(&p).unwrap();
                check(p, l.size(), tag);
                unsafe { A.dealloc(std::ptr::with_exposed_provenance_mut(p), l) };
            }
        }
    }
    for (p, (l, tag)) in live {
        check(p, l.size(), tag);
        unsafe { A.dealloc(std::ptr::with_exposed_provenance_mut(p), l) };
    }
    // Neighbouring extents merge, whichever order they come back in.
    let third = Layout::from_size_align(100_000, 8).unwrap();
    let whole = Layout::from_size_align(300_000, 8).unwrap();
    unsafe {
        let all = A.alloc(whole);
        A.dealloc(all, whole);
        for order in [[0, 1, 2], [2, 1, 0], [0, 2, 1], [1, 0, 2]] {
            let parts = [A.alloc(third), A.alloc(third), A.alloc(third)];
            order.iter().for_each(|&i| A.dealloc(parts[i], third));
            let again = A.alloc(whole);
            assert_eq!(again, all, "{order:?}");
            A.dealloc(again, whole);
        }
    }
    // Refusals are null, not wrapped sums.
    for (size, align) in [(isize::MAX as usize - 7, 8), (1 << 40, 1 << 20)] {
        assert!(unsafe { A.alloc(Layout::from_size_align(size, align).unwrap()) }.is_null());
    }
}
