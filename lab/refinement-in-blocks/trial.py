#!/usr/bin/env python3
# SPDX-License-Identifier: Apache-2.0 OR MIT
"""Refinement in the blocks of local moving (#1134): its quality, its bits, its reads.

    trial.py check   --out DIR --after BIN                      a minute, on web-google
    trial.py budgets --out DIR --after BIN GRAPH...             reads under hard limits
    trial.py quality --out DIR --after BIN --before BIN GRAPH... modularity over the seeds
    trial.py hash    --out DIR --after BIN GRAPH...             1, 4 and 16 threads
    trial.py table   --out DIR                                  the rows as tables

com-friendster at 16, 8 and 4 GiB is one command, after `check`:

    trial.py budgets --first --out DIR --after BIN friendster

- Time: about an hour on 16 threads of a quiet host. Two rounds of seven runs of level 0, of
  about 100 s each: com-orkut's 6 to 9 s, for 15 times the entries and 4 sweeps, not 6. Then
  the first quotient graph: the case that is ended runs on one thread, 20 to 30 minutes.
- Disk: 10.7 GB in DIR/stores, written once, for the store; the rows are small. The runs read
  up to 0.9 TB from the drive.
- Memory: a hard limit of 32G for the runs in RAM, of which level 0 uses about 14; the others
  run at their budgets.

`twitter-sym` can follow `friendster`, for two thirds of that. DIR holds no other graph's rows of
an older program: a row that is there is not run again.

BIN is `leiden_bench` (`cargo build --release -p everygraph-community --features arms --example
leiden_bench`); `--before` is the same program with the other rule. For the order of refinement both
end an iteration by the same rule (ADR 0015, fourth amendment). GRAPH is
a directory of $EVERYGRAPH_DATA/export, or a path. `--cpus` pins the runs (default: the half of
the cores of the long runs).

Each case is one row of DIR/KIND.jsonl, under its own hard limit (tools/bound.sh, no swap).
A case that has its row is not run again, so a trial that was stopped goes on with the same
command. A case that the budget refused or the kernel ended is a row too, with its exit status
and what it said last.

What a run of `budgets` reads, by the model, written before the runs. S is the data part of the
store, B what a sweep reads when it reads each block of the schedule once in whole pages of
4 KiB (`model_sweep_bytes`; S plus about a page for each block):

    strengths                S        a scan
    each sweep               <= B     the first one B, the later ones only their active nodes
    refinement               <= B     only the nodes that are still alone
    after it                 S        a scan, for the modularity of the refined communities

These bounds hold on one thread. A worker takes a reader for each 256 nodes, in the sweeps and in
refinement, and one that gets another worker's reads the page at the cut again: a small part of a
block of 2^14 entries, a large one where the lists are short (roadnet-ca: at the model on one
thread; on 16, 1.3 to 1.6 times it in the sweeps and 1.2 in refinement, less on a busy host).

With direct reads none of these depends on the budget. With reads through the page cache they
fall as far as the budget leaves room for a part of S, and are never more than read-ahead adds.
What a run holds on n nodes, by the model: 12 bytes a node for the strengths and the result, and
the larger of local moving (25, and 24 for each node of its largest round) and refinement (24,
and 16 for each node of its largest round), with 8 more where a list is too wide for a table;
so about 45 bytes a node: 2.95 GB on com-friendster and 1.9 GB on twitter-2010, beside the index
and the buffers.

The build of the first quotient graph, by its model, written after the first runs on web-google,
com-livejournal and roadnet-ca and before any on com-orkut and com-friendster. It reads the lists
in the order of the members of the refined communities, one or two times (a second time where the
budget has no room for the rows beside the graph). A read takes the pages of 4 KiB of one list,
less those that the reader kept from the list before it; the window plays no part, as nothing is
read ahead. So a pass reads

    at most    n' x 4 KiB + S     n' nodes with an entry, no two after one another in a page
    by a walk  model_quotient     over the members that refinement gave, which `--refined 1` does

and more for a row that is too wide for a table: every thread together reads it once to sum it
and twice to write it. So a row of more than 2^18 entries, set aside untried, adds two walks of
its lists, and one of 2^15 to 2^18 entries up to three (com-orkut read 1.2 times its walk, which
is what this explains; it was added after that run). com-friendster: 65.6 M nodes, so at most
279 GB, 27 stores for the walk of a pass; in the ADR's third amendment the wide rows hold 31 % of
its entries. A run whose walk says more than MOST_STORES and more than
WHOLE bytes is not run whole: one case, on one thread, ends after STOP stores of that step. One
thread builds the rows in order, so the entries that it has read stand against those that the
walk has passed after as many bytes (`model_first`).

The buckets of #60, by the same model: one pass in the order of the nodes reads S. Each entry goes
to a bucket as a record, 16 bytes in the design of #60 and 8 in the prototype (7.6 measured,
FINDINGS M1-02); a bucket that leaves the memory is written once and read back once. On
com-friendster that is 10.3 GB when the buckets stay in memory, and when all of them leave it
58 GB written and 58 read more at 16 bytes an entry, 29 and 29 at 8.
"""

