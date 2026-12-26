#!/usr/bin/env bash
# Builds each allocator into out/: NAME.size.wasm (opt-level z, probe only) and NAME.wasm (opt-level 3).
# Needs a rustc with the wasm32-unknown-unknown target (set RUSTC to choose one) and wasm-opt.
set -uo pipefail
cd "$(dirname "$0")"; mkdir -p out
T=wasm32-unknown-unknown
opt() { wasm-opt --enable-bulk-memory --enable-sign-ext --enable-mutable-globals --enable-nontrapping-float-to-int --enable-multivalue --enable-reference-types "$@"; }
for a in ${@:-bump ralloc-z lol alloc_cat wee talc rlsf dlmalloc wasmalloc ralloc}; do
  f=$a; [ "$a" = dlmalloc ] && f=
  cargo build -q --target $T --release --features "size,$f" 2>out/$a.log && opt -Oz target/$T/release/wasm_bench.wasm -o out/$a.size.wasm 2>>out/$a.log &&
  cargo build -q --target $T --profile fast --features "$f" 2>>out/$a.log && opt -O3 target/$T/fast/wasm_bench.wasm -o out/$a.wasm 2>>out/$a.log ||
  echo "FAIL $a: $(grep -m1 -iE '^error|fatal' out/$a.log)"
done
