# ralloc

A memory allocator for Rust, written in Rust. It aims to be faster than jemalloc across many styles of allocation, and to give memory back to the OS when a program is done with it.

[![CI](https://github.com/gilescope/ralloc/actions/workflows/ci.yml/badge.svg)](https://github.com/gilescope/ralloc/actions/workflows/ci.yml)

**Status: experimental.** It is not on crates.io, has run only on small machines, and nothing in it is formally verified yet. That is planned: see [the plan](docs/PLAN.md).

## Use

```rust
#[global_allocator]
static ALLOC: ralloc::Ralloc = ralloc::Ralloc;
```

Clone the repository and depend on it by path:

```toml
[dependencies]
ralloc = { path = "../ralloc/crates/ralloc" }
```

A `git = "…"` dependency does not work: this repository uses SHA-256 object names, which cargo (1.101) cannot fetch.

It needs Rust 1.88 or later. It is developed and tested on x86-64 Linux; the code for other systems comes from upstream and has not been tested here.

### WebAssembly

The `z` feature puts code size first. `Ralloc` becomes a separate small allocator that adds about 1 KB to a module, where Rust's default adds 7.7 KB. Builds without `z` are unaffected.

```toml
[target.'cfg(target_family = "wasm")'.dependencies]
ralloc = { path = "../ralloc/crates/ralloc", features = ["z"] }
```

## How it compares

CPU time over ten loads, relative to jemalloc. Lower is better.

| ralloc | rimalloc | mimalloc | snmalloc | yimalloc |
|---|---|---|---|---|
| **0.66** | 0.79 | 0.82 | 0.82 | 0.83 |

MiB still resident 1.5 s after freeing 226 MiB of blocks of 64 KiB to 2 MiB:

| | ralloc | yimalloc | jemalloc | mimalloc |
|---|---|---|---|---|
| with light work going on | **4** | 117 | 153 | 249 |
| process then idle | 226 | **116** | 153 | 249 |

These are our own benchmarks, with each allocator's default settings, on a shared cloud VM with two cores. Repeats vary by 20% or so, and nothing has been measured beyond two threads. Please measure your own program.

Known weak spots:

- A process that stops dead after freeing large blocks keeps them, because memory goes back during calls to the allocator and there is no background thread.
- Free memory beside slabs that keep being freed and reused can stay resident.
- Peak memory on medium blocks is about twice yimalloc's.
- yimalloc is about 1.3x faster on large blocks.

The [climb log](docs/CLIMB.md) has every step, including what did not work.

## How it works

ralloc is shaped like mimalloc: each thread has its own heap of slabs, and frees from other threads are handed over without locks. On top of that, it:

- gives back OS pages inside slabs that are still in use;
- hands freed blocks out again in address order, for locality;
- does its tidying in steps of a few microseconds, not in long pauses;
- spaces medium blocks so that they do not compete for the same cache sets.

| crate | |
|---|---|
| `crates/ralloc` | the public API |
| `crates/ralloc-core` | the allocator, which holds nearly all the `unsafe` |
| `crates/ralloc-tiny` | the small allocator behind `z` |

## Develop

```sh
cargo test --release -p ralloc-core                                  # also with the feature sets in ci.yml
RUSTFLAGS="--cfg loom" cargo test --release -p ralloc-core --test loom_xthread
bench/build.sh jemalloc ralloc && bench/run.py 9 jemalloc,ralloc     # CPU time
bench/shuffle.py jemalloc,ralloc vec_grow 40                         # to settle small differences
```

## Credits and licence

ralloc is forked from [rusty_alloc](https://github.com/remade-with-rust/rusty_alloc) 2.8.0, a Rust remake of Microsoft's [mimalloc](https://github.com/microsoft/mimalloc). Both are MIT licensed, and so is ralloc: see [LICENSE](LICENSE) and [NOTICE.md](NOTICE.md).
