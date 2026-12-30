import json,statistics as st,collections,sys,glob
import matrix as m
from both import fam
from check import p
rows=collections.defaultdict(lambda:collections.defaultdict(dict))
norm=lambda a:' '.join(sorted(x for x in (' '+a).split(' --') if x.strip()))
for f in glob.glob("s*.jsonl")+glob.glob("f-*.jsonl"):
    for l in open(f):
        r=json.loads(l); rows[r['graph']][norm(r['args'])][r['seed']]=r
for its in ("3",):
  A=f"iterations {its} levels 60 refine connected stop first:0.1"
  for B in (f"iterations {its} levels 60 refine random stop first:0.1",f"iterations {its} levels 60 stop first:0.1"):
    print(B)
    for g in rows:
        if g not in fam: continue
        a,b=rows[g].get(A,{}),rows[g].get(B,{}); k=sorted(set(a)&set(b))[:7]
        if len(k)<7: continue
        qa=[a[s]['modularity'] for s in k]; qb=[b[s]['modularity'] for s in k]
        ins=[b[s]['instructions']/a[s]['instructions'] for s in k if 'instructions' in a[s] and 'instructions' in b[s]]
        print(f"  {fam[g]:10}{g:26} random-connected {(st.mean(qb)-st.mean(qa))*1e5:8.1f}  p {p(qa,qb):.3f} instr {st.median(ins) if ins else 0:.2f} peak {st.median(b[s]['peak_reserved']/a[s]['peak_reserved'] for s in k):.2f}")
