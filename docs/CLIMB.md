# Hill climb

ralloc starts from the best pure-Rust allocator measured, and each step has to pay for itself.

**Rules.** Compare with the previous step in the same interleaved run. Keep a step only if the tests pass in every feature mode, and it wins on speed or memory without a real loss on the other. `bench/build.sh && bench/run.py 9`.

**Machine so far.** A shared 2-vCPU cloud VM. CPU time, best of 9; the median spread between repeats is about 15%, so differences under 5% mean nothing. There are no results yet for more than two threads.

## Choosing the base

CPU time relative to jemalloc 5.4.0, defaults, lower is better. "Core" leaves out `large` and `realloc_big`, which mostly time page faults and `mremap`.

| | core geomean | worst load |
|---|---|---|
| **rusty_alloc 2.8.0** | **0.72** | **0.99** |
| rimalloc | 0.76 | 1.61 |
| yimalloc 0.3.1 | 0.79 | 1.54 |
| snmalloc (C++) | 0.81 | 2.40 |
| mimalloc 3.7.3 (C) | 0.81 | 1.19 |

From an earlier run of the whole field: rallocator's mimalloc port 0.83, allox 0.88, ps-rusty_alloc 0.93, rallocator's snmalloc port 0.94. sefer-alloc was 1.49 in wall time.

## Step 1: give back pages inside live slabs

Resident MiB with about 222 MiB live, then 1.5 s after freeing:

| | free all, light work | free all, then idle | free 95% at random, light work |
|---|---|---|---|
| base | 222 | 222 | 222 |
| **step 1** | **11** | **71** | **74** |
| yimalloc, the next best | 21 | 21 | 211 |
| jemalloc, `dirty_decay_ms:0` | 16 | 16 | 124 |
| mimalloc, `PURGE_DELAY=0` | 17 | 17 | 209 |

What changed:

- **Holes** (`page_punch_holes`). When an OS page inside a slab holds only free blocks, they leave the free list and the page goes back. A 16-bit mask remembers which. They are linked again when the slab runs dry. The malloc and free fast paths are untouched.
- **Sweeps** (`Heap::sweep`). Every 64 slow-path trips a heap looks at the clock, and every 50 ms or more it sweeps. A page goes only if it was idle at two sweeps running. Sweeping is held to about 2% of the time.
- **Lone empty slabs** are purged by the same two-look rule. They were exempt.
- **At most one emptied 32 MiB chunk** waits for the clock.

Cost: speed level with the base, within noise (core 0.71 against 0.72). Instructions +0.1 to +0.6% on four loads and +2.7% on `slots_cold`, overstated because valgrind makes the clock-driven sweeps run far more often.

Tests: about 200 pass in five feature modes. Two bugs planted in the new code were both caught by the new tests.

Not done: Miri on the new code (it could not be installed there), loom, and any proof.

## Next

1. **Idle processes.** 71 MiB stays when nothing runs at all. This needs a background thread.
2. **Sized free.** Rust hands `dealloc` the size, and the base ignores it.
3. **`churn`.** Only 5% ahead of jemalloc; rallocator's snmalloc port was about 10% ahead of ours on wall time.
4. **A real machine:** 8 or more cores, `perf`, and hugepages.
5. **Exiting threads** don't punch holes in the slabs they leave behind.
