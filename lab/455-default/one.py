"""The default beside one iteration, of the product's own program: counted instructions, Q."""
import json,os,subprocess,sys,statistics as st
S=os.environ["EVERYGRAPH_SCRATCH"]+"/lane455"; D=os.environ["EVERYGRAPH_DATA"]+"/export"
big={"europe-osm":"europe-osm","com-orkut":"orkut"}; out=open(S+"/one.jsonl","a")
for g in sys.argv[2:]:
    d=f"{D}/{big[g]}" if g in big else f"{S}/graphs/{g}"; w=["--weights","file"] if os.path.exists(d+"/weights.f64") else []
    ratio=[];q=[[],[]];t=[]
    for seed in (31,32,33):
        r=[]
        for v,a in (("default",[]),("one iteration",["--iterations","1"])):
            subprocess.run(["perf","stat","-x,","-e","instructions:u","-o",S+"/one.perf",S+"/bench-6","run","--graph",d,"--threads",sys.argv[1],"--seed",str(seed),*w,*a],stdout=open(S+"/one.out","w"),check=True)
            x=json.load(open(S+"/one.out")); x|=dict(graph=g,variant=v,instructions=int([l for l in open(S+"/one.perf") if "instr" in l][0].split(",")[0])); r.append(x); print(json.dumps(x),file=out,flush=True)
        ratio.append(r[1]["instructions"]/r[0]["instructions"]); t.append(min(r[1]["seconds_all"])/min(r[0]["seconds_all"])); q[0].append(r[0]["modularity"]); q[1].append(r[1]["modularity"])
    print(f"{g:24} instr {st.median(ratio):.2f} time {st.median(t):.2f} Q {st.mean(q[0]):.5f} one {st.mean(q[1]):.5f} {(st.mean(q[1])-st.mean(q[0]))*1e5:.0f}",flush=True)
