"""The tables of the repair for docs/FINDINGS.md."""
import json,os,collections,statistics as st
L=os.environ['EVERYGRAPH_SCRATCH']+'/lane455/'
import numpy as np
d=collections.defaultdict(dict)
for l in open(L+'q-abl.jsonl'):
    r=json.loads(l); d[r['graph'],r['of'],r['variant']][r['seed']]=r['quality']
def single(g,gamma):
    p=L+'graphs/'+g; k=np.diff(np.fromfile(p+'/offsets.u64','<u8')).astype(float); return -gamma*(k*k).sum()/k.sum()**2
def f(x,big): return (f'{x:,.0f}' if big else f'{x:.4f}' if abs(x)<1 else f'{x:.2f}').replace('-','−')
print('| Graph | Resolution | Each node alone | Before | Chosen | Now |\n|---|--:|--:|--:|--:|--:|')
for g,o,name in [(g,f'--gamma {r}',f'{r}') for g in('ego-facebook','planted-20x100-80-8') for r in(20,50,100)]+[('com-youtube',f'--objective cpm --gamma {r}',f'{r}, Potts') for r in(.5,.8)]+[('star-100',f'--objective cpm --gamma {r}',f'{r}, Potts') for r in(.05,.1,.5)]:
    big='com-' in g; cpm='cpm' in o; u=0 if cpm else single(g,float(name)); c=[]
    for v in('old','chosen','all'):
        q=list(d[g,o,v].values())
        if not q: c.append('–'); continue
        b=sum(x<u-1e-12 for x in q); c.append(f(st.mean(q),big)+(f' ({b} of {len(q)})' if b else ''))
    print(f'| {g} | {name} | {f(u,False) if u else 0} | '+' | '.join(c)+' |')
