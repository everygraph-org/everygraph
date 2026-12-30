"""Follows the least of each refusal of `run communities`, and prints the words of each."""
import json,random,re,subprocess,sys,os
B=sys.argv[1]
subprocess.run([B,"ingest","g.txt","--undirected","--overwrite"],check=True,capture_output=True)
def run(budget,js):
    subprocess.run(["cp","g.eg","h.eg"])
    r=subprocess.run([B,"run","communities","h.eg","--threads","1","--memory",str(budget),*(["--json"] if js else [])],capture_output=True,text=True)
    return r
b=int(sys.argv[2]); seen=[]
while True:
    r=run(b,True)
    try: d=json.loads(r.stdout)
    except Exception: print(r.stdout[:300],r.stderr[:300]); break
    if "error" not in d: print("ends at",b); break
    ways=[(w["needs_bytes"],w.get("note")) for w in d["ways_forward"] if w.get("needs_bytes")]
    seen.append((b,d.get("when"),[w[0] for w in ways],d.get("smallest_budget_bytes"),d["why"]))
    b=min(w[0] for w in ways)
for s in seen: print(s)
if True:
    for s in seen:
        print(f"\n$ everygraph run communities g.eg --threads 1 --memory {s[0]}"); r=run(s[0],False); print((r.stdout+r.stderr).strip())
        for w in s[2]:
            print(f"  with {w}: exit {run(w,True).returncode}")
