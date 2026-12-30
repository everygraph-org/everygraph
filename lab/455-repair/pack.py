import json,lzma,os
L=os.environ['EVERYGRAPH_SCRATCH']+'/lane455/'; O='bench/results/leiden-default/exploratory/20261230-'
def rows(*fs):
    for f in fs: yield from map(json.loads,open(L+f))
SLIM=['graph','variant','args','seed','threads','iterations_run','modularity','quality','communities','hash_levels','hash_membership']
def slim(r): return {k:r[k] for k in SLIM if k in r}
def put(name,rs,f=lambda r:r):
    with lzma.open(O+name+'.jsonl.xz','wt',preset=9) as o:
        n=0
        for r in rs: o.write(json.dumps(f(r))+'\n'); n+=1
    print(name,n,os.path.getsize(O+name+'.jsonl.xz'))
put('repair-check',rows('n-small-6.jsonl','n-small-7.jsonl','n-mid-6.jsonl','n-mid-7.jsonl'))
put('repair-rules',rows('q-abl.jsonl'))
put('repair-resolutions',[*rows('q-gamma.jsonl'),*({**r,'variant':'final-'+r['variant'][4:]} for r in rows('n-gamma.jsonl'))],slim)
put('repair-seeds',rows('n-karate.jsonl','q-many.jsonl'),slim)
put('fast',rows('n-osm.jsonl'))
def reads():
    for g in('web-google','com-youtube'):
        for v,n in(('4','old'),('7','7')): yield {'graph':g,'variant':n}|json.load(open(f'{L}r-{g}-{v}.json'))
put('reads',reads())
