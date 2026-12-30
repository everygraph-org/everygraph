"""Runs (graph, arguments, seed) for a program with some of the four rules off, and counts how often C and D take effect."""
import json,os,subprocess,sys
from concurrent.futures import ThreadPoolExecutor
L=os.environ['EVERYGRAPH_SCRATCH']+'/lane455/'; out=L+'q-abl.jsonl'
done=set()
if os.path.exists(out):
    for l in open(out): r=json.loads(l); done.add((r['graph'],r['of'],r['variant'],r['seed']))
SMALL="karate w-karate ego-facebook planted-20x100-80-8 synth-bipartite-300x200 nested-sbm-0.2 nested-sbm-0.4 nested-sbm-0.6 nested-sbm-0.7 lfr-0.2 lfr-0.4 lfr-0.6 lfr-0.7 soc-epinions1".split()
V={'old':('bench-4',None),'chosen':('bench-6',None),'all':('bench-ab',''),'-A':('bench-ab','A'),'-B':('bench-ab','B'),'-C':('bench-ab','C'),'-D':('bench-ab','D')}
S=range(101,122); jobs=[]
def add(g,of,seeds=S,vs=V):
    for s in seeds:
        for v in vs: jobs.append((g,of,v,s))
cpm=lambda x:f'--objective cpm --gamma {x}'
which=sys.argv[1]
if which=='small':
    for r in(.05,.1,.5): add('star-100',cpm(r))
    add('star-100','--gamma 1.834'); add('star-1000','--gamma 1.834')
    for g in('planted-20x100-80-8','ego-facebook'):
        for r in(1.834,5,20,50,100): add(g,f'--gamma {r}')
        for r in(.1,.5): add(g,cpm(r))
    for g in SMALL+['star-10','star-100','star-1000','path-300','grid-30']: add(g,'')
    add('K3-3000','',range(101,201)); add('K10-1000',''); add('K100-100','')
else:
    M="com-youtube web-google roadnet-ca wiki-clickstream".split()
    for g in M: add(g,'',range(101,108),['chosen','all','-A','-B','-C','-D'])
    for r in(.5,.8): add('com-youtube',cpm(r),range(101,108))
def run(j):
    g,of,v,s=j
    if j in done: return
    b,off=V[v]; d=L+('graphs2/' if g[0]=='K' else 'graphs/')+g
    a=[L+b,'run','--graph',d,'--threads','1' if which=='small' else '4','--seed',str(s),'--reps','1',*of.split()]
    if os.path.exists(d+'/weights.f64'): a+=['--weights','file']
    p=subprocess.run(a,capture_output=True,text=True,env=os.environ|({'EG_OFF':off} if off is not None else {}))
    if p.returncode: print(j,p.stderr[-300:],file=sys.stderr); return
    r=json.loads(p.stdout); e=p.stderr.split('\n')
    return json.dumps({'graph':g,'of':of,'variant':v,'seed':s,'quality':r['quality'],'modularity':r['modularity'],'communities':r['communities'],'C':sum(l.startswith('C ') for l in e),'D':sum(l.startswith('D ') for l in e),'levels':len(r['stats']),'seconds':r['seconds_all'][0],'hash':r['hash_membership']})
with open(out,'a') as f, ThreadPoolExecutor(8 if which=='small' else 2) as ex:
    for x in ex.map(run,jobs):
        if x: f.write(x+'\n'); f.flush()
