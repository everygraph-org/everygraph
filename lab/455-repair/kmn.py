import os,json,sys
import numpy as np
L=os.environ['EVERYGRAPH_SCRATCH']+'/lane455/graphs2/'
def save(name,n,pairs):
    d=L+name; os.makedirs(d,exist_ok=True)
    a=np.array(pairs,dtype=np.int64); u=np.concatenate([a[:,0],a[:,1]]); v=np.concatenate([a[:,1],a[:,0]])
    o=np.lexsort((v,u)); u,v=u[o],v[o]
    off=np.zeros(n+1,dtype=np.uint64); off[1:]=np.cumsum(np.bincount(u,minlength=n)); off.tofile(d+'/offsets.u64'); v.astype(np.uint32).tofile(d+'/targets.u32')
    json.dump({"name":name,"nodes":n,"entries":len(v)},open(d+'/meta.json','w'))
for a,b in((2,100),(3,300),(3,3000),(5,1000),(10,1000),(30,30),(100,100)):
    save(f"K{a}-{b}",a+b,[(i,a+j) for i in range(a) for j in range(b)])
