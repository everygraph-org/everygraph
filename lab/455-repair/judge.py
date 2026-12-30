"""The rule on rows of seeds that nothing had used: judge.py OLD NEW ... ; the spread is 2.7 standard deviations of the best reference."""
import sys, statistics as st, matrix as m, random
from both import fam
a,b=m.load(sys.argv[1::2]),m.load(sys.argv[2::2])
def sf(x):
    if not any(x): return 1.
    random.seed(1); s=abs(sum(x)); N=20000
    return (1+sum(abs(sum(y if random.random()<.5 else -y for y in x))>=s-1e-15 for _ in range(N)))/(N+1)
from check import p
for g in b:
    tool,r=max(m.refs[g].items(),key=lambda t:st.mean(t[1])); r=r[:7]; sp=2.7*st.stdev(r)*1e5; sp=0 if sp<1e-4 else sp
    v=list(b[g].values())[0]; w=list(a.get(g,{'':{}}).values())[0]; k=[s for s in v if s in w]
    q=[x['modularity'] for x in v.values()]; o=[x['modularity'] for x in w.values()]
    f=lambda q:(st.mean(q)-st.mean(r))*1e5
    F=lambda q:'FAILS' if q and -f(q)>max(sp,1e-4) else ''
    x=[(v[s]['modularity']-w[s]['modularity'])*1e5 for s in k]
    i=[v[s]['instructions']/w[s]['instructions'] for s in k if v[s].get('instructions') and w[s].get('instructions')]
    pk=[v[s]['peak_reserved']/w[s]['peak_reserved'] for s in k]
    print(f"{g:24} {fam[g]:9} {tool:17} n {len(q)} sp {sp:7.1f} chosen {f(o) if o else 0:+8.1f} {F(o):5} now {f(q):+8.1f} {F(q):5} p {p(q,r):.4f} sd {st.stdev(q)*1e5:6.1f} | paired {st.mean(x) if x else 0:+8.2f} se {st.stdev(x)/len(x)**.5 if len(x)>1 else 0:6.2f} p {sf(x):.4f} | instr {st.median(i) if i else 0:.3f} [{min(i,default=0):.2f} {max(i,default=0):.2f}] peak {st.median(pk) if pk else 0:.3f}")
