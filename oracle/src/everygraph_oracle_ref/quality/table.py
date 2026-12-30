# SPDX-License-Identifier: Apache-2.0 OR MIT
"""The quality table: every tool on every graph, one JSON line a row, and its Markdown.

Rows, by `row`: `run` (the machine, the revision, the settings), `graph`, `partition` (one
tool, one seed: its measures), `tool` (one tool over its seeds: the spread) and `order` (a
renumbered graph against the graph it renumbers).
"""

from __future__ import annotations

import datetime
import itertools
import json
import lzma
import os
import platform
import statistics
import subprocess
from pathlib import Path

import numpy as np

from .csr import Csr
from .graphs import REPO, known_groups, prepare, source
from .measure import agreement, chance, measure, similarity, spread
from .tools import Job, partitions

FORMAT = "everygraph-quality"
VERSION = 1
# Everygraph's default (ADR 0015), its other two qualities and its fast mode; then the references.
DEFAULT_TOOLS = ["everygraph", "everygraph-low", "everygraph-high", "everygraph-fast", "networkit-leiden", "networkit-plm", "igraph-leiden",
                 "igraph-multilevel", "leidenalg", "gve-leiden"]
# The exact optimum takes an integer program: only for a graph this small.
EXACT_NODES = 40
# What Everygraph says of its own modularity may differ by the rounding of the weights to
# integers and of the sums.
SAME = 1e-6


def machine() -> dict:
    cpu = next((line.split(":")[1].strip() for line in Path("/proc/cpuinfo").read_text().splitlines() if line.startswith("model name")), platform.machine())
    revision = subprocess.run(["git", "-C", REPO, "describe", "--always", "--dirty", "--abbrev=12"], capture_output=True, text=True).stdout.strip()
    return {
        "started": datetime.datetime.now(datetime.UTC).isoformat(timespec="seconds"),
        "revision": revision,
        "cpu": cpu,
        "cpus": os.process_cpu_count() if hasattr(os, "process_cpu_count") else len(os.sched_getaffinity(0)),
        "memory_gib": round(os.sysconf("SC_PAGE_SIZE") * os.sysconf("SC_PHYS_PAGES") / 2**30, 1),
        "load": round(os.getloadavg()[0], 1),
        "system": platform.platform(),
    }


def run(names: list[str], tools: list[str] | None, seeds: int, threads: int, resolution: float, cuts: int | None,
        data: Path | None, work: Path, everygraph: Path, gve: Path, out: Path) -> int:
    """Writes the rows to `out`. Returns 1 when a partition of Everygraph has a disconnected
    community, or another modularity than the program says."""
    failed = []
    with out.open("x") as f:

        def write(row: str, **fields) -> None:
            print(json.dumps({"row": row, **fields}), file=f, flush=True)

        write("run", format=FORMAT, version=VERSION, **machine(), seeds=seeds, resolution=resolution, cuts=cuts)
        for name in names:
            d = prepare(name, data, work, everygraph)
            meta = json.loads((d / "meta.json").read_text())
            g = Csr.load(d)
            planted = {level: np.load(d / f"planted-{level}.npy") for level in meta.get("planted", {}).get("levels", [])}
            truth = {f"planted_{level}": measure(g, labels, resolution, cuts=cuts) for level, labels in planted.items()}
            if any(m["disconnected"] for m in truth.values()):
                raise SystemExit(f"{name}: a planted community is not connected, so no tool can be asked to find it")
            write("graph", **meta, **truth)
            groups = known_groups(name, d)
            exact = ["igraph-optimal"] if g.n <= EXACT_NODES and tools is None else []
            for tool in (tools or DEFAULT_TOOLS) + exact:
                job = Job(d, d / "partitions" / tool.replace(":", "-"), [0] if tool in exact else list(range(seeds)), None, threads, resolution, everygraph, gve)
                made, found = [], []
                for part in partitions(tool, job):
                    labels = np.load(part.pop("labels"))
                    row = {"graph": name, "tool": tool, **part, **measure(g, labels, resolution, cuts=cuts)}
                    row |= {f"planted_{level}": similarity(truth, labels) for level, truth in planted.items()}
                    if groups:
                        row["known_groups"] = agreement(labels, groups)
                    write("partition", **row)
                    made.append(row)
                    found.append(labels)
                    if tool.startswith("everygraph"):
                        if row["disconnected"]:
                            failed.append(f"{name}, {tool}, seed {row['seed']}: {row['disconnected']} disconnected communities")
                        if not np.isclose(row["modularity"], row["reported_modularity"], rtol=0, atol=SAME):
                            failed.append(f"{name}, {tool}, seed {row['seed']}: modularity {row['modularity']}, the program says {row['reported_modularity']}")
                write("tool", graph=name, tool=tool, **_over_seeds(made), **spread(found))
                if "order_of" in meta:
                    _against_order(write, name, tool, d, work / meta["order_of"], found)
    for line in failed:
        print(f"FAILED {line}")
    return 1 if failed else 0


def _over_seeds(rows: list[dict]) -> dict:
    first, values = rows[0], [r["modularity"] for r in rows]
    return {
        **{k: first[k] for k in ("version", "algorithm", "iterations", "threads")},
        "repetitions": len(rows),
        "modularity_mean": statistics.fmean(values),
        "modularity_min": min(values),
        "modularity_max": max(values),
        "seconds_median": statistics.median(r["seconds"] for r in rows),
    }


def _against_order(write, name: str, tool: str, d: Path, base: Path, found: list) -> None:
    """Each partition of a renumbered graph against the one of the same seed on the graph
    that it renumbers, when this work directory has it."""
    place, kept = np.load(d / "place.npy"), []
    for seed, labels in enumerate(found):
        before = base / "partitions" / d.joinpath(tool.replace(":", "-")).name / f"seed-{seed}.npy"
        if before.exists():
            kept.append(similarity(np.load(before), labels[place]))
    if kept:
        write("order", graph=name, order_of=base.name, tool=tool, seeds=len(kept), **{k: statistics.fmean(s[k] for s in kept) for k in kept[0] if kept[0][k] is not None})


