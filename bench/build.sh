#!/usr/bin/env bash
# Builds one binary per allocator into bench/bin.
set -uo pipefail
cd "$(dirname "$0")"; mkdir -p bin
for a in ${@:-system jemalloc mimalloc snmalloc rimalloc yimalloc rusty psrusty allox rsn rmi sefer ralloc}; do
  f=(--features "$a"); [ "$a" = system ] && f=()
  if cargo build -q --release "${f[@]}" 2>bin/$a.log; then cp target/release/ralloc-bench bin/$a; echo "ok   $a"
  else echo "FAIL $a: $(grep -m1 -E '^error' bin/$a.log)"; fi
done
