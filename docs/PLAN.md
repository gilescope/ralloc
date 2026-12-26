# ralloc: plan

Status: draft 2, 2026-12-26.

**Changed direction:** ralloc now starts from the fastest pure-Rust allocator measured, a fork of rusty_alloc 2.8.0, and climbs from there. Results are in `CLIMB.md`. This affects the plan in three ways:

- Section 4 is no longer the starting design. The base is mimalloc-shaped, with free lists inside blocks. D2 (bitmaps) and D4 (`fetch_or` remote frees) become experiments that must beat it. D6 (page-aware return) has a first version working.
- The base has about 820 lines mentioning `unsafe` in 14,500 lines of code, all in `ralloc-core` but not in a small part of it. Shrinking that is now work to schedule, not something we get by design.
- Verifying a mimalloc-shaped allocator is a known quantity: both Verus and Rattle have one to learn from.

## 1. Goals

1. Pure Rust, exposed as `GlobalAlloc`, for Rust programs.
2. All `unsafe` confined to one inner crate, with that crate's constraints machine-checked.
3. Faster than jemalloc across a broad set of workloads.
4. Give unused memory back to the OS promptly.

Assumed non-goals for v1: C `malloc` ABI as a product, 32-bit, Windows, `no_std` targets without an MMU, hardened-allocator features.

### Success criteria

| Goal | Measure | Target |
|---|---|---|
| Speed | geomean vs jemalloc 5.4.0 over the suite | at least 5% faster |
| Breadth | worst single benchmark vs jemalloc | no more than 5% slower |
| Footprint | RSS integrated over time (MiB·s) | no worse than jemalloc on geomean |
| Return | RSS 1 s after freeing everything | within 10% of live + metadata |
| Pauses | slowest calls, on a large sparse heap | p99.99 no worse than jemalloc; no work that grows with the heap |
| Code size | the `z` feature on wasm | under 1 KB, at no cost to the general allocator |
| Safety | theorems T1–T6 (section 5) | verified in CI, no unproved holes |

mimalloc v3 is the stretch baseline. Beating jemalloc alone is no longer rare, so it is a weak claim by itself.

## 2. What the literature says

Read depth: **F** = queried the full text, **R** = read the repo, **S** = abstract or search extract only. S items need a proper read before we lean on them.

### Performance

