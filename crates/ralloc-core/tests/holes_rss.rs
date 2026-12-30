//! Alone in its process, since it reads the RSS.
#![cfg(all(target_os = "linux", not(miri)))]
#![allow(clippy::undocumented_unsafe_blocks)] // Every block here is allocated, checked and freed by the test itself.
use rusty_alloc::alloc::{collect, free, malloc};

fn rss() -> usize {
    let s = std::fs::read_to_string("/proc/self/statm").unwrap();
    s.split(' ').nth(1).unwrap().parse::<usize>().unwrap() * 4096
}

/// One live block in a hundred doesn't pin the rest.
#[test]
fn sparse_pages_go_back() {
    unsafe {
        let n = 64 << 10;
        let blocks: Vec<*mut u8> = (0..n)
            .map(|_| {
                let p = malloc(1024);
                p.write_bytes(7, 1024);
                p
            })
            .collect();
        let full = rss();
        for (i, &p) in blocks.iter().enumerate() {
            if i % 100 != 0 {
                free(p)
            }
        }
        collect(true);
        let left = rss();
        assert!(
            full - left > 48 << 20,
            "only {} MiB of 64 went back",
            (full - left) >> 20
        );
        for &p in blocks.iter().step_by(100) {
            assert!(std::slice::from_raw_parts(p, 1024).iter().all(|&b| b == 7));
            free(p)
        }
    }
}