# ---------------------------------------------------------------- the Markdown


def _number(x, digits: int = 4) -> str:
    return "" if x is None else f"{x:,}" if isinstance(x, int) else f"{x:.{digits}f}"


def report(files: list[Path]) -> str:
    """The rows as Markdown: a table a graph, medians over the seeds beside the modularity."""
    lines = []
    for file in files:
        with (lzma.open if file.suffix == ".xz" else open)(file, "rt") as f:
            rows = [json.loads(line) for line in f]
        head = rows[0]
        lines += [f"{head['cpu']}, {head['cpus']} CPUs, {head['memory_gib']} GiB, load {head['load']}; revision {head['revision']}, {head['started']}. "
                  f"{head['seeds']} seeds, resolution {head['resolution']}.", ""]
        values = {}
        for r in (r for r in rows if r["row"] == "partition"):
            values.setdefault(r["graph"], {}).setdefault(r["tool"], []).append(r["modularity"])
        for graph in (r for r in rows if r["row"] == "graph"):
            lines += _table(graph, [r for r in rows if r.get("graph") == graph["name"]]) + _differences(graph["name"], values)
    return "\n".join(lines)


def _table(graph: dict, rows: list[dict]) -> list[str]:
    levels = graph.get("planted", {}).get("levels", [])
    known = any("known_groups" in r for r in rows)
    head = ["tool", "version", "iterations", "runs", "threads", "modularity, mean (min to max)", "communities", "under 10", "disconnected",
            "conductance", "poorly connected", "seeds alike", "frustrated nodes"]
    head += [f"like the {level}" for level in levels] + ["precision, recall of the known groups"] * known
    lines = [f"### {graph['name']}: {graph['family']}, {graph['nodes']:,} nodes, {graph['pairs']:,} pairs", ""]
    for level in levels:
        p = graph[f"planted_{level}"]
        lines += [f"Planted {level}: {p['communities']}, {p['disconnected']} disconnected, modularity {p['modularity']:.4f}.", ""]
    lines += ["| " + " | ".join(head) + " |", "|" + "---|" * len(head)]
    for tool in (r for r in rows if r["row"] == "tool"):
        parts = [r for r in rows if r["row"] == "partition" and r["tool"] == tool["tool"]]

        def median(key: str, of=lambda r: r):
            values = [of(r)[key] for r in parts if of(r)[key] is not None]
            return statistics.median(values) if values else None

        cells = [tool["tool"].partition(":")[0], tool["version"], _number(tool["iterations"]) or "none", str(tool["repetitions"]), str(tool["threads"]),
                 f"{tool['modularity_mean']:.4f} ({tool['modularity_min']:.4f} to {tool['modularity_max']:.4f})",
                 *(f"{median(k):,.0f}" for k in ("communities", "under_10", "disconnected")),
                 _number(median("conductance_median"), 3), _number(median("poorly_connected"), 3),
                 _number(tool.get("element_centric"), 3), _number(tool.get("frustrated_nodes"), 3)]
        cells += [_number(median("element_centric", lambda r: r[f"planted_{level}"]), 3) for level in levels]  # noqa: B023
        if known:
            cells.append(", ".join(_number(median(k, lambda r: r["known_groups"]), 3) for k in ("precision", "recall")))
        lines.append("| " + " | ".join(cells) + " |")
    for r in (r for r in rows if r["row"] == "order"):
        lines += ["", f"{r['tool']} against {r['order_of']} at the same seed: element-centric {r['element_centric']:.3f}, "
                      f"pairs kept {_number(r.get('pairs_kept'), 3) or 'none'}, communities kept {_number(r.get('communities_kept'), 3) or 'none'}."]
    return lines + [""]


def _differences(name: str, values: dict) -> list[str]:
    """The differences of mean modularity that a document quotes, each with its `chance`:
    Everygraph against the best reference, fast against the default, and a stored order
    against the orders before it in the file."""
    here = values.get(name, {})
    ours = [tool for tool in here if tool.startswith("everygraph")]
    references = [tool for tool in here if tool not in ours and tool != "igraph-optimal"]
    against = []
    if references:
        best = max(references, key=lambda tool: round(statistics.fmean(here[tool]), 9))
        against += [(tool, f"{best}, the best reference", here[best]) for tool in ours]
    if {"everygraph", "everygraph-fast"} <= here.keys():
        against.append(("everygraph-fast", "everygraph", here["everygraph"]))
    for other in itertools.takewhile(lambda other: other != name, values):
        if other.partition("@")[0] == name.partition("@")[0]:
            against += [(tool, other, values[other][tool]) for tool in ours if tool in values[other]]
    lines = [f"- {tool} against {what}: modularity {statistics.fmean(here[tool]) - statistics.fmean(b):+.5f}, p {chance(here[tool], b):.4f}" for tool, what, b in against]
    return lines + [""] * bool(lines)


def main(a) -> int:
    if a.quality == "report":
        print(report(a.files))
        return 0
    if a.quality == "score":
        from .tools import _names, read_labels

        print(json.dumps(measure(Csr.load(a.graph), read_labels(a.labels, _names(a.graph)), a.resolution, a.cpm), indent=1))
        return 0
    for name in a.graphs:
        source(name)  # refuses an unknown name before any work
    return run(a.graphs, a.tools, a.seeds, a.threads, a.resolution, a.cuts, a.data_root, a.work, a.everygraph.resolve(), a.gve.resolve(), a.out)
