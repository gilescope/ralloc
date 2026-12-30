#!/usr/bin/env bash
# Fails if the `z` allocator adds more than LIMIT bytes to a module, over one that never frees. No wasm-opt.
set -euo pipefail
cd "$(dirname "$0")"
LIMIT=${1:-1300}
size() {
  cargo build -q --locked --target wasm32-unknown-unknown --release --features "size,$1"
  wc -c < target/wasm32-unknown-unknown/release/wasm_bench.wasm
}
none=$(size bump)
z=$(size ralloc-z)
echo "ralloc z adds $((z - none)) bytes, of at most $LIMIT"
[ $((z - none)) -le "$LIMIT" ]
