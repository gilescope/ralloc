# Hill climb

ralloc starts from the best pure-Rust allocator measured, and each step has to pay for itself.

**Rules.** Compare with the previous step in the same interleaved run. Keep a step only if the tests pass in every feature mode, and it wins on speed or memory without a real loss on the other. `bench/build.sh && bench/run.py 9` for the whole suite, and `bench/shuffle.py` with 40 runs or more to settle a difference under 15%.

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

## Step 4: reuse warm memory, and less code

- **Old segments fill first.** New 32 MiB segments went to the front of the search order, so the newest memory was used and older segments never drained. They now go last.
- **Best-fit spans.** A slab took the first free span that was long enough, in the order they were freed. It now takes the shortest that fits, then a resident one, then the lowest, over at most 64.
- **Freed chunks are counted in bytes.** A chunk records how far into it memory was used. An exiting thread used to have 32 MiB purged for the few hundred KiB it had touched, and the next thread faulted them in again.
- **Guard sampling and its random generator** are left out of plain builds.

Best CPU nanoseconds per operation, median peak MiB, median page faults (`bench/peaks.py`):

| | step 3 | step 4 | yimalloc |
|---|---|---|---|
| `threads` | 75.7 / 3.1 / 138,815 | **48.3** / 3.1 / **432** | 73.2 / 3.1 / 418 |
| `burst` | 27.4 / 65.8 / 7,114 | **20.9 / 35.8 / 3,789** | 64.5 / 35.9 / 7,978 |
| `large` | 330.5 / 39.7 / 9,633 | **268.8 / 35.6 / 8,565** | 147.1 / 25.1 / 6,206 |
| `app` | 300.2 / 14.2 / 3,441 | **263.0 / 10.8 / 1,371** | 280.9 / 9.8 / 1,875 |
| `medium` | 51.2 / 27.2 / 10,852 | **48.2 / 22.7 / 9,499** | 50.6 / 11.9 / 2,696 |

Across the suite: 0.71x jemalloc's CPU time (core), against 0.75 for step 3, 0.80 yimalloc, 0.81 rimalloc and 0.87 mimalloc in the same run. `vec_grow` is the one load clearly behind jemalloc (1.24).

Allocator machine code in a native release binary: 51.4 KB before, 48.1 KB after.

## Step 5: one clock read, and four ideas dropped

A freed span used to read the clock twice, once to stamp it and once to decide whether a step of tidying was due. One read now does both, and the two compiled copies of the span-free code are one.

- `large`: 5% less CPU time (median of 40 shuffled runs, 54.3 against 57.6 ms) and 2.8% fewer instructions. Other loads are level.
- Code: 47.6 KB, from 48.3 KB.
- Pauses and memory return are unchanged. All five feature modes pass.

Tried and dropped:

| idea | result |
|---|---|
| Coarse clock for the time a span was freed | Runs up to several ms behind, so spans looked too old and were purged just before reuse. A test caught it, and an idle process kept more memory (mean 175 MiB against 131). |
| Coarse clock only for the "is a step due" check | No faster, and idle memory worse (168 against 131). |
| Looking at 8, 16 or 32 spans, not 64 | No clear difference in speed or memory. |
| Medium slabs of 256 KiB, not 512 | 2 MiB less at peak on `medium`, but about 14% slower. |

*This step also claimed that `vec_grow` was level with jemalloc and that page faults might explain `large`. Step 6 found the first wrong, and the second at most a fifth of it.*

## Step 6: a tighter span search, and fewer looks at the clock

A sampling profile of `large` put about a quarter of the time in the search for a free span and 10% in reading the clock. The writes to the blocks, where page faults land, make up about a fifth of the gap to yimalloc. The benchmark writes only the first and last byte of each block, so its fault count says how much address space was reused.

