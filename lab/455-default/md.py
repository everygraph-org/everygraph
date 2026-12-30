"""The tables of docs/FINDINGS.md from the rows of the last check."""
import sys, statistics as st, matrix as m
from both import fam
from check import p
rows=m.load(sys.argv[1:]); med=st.median; V=["0","1","c3","c2p.5"]
gs=sorted((g for g in rows if g in fam), key=lambda g:["social","web","road","bipartite","weighted","directed","planted"].index(fam[g]))
print("| Graph | Family | Best reference | Spread | Before | Before, no cap | **Now** | Two, prolonged |\n|---|---|---|--:|--:|--:|--:|--:|")
for g in gs:
    tool,b=max(m.refs[g].items(),key=lambda t:st.mean(t[1])); b=b[:7]; sp=2.7*st.stdev(b)
    if sp<1e-9: sp=0
    names={"networkit-leiden":"NetworKit Leiden","igraph-leiden":"igraph Leiden","leidenalg":"leidenalg","gve-leiden":"GVE-Leiden"}
    c=[]
    for v in V:
        q=[x["modularity"] for x in rows[g].get(v,{}).values()]
        if not q: c.append("—"); continue
        d=(st.mean(q)-st.mean(b))*1e5; t=f"{d:+.1f}".replace("-","−")
        if abs(d)<.05: t="0"
        if -d>max(sp*1e5,1e-4): t="**"+t+"**"
        if p(q,b)<.01: t+=" ≠"
        c.append(t)
    print(f"| {g} | {fam[g]} | {names[tool]} {st.mean(b):.5f} | {sp*1e5:.1f} | "+" | ".join(c)+" |")
print("\n| Graph | Q | Its σ | Instructions | Time | Peak memory | Sweeps of level 0 | Levels | Communities | Of under 10 nodes |\n|---|--:|--:|--:|--:|--:|--:|--:|--:|--:|")
for g in gs:
    a,b=rows[g]["0"],rows[g]["c3"]; k=[s for s in b if s in a]
    r=lambda f: med(f(b[s])/f(a[s]) for s in k); sw=lambda x: sum(e["sweeps"] for e in x["stats"] if e["level"]==0)
    two=lambda f: f"{med(f(a[s]) for s in k):,.0f} → {med(f(b[s]) for s in k):,.0f}"
    q=[x["modularity"] for x in b.values()]
    print(f"| {g} | {st.mean(q):.5f} | {st.stdev(q)*1e5:.1f} | {r(lambda x:x['instructions']):.2f} | {r(lambda x:min(x['seconds_all'])):.2f} | {r(lambda x:x['peak_reserved']):.2f} | {two(sw)} | {two(lambda x:len(x['level_sizes']))} | {two(lambda x:x['communities'])} | {two(lambda x:x['small'])} |")
print("\nfamily: instructions, time")
for v in V[1:]:
    out=[]
    for f in dict.fromkeys(fam[g] for g in gs):
        i=[];t=[];pk=[]
        for g in gs:
            if fam[g]!=f or v not in rows[g]: continue
            a,b=rows[g]["0"],rows[g][v]; k=[s for s in b if s in a]
            i.append(med(b[s]["instructions"]/a[s]["instructions"] for s in k)); t.append(med(min(b[s]["seconds_all"])/min(a[s]["seconds_all"]) for s in k)); pk.append(med(b[s]["peak_reserved"]/a[s]["peak_reserved"] for s in k))
        out.append((f,round(st.geometric_mean(i),2),round(st.geometric_mean(t),2),round(st.geometric_mean(pk),2)))
    print(v,out)
