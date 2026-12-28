# SPDX-License-Identifier: Apache-2.0 OR MIT
"""The tables of bench/specs/references.toml, from its rows and its validation:

    python3 bench/references/tables.py DIR ROWS.jsonl [ROWS.jsonl ...] [--times | --best]
    python3 bench/references/tables.py --order CONSECUTIVE.jsonl INTERLEAVED.jsonl
    python3 bench/references/tables.py --capacity ROWS.jsonl

- the validation of every tool's output against Everygraph's (the `*.json` files of
  DIR, which the `validate` cases of the spec write in {work}/refs/validation);
- memory peaks, and with `--times` (official rows only) the median kernel time of each
  case with its spread, and for Leiden its modularity with its spread.

With `--best` (official rows only): per kernel, graph and thread count, Everygraph against
the fastest other tool that passed its validation, with algorithm, precision, storage and
measurement level of both in the same row, the ratio of the medians, and the issue of a
gap (`GAPS`).

With `--order`: the order check (README.md), the same cases run consecutively and then
interleaved; per case the median of each run and their ratio with a 95% percentile
bootstrap interval (each run resampled on its own, 10,000 resamples, seeded).

With `--capacity`: the capacity curve of the `capacity` group, per tool, kernel and
budget: the outcome (seconds, OOM, refusal, timeout) and the counters that show where
the data lived: anonymous and file peaks, bytes read, major faults (memory.stat).

A row is shown only when its tool passed the last validation of its graph and kernel
(`passed`): a tool whose output was not checked, or differs, is not reported.
Leiden tools do not run with equal settings, so their table has no ratio.
"""

import glob
import json
import os
import statistics
import sys
from collections import defaultdict

GRAPHS = ["lj", "orkut", "roadnet-ca", "web-google", "forest-20", "rmat-20-a570", "twitter-sym", "uk-2005",
          "europe-osm", "friendster"]
GIB = 1 << 30
KERNELS = {"pagerank": "pr64", "cc": "cc", "kcore": "kcore", "bfs": "bfs", "sssp": "sssp", "tc": "tc",
           "leiden": "leiden", "louvain": "leiden"}


def load_validation(directory):
    """{graph: line of run.py validate}, from the files of DIR."""
    out = {}
    for path in sorted(glob.glob(os.path.join(directory, "*.json"))):
        line = json.loads(open(path).read().splitlines()[-1])
        out[line["graph"]] = line
    return out


def check_of(row):
    """(graph, kernel, tool) of the validation check that covers a harness row."""
    bench, v = row["benchmark"], row.get("vars", {})
    if bench.startswith("friendster-"):
        tool, (kernel, graph) = bench.split("-", 1)[1], (v.get("kernel", "cc"), "friendster")
        if tool == "ucr":
            tool, kernel = kernel.split("/")
        elif tool == "gbbs" and kernel == "connectit":
            tool, kernel = "connectit", "cc"
        elif tool == "cost":
            kernel = "cc"
        return graph, kernel.removesuffix("64"), tool
    family, tool = bench.split("-", 1)
    kernel = KERNELS[family]
    if kernel == "leiden":
        tool = {"gve": f"gve-{v.get('type')}", "igraph": "igraph",
                "networkit": "networkit-leiden" if family == "leiden" else "networkit-plm"}[tool]
    return v.get("graph"), kernel, tool


def passed(row, validation):
    """Whether the row's tool passed the last validation of its graph and kernel.
    Everygraph's own rows (`eg`) need a validation of the graph that skipped nothing."""
    graph, kernel, tool = check_of(row)
    line = validation.get(graph)
    if line is None or line.get("skipped_count", len(line.get("skipped", []))) > 0:
        return False
    if tool == "eg":
        return any(r["kernel"] == kernel for r in line["results"])
    return any(r["kernel"] == kernel and r["tool"] == tool and r["valid"] for r in line["results"])


