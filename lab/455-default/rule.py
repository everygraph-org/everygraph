import sys, statistics as st, matrix as m
rows = m.load(sys.argv[1:]); vs = list(dict.fromkeys(v for g in rows for v in rows[g]))
print("below the best by more than the spread (S: larger of the two ranges over the seeds), told apart (T), cost range")
for v in vs:
    S, T, n, cost = [], [], 0, []
    for g in rows:
        s = rows[g].get(v)
        if not s or not m.refs[g] or len(s) < 3: continue
        n += 1; q = [r["modularity"] for r in s.values()]
        b = max(m.refs[g].values(), key=st.mean)[:7]; d = st.mean(b) - st.mean(q)
        if d > max(max(q) - min(q), max(b) - min(b), 1e-9): S.append(f"{g}({d*1e5:.0f}>{max(max(q) - min(q), max(b) - min(b))*1e5:.0f})")
        if d > 0 and m.p(q, b) < .0101: T.append(g)
        base = next(iter(rows[g].values())); k = [x for x in s if x in base]
        c = lambda r: r.get("instructions") or min(r["seconds_all"])
        if k: cost.append(st.median(c(s[x]) / c(base[x]) for x in k))
    print(f"{v:14} n={n} S={len(S)} T={len(T)} cost {st.geometric_mean(cost):.2f} [{min(cost):.2f} {max(cost):.2f}]  ", *S)
