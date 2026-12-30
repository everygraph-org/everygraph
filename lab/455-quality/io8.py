"""What a run reads from the disk, by /proc/PID/io and the major faults of the process, from a file that no page of is in memory:
    io8.py OUT GRAPH DIR STORE ARGS..."""
import json,os,resource,subprocess,sys,time
out,name,d,store,*args=sys.argv[1:]
L=os.environ['EVERYGRAPH_SCRATCH']+'/lane455/'
data=store+'/adjacency.data'; size=os.path.getsize(data)
def cold():
    f=os.open(data,os.O_RDONLY); os.posix_fadvise(f,0,0,os.POSIX_FADV_DONTNEED); os.close(f)
    return subprocess.run(['fincore','-nbo','RES',data],capture_output=True,text=True).stdout.strip()
for order in ('0','1'):
    left=cold(); t=time.time(); before=resource.getrusage(resource.RUSAGE_CHILDREN).ru_majflt
    p=subprocess.Popen([L+'bench-o','run','--graph',d,'--store',store,'--reps','1','--order',order,*args],stdout=subprocess.PIPE,text=True)
    io={}
    import threading
    def watch():
        while p.poll() is None:
            try: io.update(l.split(': ') for l in open(f'/proc/{p.pid}/io').read().split('\n') if l)
            except OSError: pass
            time.sleep(.2)
    w=threading.Thread(target=watch); w.start(); o=p.stdout.read(); p.wait(); w.join()
    if p.returncode: print(name,order,'status',p.returncode); continue
    r=json.loads(o); r|={'graph':name,'order':order,'args':' '.join(args),'store_bytes':size,'cached_before':left,'major_faults':resource.getrusage(resource.RUSAGE_CHILDREN).ru_majflt-before,'proc_read_bytes':int(io['read_bytes']),'wall':time.time()-t}
    open(out,'a').write(json.dumps(r)+'\n')
    print(name,'ids' if order=='1' else 'drawn',f"{r['read_bytes']/size:.3f} files while it ran, {r['proc_read_bytes']/1e9:.2f} GB in all, {r['major_faults']:,} major faults, {r['wall']:.0f} s, Q {r['modularity']}, sweeps {[s['sweeps'] for s in r['stats'] if s['level']==0]}",flush=True)
