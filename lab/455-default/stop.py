import sys, statistics as st, matrix as m
from both import fam
from collections import defaultdict
F=["social","web","road","bipartite","weighted","directed","planted"]
def show(files, vs, base):
    rows=m.load(files); print(files)
    gs=[g for g in rows if all(v in rows[g] for v in vs) and g in fam]
    print(len(gs),"graphs"); print("  rule   "+" ".join(f"{f:>9}" for f in F)+"   sweeps  instr")
    for v in vs:
        d=defaultdict(list); sw=[]; ins=[]
        for g in gs:
            b=max(m.refs[g].values(),key=st.mean)[:7]; s=rows[g][v]
            d[fam[g]].append((st.mean(b)-st.mean(r["modularity"] for r in s.values()))*1e5)
            k=[x for x in s if x in rows[g][base]]
            f=lambda r: sum(e["sweeps"]*e["entries"] for e in r["stats"])
            sw.append(st.median(f(s[x])/f(rows[g][base][x]) for x in k))
            if all("instructions" in r for r in list(s.values())+list(rows[g][base].values())): ins.append(st.median(s[x]["instructions"]/rows[g][base][x]["instructions"] for x in k))
        print(f"{v:10}"+" ".join(f"{st.mean(d[f]):9.1f}" if d[f] else " "*9 for f in F)+f"   {st.geometric_mean(sw):.2f}  {st.geometric_mean(ins) if ins else 0:.2f} ({len(ins)})")
show(["s5-small.jsonl","s5-mid.jsonl"],["3","3 first.05","3 first.1"],"3")
show(["s3.jsonl"],["3","3 q.001","3 first.01","3 first.1"],"3")
show(["s4.jsonl"],["3 first.05","3 first.1","3 first.2"],"3 first.1")
show(["s9-small.jsonl","s9-mid.jsonl"],["c3","c3.2","c3.5"],"c3")
show(["s9-small.jsonl","s9-mid.jsonl"],["c3","c3.5"],"c3")
