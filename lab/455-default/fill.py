"""Fills the marks of findings.py and of the ADR from the rows of the last check: fill.py ROWS..."""
import subprocess,sys,os,re,statistics as st
sys.path.insert(0,os.path.dirname(os.path.abspath(__file__)))
L=os.path.dirname(os.path.abspath(__file__))
t=subprocess.run([sys.executable,L+"/md.py",*sys.argv[1:]],capture_output=True,text=True,check=True).stdout
t1,t2,fam=t.split("\n\n")[0:3]
rows=[r.split(" | ") for r in t1.splitlines()[2:]]
import ast
f=dict((l.split(" ",1)[0],ast.literal_eval(l.split(" ",1)[1])) for l in fam.strip().splitlines()[1:])
now={x[0]:x[1:] for x in f["c3"]}; two={x[0]:x[1:] for x in f["c2p.5"]}
names=list(now)
t3="| | "+" | ".join(n.capitalize() for n in names)+" |\n|---|"+"--:|"*len(names)+"\n"
for k,i in (("Instructions",0),("Time (exploratory)",1),("Peak memory",2)): t3+=f"| {k} | "+" | ".join(f"{now[n][i]:.2f}" for n in names)+" |\n"
t3+="| Instructions of two, prolonged | "+" | ".join(f"{two[n][0]:.2f}" for n in names)+" |\n"
num=lambda c: float(re.sub(r"[*≠+ ]","",c.strip(" |")).replace("−","-"))
above=[r[0].strip("| ") for r in rows if num(r[6])>float(r[3].replace("—","0")) and num(r[6])>0]
before=sum("**" in r[4] for r in rows); fails=[r[0].strip("| ") for r in rows if "**" in r[6]]; fails2=[r[0].strip("| ") for r in rows if "**" in r[7]]
print(t); print("above",above,"before fails",before,len(rows),"now fails",fails,"two",fails2)
if os.environ.get("WRITE"):
    s=open(L+"/findings.py").read()
    for k,v in (("@@T1@@",t1),("@@T2@@",t2),("@@T3@@",t3.rstrip()),("@@ABOVE@@",", ".join(above[:-1])+" and "+above[-1]),("@@NBEFORE@@",str(before)),("@@N@@",str(len(rows)))): s=s.replace(k,v)
    for k in ("COMMIT",): s=s.replace(f"@@{k}@@"+("\n" if k=="FRIEND" and not os.environ[k] else ""),os.environ[k])
    open(L+"/findings-filled.py","w").write(s)
    p="/home/tux/everygraph-work/scratch/lane455/../wt-455-the-default-and-the-quality-mode/docs/adr/0015-leiden-visiting-order.md"; a=open(p).read().replace("@@NBEFORE@@",str(before)).replace("@@N@@",str(len(rows))); open(p,"w").write(a)