| Source | Finding | Consequence |
|---|---|---|
| [Characterizing a Memory Allocator at Warehouse Scale](https://zzhou612.com/publication/2024-asplos-malloc/2024-asplos-malloc.pdf), ASPLOS'24 (F) | malloc is about 4.3% of fleet cycles. 53% of that is the per-CPU cache; an mmap refill costs about 12.9 µs against about 3.1 ns for a cache hit. Fragmentation is mostly external. | Application-level wins will be single digits. Placement matters as much as fast-path instructions. |
| [BatchIt](https://www.microsoft.com/en-us/research/publication/batchit-optimizing-message-passing-allocators-for-producer-consumer-workloads-an-intellectual-abstract/), ISMM'24 (S) | Batching remote frees per slab gives over 20% on some producer-consumer loads. | Batch remote frees by slab. |
| [Are Your Epochs Too Epic?](https://arxiv.org/html/2401.11347v1), PPoPP'24 (S) | Large batch frees interact badly with popular allocators. | Add an epoch-reclamation benchmark (crossbeam-style). |
| [SpeedMalloc](https://arxiv.org/html/2508.20253v1), 2025 (S) | Proposes a helper core for allocator metadata; attributes gains to less cache pollution. | Keep metadata dense and off the user's cache lines. The hardware part is not usable. |
| [Exgen-Malloc](https://arxiv.org/pdf/2510.10219), 2025 (S) | A single-threaded design beats multi-threaded allocators on single-threaded code. | Thread-local paths must contain no atomics RMWs. |
| [SJMalloc](https://arxiv.org/html/2410.17928), 2024 (S) | Out-of-band metadata can be competitive on speed. | Supports the bitmap design below. |
| [Reconsidering "Reconsidering Custom Memory Allocation"](https://arxiv.org/html/2605.17119v1), ISMM'26 (S) | Fragmented heaps can slow naive allocation by up to 2x. | Benchmark on aged heaps, not only fresh ones. |

### Returning memory

[Lost Bytes](https://www.ibr.cs.tu-bs.de/vss/Publications/2026/fistanto_26_lost_bytes.pdf), PLOS'26 (F), is the most relevant paper to goal 4. It measures musl's mallocng only. Up to 75% of hole bytes stayed resident (LuaJIT). Causes are blocks straddling page boundaries, live neighbours on a page, and deliberate hoarding. It recommends page-aligned block placement and tracking free *pages*, not only free slots. It also notes that eager return is costly because of TLB shootdowns.

Comparison points: jemalloc waits 10 s by default before purging; [mimalloc v3](https://github.com/microsoft/mimalloc) waits 1 s.

There is a real tension with hugepages: returning 4 KiB pages breaks up 2 MiB ones. Resolution: fill nearly full chunks first, prefer returning whole 2 MiB chunks, and return smaller runs only after a longer delay.

### Verification

| Source | Finding |
|---|---|
| [Verus, SOSP'24](https://www.chajed.io/papers/verus:sosp2024.pdf) (F) | Verified concurrent mimalloc port: 3.1K lines of code, 13.7K of proof, about a minute to check. No realloc, aligned allocation, or sizes over 128 KiB. 2–14x slower than mimalloc on allocation-heavy benchmarks; completes 8 of 19. |
| [VerusBelt](https://dl.acm.org/doi/pdf/10.1145/3808325), PLDI'26 (S) | Soundness proof for a significant subset of Verus, including the ghost types we would use. |
| [Verifying a Memory Allocator for Rust](https://zenodo.org/records/21719846) and [a hypervisor allocator](https://repositum.tuwien.at/handle/20.500.12708/230520), both FMCAD'26 (S) | The first verifies a TLSF allocator; the second uses Verus and links verified code to deployable code. |
| [Aeneas for crypto](https://arxiv.org/html/2609.15648v1), 2026 (S) | Aeneas does not support raw pointers, interior mutability or concurrency. |
| Verus `main`, 2026-12-23 (R) | The atomics in `vstd/atomic.rs` all execute as `SeqCst`. |

### Closest prior art: Rattle's own heap

[Rattle](https://github.com/anthropics/rattle) (R), published 2026-12-17, is a Rust-like language with contracts and verified `unsafe`. Its standard library already contains a **verified, multi-threaded, mimalloc-derived allocator** in `rattle/library/heap`. Read it before writing any proof here.

Its README is frank about memory return, which is where ralloc can differ:

- Up to 64 empty segments (128 MiB) stay mapped, and an idle program keeps them.
- Freed large blocks stay resident for reuse, up to 880 MiB.
- No proof bounds memory or time, and no contract rules out a leak.
- It is not usable from ordinary Rust programs as it stands.

### Also close: rimalloc

[rimalloc](https://github.com/moggedhedien/rimalloc) (R) is a pure-Rust mimalloc v2 port with Lean proofs, loom, Miri and fuzzing. It reports beating C mimalloc on its own microbenchmarks.

Its Lean proofs cover *models* of the arithmetic and invariants, tied to the Rust by test vectors and debug assertions. They are not proofs about the pointer code. `unsafe` appears on 215 lines across 14 of its 21 source files.

[yimalloc](https://github.com/helloyigoza/yimalloc) (S) and others also claim to beat jemalloc, on self-reported numbers.

**So neither "fast pure-Rust allocator" nor "verified allocator" is new.** The gap is one that is usable from ordinary Rust, verified at the pointer level, fast against tuned C allocators, and prompt at returning memory page by page. I found nothing that has all four.

## 3. Architecture

```
ralloc          #![forbid(unsafe_code)]   public type, config
ralloc-policy   #![forbid(unsafe_code)]   size classes, slab choice, purge timing
ralloc-core     the only unsafe           region, slabs, remote frees, GlobalAlloc impl
```

`ralloc-core` rules:

- Its public API must be sound for **any** safe caller. Verus `requires` clauses are not enforced on unverified callers, so they may not carry safety at this boundary.
- A bad policy may waste memory or run slowly. It may not cause UB.
- Ownership is by move-only tokens (`Block`, `Slab`, `PageRun`). Policy never sees a raw pointer.
- `unsafe impl GlobalAlloc` lives here, generic over the policy.
- OS calls sit in one small `os` module with trusted specs.
- No panics reach the `GlobalAlloc` boundary, and nothing allocates internally.

## 4. Core design

**D1. One reserved virtual region.** Reserve a large range up front (for example 1 TiB, falling back to smaller) and index metadata by `(ptr - base) >> shift`. All pointers share one provenance, there is no pointer-mask header lookup, and whole 2 MiB chunks can be released because no header lives inside them. Risks: `RLIMIT_AS`, strict overcommit, a heap-size cap.

**D2. Out-of-band bitmaps, not in-block free lists.** Allocation is find-first-set on a thread-local 64-bit word, then `base + bit * stride`.
- Nothing is stored in free blocks, so freeing never dirties a page we want to return.
- Use-after-free in user code cannot corrupt allocator metadata.
- Proofs avoid reasoning about links threaded through untyped memory.
- **[hypothesis]** It keeps up with mimalloc's free lists. Risks are losing LIFO cache reuse and an extra metadata miss on free.

**D3. Use the `Layout` on free.** Rust passes size and alignment to `dealloc`; C does not. Size class and the large/small split need no lookup.

**D4. Remote free is one `fetch_or`.** Each slab has a remote bitmap on its own cache lines. The freeing thread sets a bit; the owner collects with `swap(0)`. There is no list and no ABA problem. A one-entry per-thread buffer merges bits for the same word, which is the BatchIt idea.

**D5. Shared atomics are RMWs and loads only.** Verus's library atomics are `SeqCst`. On x86-64, a `SeqCst` RMW or load compiles to the same instructions as the acquire/release version; only plain stores cost more. Avoiding shared stores lets us ship the exact orderings the proof covers at no x86 instruction cost. AArch64 may pay something, so measure it.

**D6. Page-aware return.**
- Track live blocks per page, not just per slab.
- Choose slab sizes and strides to limit page straddling.
- Purge order: whole free 2 MiB chunks, then free slabs, then free page runs inside slabs.
- Decay-based timing, starting at 1 s for chunks and tuned from there.

**D7. Large allocations.** Page runs from the region up to a threshold. Above it, use a dedicated `mmap`, freed immediately with `munmap` and grown with `mremap`, which suits large `Vec` growth. `Layout` tells `dealloc` which path was used.

**D8. Thread-local caches, not rseq.** Per-CPU caches save memory with many threads, but need assembly critical sections that Verus cannot see, and [rseq is in flux](https://lwn.net/Articles/1070072/). Revisit after v1.

## 5. Verification

| | Theorem |
|---|---|
| T1 | Live blocks never overlap each other or metadata |
| T2 | Every block satisfies the requested size and alignment |
| T3 | Each slot is exactly one of: free, live, or remotely freed and pending |
| T4 | A purge never touches a page containing a live block |
| T5 | Each remote free is collected exactly once |
| T6 | Size-class mapping is total, monotone, and bounds internal waste |

### Verus or Rattle?

Both can verify the `unsafe` core. They fail in different places.

| | Verus | Rattle |
|---|---|---|
| Proof is about | the Rust source that rustc compiles | Rattle's MIR, not rustc's |
| Atomics | sequentially consistent only | acquire/release modelled; `Relaxed` treated as acquire/release |
| Rust aliasing rules | not checked; use Miri | no aliasing model; use Miri |
| Platforms | wherever rustc targets | x86-64 Linux |
| Use from a Rust program | direct | needs a generated `.rs`; verified FFI is missing |
| Trusted solver | Z3 and Verus's encoding | AnTT's kernel, front end, machine model |
| Proof size, existing allocator | 4.3 lines per line of code | about 7 lines per line (`library/heap`, my raw line count) |
| Status | active | research preview: "Not maintained" |
| Setup | a binary release | 4–6 h bootstrap on 12 cores, 32 GiB RAM |

**Compiling one source as both Rust and Rattle.** Rattle accepts ordinary `.rs` files through its Rust dialect, but they may not contain contracts, and an allocator's `unsafe` needs contracts. So the workable direction is:

1. Write the core as `.rt` with `#![dialect(Rust)]` and contracts.
2. Erase contracts and ghost code to produce `.rs`.
3. Build the `.rs` with rustc, and check it with Miri, loom and fuzzing.

The eraser, and the assumption that both compilers agree on the shared subset, become trusted. Rattle documents that its front end silently miscompiles some programs, so this gap is real. The subset also excludes `asm!`, unions and `static mut`. Page purging needs `madvise`, which I did not find in Rattle's library, so it may have to enter as an axiom.

**Recommendation:** Verus for the shipped core, because its proof is about the code users run. Write the core in the plain subset both accept, and trial Rattle on one module: the remote-free bitmap (D4), where its acquire/release model covers something Verus's library does not. M1 compares the two on that module, and we switch if Rattle clearly wins.

### Other checks

- **Aeneas/Lean** for `ralloc-policy`, optionally. The crate is safe and sequential, so it fits, and it is a use for your fork. T6 goes through the core's tool first.
- **loom** on the same remote-free code, **Miri** on the whole crate, and **differential fuzzing** against a shadow model.

**Trusted, not proven:** OS call specs, thread-local setup and teardown, fork handling, the verifier, rustc and LLVM. Callers must also honour the `GlobalAlloc` contract.

**Not claimed:** speed, RSS bounds, or progress.

## 6. Benchmarks

- **Baselines, pinned:** jemalloc 5.4.0 (default and tuned: background thread, HPA), mimalloc v3.7.3, snmalloc, tcmalloc, glibc, rimalloc.
- **mimalloc-bench** through a separate test-only C shim. The shim lacks sized free, so it understates us.
- **Rust workloads:** serde_json, rustc or cargo check, a tokio server, polars or datafusion, crossbeam-epoch churn.
- **Shapes:** single-thread churn, producer-consumer, thread churn, more threads than cores, aged heap, burst then idle, realloc growth.
- **Report:** wall time, p99 latency, peak RSS, RSS·time, TLB misses, syscalls.

**Build and CI: EarthBuild**

One `Earthfile` holds every check, so CI and local runs execute the same targets. Planned targets: `+lint`, `+test`, `+miri`, `+loom`, `+verify`, `+unsafe-audit`, `+icount`, `+bench`, `+fuzz`, with `+ci` running the per-PR set. The GitHub workflow only installs `earth` and calls `+ci`. Verifier versions are pinned in the image. A Rattle toolchain image, if adopted, is built rarely and pulled by digest because of its bootstrap time. Wall-clock benchmarks run on the dedicated machine, not shared runners.

- Every PR: fmt, clippy, tests, Miri, loom, proofs, a check that `unsafe` exists only in `ralloc-core`, and instruction-count regression limits.
- Nightly: fuzzing and wall-clock runs on **dedicated hardware**. Shared runners are too noisy for wall-clock gates.

## 7. Milestones

| | Work | Exit criterion |
|---|---|---|
| M0 | Harness and baselines (done), fork of the best base (done), Earthfile, results on a real machine | At least 10% faster than jemalloc on small-object benchmarks. Met on a 2-vCPU VM only. |
| M1 | `ralloc-core`, single-threaded; remote-free module in both Verus and Rattle | T1–T3 and T6 verified; within 5% of the spike; verifier chosen |
| M2 | Remote frees, thread exit, slab adoption | T5 verified; loom clean; producer-consumer beats jemalloc |
| M3 | Page-aware return | T4 verified; return target met |
| M4 | Large allocations, realloc, alignment | Full suite runs |
| M5 | Tuning, AArch64, macOS, release | All section 1 criteria met |

M0 comes first because Verus-mimalloc is 2–14x slower than mimalloc itself on hot benchmarks. We need to know the design has speed to spare, and to write proofs around the fast code rather than the reverse.

## 8. Main risks

1. **Idle owners.** If a thread sleeps, slabs freed remotely stay stranded, which breaks goal 4. Options are a background thread, letting remote freers adopt slabs, or accepting it. This is the hardest open design problem and it affects T5.
2. **Proof cost.** Existing verified allocators needed roughly 4 to 7 lines of proof per line of code. D2 and D4 aim to lower that; M1 will show whether they do.
3. **Bitmaps lose to free lists.** M0 decides. The fallback is a small thread-local array in front of the bitmap.
4. **Verifier churn or abandonment.** Pin versions. Rattle's authors say it is not maintained, so depending on it could mean owning a fork.

## 9. Open decisions

1. Rust-only: does that mean `GlobalAlloc` only, as assumed, or also a drop-in C `malloc`?
2. Is a background thread acceptable? Without one, a fully idle process cannot return memory after the decay delay.
3. Platforms for v1: Linux x86-64 only, or AArch64 and macOS from the start?
4. Crate name: `ralloc` on crates.io is taken by Redox's old allocator, and `rallocator` is taken too. The repo name is unaffected.
5. Dedicated benchmark machine: which one?
