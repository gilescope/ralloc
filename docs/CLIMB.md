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

*Corrected by step 3: as first written, sweeps stalled single calls for 24 to 29 ms, which the averages above hid. The memory figures above are from that version.*

## Step 2: hand blocks out again in address order

**Why.** mimalloc-style allocators reuse blocks in the order they were freed, which on a worked heap is close to random. [ISMM'26](https://arxiv.org/pdf/2605.17119) puts the cost of a fragmented heap at 18 to 27% of run time for mimalloc on three programs.

**What.** When a slab's freed blocks become allocatable again, they are put in address order, if at least a quarter of the slab is free. In a fuller slab there are no runs to restore: sorting always made `slots_cold` 79% slower, and a quarter costs nothing measurable. Slabs are prefetched before the walk.

Nanoseconds per node to *walk* a structure after it was built, and to build it (`bench/locality.py`):

| | list, fresh heap | list, half in old gaps | building that list |
|---|---|---|---|
| jemalloc | 2.4 | 3.9 | 10.6 |
| mimalloc | 2.6 | 10.1 | 15.5 |
| before | 2.3 | 10.1 | 14.0 |
| **ralloc** | **2.7** | **4.0** | **10.0** |

The gain is for structures built in one go and walked in order. A `BTreeMap` and three-part records showed none.

## Step 3: tidy in small steps

The tidying that a malloc or free takes on is a few microseconds of work, however large the heap. This bounds the work, not the time: it's measured, not proven, and a page fault or an interrupt still takes what it takes. An explicit `collect` and a thread's exit still do all their work at once.

- One sweep, in steps of about 6 µs, collects remote frees, retires empty slabs and gives memory back. It replaces the collect of the whole heap every 10,000 slow calls.
- Memory goes back 64 KiB at a time. A program that frees a lot pays as it goes, a step for each slab emptied.
- In a program that makes few calls, a step may take 40 µs.

Microseconds of CPU time for a single call, over a 60% empty heap (`ralloc-bench pauses`; ranges over runs):

| | p99.99 | calls over 20 µs, of 3 million | worst |
|---|---|---|---|
| jemalloc | 15–17 | 98–177 | 166–340 |
| mimalloc | 16 | 138–161 | 286–295 |
| step 2, before this | 255 | 2,266–2,518 | 11,064 |
| **ralloc** | **14–17** | **85–215** | **88–292** |

The worst cases are shared by all of them and vary from run to run, so they are most likely the machine's. One run of ralloc showed a 3.1 ms free, and one of jemalloc 2.1 ms.

**The price is slower return.** With 95% freed at random and light work, 222 MiB falls to 187 after 1.5 s and 74 after 5 s; before, it was 74 after 1.5 s. A process that stops dead after freeing everything keeps 115 MiB; before, 71.

**Speed** is level with the base within noise (core 0.77 against 0.75; the spread that day was 30%). `vec_grow` was 23% slower than jemalloc in that run for both, and 5% faster in this morning's.

## `z`: small code for WebAssembly

`ralloc` with the `z` feature is a separate small allocator, `ralloc-tiny`, under the same `Ralloc` name. The general one is unchanged by it. It needs no block headers, because Rust passes sizes back on free.

Bytes added to a module over an allocator that never frees (`opt-level = "z"`, `wasm-opt -Oz`), and milliseconds in Node 22 (`bench/wasm`):

| | bytes | gzip | small | mixed | large | app |
|---|---|---|---|---|---|---|
| rlsf | 926 | 475 | 116 | 65 | 29 | 100 |
| **ralloc `z`** | **941** | **405** | **55** | **22** | **58** | **81** |
| talc | 1,406 | 729 | 91 | 56 | 26 | 89 |
| dlmalloc (Rust's default) | 7,689 | 2,965 | 103 | 101 | 36 | 84 |
| ralloc | 19,376 | 9,155 | 63 | 47 | 32 | 85 |

- Memory is within 0.1 MiB of dlmalloc on small blocks, and 12 to 18% more on mixed and large.
- Weak spot: blocks over 32 KiB come from a list searched in order.
- Blocks up to 32 KiB stay with their size class, so a program that moves from one size to another can hold more than it needs.
- lol_alloc is smaller (440 bytes), but took 32 s on `small`.

## Next

1. **Idle processes.** Needs a background thread, which is a decision for Giles.
2. **A real machine:** 8 or more cores, `perf`, and hugepages. Giving back 4 KiB pages may break up huge pages; untested here.
3. **Which slab to allocate from.** Google's fullest-first choice saved 1.4% of memory fleet-wide at no speed cost.
4. **Miri and loom** on steps 1 to 3, then the first proofs. `ralloc-tiny` is about 200 lines and would be a good first target for Verus.
5. **Large blocks in `z`.**