def validation_table(validation):
    cells, facts = defaultdict(dict), defaultdict(dict)
    for graph, line in validation.items():
        for r in line["results"]:
            cells[(r["kernel"], r["tool"])][graph] = "yes" if r["valid"] else f"**no** ({r['detail']})"
            if r["valid"] and r["kernel"] != "leiden":
                facts[r["kernel"]][graph] = r["detail"].split(" (ours")[0]
    graphs = [g for g in GRAPHS if g in validation]
    print("| kernel | tool | " + " | ".join(graphs) + " |")
    print("|---|---|" + "---|" * len(graphs))
    for (kernel, tool), by in sorted(cells.items()):
        print(f"| {kernel} | {tool} | " + " | ".join(by.get(g, "—") for g in graphs) + " |")
    print("\n| kernel | " + " | ".join(graphs) + " |")
    print("|---|" + "---|" * len(graphs))
    for kernel in ("cc", "kcore", "bfs", "sssp", "tc"):
        row = facts[kernel]
        if kernel == "tc":
            row = {g: d.split(": ")[-1].split(",")[0].rstrip("}") + " triangles" for g, d in row.items()}
        print(f"| {kernel} | " + " | ".join(row.get(g, "—") for g in graphs) + " |")


def spread(xs):
    xs = sorted(x for x in xs if x is not None)
    return (statistics.median(xs), xs[0], xs[-1]) if xs else (None, None, None)


def case_table(rows, validation, times):
    by_case = defaultdict(list)
    for r in rows:
        if r["status"] == "ok" and r["group"] != "validation" and passed(r, validation):
            by_case[r["case"]].append(r)
    head = "| case | anon peak GiB | memory.peak GiB |"
    if times:
        head += " kernel s, median (min–max) | modularity, median (min–max) |"
    print("\n" + head)
    print("|---|" + "---|" * (head.count("|") - 2))
    for case, rs in by_case.items():
        anon = statistics.median(r["memory"]["anon_peak_bytes"] for r in rs) / GIB
        peak = statistics.median(r["memory"]["peak_bytes"] for r in rs) / GIB
        line = f"| {case} | {anon:.2f} | {peak:.2f} |"
        if times:
            t, q = (spread(r["metrics"].get(k) for r in rs) for k in ("seconds", "modularity"))
            line += f" {t[0]:.4g} ({t[1]:.4g}–{t[2]:.4g}) |" if t[0] is not None else " — |"
            line += f" {q[0]:.4f} ({q[1]:.4f}–{q[2]:.4f}) |" if q[0] is not None else " — |"
        print(line)


# The issue that works on the gap of each kernel.
GAPS = {"pr64": "#438", "cc": "#838", "kcore": "#670", "bfs": "#670", "sssp": "#670"}
# The kernels that the spec does not compare, and why.
NOT_COMPARED = {
    "triangles": "Everygraph's count is not in the validation yet (#100)",
    "communities": "no row of Everygraph in the spec yet (#100); the settings of the tools differ, so a time "
                   "stands next to its modularity, with no ratio",
}


def level(row):
    """The measurement level of a row's primary metric, for people."""
    lv = (row.get("levels") or {}).get(row["primary"])
    if lv is None:
        return "kernel in process, level not recorded"
    if lv == "process":
        return "kernel in process, one number per process"
    return f"kernel in process, {next(iter(lv.values()))} of iterations"


def described(row):
    c, rec = row["conditions"], row.get("recorded") or {}
    return (f"{rec.get('algorithm', c.get('tool'))}; {c.get('precision', 'exact')}; {c.get('storage')}; "
            f"{level(row)}")


