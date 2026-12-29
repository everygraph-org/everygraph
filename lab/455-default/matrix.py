"""Variant x graph: (mean Q - best reference) in 1e-5, '*' below it by p<.01; then instructions or seconds as a ratio to the first variant."""
import json, sys, lzma, glob, os, collections, itertools, statistics as st
from math import comb
refs = collections.defaultdict(lambda: collections.defaultdict(list))
W = os.environ["EVERYGRAPH_SCRATCH"] + "/wt-455-the-default-and-the-quality-mode/bench/results/quality/exploratory/*.xz"
for f in glob.glob(W):
    for l in lzma.open(f, "rt"):
        r = json.loads(l)
        if "seed" in r and "modularity" in r and not r["tool"].startswith("everygraph") and "optimal" not in r["tool"]:
            refs[r["graph"]][r["tool"]].append(r["modularity"])
for f in glob.glob(os.environ["EVERYGRAPH_SCRATCH"] + "/lane455/refs-*.jsonl"):
    for l in open(f):
        r = json.loads(l)
        if "seed" in r and "modularity" in r: refs[r["graph"]][r["tool"]].append(r["modularity"])
def p(a, b):
    x = a + b; n = len(a); d = abs(st.mean(a) - st.mean(b)); s = sum(x); hit = 0
    for c in itertools.combinations(range(len(x)), n):
        t = sum(x[i] for i in c); hit += abs(t / n - (s - t) / len(b)) >= d - 1e-12
    return hit / comb(len(x), n)
def load(files):
    rows = {}
    for f in files:
        for l in open(f):
            r = json.loads(l); rows.setdefault(r["graph"], {}).setdefault(r["variant"], {})[r["seed"]] = r
    return rows
if __name__ == "__main__":
    rows = load(sys.argv[1:]); gs = list(rows); vs = list(dict.fromkeys(v for g in gs for v in rows[g]))
    short = {g: g.replace("nested-sbm-", "sbm").replace("planted-20x100-80-8", "planted").replace("synth-bipartite-300x200", "bip").replace("com-", "")[:8] for g in gs}
    print(f"{'':16}" + "".join(f"{short[g]:>9}" for g in gs))
    best = {g: max(((st.mean(q), t) for t, q in refs[g].items()), default=(0, None)) for g in gs}
    print(f"{'best':16}" + "".join(f"{best[g][0]:9.5f}" for g in gs))
    for what in ("Q", "cost", "comm"):
        print()
        for v in vs:
            out = ""
            for g in gs:
                s = rows[g].get(v)
                if not s: out += f"{'-':>9}"; continue
                if what == "Q":
                    q = [r["modularity"] for r in s.values()]
                    if not best[g][1]: out += f"{st.mean(q):9.5f}"; continue
                    ref = refs[g][best[g][1]][:7]
                    d = st.mean(q) - best[g][0]
                    mark = " "
                    if len(q) >= 3 and p(q, ref) < .0101: mark = "*" if d < 0 else "+"
                    out += f"{d*1e5:8.0f}{mark}"
                elif what == "cost":
                    b = rows[g][vs[0]]; k = [x for x in s if x in b]
                    c = lambda r: r.get("instructions") or min(r["seconds_all"])
                    out += f"{st.median(c(s[x]) / c(b[x]) for x in k):9.2f}" if k else f"{'?':>9}"
                else: out += f"{st.median(r['communities'] for r in s.values()):9.0f}"
            print(f"{v:16}{out}")
