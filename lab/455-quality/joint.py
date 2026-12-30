import json,sys,os
from collections import defaultdict
from statistics import mean,stdev
d=defaultdict(dict)
for l in open(os.environ['EVERYGRAPH_SCRATCH']+'/lane455/q-joint.jsonl'):
    r=json.loads(l); j,g=r['variant'].split('-'); d[r['graph'],float(g)].setdefault(j,{})[r['seed']]=r
print("graph gamma single | per arm: runs below single, mean Q - j0 (e-5), sd, instr ratio, alone, held, communities")
for (g,ga),v in d.items():
    o=f"{g:24} {ga:<6} {v['j0'][11]['single']:.5f} j0 {mean(r['modularity'] for r in v['j0'].values()):.5f}"
    for j,rs in sorted(v.items()):
        q=[r['modularity'] for r in rs.values()]; b=[r['modularity'] for r in v['j0'].values()]
        o+=f" | {j} {sum(r['modularity']<r['single']-1e-12 for r in rs.values())}/{len(rs)} {1e5*(mean(q)-mean(b)):+.1f} sd {1e5*stdev(q):.1f} x{sum(r['instructions'] or 1 for r in rs.values())/sum(r['instructions'] or 1 for r in v['j0'].values()):.2f} {mean(r['alone'] for r in rs.values()):.0f} {mean(r['held_back'] for r in rs.values()):.0f} c{mean(r['communities'] for r in rs.values()):.0f}"
    print(o)
