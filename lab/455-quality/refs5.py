"""Modularity of reference partitions on an export: refs.py GRAPH DIR TOOL SEEDS THREADS OUT"""
import json, os, sys
from pathlib import Path
import numpy as np
from everygraph_oracle_ref.quality import tools
from everygraph_oracle_ref.quality.csr import Csr
name, d, tool, seeds, threads, out = sys.argv[1:]
L = Path(os.environ["EVERYGRAPH_SCRATCH"]) / "lane455"
g = None
job = lambda s: tools.Job(Path(d), L / f"ref-{name}-{tool}", [s], tools.named(tool)[1], int(threads), 1.0, Path("none"), L / "gve/leiden")
for s in range(1, int(seeds) + 1):
    for row in tools.partitions(tool, job(s)):
        g = g or Csr.load(Path(d))
        lab = np.unique(np.load(row["labels"]), return_inverse=True)[1]; k = lab.max() + 1
        inside = vol = 0
        inside, vol = 0, np.bincount(lab, np.diff(g.offsets).astype(float), k)
        for a in range(0, g.n, 1 << 20):
            b = min(g.n, a + (1 << 20)); e = slice(g.offsets[a], g.offsets[b])
            u = np.repeat(lab[a:b], np.diff(g.offsets[a:b + 1])); inside += int((u == lab[g.targets[e]]).sum())
        t = vol.sum(); q = inside / t - float(((vol / t) ** 2).sum()); sizes = np.bincount(lab)
        os.remove(row["labels"])
        with open(out, "a") as f: f.write(json.dumps({"graph": name, "tool": tool, "seed": s, "modularity": q, "communities": int(k), "small": int((sizes < 10).sum()), "seconds": row["seconds"], "version": row["version"], "iterations": row["iterations"], "threads": int(threads)}) + "\n")