def best_table(rows, validation):
    """Everygraph against the fastest validated other tool, per kernel, graph and threads."""
    by = defaultdict(lambda: defaultdict(list))
    for r in rows:
        if r["status"] != "ok" or r["group"] in ("validation", "communities", "triangles", "native", "capacity"):
            continue
        if not r["official"] or r.get("disturbance", {}).get("disturbed") or not passed(r, validation):
            continue
        graph, kernel, tool = check_of(r)
        # Like for like: Everygraph's SSSP is f64; the integer codes are not its peers.
        if kernel == "sssp" and tool not in ("eg", "gap-f64"):
            continue
        by[(kernel, graph, r["threads"])][tool].append(r)
    print("| kernel | graph | threads | Everygraph: algorithm; precision; storage; level | s | "
          "best known: tool; algorithm; precision; storage; level | s | ratio | issue of the gap |")
    print("|" + "---|" * 9)
    for (kernel, graph, threads), tools in sorted(by.items(), key=lambda k: (k[0][0], GRAPHS.index(k[0][1])
                                                                              if k[0][1] in GRAPHS else 99, k[0][2])):
        ours = tools.get("eg")
        others = {t: rs for t, rs in tools.items() if t != "eg"}
        if not ours or not others:
            continue
        med = {t: statistics.median(r["metrics"][r["primary"]] for r in rs) for t, rs in tools.items()}
        best = min(others, key=med.get)
        ratio = med["eg"] / med[best]
        gap = GAPS.get(kernel, "") if ratio > 1 else "none: Everygraph is the fastest here"
        print(f"| {kernel} | {graph} | {threads} | {described(ours[0])} | {med['eg']:.4g} | "
              f"{best}: {described(others[best][0])} | {med[best]:.4g} | {ratio:.2f} | {gap} |")
    for kernel, why in NOT_COMPARED.items():
        print(f"| {kernel} | — | — | {why} | | | | | |")


def order_table(consecutive, interleaved):
    """Interleaved against consecutive order, per case: medians and their ratio."""
    import random

    def counted(rows):
        by = defaultdict(list)
        for r in rows:
            if r["status"] == "ok" and not r.get("disturbance", {}).get("disturbed"):
                by[r["case"]].append(r["metrics"][r["primary"]])
        return by

    a, b = counted(consecutive), counted(interleaved)
    rng = random.Random(265)
    print("| case | consecutive s | interleaved s | ratio [95% interval] | n |")
    print("|---|---|---|---|---|")
    for case in a:
        if case not in b or len(a[case]) < 2 or len(b[case]) < 2:
            continue
        ratios = sorted(statistics.median(rng.choices(b[case], k=len(b[case])))
                        / statistics.median(rng.choices(a[case], k=len(a[case]))) for _ in range(10000))
        ma, mb = statistics.median(a[case]), statistics.median(b[case])
        print(f"| {case} | {ma:.4g} | {mb:.4g} | {mb / ma:.3f} [{ratios[250]:.3f}, {ratios[9749]:.3f}] | "
              f"{len(a[case])}, {len(b[case])} |")


def capacity_table(rows):
    """The capacity curve: one line per tool, kernel and budget, in budget order."""
    def outcome(r):
        if r["status"] == "ok" and (r.get("recorded") or {}).get("status", "ok") != "ok":
            return r["recorded"]["status"]
        if r["status"] != "ok":
            return r["status"]
        return f"{r['metrics'][r['primary']]:.3g} s"

    lines = []
    for r in rows:
        if r["group"] != "capacity":
            continue
        v, m, io = r["vars"], r.get("memory") or {}, r.get("io") or {}
        kernel = v.get("op") or v.get("kernel")
        lines.append(((r["conditions"]["tool"], kernel, int(v["budget"])), [
            outcome(r), f"{m.get('anon_peak_bytes', 0) / GIB:.2f}", f"{m.get('file_peak_bytes', 0) / GIB:.2f}",
            f"{io.get('read_bytes', 0) / GIB:.2f}", str(m.get("major_faults", "—"))]))
    print("| tool | kernel | budget GiB | outcome | anon peak GiB | file peak GiB | read GiB | major faults |")
    print("|---|---|---|---|---|---|---|---|")
    for (tool, kernel, budget), cells in sorted(lines):
        print(f"| {tool} | {kernel} | {budget} | " + " | ".join(cells) + " |")


def main(argv):
    if argv[:1] == ["--capacity"]:
        capacity_table([json.loads(line) for path in argv[1:] for line in open(path)])
        return
    if argv[:1] == ["--order"]:
        order_table(*([json.loads(line) for line in open(path)] for path in argv[1:3]))
        return
    times, best = "--times" in argv, "--best" in argv
    args = [a for a in argv if a not in ("--times", "--best")]
    validation = load_validation(args[0])
    rows = [json.loads(line) for path in args[1:] for line in open(path)]
    if best:
        best_table(rows, validation)
        return
    validation_table(validation)
    case_table(rows, validation, times)


if __name__ == "__main__":
    main(sys.argv[1:])