import argparse
import json
import os
import resource
import statistics
import subprocess
import sys
import time
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
GIB = 1 << 30

# Fixed before the first run of the new rule. No seed is added after a look at the results.
# FINDINGS § F3-05 used 1 to 7.
SEEDS = range(11, 18)
SEEDS_TWITTER = range(11, 25)
THREADS = 16
THETA = "0.01"
# The windows of the readers of a stream.
WINDOW = 1 << 18
# What a process holds that the ledger does not count, taken off the hard limit.
OUTSIDE = 160 << 20

# The hard limits of the runs in RAM, and the budgets of `budgets`, by the bytes of the raw
# lists: the graphs of the issue in GiB, any other in parts of what its state needs.
LIMITS = {"friendster": "32G", "twitter-sym": "32G"}
# When the build of the first quotient graph is run to its end, by its model, and the stores
# after which it is ended where it is not.
MOST_STORES = 20
WHOLE = 64e9
STOP = 3


def cpu_half():
    script = f'. "{ROOT}/tools/host_lock.sh"; host_half long'
    done = subprocess.run(["bash", "-c", script], capture_output=True, text=True)
    return done.stdout.strip() or f"0-{os.cpu_count() - 1}"


def cpus(spec):
    for part in spec.split(","):
        a, _, b = part.partition("-")
        yield from range(int(a), int(b or a) + 1)


def busy(spec):
    """Seconds that the cores of `spec` were busy since the start of the host."""
    ids = {f"cpu{c}" for c in cpus(spec)}
    total = 0
    for line in Path("/proc/stat").read_text().splitlines():
        name, *t = line.split()
        if name in ids:
            t = [int(x) for x in t]
            total += sum(t[:8]) - t[3] - t[4]
    return total / os.sysconf("SC_CLK_TCK")


class Trial:
    def __init__(self, a, kind):
        self.a = a
        self.first = ["--first"] if a.first else []
        self.path = Path(a.out) / f"{kind}.jsonl"
        Path(a.out).mkdir(parents=True, exist_ok=True)
        self.done = {r["key"] for r in rows(self.path)}

    def run(self, key, binary, limit, args, cold=None, **about):
        """One case: a row, unless it has one."""
        if key in self.done:
            return
        if cold:
            for name in cold:
                fd = os.open(name, os.O_RDONLY)
                os.fsync(fd)
                os.posix_fadvise(fd, 0, 0, os.POSIX_FADV_DONTNEED)
                os.close(fd)
        command = [str(ROOT / "tools/bound.sh"), *self.first, limit, "taskset", "-c", self.a.cpus]
        command += [binary, *map(str, args)]
        load = os.getloadavg()[0]
        own = resource.getrusage(resource.RUSAGE_CHILDREN)
        start, before = time.time(), busy(self.a.cpus)
        done = subprocess.run(command, capture_output=True, text=True)
        wall, used = time.time() - start, busy(self.a.cpus) - before
        now = resource.getrusage(resource.RUSAGE_CHILDREN)
        mine = now.ru_utime + now.ru_stime - own.ru_utime - own.ru_stime
        cores = len(list(cpus(self.a.cpus)))
        row = {
            "key": key,
            **about,
            "limit": limit,
            "args": " ".join(map(str, args)),
            "exit": done.returncode,
            "wall": round(wall, 2),
            "load": load,
            "others_share": round(max(0.0, used - mine) / (wall * cores), 3),
        }
        try:
            row["out"] = json.loads(done.stdout)
        except json.JSONDecodeError:
            lines = [x for x in done.stderr.splitlines() if x.strip()]
            told = [x for x in lines if "Budget" in x or "rror" in x]
            row["error"] = (told or lines or [""])[-1][:600]
        with self.path.open("a") as f:
            f.write(json.dumps(row) + "\n")
        print(f"{key}: exit {done.returncode}, {wall:.1f} s", flush=True)


def rows(path):
    if not Path(path).exists():
        return []
    # A run that was stopped while it wrote leaves half a line.
    out = []
    for line in Path(path).read_text().splitlines():
        try:
            out.append(json.loads(line))
        except json.JSONDecodeError:
            continue
    return out


