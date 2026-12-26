#!/usr/bin/env python3
"""Walk cost of structures by allocator. usage: locality.py [reps] [allocator,...]"""
import os, subprocess, sys
H = os.path.dirname(os.path.abspath(__file__))
reps = int(sys.argv[1]) if len(sys.argv) > 1 else 5
al = (sys.argv[2] if len(sys.argv) > 2 else "jemalloc,mimalloc,snmalloc,yimalloc,rimalloc,base,ralloc").split(",")
L = "loc_list_fresh loc_list_aged loc_list_frag loc_record_aged loc_record_frag loc_tree_frag".split()
r = {(a, w): [] for a in al for w in L}
for _ in range(reps):
    for w in L:
        for a in al:
            o = subprocess.run([f"{H}/bin/{a}", w], capture_output=True, text=True, check=True).stdout.split()
            r[a, w].append([float(x) for x in o])
print("walk ns / build ns / same-page pct / near-forward pct / pages per 1000 nodes (best of %d)" % reps)
print(f"{'':10}" + "".join(f"{w[4:]:>30}" for w in L))
for a in al:
    c = []
    for w in L:
        v = r[a, w]
        c.append(f"{min(x[0] for x in v):.2f}/{min(x[1] for x in v):.1f}/{v[0][2]:.0f}/{v[0][3]:.0f}/{v[0][4]:.0f}")
    print(f"{a:10}" + "".join(f"{x:>30}" for x in c))
