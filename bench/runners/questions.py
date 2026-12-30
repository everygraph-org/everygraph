# SPDX-License-Identifier: Apache-2.0 OR MIT
"""The questions on nodes through the Python call and on NumPy arrays (bench/specs/queries.toml,
ADR 0004): neighbours, common neighbours of a hub and of small nodes, three hops with a limit.

    questions.py --graph EXPORT --data ROOT --query neighbors|common|khop
        [--threads T] [--rounds R] [--nodes N] [--limit L]

`EXPORT` is an export of the harness, whose arrays are the plain form; the call opens the graph
file that it is of. Every round asks the same nodes of `call` and of `arrays` in turn, on `T`
threads; the round before the first is not counted. One JSON line, as `query_bench` prints it.
"""

import argparse
import json
import threading
import time
import warnings
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

import numpy as np

import everygraph as eg

parser = argparse.ArgumentParser()
parser.add_argument("--graph", type=Path, required=True)
parser.add_argument("--data", type=Path, required=True)
parser.add_argument("--query", choices=("neighbors", "common", "khop"), required=True)
parser.add_argument("--threads", type=int, default=1)
parser.add_argument("--rounds", type=int, default=5)
parser.add_argument("--nodes", type=int, default=10_000)
parser.add_argument("--limit", type=int, default=100_000)
args = parser.parse_args()

meta = json.loads((args.graph / "meta.json").read_text())
name = Path(meta["source"]).name
graph = eg.open(args.data / Path(name).stem / name)
direction = {"both": "both", "out": "out"}[meta["lists"]]
offsets = np.fromfile(args.graph / "offsets.u64", dtype=np.uint64).astype(np.int64)
targets = np.fromfile(args.graph / "targets.u32", dtype=np.uint32)
degrees = np.diff(offsets)
hub = int(degrees.argmax())
# The identifiers, in the order of the graph.
names = graph.degrees().to_arrow()["node"].to_numpy()
local = threading.local()


def around(v):
    return targets[offsets[v] : offsets[v + 1]]


def common(v):
    long, short = around(hub), around(v)
    at = np.minimum(np.searchsorted(long, short), len(long) - 1)
    return len(short[long[at] == short])


def khop(v):
    """The nodes within three steps, in the order that they are found."""
    if not hasattr(local, "seen"):
        local.seen = np.zeros(len(degrees), dtype=bool)
    seen = local.seen
    seen[v] = True
    found, last, count = [np.array([v])], [np.array([v])], 1
    for _ in range(3):
        news = []
        for u in np.concatenate(last):
            new = around(u)
            new = new[~seen[new]][: args.limit - count]
            seen[new] = True
            count += len(new)
            news.append(new)
            if count == args.limit:
                break
        found += news
        last = news
        if count == args.limit or not news:
            break
    seen[np.concatenate(found)] = False
    return count


forms = {
    "neighbors": {
        "call": lambda v: len(graph.neighbors(names[v], direction=direction)),
        "arrays": lambda v: len(around(v).copy()),
    },
    "common": {
        "call": lambda v: len(graph.common_neighbors(names[hub], names[v])),
        "arrays": common,
    },
    "khop": {
        "call": lambda v: len(graph.khop(names[v], k=3, direction=direction, limit=args.limit)),
        "arrays": khop,
    },
}[args.query]

fits = degrees > 0
if args.query == "common":
    fits &= degrees <= 64
    fits[hub] = False
asked = np.random.default_rng(42).choice(np.flatnonzero(fits), args.nodes)
parts = [part.tolist() for part in np.array_split(asked, args.threads)]
times = {form: [] for form in forms}
rows = {}
# A limit that cuts is no news here.
warnings.simplefilter("ignore")
with ThreadPoolExecutor(args.threads) as pool:
    for turn in range(args.rounds + 1):
        for form in sorted(forms, reverse=turn % 2 == 1):
            ask = forms[form]
            start = time.perf_counter()
            rows[form] = sum(pool.map(lambda part: sum(map(ask, part)), parts))
            seconds = time.perf_counter() - start
            if turn > 0:
                times[form].append(round(seconds * 1e9 / args.nodes, 1))
print(
    json.dumps(
        {
            "query": args.query,
            "threads": args.threads,
            "nodes": len(degrees),
            "entries": len(targets),
            "hub_neighbors": int(degrees[hub]),
            "asked": args.nodes,
            # They differ by the loops, which an export drops.
            "rows": rows,
            "ns": times,
        }
    )
)