- **Span search.** Length, purged and address are packed into one number, and the least wins. The choice is the same.
- **Clock.** While a sweep was under way, every slow trip read the clock to see if the next step was due: 74,000 reads in 2 million operations of `medium`. It now looks after 1, 2, 4 trips and so on, up to 64, and starts again at 1 when a step was due. A quiet program still gets a step on every trip.

CPU milliseconds, median of 40 shuffled runs (`bench/shuffle.py`):

| | step 5 | step 6 | yimalloc |
|---|---|---|---|
| `large` | 59.6 | **54.2** | 41.1 |
| `medium` | 116.3 | **103.2** | 126.1 |

- Other loads are level. Across the suite, 0.69x jemalloc (core), against 0.70 for step 5, 0.82 yimalloc and 0.83 mimalloc in the same run. The machine was noisy that day.
- Code size is unchanged at 47.6 KB. Pauses and memory return are level with step 5.
- All five feature modes pass. A new test covers a flaw in the first version, which gave up after 64 spans even if none had fitted; it fails with the flaw put back.

**`vec_grow` is about 12% behind jemalloc.** Over 60 shuffled runs: 63.9 against 57.0 ms at the median, 47.7 against 42.9 at best. ralloc runs 11% fewer instructions there and has as many simulated cache misses, and mimalloc is 21% behind. A guess, not tested: it grows eight vectors side by side, and mimalloc-shaped allocators place their buffers at the same offset within a page, which processors handle badly.

## Step 7: medium blocks no longer line up

**The guess from step 6 holds.** Every 16 or 32 KiB block started at offset 0 of an OS page. A toy allocator, in which only that offset changed, ran the `vec_grow` loop 11% faster with buffers 64 bytes apart (median 46.0 against 51.7 ms, 40 shuffled runs). jemalloc varies the offset of blocks from 16 KiB up.

**What.** Blocks over 8 KiB, up to 64 KiB, are spaced by their size plus one cache line. Most classes have room to spare at the end of a slab. The 10, 16, 32 and 64 KiB classes hold one block fewer.

CPU milliseconds, median of 40 shuffled runs:

| | step 6 | step 7 | jemalloc | yimalloc |
|---|---|---|---|---|
| `vec_grow` | 62.8 | **54.9** | 56.7 | 56.0 |
| `medium` | 87.7 | **76.2** | 416.5 | 107.9 |
| `large` | 47.5 | 48.0 | 127.9 | 34.3 |

Across the suite, 0.66x jemalloc (core), against 0.68 for step 6, 0.85 yimalloc and 0.86 mimalloc in the same run. The worst load is `vec_grow` at 1.04, which is within noise.

The price:

- **Memory.** `medium` peaks at 24.1 MiB, from 22.9.
- **Page-aligned blocks.** They used to be aligned for free, and now take a bigger block and use the aligned part of it. Over 48 KiB they get a 64 KiB slice each. On random 16, 32 and 64 KiB blocks (`paged`), the peak is 14.9 MiB against 13.6 before, and 117 ns against 177. jemalloc and yimalloc peak at 14.7 and 15.0.
- **Code.** 180 bytes more, at 47.8 KB.

Pauses and memory return are level with step 6, and all five feature modes pass. One older test read the last byte of a freed block, which now shares an OS page with the next block, and was changed to read the last whole page.

## Step 8: fewer clock reads for large blocks, and giving them back

**Clock.** Each free of a large block read the clock, 12% of `large`. In a run of frees less than 1 ms apart, one in eight now does. A span freed without a look is stamped by the first pass that finds it: late, which is safe, and never early, which step 5 showed is not.

**Large blocks came back late.** New measurements (`rss_big_*`) free 226 MiB of blocks of 64 KiB to 2 MiB. After 1.5 s ralloc still had all of it, and it took up to 5 s to start. The frees all fell within the 1 ms rest after the first, and light work seldom reaches the slow path. Now, when a segment empties, the rest ends and a sweep is due. A program that took a segment within the last 10 ms is taken to be cycling, and is left alone.

