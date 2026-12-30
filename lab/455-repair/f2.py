"""Writes the section of the repair into docs/FINDINGS.md."""
import json,os,sys,io,contextlib,subprocess,collections,statistics as st
sys.argv=['x','n-small-6.jsonl','n-small-7.jsonl','n-mid-6.jsonl','n-mid-7.jsonl']
with contextlib.redirect_stdout(io.StringIO()): exec(open('judge.py').read())
mi=lambda s:s.replace('-','−')
out=[]
order=['social','web','road','bipartite','weighted','directed','planted']
for g in sorted(b,key=lambda g:order.index(fam[g])):
    tool,r=max(m.refs[g].items(),key=lambda t:st.mean(t[1])); r=r[:7]; sp=2.7*st.stdev(r)*1e5; sp=0 if sp<1e-4 else sp
    v=list(b[g].values())[0]; w=list(a[g].values())[0]; k=[s for s in v if s in w]; assert len(k)==21,(g,len(k))
    def c(x):
        q=[y['modularity'] for y in x.values()]; d=(st.mean(q)-st.mean(r))*1e5; t='0' if abs(d)<.05 else f'{d:+.1f}'
        if -d>max(sp,1e-4): t=f'**{t}**'
        return t+(' ≠' if p(q,r)<.01 else '')
    x=[(v[s]['modularity']-w[s]['modularity'])*1e5 for s in k]
    i=[v[s]['instructions']/w[s]['instructions'] for s in k if v[s].get('instructions') and w[s].get('instructions')]
    d='0' if not any(x) else f'{st.mean(x):+.1f} ± {st.stdev(x)/21**.5:.1f}'
    out.append(f'| {g} | {fam[g]} '+mi(f'| {sp:.1f} | {c(w)} | {c(v)} | {d} | {st.median(i):.2f} |'))
check='| Graph | Family | Spread | As it was chosen | **Now** | Now less chosen, seed by seed | Instructions |\n|---|---|--:|--:|--:|--:|--:|\n'+'\n'.join(out)
high=subprocess.run([sys.executable,'fs.py'],capture_output=True,text=True).stdout.strip()
open("check.md","w").write(check); open("high.md","w").write(high)
A,B=m.load(['q-gamma.jsonl']),m.load(['q-gamma.jsonl'])
import numpy as np
def single(g):
    q=L_+'/graphs/'+g; o=np.fromfile(q+'/offsets.u64','<u8'); k=np.diff(o).astype(float)
    if os.path.exists(q+'/weights.f64'):
        w=np.append(np.fromfile(q+'/weights.f64','<f8'),0.); k=np.add.reduceat(w,np.minimum(o[:-1],len(w)-1).astype(int))*(np.diff(o)>0)
    return (k*k).sum()/k.sum()**2
L_=os.getcwd(); rows=[]
for y in('1.834','5','20','100'):
    ab=bb=n=0; up=[]; dn=[]; fl=0
    for g in B:
        u=-float(y)*single(g); x0,x1=A[g][f'before-{y}'],B[g][f'now-{y}']; k=sorted(set(x0)&set(x1)); n+=len(k)
        ab+=sum(x0[s]['modularity']<u-1e-12 for s in k); bb+=sum(x1[s]['modularity']<u-1e-12 for s in k)
        x=[x1[s]['modularity']-x0[s]['modularity'] for s in k]; import itertools
        t=abs(sum(x)); pv=1. if not any(x) else sum(abs(sum(z))>=t-1e-15 for z in itertools.product(*((q,-q) for q in x)))/2**len(x)
        if pv<.05: (up if sum(x)>0 else dn).append((g,round(st.mean(x)*1e5,1)))
        else: fl+=1
    rows.append((y,n,ab,bb,up,dn,fl)); print(rows[-1])
print(check); print(high)
