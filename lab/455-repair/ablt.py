import json,os,collections,statistics as st,sys
L=os.environ['EVERYGRAPH_SCRATCH']+'/lane455/'
d=collections.defaultdict(dict)
for l in open(L+'q-abl.jsonl'):
    r=json.loads(l); d[r['graph'],r['of'],r['variant']][r['seed']]=r
last=None
for (g,o,v),rs in d.items():
    if len(sys.argv)>1 and not any(a in g+' '+o for a in sys.argv[1:]): continue
    if (g,o)!=last: print('\n',g,o); last=(g,o)
    q=[r['quality'] for r in rs.values()]; al=d[g,o,'all']
    x=[(rs[s]['quality']-al[s]['quality'])*1e5 for s in rs if s in al]
    print(f"  {v:7} n {len(q):3} mean {st.mean(q):14.6f} min {min(q):14.6f}  -all {st.mean(x):9.2f}e-5 se {(st.stdev(x)/len(x)**.5 if len(x)>1 else 0):7.2f} C {sum(r['C']>0 for r in rs.values())} D {sum(r['D']>0 for r in rs.values())} comm {st.median(r['communities'] for r in rs.values())}")