def graph_dir(name):
    if "/" in name:
        return Path(name)
    return Path(os.environ["EVERYGRAPH_DATA"]) / "export" / name


def store(a, graph):
    """The store of `graph`, written once: list by list, so in little memory."""
    out = Path(a.out) / "stores" / graph.name
    if not (out / "adjacency.index").exists():
        limit = ["bash", str(ROOT / "tools/bound.sh"), "8G"]
        command = [a.after, "encode", "--graph", graph, "--out", out]
        subprocess.run([*limit, *map(str, command)], check=True)
    return out


def usual_limit(name):
    return LIMITS.get(name, "8G")


def budgets(a, graphs, limits=None, rounds=2):
    """Level 0 to the end of refinement, in memory and at each budget with direct reads and
    through the page cache; then whole runs."""
    trial = Trial(a, "budgets")
    for name in graphs:
        graph = graph_dir(name)
        name = graph.name
        kept = store(a, graph)
        cold = [kept / "adjacency.data"]
        common = ["run", "--graph", graph, "--store", kept, "--threads", THREADS]
        common += ["--seed", SEEDS[0]]
        steps = [*common, "--refined", 1]
        streamed = ["--source", "streamed", "--window", WINDOW]

        def case(what, limit, args, r, name=name):
            in_bytes = int(limit[:-1]) << {"G": 30, "M": 20}[limit[-1]]
            ledger = (in_bytes - OUTSIDE) >> 20
            key = f"{name}/{what}/{limit}/{r}"
            args = [*args, "--budget-mib", ledger]
            trial.run(key, a.after, limit, args, cold, graph=name, what=what, round=r)

        for r in range(rounds):
            cases = [("ram", usual_limit(name), [*steps, "--source", "compressed"])]
            for limit in limits or ["16G", "8G", "4G"]:
                cases.append(("direct", limit, [*steps, *streamed, "--direct", 1]))
                cases.append(("buffered", limit, [*steps, *streamed]))
            for i in range(len(cases)):
                case(*cases[(i + r) % len(cases)], r)
        row = next((r for r in rows(trial.path) if r["graph"] == name and "out" in r
                    and "model_quotient" in r["out"]), None)
        if row is None:
            print(f"{name}: no run of level 0 gave the model of the quotient graph")
            continue
        model, size = row["out"]["model_quotient"][0], row["out"]["store_bytes"]
        tops = limits or ["16G", "8G"]
        if model > MOST_STORES * size and model > WHOLE:
            stop = ["--stop-step", STOP * size, "--threads", 1]
            case("quotient", tops[0], [*common, *streamed, "--direct", 1, *stop], 0)
            continue
        # To the last level: the quotient graphs are in memory, whatever the budget.
        case("whole-ram", usual_limit(name), [*common, "--source", "compressed"], 0)
        for limit in tops:
            case("whole-direct", limit, [*common, *streamed, "--direct", 1], 0)


def variants(graph):
    """The refinements that a graph is asked: directed where it knows its arcs."""
    greedy, drawn = [], ["--refine", "random", "--theta", THETA]
    if (graph / "arcs.u8").exists():
        return [("directed", greedy, [1]), ("directed-randomized", drawn, [1])]
    if graph.name == "twitter-sym":
        return [("greedy", greedy, [1]), ("randomized", drawn, [1])]
    return [("greedy", greedy, [1, 3]), ("randomized", drawn, [1])]


def quality(a, graphs):
    trial = Trial(a, "quality")
    for name in graphs:
        graph = graph_dir(name)
        name = graph.name
        directed = ["--directed", 1] if (graph / "arcs.u8").exists() else []
        seeds = SEEDS_TWITTER if name == "twitter-sym" else SEEDS
        for variant, refine, iterations in variants(graph):
            for k in iterations:
                for seed in seeds:
                    arms = [("before", a.before), ("after", a.after)]
                    for arm, binary in arms[:: 1 if seed % 2 else -1]:
                        args = ["run", "--graph", graph, "--threads", THREADS, *directed]
                        args += [*refine, "--iterations", k, "--seed", seed]
                        about = dict(graph=name, variant=variant, iterations=k, seed=seed)
                        key = f"{name}/{variant}/{k}/{seed}/{arm}"
                        trial.run(key, binary, usual_limit(name), args, arm=arm, **about)


