import json, sys, lzma, glob, os, collections, statistics as st
refs = collections.defaultdict(lambda: collections.defaultdict(list))
W = os.environ["EVERYGRAPH_SCRATCH"] + "/wt-455-the-default-and-the-quality-mode/bench/results/quality/exploratory/*.xz"
for f in glob.glob(W):
    for l in lzma.open(f, "rt"):
        r = json.loads(l)
        if r["row"] == "partition" or "seed" in r and "modularity" in r:
            if not r["tool"].startswith("everygraph") and "optimal" not in r["tool"]: refs[r["graph"]][r["tool"]].append(r["modularity"])
rows = collections.OrderedDict()
for f in sys.argv[1:]:
    for l in open(f):
        r = json.loads(l); rows.setdefault(r["graph"], collections.OrderedDict()).setdefault(r["variant"], {})[r["seed"]] = r
for g, vs in rows.items():
    base = next(iter(vs.values()))
    best = max(((st.mean(q), t, min(q), max(q)) for t, q in refs[g].items()), default=None)
    print(f"\n## {g}  best ref: {best and '%s %.5f [%.5f %.5f]' % (best[1], best[0], best[2], best[3])}")
    print(f"{'variant':22} {'mean Q':>8} {'min':>8} {'max':>8} {'-ref':>8} {'instr':>6} {'sec':>6} {'comm':>7} {'<10':>6} sweeps lev")
    for v, s in vs.items():
        q = [r["modularity"] for r in s.values()]
        both = [k for k in s if k in base]
        ratio = lambda key: st.median(key(s[k]) / key(base[k]) for k in both) if both else 0
        ins = ratio(lambda r: r["instructions"]) if "instructions" in next(iter(s.values())) else 0
        sec = ratio(lambda r: min(r["seconds_all"]))
        m = lambda key: st.median(key(r) for r in s.values())
        print(f"{v:22} {st.mean(q):8.5f} {min(q):8.5f} {max(q):8.5f} {st.mean(q)-best[0] if best else 0:+8.5f} {ins:6.2f} {sec:6.2f} {m(lambda r: r['communities']):7.0f} {m(lambda r: r['small']):6.0f} {m(lambda r: sum(x['sweeps'] for x in r['stats'])):4.0f} {m(lambda r: len(r['stats'])):4.0f}  n={len(q)}")
