"""The tables of the second pull request, from q-check, q-count, q-gamma, q-order and the references."""
import json,os,sys,random
from collections import defaultdict
from pathlib import Path
from statistics import mean,median,stdev
import numpy as np
L=Path(os.environ['EVERYGRAPH_SCRATCH'])/'lane455'; sys.path.insert(0,str(L))
import matrix as m
D=Path(os.environ["EVERYGRAPH_DATA"])/"export"
FAR={"europe-osm":"europe-osm","com-orkut":"orkut"}
ORDER=list(dict.fromkeys([l.split('|')[1].strip() for l in open(os.environ['W']+'/docs/FINDINGS.md') if l.count('|')==9 and any(t in l for t in('leidenalg 0','Leiden 0'))]))
FAM={}
for l in open(os.environ['W']+'/docs/FINDINGS.md'):
    c=[x.strip() for x in l.split('|')]
    if len(c)==10 and c[1] in ORDER and c[1] not in FAM: FAM[c[1]]=c[2]
def load(f):
    d=defaultdict(lambda:defaultdict(dict))
    p=L/f
    if p.exists():
        for l in open(p):
            r=json.loads(l); d[r['graph']][r['variant']][r['seed']]=r
    return d
def p(x):
    """Paired sign-flip test."""
    if not any(x): return 1.0
    if len(x)<=14:
        import itertools
        s=abs(sum(x)); a=[abs(sum(t)) >= s-1e-15 for t in itertools.product(*((y,-y) for y in x))]; return sum(a)/len(a)
    random.seed(1); s=abs(sum(x)); N=20000
    return (1+sum(abs(sum(y if random.random()<.5 else -y for y in x))>=s-1e-15 for _ in range(N)))/(N+1)
def pair(v,a,b,q='modularity'):
    k=sorted(set(v.get(a,{}))&set(v.get(b,{}))); return [v[a][s][q]-v[b][s][q] for s in k]
def e(x,s=1): return f"{1e5*x:+.1f}".replace('-','−') if abs(x*1e5)>=.05 else '0'
sec=lambda r:min(r['seconds_all'])
def ratio(v,a,b,f):
    k=[s for s in set(v.get(a,{}))&set(v.get(b,{})) if f(v[a][s]) and f(v[b][s])]
    return f"{median(f(v[a][s])/f(v[b][s]) for s in k):.2f}" if k else '–'
c=load('q-check.jsonl'); n=load('q-count.jsonl'); G=[g for g in ORDER if g in c]
def tools(g): return {t:mean(q[:7]) for t,q in m.refs[g].items()}
def best(g):
    t,q=max(((t,q[:7]) for t,q in m.refs[g].items()),key=lambda x:mean(x[1])); return t,mean(q),2.7*stdev(q)
print("### repair: before -> now, paired\n| Graph | Seeds | Before | Now | Difference | p | Instructions | Communities |\n|---|--:|--:|--:|--:|--:|--:|--:|")
for g in G:
    v=c[g]; x=pair(v,'normal','before'); f=lambda a:median(r['communities'] for r in v[a].values())
    if x: print(f"| {g} | {len(x)} | {mean(r['modularity'] for r in v['before'].values()):.5f} | {mean(r['modularity'] for r in v['normal'].values()):.5f} | {e(mean(x))} | {p(x):.4f} | {ratio(n[g] if g in n else v,'normal','before',lambda r:r['instructions'])} | {f('before'):,.0f} → {f('normal'):,.0f} |")
print("\n### the three\n| Graph | Family | Best | Spread | low | normal | high | hi-no p | I low | I high | T low | T high | C l n h |\n|---|")
for g in G:
    v=c[g]; t,b,s=best(g); o=f"| {g} | {FAM[g]} | {t} {b:.5f} | {1e5*s:.1f} |"
    for a in('low','normal','high'):
        q=[r['modularity'] for r in v.get(a,{}).values()]
        if not q: o+=" – |"; continue
        d=mean(q)-b; w=e(d); r=m.refs[g][t][:7]
        if d<-s: w=f"**{w}**"
        o+=f" {w} |"
    x=pair(v,'high','normal'); h=pair(v,'normal','low')
    if x: o+=f" {e(mean(x))} {p(x):.4f} (n-l {e(mean(h))} {p(h):.4f}) |"
    w=n[g] if g in n else v
    I=lambda r:r['instructions']
    o+=f" {ratio(w,'low','normal',I)} | {ratio(w,'high','normal',I)} | {ratio(v,'low','normal',sec)} | {ratio(v,'high','normal',sec)} | {ratio(v,'high','normal',lambda r:r['peak_reserved'])} mem |"
    o+=" ".join(f"{median(r['communities'] for r in v[a].values()):,.0f}" for a in('low','normal','high') if a in v)
    print(o)
print("\n### beside the tools")
T=['gve-leiden','networkit-leiden','networkit-plm','igraph-leiden','leidenalg','igraph-multilevel']
print("| Graph | low | normal | high | "+" | ".join(T)+" |")
for g in G:
    t=tools(g); q={a:mean(r['modularity'] for r in c[g][a].values()) for a in('low','normal','high') if a in c[g]}
    print(f"| {g} | "+" | ".join(f"{q[a]:.5f}" if a in q else '–' for a in('low','normal','high'))+" | "+" | ".join(f"{t[x]:.5f}" if x in t else '–' for x in T)+" |")
def single(g):
    d=D/FAR[g] if g in FAR else L/'graphs'/g
    off=np.fromfile(d/'offsets.u64',dtype=np.uint64) if (d/'offsets.u64').exists() else None
    if off is None: print(g,sorted(os.listdir(d))); sys.exit()
    if (d/'weights.f64').exists():
        w=np.concatenate([[0],np.cumsum(np.fromfile(d/'weights.f64',dtype=np.float64))]); x=w[off[1:].astype(int)]-w[off[:-1].astype(int)]
    else: x=np.diff(off.astype(np.int64)).astype(float)
    return float(((x/x.sum())**2).sum())
gm=load('q-gamma.jsonl')
if gm:
    print("\n### resolutions: runs below single nodes; mean Q before -> now")
    for g in gm:
        s=single(g); o=f"{g:24}"
        for y in('1.834','5','20','100'):
            v=gm[g]; a,b=(v.get(f'{k}-{y}',{}) for k in('before','now'))
            if a and b:
                u=-float(y)*s; f=lambda z:sum(r['modularity']<u-1e-12 for r in z.values())
                x=pair(v,f'now-{y}',f'before-{y}')
                o+=f" | {y}: {f(a)}/{len(a)}→{f(b)}/{len(b)} single {u:.5f} Q {mean(r['modularity'] for r in a.values()):.5f}→{mean(r['modularity'] for r in b.values()):.5f} d {e(mean(x))} p {p(x):.3f}"
        print(o)
od=load('q-order.jsonl')
if od:
    print("\n### the order\n graph seeds | blocks | ids-blocks p | instr ids/blocks | time ids/blocks || the same, fast")
    for g in sorted(od,key=ORDER.index):
        v=od[g]; o=f"| {g} | {len(v['b'])} "
        for a,b in(('i','b'),('if','bf')):
            x=pair(v,a,b)
            if x: o+=f"| {mean(r['modularity'] for r in v[b].values()):.5f} sd {1e5*stdev(r['modularity'] for r in v[b].values()):.1f} | {e(mean(x))} | p {p(x):.4f} | {ratio(v,a,b,lambda r:r['instructions'])} | {ratio(v,a,b,sec)} "
        print(o+"|")
