"""Variants of Leiden on graphs, interleaved: for each graph and seed, every variant in turn.

    trial.py BENCH OUT --graphs G... --variants "NAME=args" ... --seeds 11:14 --threads T
"""
import argparse, ctypes, json, os, signal, subprocess, sys, tempfile, time
from pathlib import Path
S = Path(os.environ["EVERYGRAPH_SCRATCH"]) / "lane455"
D = Path(os.environ["EVERYGRAPH_DATA"]) / "export"
FAR = {"europe-osm": "europe-osm", "com-orkut": "orkut", "com-friendster": "friendster", "twitter-2010": "twitter-sym",
       "forest-20": "forest-20", "rmat-20-a570": "rmat-20-a570"}
ap = argparse.ArgumentParser()
ap.add_argument("bench"); ap.add_argument("out")
ap.add_argument("--graphs", nargs="+"); ap.add_argument("--variants", nargs="+")
ap.add_argument("--seeds", default="11:14"); ap.add_argument("--threads", type=int, default=1)
ap.add_argument("--count", action="store_true")
ap.add_argument("--reps", type=int, default=1)
ap.add_argument("--limit", type=float, default=1800, help="seconds of one run")
a = ap.parse_args()
lo, hi = map(int, a.seeds.split(":"))
done = set()
if Path(a.out).exists():
    for l in open(a.out):
        r = json.loads(l); done.add((r["graph"], r["variant"], r["seed"]))
# A program with `--ctl` counts only what it times; another counts whole, the reading of its graph too.
CTL = "bench-4" in a.bench
LIBC = ctypes.CDLL(None)
signal.signal(signal.SIGTERM, lambda *_: sys.exit(143))  # `run` then kills the group
def child():
    """A group of its own, which ends with this process."""
    os.setsid(); LIBC.prctl(1, signal.SIGKILL)
def run(cmd):
    """The run, whole or not at all: past the limit its group is killed, with the program that perf started."""
    p = subprocess.Popen(cmd, stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True, preexec_fn=child)
    try:
        out, err = p.communicate(timeout=a.limit)
    except subprocess.TimeoutExpired:
        out, err = "", f"more than {a.limit} s"
    finally:
        if p.poll() is None:
            os.killpg(p.pid, signal.SIGKILL); p.wait()
    return p.returncode, out, err
def cpu():
    x = [int(v) for v in open("/proc/stat").readline().split()[1:9]]
    return sum(x) - x[3] - x[4], sum(x)
for g in a.graphs:
    d = D / FAR[g] if g in FAR else S / "graphs" / g
    w = ["--weights", "file"] if (d / "weights.f64").exists() else []
    for seed in range(lo, hi):
        for v in a.variants:
            name, _, args = v.partition("=")
            if (g, name, seed) in done: continue
            t = tempfile.mkdtemp(dir=S)
            ctl = f"{t}/ctl"; os.mkfifo(ctl); os.mkfifo(ctl + ".ack")
            pre = ["perf", "stat", "-x,", "-e", "instructions:u", *(["-D", "-1", "--control", f"fifo:{ctl},{ctl}.ack"] if CTL else []), "-o", f"{t}/perf"] if a.count else []
            b0 = cpu(); t0 = time.time()
            status, out, err = run(pre + ["setpriv", "--pdeathsig", "KILL", a.bench, "run", "--graph", str(d), "--threads", str(a.threads), "--seed", str(seed), "--reps", str(a.reps), *w, *args.split(), *(["--ctl", ctl] if a.count and CTL else [])])
            if status:
                print(g, name, seed, status, err[-500:], file=sys.stderr); continue
            r = json.loads(out)
            b1 = cpu()
            r |= {"graph": g, "variant": name, "args": args, "load": round((b1[0] - b0[0]) / max(1, b1[1] - b0[1]), 3)}
            if a.count:
                n = next(l for l in open(f"{t}/perf") if "instructions" in l).split(",")[0]
                r["instructions"] = int(n) if n.isdigit() else None  # too short to be counted
            subprocess.run(["rm", "-r", t])
            with open(a.out, "a") as f: f.write(json.dumps(r) + "\n")
