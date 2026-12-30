"""The tables of the three qualities and of the order, from e-*.jsonl, o-*.jsonl and the references."""
import os,sys,json
from pathlib import Path
from statistics import mean,median,stdev,geometric_mean
S=os.environ['EVERYGRAPH_SCRATCH']; L=Path(S)/'lane455'; sys.path.insert(0,str(L))
src=open(L/'find2.py').read().split("c=load('q-check.jsonl')")[0]; exec(src)
from collections import defaultdict
def every(*fs):
    d=defaultdict(lambda:defaultdict(dict))
    for f in fs:
        for g,v in load(f).items():
            for a,s in v.items(): d[g][a].update(s)
    return d
c=every('e-small.jsonl','e-mid.jsonl','e-large.jsonl'); G=[g for g in ORDER if g in c and len(c[g].get('high',()))>1]
def tools(g): return {t:mean(q[:7]) for t,q in m.refs[g].items()}
def best(g):
    t,q=max(((t,q[:7]) for t,q in m.refs[g].items()),key=lambda x:mean(x[1])); return t,mean(q),2.7*stdev(q)
NAME={'networkit-leiden':'NetworKit Leiden','gve-leiden':'GVE-Leiden','igraph-leiden':'igraph Leiden','leidenalg':'leidenalg','networkit-plm':'NetworKit PLM','igraph-multilevel':'igraph Louvain'}
T=['gve-leiden','networkit-leiden','networkit-plm','igraph-leiden','leidenalg']; A=('low','normal','high')
I=lambda r:r.get('instructions')
import io,contextlib
with contextlib.redirect_stdout(io.StringIO()): from check import p as perm
import functools
told=lambda a,b: ptold(tuple(a),tuple(b[:7]))<.01
ptold=functools.lru_cache(None)(lambda a,b: perm(list(a),list(b)))
if __name__=='__main__':
    bad={a:[] for a in A}; up=[]; ge=defaultdict(list)
    print("| Graph | Family | Best reference | Spread | `low` | **`normal`** | `high` | `high` less `normal`, seed by seed |\n|---|---|---|--:|--:|--:|--:|--:|")
    for g in G:
        v=c[g]; t,b,s=best(g); row=f"| {g} | {FAM[g]} | {NAME[t]} {b:.5f} | {1e5*s:.1f} |"
        for a in A:
            d=mean(r['modularity'] for r in v[a].values())-b; f=d<-s-5e-7
            if f: bad[a].append((g,round(1e5*d,1)))
            row+=f" **{e(d)}** |" if f else f" {e(d)} |"
        x=pair(v,'high','normal'); up.append((g,len(x),round(1e5*mean(x),1),round(p(x),4)))
        print(row+f" {e(mean(x))} ± {1e5*stdev(x)/len(x)**.5:.1f} |" if any(x) else row+" 0 |")
    print(bad); print(up)
    print("\n| Graph | Instructions, `low` | `high` | Time, `low` | `high` | Communities, `low` → `normal` → `high` | Of under 10 nodes |\n|---|--:|--:|--:|--:|--:|--:|")
    for g in G:
        v=c[g]; f=lambda a,k:f"{median(r[k] for r in v[a].values()):,.0f}"; r=[ratio(v,a,'normal',k) for k in(I,sec) for a in('low','high')]
        for k,x in zip(('il','ih','tl','th'),r):
            if x!='–': ge[k].append(float(x))
        print(f"| {g} | {' | '.join(r)} | {' → '.join(f(a,'communities') for a in A)} | {' → '.join(f(a,'small') for a in A)} |")
    print({k:(min(x),max(x),round(geometric_mean(x),2)) for k,x in ge.items()})
    pk=[float(ratio(c[g],'high','normal',lambda r:r['peak_reserved'])) for g in G]; print('peak high',min(pk),max(pk))
    print("\n| Graph | `low` | `normal` | `high` | "+" | ".join(NAME[x] for x in T)+" |\n|---|"+"--:|"*(3+len(T)))
    w={a:{x:[0,0,0] for x in T} for a in A}
    for g in G:
        q=tools(g); Q={a:[r['modularity'] for r in c[g][a].values()] for a in A}
        for a in A:
            for x in T:
                if x in q:
                    d=mean(Q[a])-q[x]; k=told(Q[a],m.refs[g][x]); w[a][x][0 if k and d>0 else 1 if k and d<0 else 2]+=1
        cell=lambda x: '–' if x not in q else f"{q[x]:.5f} ({e(mean(Q['normal'])-q[x])}{' ≠' if told(Q['normal'],m.refs[g][x]) else ''})"
        print(f"| {g} | "+" | ".join(f"{mean(Q[a]):.5f}" for a in A)+" | "+" | ".join(cell(x) for x in T)+" |")
    for a in A: print(a,{x:tuple(k) for x,k in w[a].items()},'(above, below, not told)')
    o=every('o-small.jsonl','o-mid.jsonl','o-large.jsonl')
    if o:
        for x,y,what in(('i','b','deterministic'),('if','bf','fast')):
            print(f"\n{what}\n| Graph | Family | Seeds | Draw | Ids less draw, seed by seed | Spread | p | Instructions | Time |\n|---|---|--:|--:|--:|--:|--:|--:|--:|")
            for g in ORDER:
                if g not in o or x not in o[g]: continue
                v=o[g]; d=pair(v,x,y); b=[r['modularity'] for r in v[y].values()]
                if len(d)<2: continue
                print(f"| {g} | {FAM[g]} | {len(d)} | {mean(b):.5f} | {e(mean(d))} ± {1e5*stdev(d)/len(d)**.5:.1f} | {2.7e5*stdev(b):.1f} | {p(d):.4f} | {ratio(v,x,y,I)} | {ratio(v,x,y,sec)} |")
