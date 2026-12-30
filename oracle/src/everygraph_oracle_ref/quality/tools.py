# SPDX-License-Identifier: Apache-2.0 OR MIT
"""The tools whose partitions the protocol compares, and the readers of what they write.

A tool runs in a process of its own (`python -m everygraph_oracle_ref.quality.tools`): it
reads one prepared graph, makes one partition a seed, and leaves each as an array of
labels in the graph's order. Its defaults stand, but for the resolution, the threads and
the iterations, which each row of the result names.
"""

from __future__ import annotations

import argparse
import json
import os
import random
import subprocess
import sys
import time
from collections.abc import Callable, Iterator
from dataclasses import dataclass
from pathlib import Path

import numpy as np

from .csr import Csr

# ---------------------------------------------------------------- what a tool wrote


def read_labels(path: Path, names=None) -> np.ndarray:
    """The label of each node, in the graph's order, from what a tool wrote:

    - `.npy`: one label a node, in the graph's order;
    - `.parquet` or `.csv`: a table with the columns `node` and `community`, as
      `everygraph run communities --out`, in any order;
    - other text: a label a line, in the graph's order, as igraph's and NetworKit's
      writers; or a node and its label a line, as the outputs of LDBC Graphalytics.

    `names` holds the identifier of each node (a polars Series); without it a node is
    named by its place, and a table's rows are in the graph's order.
    """
    import polars as pl

    if path.suffix == ".npy":
        return np.load(path)
    if path.suffix == ".parquet":
        table = pl.read_parquet(path, columns=["node", "community"])
    elif path.suffix == ".csv":
        table = pl.read_csv(path, columns=["node", "community"], infer_schema_length=None, schema_overrides=None if names is None else {"node": names.dtype})
    else:
        with path.open() as f:
            line = f.readline()
        separator = next((s for s in "\t ," if s in line), None)
        table = pl.read_csv(path, has_header=False, separator=separator or "\n", infer_schema_length=None)
        if table.width == 1:
            return table.to_series().to_numpy()
        table = table.select(pl.nth(0).alias("node"), pl.nth(1).alias("community"))
        if names is None:
            names = pl.Series(np.arange(table.height))
    if names is None:
        return table["community"].to_numpy()
    if table.height != len(names):
        raise ValueError(f"{path}: {table.height} rows for {len(names)} nodes")
    wanted = pl.DataFrame({"node": names})
    found = wanted.join(table.with_columns(pl.col("node").cast(names.dtype)), on="node", how="left", maintain_order="left")
    if found["community"].null_count():
        raise ValueError(f"{path}: not one row for each node of the graph")
    return found["community"].to_numpy()


# ---------------------------------------------------------------- the tools


@dataclass
class Job:
    graph: Path  # a prepared graph (graphs.py)
    out: Path
    seeds: list[int]
    iterations: int | None
    threads: int
    resolution: float
    everygraph: Path
    gve: Path


@dataclass
class Made:
    seed: int
    labels: np.ndarray
    seconds: float  # of the tool's own call: loading the graph is outside it
    facts: dict  # what else the tool says of this partition


@dataclass(frozen=True)
class Tool:
    run: Callable[[Job], Iterator[Made]]
    algorithm: str
    version: Callable[[Job], str]
    iterations: int | None  # its default; None where it has no such count
    parallel: bool = True


def _timed(call):
    start = time.perf_counter()
    result = call()
    return result, time.perf_counter() - start


