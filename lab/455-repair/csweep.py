"""Runs with the check at the end of a level off (C) that end below single nodes or below one community."""
import json,os,subprocess,sys
from concurrent.futures import ThreadPoolExecutor
import numpy as np
L=os.environ['EVERYGRAPH_SCRATCH']+'/lane455/'
def floor(d,cpm,g):
    o=np.fromfile(d+'/offsets.u64','<u8'); k=np.diff(o).astype(float)
    if os.path.exists(d+'/weights.f64'):
        w=np.fromfile(d+'/weights.f64','<f8'); k=np.add.reduceat(np.append(w,0),np.minimum(o[:-1],len(w)).astype(int))*(np.diff(o)>0)
    m=k.sum(); n=len(k)
    return (0., m/2-g*n*(n-1)/2) if cpm else (-g*(k*k).sum()/m/m, 1-g)
G=['star-10','star-100','star-1000','path-300','grid-30','karate','w-karate','ego-facebook','planted-20x100-80-8','K3-3000','K10-1000','K100-100']
jobs=[]
for g in G:
    d=L+('graphs2/' if g[0]=='K' else 'graphs/')+g
    for cpm,rs in((0,(1,1.2,1.5,1.834,2,3,5,20,100)),(1,(.01,.02,.05,.1,.2,.5))):
        for r in rs:
            f=floor(d,cpm,r)
            for s in range(1001,1001+(60 if 'ego' not in g and 'planted' not in g else 10)):
                for v in('C','CB','CD','AC'): jobs.append((g,d,cpm,r,s,v,f))
def run(j):
    g,d,cpm,r,s,v,f=j
    a=[L+'bench-ab','run','--graph',d,'--threads','1','--seed',str(s),'--reps','1','--gamma',str(r)]+(['--objective','cpm'] if cpm else [])
    if os.path.exists(d+'/weights.f64'): a+=['--weights','file']
    p=subprocess.run(a,capture_output=True,text=True,env=os.environ|{'EG_OFF':v})
    if p.returncode: return j[:6],None,p.stderr[-200:]
    return (g,cpm,r,s,v),json.loads(p.stdout)['quality'],f
from collections import Counter
c=Counter();n=Counter();w={}
with ThreadPoolExecutor(8) as ex:
    for k,q,f in ex.map(run,jobs):
        if q is None: print(k,f); continue
        g,cpm,r,s,v=k; key=(g,'cpm' if cpm else 'mod',r,v); n[key]+=1; e=1e-9*max(1,abs(f[0]))
        if q<f[0]-e: c[key]+=1; w[key]=min(w.get(key,(9e9,0,0)),(q,s,f[0]))
for k in c: print(*k,f'{c[k]} of {n[k]} below single nodes, worst',w[k])
print('done',sum(n.values()))
