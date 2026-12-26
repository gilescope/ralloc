#!/usr/bin/env python3
"""Peak RSS, page faults and CPU per workload. usage: peaks.py alloc,... [workload,...] [reps]"""
import os, subprocess, sys
H = os.path.dirname(os.path.abspath(__file__))
al = sys.argv[1].split(",")
W = (sys.argv[2] if len(sys.argv) > 2 else "slots_cold,medium,large,burst,app,prodcons,larson,threads").split(",")
reps = int(sys.argv[3]) if len(sys.argv) > 3 else 5
def once(a, w):
    r, wr = os.pipe()
    pid = os.fork()
    if not pid:
        os.dup2(wr, 1); os.execv(f"{H}/bin/{a}", [a, w])
    os.close(wr); out = os.fdopen(r).read().split(); _, st, ru = os.wait4(pid, 0)
    assert st == 0, (a, w, st)
    return float(out[0]), float(out[1]) / 1024, ru.ru_minflt
res = {(a, w): [] for a in al for w in W}
for i in range(reps):
    for w in W:
        for a in al[i % len(al):] + al[:i % len(al)]: res[a, w].append(once(a, w))
print("best ns/op, median peak MiB, median faults")
print(" " * 10 + "".join(f"{w:>22}" for w in W))
for a in al:
    print(f"{a:10}" + "".join("{:>22}".format("{:.1f} {:.1f} {}".format(min(x[0] for x in v), sorted(x[1] for x in v)[reps // 2], sorted(x[2] for x in v)[reps // 2])) for w in W for v in [res[a, w]]))