def _everygraph(quality: str, *more: str):
    def run(job: Job) -> Iterator[Made]:
        # Without a weight column its default is the number of edges of a pair, which the
        # graph that the references read does not hold: a pair there counts 1.
        weighted = json.loads((job.graph / "meta.json").read_text())["weighted"]
        for seed in job.seeds:
            out = job.out / f"seed-{seed}.parquet"
            call = [job.everygraph, "run", "communities", job.graph / "graph.eg", "--seed", str(seed),
                    "--quality", quality, *more, "--resolution", str(job.resolution),
                    "--threads", str(job.threads), "--out", out, "--overwrite", "--json"]
            done = subprocess.run(call + ["--no-weight"] * (not weighted), capture_output=True, text=True)
            if done.returncode:
                raise SystemExit(f"everygraph: exit status {done.returncode}: {done.stdout}{done.stderr}")
            said = json.loads(done.stdout)["meta"]
            yield Made(seed, read_labels(out, _names(job.graph)), said["run"]["wall_ns"] / 1e9, {"reported_modularity": said["modularity"], "iterations": said["iterations"]})
            out.unlink()

    return run


def _names(graph: Path):
    import polars as pl

    names = graph / "names.parquet"
    return pl.read_parquet(names)["node"] if names.exists() else None


def _networkit(make):
    def run(job: Job) -> Iterator[Made]:
        import networkit as nk

        nk.setNumberOfThreads(job.threads)
        g = Csr.load(job.graph)
        u, v, w = g.all_pairs()
        weighted = w is not None
        h = nk.GraphFromCoo((np.ones(len(u)) if w is None else w, (u, v)), n=g.n, weighted=weighted)
        for seed in job.seeds:
            nk.engineering.setSeed(seed, True)
            algorithm = make(nk.community, h, job)
            _, seconds = _timed(algorithm.run)
            yield Made(seed, np.asarray(algorithm.getPartition().getVector()), seconds, {})

    return run


def _as_igraph(job: Job):
    import igraph as ig

    g = Csr.load(job.graph)
    u, v, w = g.all_pairs()
    return ig.Graph(n=g.n, edges=np.column_stack([u, v])), w


def _igraph(call):
    def run(job: Job) -> Iterator[Made]:
        h, w = _as_igraph(job)
        for seed in job.seeds:
            random.seed(seed)  # python-igraph draws from Python's generator
            found, seconds = _timed(lambda: call(h, w, job))
            yield Made(seed, np.asarray(found.membership), seconds, {})

    return run


def _leidenalg(job: Job) -> Iterator[Made]:
    import leidenalg

    h, w = _as_igraph(job)
    for seed in job.seeds:
        found, seconds = _timed(lambda: leidenalg.find_partition(
            h, leidenalg.RBConfigurationVertexPartition, weights=w, resolution_parameter=job.resolution,
            n_iterations=job.iterations, seed=seed))
        yield Made(seed, np.asarray(found.membership), seconds, {})


def _optimal(job: Job) -> Iterator[Made]:
    h, w = _as_igraph(job)
    found, seconds = _timed(lambda: h.community_optimal_modularity(weights=w, resolution=job.resolution))
    yield Made(job.seeds[0], np.asarray(found.membership), seconds, {})


def _gve(job: Job) -> Iterator[Made]:
    out = job.out / "labels"
    call = [job.gve, job.graph, out, len(job.seeds), job.threads, job.resolution]
    done = subprocess.run([str(x) for x in call], check=True, stdout=subprocess.PIPE, text=True)
    for i, (seed, line) in enumerate(zip(job.seeds, done.stdout.splitlines(), strict=True)):
        path, said = Path(f"{out}.{i}"), json.loads(line)
        yield Made(seed, np.fromfile(path, dtype=np.uint32), said["seconds"], {"passes": said["passes"]})
        path.unlink()


def _package(name: str):
    def version(_: Job) -> str:
        from importlib.metadata import version

        return version(name)

    return version


def _built(job: Job) -> str:
    """The commit that gve/build.sh built, which it leaves beside the program."""
    return f"puzzlef/leiden-communities-openmp {job.gve.with_name('COMMIT').read_text().strip()[:7]}"


def _program(job: Job) -> str:
    said = subprocess.run([job.everygraph, "--version"], check=True, capture_output=True, text=True).stdout
    return said.strip().removeprefix("everygraph ")