MiB left 1.5 s after freeing 226 MiB of large blocks:

| | step 7 | step 8 | jemalloc | mimalloc | yimalloc |
|---|---|---|---|---|---|
| all, light work | 226 | **4** | 153 | 249 | 117 |
| all, then idle | 226 | 226 | 153 | 249 | 116 |
| 95% at random, light work | 226 | 226 | 185 | 249 | 129 |

The last row falls to 17 MiB by 5 s. The middle one stays: a process that stops dead makes no call to do the work in.

**Speed.** `large` is about 8% faster (median of 40 shuffled runs, 39.6 against 43.1 ms; yimalloc 31.2). Across the suite 0.66x jemalloc, level with step 7. `paged` is no slower, and pauses are level over 14 shuffled runs. The code grew by about 350 bytes. All five feature modes pass.

Tried and dropped:

| idea | result |
|---|---|
| Setting a new page's flag without a locked exchange | No faster. The profile showed the lock waiting for earlier cache misses, which then wait elsewhere. |
| Skipping the clock for slabs too | Idle memory 6% worse over 40 runs. |
| Giving back at once whenever a segment empties | An idle process fell from 226 to 117 MiB, but `frames`, which takes and drops 96 MiB in a loop, took 98 ms and not 44. |
| Free spans binned by size | Not built. After step 6 the search is 10% of `large`. |

`frames`, median ms: ralloc 44, mimalloc 34, jemalloc 433, yimalloc 1,475.

*Two measurements changed in this step. `rss_idle` now times each free, which slows the loop enough for ralloc to keep pace: 71 MiB, for step 7 as well, where the older figures say 115 to 135. And the program that `codesize.sh` measures now makes page-aligned allocations: step 7 is 49.0 KB by that measure, and step 8 is 49.4.*

## Step 9: a busy slab no longer keeps its neighbour

**The flaw**, found by the first CI run. A free span had one age. A slab freed beside it merged with it, and the whole counted as just freed. So a program that kept taking and freeing slabs there kept all of it resident.

**What.** A free span now also remembers its cold part: the stretch that nothing has used since a given time. A merge keeps the cold part of the neighbour with more to give back, a carve only trims it, and it is purged from its far end, so no progress is lost. It fits in two fields that a free span had no use for.

MiB resident 1.5 s after freeing 19 MiB of large blocks, while taking and dropping some 2 MiB of small ones (`rss_busy`):

| | step 8 | step 9 | jemalloc | mimalloc | yimalloc |
|---|---|---|---|---|---|
| | 22 | **6** | 21–26 | 25 | 16 |

About 2.4 MiB of that is the program itself.

The price:

- **`large` is 4% slower** (median of 60 shuffled runs, 40.1 against 38.7 ms). Other loads, pauses and the other memory measurements are level.
- **Code.** 1.5 KB more, at 50.9 KB.

**Tests.** A model test makes 60,000 random takes, frees, growths and purges, and checks each against its own record of when every slice was last used. Five bugs planted in the new code were all caught. All five feature modes pass, and the unit tests passed 100 repeats on one to eight threads.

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

1. **Idle processes.** One that stops dead after freeing large blocks keeps them all. Needs a background thread, which is a decision for Giles.
2. **`medium` and `larson` at peak**: 24 MiB against yimalloc's 12, and 16 against 6.
3. **`large`**: 1.3x yimalloc.
4. **Large blocks freed at random** take up to 5 s to start going back.
5. **Less code.** 50.9 KB of machine code, and 14,500 lines of source to verify. Look for whole features a Rust-only allocator can drop.
6. **A real machine:** 8 or more cores, `perf`, and hugepages. Giving back 4 KiB pages may break up huge pages; untested here.
7. **Miri and loom** run in CI, over the OS layer, `ralloc-tiny` and the hand-over between threads. Cover more of the core, then the first proofs. `ralloc-tiny` is about 200 lines and would be a good first target for Verus.
