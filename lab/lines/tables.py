#!/usr/bin/env python3
# SPDX-License-Identifier: Apache-2.0 OR MIT
"""tables.py rows.tsv: the tables of ADR 0042 from the rows of the measurement: the change of lines against today's bytes, for
each graph, kernel and number of threads; the means over plain arrays; the cells where lines lose more than 2 %."""
import sys,collections,statistics as st,math
t=collections.defaultdict(list); h=collections.defaultdict(set)
for l in open(sys.argv[1]):
    g,op,th,form,turn,ms,mi,mc,hh=l.rstrip('\n').split('\t')
    t[g,op,int(th),form].append(float(ms)); h[g,op,].add(hh)
print('forms',sorted({k[3] for k in t}),'hash groups',len(h),'with >1 hash',[k for k,v in h.items() if len(v)>1])
worse=[];n=0
for th in (1,16,32):
    for op in ('pr','cc','bfs','sssp','kcore','query','scc'):
        row=[];lo=[];A=[];B=[]
        for g in dict.fromkeys(k[0] for k in t):
            a=t.get((g,op,th,'lines'));b=t.get((g,op,th,'today'));r=t.get((g,op,th,'raw'))
            if not a or not b: continue
            n+=1; ma,mb,mr=map(st.median,(a,b,r)); d=ma/mb-1; row.append(f'{g[:9]} {d*100:+.0f}({len(a)})'); lo.append(ma/mb);A.append(ma/mr);B.append(mb/mr)
            if d>.02: worse.append((g,op,th,round(d*100,1),len(a)))
        gm=lambda x: math.exp(sum(map(math.log,x))/len(x))
        print(th,op,' '.join(row),f'| mean {100*(gm(lo)-1):+.0f} | B {gm(B):.2f} A {gm(A):.2f}')
print('cells',n,'worse',worse)
