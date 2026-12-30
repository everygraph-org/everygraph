import json,lzma,os
L=os.environ['EVERYGRAPH_SCRATCH']+'/lane455/'; O='bench/results/leiden-default/exploratory/20261230-'
def rows(*fs):
    for f in fs:
        if os.path.exists(L+f): yield from map(json.loads,open(L+f))
SLIM=['graph','variant','args','seed','threads','iterations_run','modularity','quality','communities','small','hash_levels','hash_membership']
def slim(r): return {k:r[k] for k in SLIM if k in r}
def put(name,rs,f=lambda r:r):
    with lzma.open(O+name+'.jsonl.xz','wt',preset=9) as o:
        n=0
        for r in rs: o.write(json.dumps(f(r))+'\n'); n+=1
    print(name,n,os.path.getsize(O+name+'.jsonl.xz'))
put('qualities-small',rows('e-small.jsonl'))
put('qualities-mid',rows('e-mid.jsonl'))
put('qualities-large',rows('e-large.jsonl'))
put('qualities-resolutions',rows('e-gamma.jsonl'),slim)
put('order-small',rows('o-small.jsonl'))
put('order-mid',rows('o-mid.jsonl'))
if os.path.exists(L+'o-large.jsonl'): put('order-large',rows('o-large.jsonl'))
put('order-reads',rows('io8.jsonl','io10.jsonl'))
