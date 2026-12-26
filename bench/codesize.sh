#!/usr/bin/env bash
# Bytes of machine code that ralloc adds to a small native program, by function.
set -euo pipefail
cd "$(dirname "$0")"
cargo build -q --release --features ralloc --config 'profile.release.strip="none"' --target-dir target/size
nm -S -C --size-sort target/size/release/ralloc-bench |
  python3 -c 'import re,sys
r=[(int(p[1],16),p[3].strip()) for p in (l.split(None,3) for l in sys.stdin) if len(p)==4 and p[2] in "tTwW" and re.search(r"rusty_alloc|__rust_(de|re)?alloc",p[3])]
print(sum(n for n,_ in r),"bytes in",len(r),"functions")
for n,f in sorted(r,reverse=True)[:25]: print(f"{n:6} {f}")'
