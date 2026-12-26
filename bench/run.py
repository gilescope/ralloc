#!/usr/bin/env python3
"""Runs every workload for every allocator, interleaved, one process each. Writes results.json.

usage: run.py [reps] [allocator,...] [workload,...]
"""
import signal; signal.signal(signal.SIGPIPE, signal.SIG_DFL)
import json, os, statistics as st, subprocess, sys, math
HERE = os.path.dirname(os.path.abspath(__file__))
SPEED = "churn slots_hot slots_cold medium large burst vec_grow realloc_big app prodcons larson threads".split()
MEM = "rss_all rss_idle rss_sparse".split()
ORDER = "jemalloc mimalloc snmalloc system rimalloc yimalloc rusty psrusty allox rsn rmi sefer step1 ralloc".split()
reps = int(sys.argv[1]) if len(sys.argv) > 1 else 5
allocs = sys.argv[2].split(",") if len(sys.argv) > 2 else [a for a in ORDER if os.path.exists(f"{HERE}/bin/{a}")]
loads = sys.argv[3].split(",") if len(sys.argv) > 3 else SPEED + MEM
res = {a: {w: [] for w in loads} for a in allocs}
fails = []
for r in range(reps):
    for w in loads:
        if w in MEM and r: continue
        k = r % len(allocs)
        for a in allocs[k:] + allocs[:k]:
            try:
                p = subprocess.run([f"{HERE}/bin/{a}", w], capture_output=True, text=True, timeout=60)
                if p.returncode: raise RuntimeError(f"exit {p.returncode} {p.stderr.strip()[-160:]}")
                res[a][w].append([float(x) for x in p.stdout.split()])
            except Exception as e:
                fails.append(f"{a}/{w}: {str(e)[:200]}")
json.dump(res, open(f"{HERE}/results.json", "w"))
sp = [w for w in loads if w in SPEED]
if sp:
    best = {a: {w: min((x[0] for x in res[a][w]), default=math.nan) for w in sp} for a in allocs}
    print("CPU time relative to jemalloc (min of %d; lower is better)" % reps)
    print(f"{'':10}" + "".join(f"{w[:9]:>10}" for w in sp) + f"{'GEO-CORE':>10}{'geo-all':>9}{'worst':>7}")
    for a in allocs:
        q = [best[a][w] / best[allocs[0]][w] for w in sp]
        ok = [x for x in q if x == x]
        # GEO-CORE leaves out the two loads that mostly time page faults and mremap, whose ratios span 100x.
        geo = lambda ws: math.exp(sum(math.log(best[a][w] / best[allocs[0]][w]) for w in ws) / len(ws)) if ws else math.nan
        fine = [w for w in sp if best[a][w] == best[a][w]]
        g, core = geo(fine), geo([w for w in fine if w not in ("large", "realloc_big")])
        print(f"{a:10}" + "".join(f"{x:10.2f}" for x in q) + f"{core:10.3f}{g:9.3f}{max(ok, default=math.nan):7.2f}" + ("" if len(ok) == len(q) else "  INCOMPLETE"))
    noise = [(max(x[0] for x in v) / min(x[0] for x in v) - 1) for a in allocs for w in sp if len(v := res[a][w]) > 1]
    if noise: print("spread max/min-1: median %.1f%%, p90 %.1f%%" % (100 * st.median(noise), 100 * sorted(noise)[int(.9 * len(noise))]))
    print("\npeak RSS MiB"); 
    for a in allocs: print(f"{a:10}" + "".join(f"{(min((x[1] for x in res[a][w]), default=math.nan))/1024:10.0f}" for w in sp))
if any(w in MEM for w in loads):
    print("\nRSS MiB: live / just freed / 1.5 s later")
    for a in allocs:
        print(f"{a:10}" + "  ".join(f"{w}: " + ("/".join(f"{x/1024:.0f}" for x in res[a][w][0][1:4]) if res[a][w] else "FAIL").rjust(14) for w in loads if w in MEM))
for f in sorted(set(fails)): print("FAIL", f, "x", fails.count(f))