def hashes(a, graphs):
    trial = Trial(a, "hash")
    for name in graphs:
        graph = graph_dir(name)
        name = graph.name
        directed = ["--directed", 1] if (graph / "arcs.u8").exists() else []
        for variant, refine, _ in variants(graph):
            for threads in [1, 4, 16]:
                args = ["run", "--graph", graph, "--threads", threads, *directed, *refine]
                args += ["--seed", SEEDS[0], "--check", 1]
                about = dict(graph=name, variant=variant, threads=threads)
                key = f"{name}/{variant}/{threads}"
                trial.run(key, a.after, usual_limit(name), args, **about)


def split_steps(out):
    """The bytes of level 0 of the first iteration: before, each sweep, refinement, after."""
    sweeps = out["stats"][0]["sweeps"]
    steps = [*out["step_bytes"], *[0] * (sweeps + 3)]
    first = out["stats"][0]
    last = sweeps + 2 if len(out["stats"]) == 1 else None
    after = sum(steps[sweeps + 2 :]) if last is None else steps[sweeps + 2]
    assert first["level"] == 0
    return steps[0], steps[1 : sweeps + 1], steps[sweeps + 1], after


def table_budgets(path):
    found = rows(path)
    ram = {(r["graph"], r["what"], r["round"]): r for r in found if "ram" in r["what"]}
    models = {r["graph"]: r["out"] for r in found if "model_quotient" in r.get("out", {})}
    quotients = []
    print("graph | case | limit | round | hash as in RAM | stores: before; sweeps; refinement;"
          " after; total | model of a sweep | read from the drive, GB | ledger, process: GB |"
          " time / RAM | others")
    for r in found:
        head = f"{r['graph']} | {r['what']} | {r['limit']} | {r['round']}"
        if "out" not in r:
            print(f"{head} | exit {r['exit']}: {r.get('error', '')}")
            continue
        out = r["out"]
        model = models.get(r["graph"])
        if out.get("stopped"):
            # The step that was ended, and the entries read since its start.
            at = max(range(len(out["step_bytes"])), key=lambda i: out["step_bytes"][i])
            entries = out["entries"] - out["step_begins"][at][2]
            quotients.append((r, out["step_bytes"][at], entries, model))
            continue
        whole = "whole-" if r["what"].startswith("whole") else ""
        ref = ram.get((r["graph"], f"{whole}ram", r["round"]), {}).get("out")
        same = ref and ref["hash_levels"] == out["hash_levels"]
        ratio = out["seconds_all"][0] / ref["seconds_all"][0] if ref else 0
        reads = "in memory | -"
        if "step_bytes" in out:
            s = out["store_bytes"]
            b, sweeps, refinement, after = split_steps(out)
            if whole:
                quotients.append((r, after, None, model))
            each = " ".join(f"{x / s:.3f}" for x in sweeps)
            total = sum(out["step_bytes"]) / s
            reads = (f"{b / s:.3f}; {each}; {refinement / s:.3f}; {after / s:.3f}; {total:.3f}"
                     f" | {out['model_sweep_bytes'] / s:.3f}")
        print(f"{head} | {'yes' if same else 'NO'} | {reads} | {out['read_bytes'] / 1e9:.2f} |"
              f" {out['peak_reserved'] / 1e9:.2f}, {out['rss_peak'] / 1e9:.2f} | {ratio:.2f} |"
              f" {r['others_share']}")


    print("\ngraph | limit | the first quotient graph, read: stores | by the model | passes |"
          " the walk, stores | rows set aside | every list alone")
    for r, read, entries, model in quotients:
        if model is None:
            continue
        size, m = model["store_bytes"], model["stats"][0]["entries"]
        walk, alone, long, _, maybe = model["model_quotient"]
        if entries:
            # Between two stores the walk's entries go up in a line.
            at = [[0, 0], *model["model_first"]]
            k = next((k for k in range(1, len(at)) if at[k][0] >= read), len(at) - 1)
            (a, x), (b, y) = at[k - 1], at[k]
            by = x + (y - x) * (read - a) / (b - a)
            read = f"ended at {read / size:.2f}: {entries / m:.4f} of the entries"
            by = f"{by / m:.4f}"
        else:
            # Of a second pass, a row that was set aside is not tried in a table again.
            passes = r["out"]["stats"][0]["passes"]
            low = passes * walk + (2 if passes == 1 else 3) * long
            most = low + (3 if passes == 1 else 4) * maybe
            read, by = f"{read / size:.2f}", f"{low / size:.2f} to {most / size:.2f}"
        passes = r["out"]["stats"][0]["passes"] if not entries else "-"
        print(f"{r['graph']} | {r['limit']} | {read} | {by} | {passes} | {walk / size:.2f} |"
              f" {long / size:.2f}, {maybe / size:.2f} | {alone / size:.2f}")


