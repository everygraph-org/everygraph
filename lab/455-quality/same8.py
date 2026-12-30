import json,os,collections
L=os.environ['EVERYGRAPH_SCRATCH']+'/lane455/'
def rows(*f):
    return {(r['graph'],r['seed'],r['variant']):r for x in f if os.path.exists(L+x) for r in map(json.loads,open(L+x))}
a=rows('n-small-7.jsonl','n-mid-7.jsonl','n-osm.jsonl'); b=rows('e-small.jsonl','e-mid.jsonl','e-large.jsonl')
c=collections.defaultdict(lambda:[0,0]); i=[]
A={(g,s):r for (g,s,v),r in a.items() if v in('7','now','default','')or v=='7'}
for (g,s,v),r in b.items():
    if v!='normal' or (g,s) not in A: continue
    o=A[g,s]; c[g][0]+=1; c[g][1]+=o['hash_levels']!=r['hash_levels']
    if o.get('instructions') and r.get('instructions'): i.append((r['instructions']/o['instructions'],g))
print({v for _,_,v in a}); print({g:tuple(x) for g,x in c.items()}); print(min(i),max(i),sorted(i)[len(i)//2])
