#!/usr/bin/env python3
"""CPU ms per run, in shuffled order. usage: shuffle.py alloc,... workload,... [reps]"""
import os, random, statistics, subprocess, sys, resource
H = os.path.dirname(os.path.abspath(__file__))
al, W, reps = sys.argv[1].split(","), sys.argv[2].split(","), int(sys.argv[3]) if len(sys.argv) > 3 else 40
def cpu():
    r = resource.getrusage(resource.RUSAGE_CHILDREN)
    return (r.ru_utime + r.ru_stime) * 1000
for w in W:
    d = {a: [] for a in al}
    for _ in range(reps):
        for a in random.sample(al, len(al)):
            t = cpu(); subprocess.run([f"{H}/bin/{a}", w], stdout=subprocess.DEVNULL, check=True); d[a].append(cpu() - t)
    for a in al:
        v = sorted(d[a]); print(f"{w:12}{a:12} min {v[0]:7.1f}  q1 {v[len(v)//4]:7.1f}  median {statistics.median(v):7.1f} ms")