TOOLS = {
    "everygraph": Tool(_everygraph("normal"), "Leiden, deterministic", _program, None),
    "everygraph-low": Tool(_everygraph("low"), "Leiden, --quality low", _program, None),
    "everygraph-high": Tool(_everygraph("high"), "Leiden, --quality high", _program, None),
    "everygraph-fast": Tool(_everygraph("normal", "--fast"), "Leiden, --fast", _program, None),
    "networkit-leiden": Tool(_networkit(lambda c, h, job: c.ParallelLeiden(h, iterations=job.iterations, gamma=job.resolution)),
                             "community.ParallelLeiden", _package("networkit"), 3),
    "networkit-plm": Tool(_networkit(lambda c, h, job: c.PLM(h, gamma=job.resolution)), "community.PLM (Louvain)", _package("networkit"), None),
    "igraph-leiden": Tool(_igraph(lambda h, w, job: h.community_leiden("modularity", weights=w, resolution=job.resolution, n_iterations=job.iterations)),
                          "Graph.community_leiden", _package("igraph"), 2, parallel=False),
    "igraph-multilevel": Tool(_igraph(lambda h, w, job: h.community_multilevel(weights=w, resolution=job.resolution)),
                              "Graph.community_multilevel (Louvain)", _package("igraph"), None, parallel=False),
    "leidenalg": Tool(_leidenalg, "find_partition, RBConfigurationVertexPartition", _package("leidenalg"), 2, parallel=False),
    "igraph-optimal": Tool(_optimal, "Graph.community_optimal_modularity (exact, by GLPK)", _package("igraph"), None, parallel=False),
    "gve-leiden": Tool(_gve, "leidenStaticOmp, f32 weights, unseeded", _built, None),
}


def named(spec: str) -> tuple[str, int | None]:
    """A tool and its iterations, from `NAME` or `NAME:ITERATIONS`."""
    name, _, count = spec.partition(":")
    if name not in TOOLS:
        raise SystemExit(f"no tool {name}: {', '.join(TOOLS)}")
    default = TOOLS[name].iterations
    if count and default is None:
        raise SystemExit(f"{name} has no count of iterations")
    return name, int(count) if count else default


def partitions(spec: str, job: Job) -> list[dict]:
    """Runs one tool in its own process; a row and the array `labels` for each seed."""
    name, iterations = named(spec)
    job.out.mkdir(parents=True, exist_ok=True)
    fields = {"tool": name, **{k: str(v) for k, v in vars(job).items() if isinstance(v, Path)},
              "seeds": job.seeds, "iterations": iterations, "threads": job.threads if TOOLS[name].parallel else 1, "resolution": job.resolution}
    env = os.environ | {"OMP_NUM_THREADS": str(fields["threads"])}
    # -P: the modules beside this file must not hide those of the standard library.
    done = subprocess.run([sys.executable, "-P", "-m", __name__, json.dumps(fields)], env=env, stdout=subprocess.PIPE, text=True)
    if done.returncode:
        raise SystemExit(f"{spec} on {job.graph.name}: exit status {done.returncode}")
    return [json.loads(line) for line in done.stdout.splitlines() if line.startswith("{")]


def _child(fields: dict) -> None:
    tool = TOOLS[fields.pop("tool")]
    job = Job(**{k: Path(v) if k in ("graph", "out", "everygraph", "gve") else v for k, v in fields.items()})
    for made in tool.run(job):
        labels = job.out / f"seed-{made.seed}.npy"
        np.save(labels, made.labels.astype(np.uint32))
        row = {"version": tool.version(job), "algorithm": tool.algorithm, "iterations": job.iterations,
               "threads": job.threads, "seed": made.seed, "seconds": round(made.seconds, 3), **made.facts, "labels": str(labels)}
        print(json.dumps(row), flush=True)


if __name__ == "__main__":
    ap = argparse.ArgumentParser()
    ap.add_argument("fields", type=json.loads)
    _child(ap.parse_args().fields)