def table_quality(path):
    cells = {}
    for r in rows(path):
        cell = cells.setdefault((r["graph"], r["variant"], r["iterations"]), {})
        cell.setdefault(r["arm"], {})[r["seed"]] = r.get("out")
    print("graph | refinement | iterations | seeds | before: Q | after: Q | against before's"
          " range | after - before by seed: mean, lower on | time after / before |"
          " refined communities, entries of level 1: after / before")
    for (graph, variant, k), arms in cells.items():
        both = [s for s in arms.get("before", {}) if arms["before"][s] and
                arms.get("after", {}).get(s)]
        if not both:
            continue
        b, c = ([arms[x][s] for s in both] for x in ("before", "after"))
        q = [[r["modularity"] for r in x] for x in (b, c)]
        spread = [f"{statistics.median(x):.5f} [{min(x):.5f}, {max(x):.5f}]" for x in q]
        mid = statistics.median(q[1])
        place = "below" if mid < min(q[0]) else "above" if mid > max(q[0]) else "in"
        off = [y - x for x, y in zip(*q)]
        lower = sum(d < 0 for d in off)

        def ratio(f):
            return statistics.median(f(y) / f(x) for x, y in zip(b, c))

        time_ratio = ratio(lambda r: r["seconds_all"][0])
        refined = ratio(lambda r: r["stats"][0]["communities"])
        level_1 = ratio(lambda r: r["stats"][min(1, len(r["stats"]) - 1)]["entries"])
        print(f"{graph} | {variant} | {k} | {len(both)} | {spread[0]} | {spread[1]} | {place} |"
              f" {statistics.mean(off):+.5f}, {lower} of {len(both)} | {time_ratio:.2f} |"
              f" {refined:.3f}, {level_1:.3f}")


def table_hash(path):
    cells = {}
    for r in rows(path):
        cells.setdefault((r["graph"], r["variant"]), []).append(r)
    for (graph, variant), found in cells.items():
        seen = {r["out"]["hash_levels"] if "out" in r else f"exit {r['exit']}" for r in found}
        apart = {r["out"].get("disconnected") for r in found if "out" in r}
        threads = [r["threads"] for r in found]
        print(f"{graph} | {variant} | threads {threads} | {' '.join(sorted(seen))} |"
              f" disconnected {apart}")


def main():
    p = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawTextHelpFormatter)
    p.add_argument("kind", choices=["check", "budgets", "quality", "hash", "table"])
    p.add_argument("graphs", nargs="*")
    p.add_argument("--out", required=True)
    p.add_argument("--after")
    p.add_argument("--before")
    p.add_argument("--limits", help="the budgets, such as 16G,8G,4G")
    p.add_argument("--rounds", type=int, default=2)
    p.add_argument("--cpus", default=None)
    p.add_argument("--first", action="store_true", help="as tools/bound.sh, for a timed trial")
    a = p.parse_args()
    a.cpus = a.cpus or cpu_half()
    limits = a.limits.split(",") if a.limits else None
    if a.kind == "budgets":
        budgets(a, a.graphs, limits, a.rounds)
    elif a.kind == "quality":
        quality(a, a.graphs)
    elif a.kind == "hash":
        hashes(a, a.graphs)
    elif a.kind == "check":
        budgets(a, ["web-google"], ["1G", "512M", "256M"], 1)
        hashes(a, ["web-google"])
        streamed = [r for r in rows(Path(a.out) / "budgets.jsonl") if r["what"] == "direct"]
        sums = [sum(r["out"]["step_bytes"]) for r in streamed]
        hash_of = {r["out"]["hash_levels"] for r in rows(Path(a.out) / "budgets.jsonl")
                   if "out" in r and not r["what"].startswith("whole")}
        threads = {r["out"]["hash_levels"] for r in rows(Path(a.out) / "hash.jsonl")
                   if r["variant"] == "greedy"}
        if len(streamed) != 3 or not all(sums) or len(hash_of) != 1 or len(threads) != 1:
            sys.exit(f"check: {len(streamed)} direct runs read {sums}, hashes {hash_of} {threads}")
        print("check: ok")
    if a.kind in ("check", "table", "budgets"):
        for kind, table in [("budgets", table_budgets), ("quality", table_quality),
                            ("hash", table_hash)]:
            if (Path(a.out) / f"{kind}.jsonl").exists() and (a.kind != "budgets" or
                                                             kind == "budgets"):
                table(Path(a.out) / f"{kind}.jsonl")


if __name__ == "__main__":
    main()
