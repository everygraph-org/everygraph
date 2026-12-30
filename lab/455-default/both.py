"""The rule of the choice on each batch of 7 seeds alone. A graph fails a variant when the mean of the best reference
is above that of the variant by more than the spread: the larger of the two ranges over 7 seeds. T: told apart, p < 0.01."""
import sys, statistics as st, matrix as m
from concurrent.futures import ProcessPoolExecutor
FAM = {"social": "karate ego-facebook com-youtube com-livejournal com-orkut", "web": "web-google", "road": "roadnet-ca europe-osm",
       "bipartite": "synth-bipartite-300x200 dblp-author-paper", "weighted": "w-karate wiki-clickstream", "directed": "soc-epinions1 cit-patents",
       "planted": "planted-20x100-80-8 lfr-0.2 lfr-0.4 lfr-0.6 lfr-0.7 nested-sbm-0.2 nested-sbm-0.4 nested-sbm-0.6 nested-sbm-0.7"}
fam = {g: f for f, gs in FAM.items() for g in gs.split()}
def judge(q, b):
    d, s = st.mean(b) - st.mean(q), max(max(q) - min(q), max(b) - min(b))
    return d, s, d > max(s, 1e-9), d > 0 and m.p(q, b) < .01
if __name__ == "__main__":
    rows = m.load(sys.argv[1:]); vs = list(dict.fromkeys(v for g in rows for v in rows[g])); base = vs[0]
    with ProcessPoolExecutor(12) as ex:
        jobs = {}
        for v in vs:
            for g in rows:
                if g not in fam: continue
                b = max(m.refs[g].values(), key=st.mean)[:7]
                for n, lo in (("A", 11), ("B", 21)):
                    q = [rows[g][v][s]["modularity"] for s in range(lo, lo + 7) if s in rows[g].get(v, {})]
                    if len(q) == 7: jobs[v, g, n] = ex.submit(judge, q, b)
        got = {k: f.result() for k, f in jobs.items()}
    c = lambda r: r["instructions"]
    for v in vs:
        cost = [st.median(c(rows[g][v][s]) / c(rows[g][base][s]) for s in rows[g][v] if s in rows[g][base]) for g in rows if v in rows[g] and set(rows[g][v]) & set(rows[g][base])]
        if not cost: continue
        print(f"\n{v}: cost {st.geometric_mean(cost):.2f} [{min(cost):.2f} {max(cost):.2f}] on {len(cost)} graphs")
        for n in "AB":
            r = {g: x for (w, g, k), x in got.items() if w == v and k == n}
            if not r: continue
            told = sorted({fam[g] for g, x in r.items() if x[3]})
            print(f"  {n}: {len(r)} graphs; told apart in {len(told)} of {len({fam[g] for g in r})} families {told}; below by more than the spread:",
                  ", ".join(f"{g} {x[0]*1e5:.1f}>{x[1]*1e5:.1f}" for g, x in r.items() if x[2]) or "none")
