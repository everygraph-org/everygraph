# SPDX-License-Identifier: Apache-2.0 OR MIT
"""The graphs of the quality protocol, each prepared once for every tool.

`prepare` makes the directory WORK/NAME. A source writes `edges.tsv`, one row an edge,
with a header: its two ends, then its weight if it has one. Everygraph ingests that file
(`graph.eg`), and it is read here, by other code, into the graph that the references and
the measures take (`csr.py`): self-loops dropped, a repeated pair once with its summed
weight, direction ignored. `names.parquet` holds the identifier of each node, in the
graph's order. The program's own modularity against the measured one (`table.py`) shows
that both read the same graph.
"""

from __future__ import annotations

import gzip
import json
import runpy
import shutil
import subprocess
import sys
import tomllib
from collections.abc import Callable
from dataclasses import dataclass
from pathlib import Path

import numpy as np
import polars as pl

from .. import golden
from .csr import Csr

REPO = golden.REPO


@dataclass
class Files:
    """Where a source reads and writes."""

    data: Path | None  # the data root of `everygraph-bench fetch`; only read
    dir: Path  # the graph's own directory
    work: Path  # the directory of every graph
    everygraph: Path

    def root(self) -> Path:
        if self.data is None:
            raise SystemExit(f"{self.dir.name}: give the data root, --data-root or $EVERYGRAPH_ORACLE_DATA")
        return self.data

    def dataset(self, name: str) -> Path:
        """The one file of a dataset of the registry."""
        registry = tomllib.loads(golden.REGISTRY.read_text())["dataset"]
        (file,) = next(d for d in registry if d["name"] == name)["file"]
        return self.root() / name / file["name"]

    def rows(self, frame: pl.DataFrame) -> None:
        frame.write_csv(self.dir / "edges.tsv", separator="\t")


@dataclass(frozen=True)
class Source:
    family: str
    write: Callable[[Files], dict | None]  # what it adds to meta.json, if anything
    directed: bool = False
    weighted: bool = False
    text: bool = False  # its names are text, `N/A` among them: none is a missing value
    groups: tuple[str, str] | None = None  # a file of SNAP's known groups and its SHA-256


# ---------------------------------------------------------------- sources


def edge_list(dataset: str, weighted: bool = False):
    """A text edge list of the registry without a header: comments, then two columns, or three."""

    def write(files: Files) -> None:
        columns = ["source", "target", "weight"][: 2 + weighted]
        files.rows(_text(files.dataset(dataset), columns))

    return write


def _text(path: Path, columns: list[str]) -> pl.DataFrame:
    with (gzip.open if path.suffix == ".gz" else open)(path, "rt") as f:
        first = next(line for line in f if not line.startswith("#"))
    separator = "\t" if "\t" in first else " "
    return pl.read_csv(path, has_header=False, comment_prefix="#", separator=separator, new_columns=columns)


def converted(dataset: str, kind: str):
    """A dataset that datasets/to_edge_list.py turns into an edge list."""

    def write(files: Files) -> None:
        with (files.dir / "edges.tsv").open("wb") as out:
            call = [sys.executable, "-I", REPO / "datasets/to_edge_list.py", kind, files.dataset(dataset)]
            subprocess.run(call, stdout=out, check=True)

    return write


def clickstream(files: Files) -> None:
    """The clicks from an article to an article: the rows of type `link` (datasets.toml)."""
    rows = pl.read_csv(files.dataset("wiki-clickstream-ptwiki-2024-01"), has_header=False, separator="\t", quote_char=None,
                       new_columns=["source", "target", "type", "weight"])
    files.rows(rows.filter(pl.col("type") == "link").drop("type"))


def crate(name: str):
    """A graph of the tests of crates/everygraph-community, from their own generator."""

    def write(files: Files) -> None:
        made = runpy.run_path(str(REPO / "crates/everygraph-community/tests/references.py"))
        n, edges, *weights = made["WEIGHTED"][name][0] if name in made["WEIGHTED"] else made["GRAPHS"][name]
        _numbered(files, n, *np.array(edges).T, *weights)

    return write


def export(name: str, dataset: str):
    """A graph too large to read as text here: the raw CSR that `everygraph-bench export`
    keeps in the data root, and a copy of the graph file that it came from (`run` writes
    into the file that it reads)."""

    def write(files: Files) -> None:
        for file in ("offsets.u64", "targets.u32"):
            (files.dir / file).symlink_to(files.root() / "export" / name / file)
        shutil.copyfile(files.root() / dataset / f"{dataset}.eg", files.dir / "graph.eg")
        table = files.dir / "nodes.parquet"
        _program(files, "run", "components", files.dir / "graph.eg", "--out", table)
        pl.read_parquet(table, columns=["node"]).write_parquet(files.dir / "names.parquet")
        table.unlink()

    return write


def _numbered(files: Files, n: int, u, v, w=None) -> None:
    """Rows whose nodes are 0..n, each node in one row at least: a graph of rows alone has
    no node without one."""
    if len(np.union1d(u, v)) != n:
        raise SystemExit(f"{files.dir.name}: a node has no edge")
    files.rows(pl.DataFrame({"source": u, "target": v} | ({} if w is None else {"weight": w})))


def _planted(files: Files, n: int, u, v, levels: dict[str, np.ndarray], how: dict) -> dict:
    _numbered(files, n, u, v)
    for level, labels in levels.items():
        np.save(files.dir / f"planted-{level}.npy", labels)
    return {"planted": how | {"levels": list(levels)}}


def lfr(mixing: float, n: int = 10_000):
    """An LFR graph (Lancichinetti, Fortunato and Radicchi 2008), by NetworKit's generator:
    mean degree 20, largest 100, communities of 20 to 100 nodes, exponents -2 and -1, and
    `mixing`, the share of a node's edges that leave its community."""

    def write(files: Files) -> dict:
        import networkit as nk

        nk.setNumberOfThreads(1)  # one thread and one seed: the same graph each time
        nk.engineering.setSeed(1, False)
        made = nk.generators.LFRGenerator(n)
        made.generatePowerlawDegreeSequence(20, 100, -2)
        made.generatePowerlawCommunitySizeSequence(20, 100, -1)
        made.setMu(mixing)
        made.run()
        u, v = np.array(list(made.getGraph().iterEdges())).T
        labels = np.asarray(made.getPartition().getVector())
        return _planted(files, n, u, v, {"communities": labels}, {"model": "LFR", "mixing": mixing, "seed": 1})

    return write


def nested_sbm(mixing: float, tops: int = 10, leaves: int = 10, size: int = 100, degree: int = 40):
    """A nested stochastic block model: `tops` groups of `leaves` blocks of `size` nodes.
    Of a node's `degree` expected edges the share `mixing` leaves its block, three
    quarters of it to the other blocks of its group. At a degree of 20 a node in 400 would
    have no edge in its block at the largest mixing here."""

    def write(files: Files) -> dict:
        import random

        import igraph as ig

        blocks = tops * leaves
        n = blocks * size
        same_top = np.equal.outer(np.arange(blocks) // leaves, np.arange(blocks) // leaves)
        p = np.where(same_top, 0.75 * mixing * degree / ((leaves - 1) * size), 0.25 * mixing * degree / (n - leaves * size))
        np.fill_diagonal(p, (1 - mixing) * degree / (size - 1))
        random.seed(1)  # python-igraph draws from Python's generator
        u, v = np.array(ig.Graph.SBM(p.tolist(), [size] * blocks).get_edgelist()).T
        block = np.arange(n) // size
        return _planted(files, n, u, v, {"blocks": block, "groups": block // leaves}, {"model": "nested SBM", "mixing": mixing, "seed": 1})

    return write


def reordered(name: str, order: str):
    """The graph `name` with its nodes renumbered, and so stored in another order: `random`
    (seed 1), or the order of the file WORK/NAME/ORDER.u32, the new place of each node."""

    def write(files: Files) -> dict:
        g = Csr.load(files.work / name)
        if order == "random":
            new = np.random.default_rng(1).permutation(g.n)
        else:
            new = np.fromfile(files.work / name / f"{order}.u32", dtype=np.uint32)
        u, v, w = g.all_pairs()
        _numbered(files, g.n, new[u], new[v], w)
        np.save(files.dir / "place.npy", new)
        return {"order_of": name}

    return write


# ---------------------------------------------------------------- the graphs

SNAP_GROUPS = "https://snap.stanford.edu/data/bigdata/communities/"

SOURCES = {
    # Small: the scheduled workflow (tier 1 of the registry, or made here).
    "ego-facebook": Source("social", edge_list("ego-facebook")),
    "com-youtube": Source("social", edge_list("com-youtube"), groups=("com-youtube.top5000.cmty.txt.gz", "fefdc0959f21dca7187921468f4512066a5f51456493eaf0456b2435d0854b1a")),
    "web-google": Source("web", edge_list("web-google"), directed=True),
    "roadnet-ca": Source("road", edge_list("roadnet-ca")),
    "synth-bipartite-300x200": Source("bipartite", edge_list("synth-bipartite-300x200")),
    "wiki-clickstream": Source("weighted", clickstream, directed=True, weighted=True, text=True),
    "soc-epinions1": Source("directed", edge_list("soc-epinions1"), directed=True),
    "karate": Source("social", crate("karate")),
    "w-karate": Source("weighted", crate("w-karate"), weighted=True),
    "planted-20x100-80-8": Source("planted", crate("planted-20x100-80-8")),
    **{f"lfr-{x}": Source("planted", lfr(x)) for x in (0.2, 0.4, 0.6, 0.7)},
    **{f"nested-sbm-{x}": Source("planted", nested_sbm(x)) for x in (0.2, 0.4, 0.6, 0.7)},
    # Middle.
    "com-livejournal": Source("social", edge_list("com-livejournal"), groups=("com-lj.top5000.cmty.txt.gz", "e77d54eb6a111f83bc2817c056da2ca8663ae6ace97d882a24c82db4fd55b6ec")),
    "dblp-author-paper": Source("bipartite", converted("dblp-author-paper", "dblp")),
    "cit-patents": Source("directed", edge_list("cit-patents"), directed=True),
    # Large.
    "com-orkut": Source("social", edge_list("com-orkut"), groups=("com-orkut.top5000.cmty.txt.gz", "cbebaf6b36efdbaa5f918b7300719099385f3afb07eb08bf07ae994a28e21904")),
    "europe-osm": Source("road", converted("europe-osm", "mtx")),
    "twitter-2010": Source("directed", export("twitter-sym", "twitter-2010"), directed=True),
    "com-friendster": Source("social", export("friendster", "com-friendster"), groups=("com-friendster.top5000.cmty.txt.gz", "1d385aab5859f9531d722224397dc993d6cbe4ef3ba34ac983004b1150601063")),
}


def source(name: str) -> Source:
    base, _, order = name.partition("@")
    if base not in SOURCES:
        raise SystemExit(f"no graph {base}: {', '.join(SOURCES)}; NAME@random is one renumbered")
    of = SOURCES[base]
    return Source(of.family, reordered(base, order), weighted=of.weighted) if order else of


# ---------------------------------------------------------------- prepare


def _program(files: Files, *args) -> None:
    done = subprocess.run([files.everygraph, *map(str, args)], capture_output=True, text=True)
    if done.returncode:
        raise SystemExit(f"everygraph {args[0]}: exit status {done.returncode}: {done.stdout}{done.stderr}")


def prepare(name: str, data: Path | None, work: Path, everygraph: Path) -> Path:
    """The directory of the graph `name`, made if it is not there."""
    of = source(name)
    if "@" in name:
        prepare(name.partition("@")[0], data, work, everygraph)
    d = work / name
    if (d / "meta.json").exists():
        return d
    if d.exists():
        shutil.rmtree(d)
    d.mkdir(parents=True)
    files = Files(data, d, work, everygraph)
    meta = of.write(files) or {}
    edges = d / "edges.tsv"
    if edges.exists():
        _program(files, "ingest", edges, "--out", d / "graph.eg", "--source", "1", "--target", "2",
                 "--directed" if of.directed else "--undirected", *(["--weight", "weight"] if of.weighted else []),
                 *(["--ids", "string"] if of.text else []))
        _read(edges, of.weighted, d)
        edges.unlink()
    g = Csr.load(d)
    meta |= {"name": name, "family": of.family, "directed": of.directed, "weighted": of.weighted, "nodes": g.n,
             "pairs": sum(len(u) for u, _, _ in g.pairs())}
    (d / "meta.json").write_text(json.dumps(meta, indent=1) + "\n")
    return d


def _read(edges: Path, weighted: bool, d: Path) -> None:
    """`edges.tsv` as names.parquet and the CSR."""
    # With an odd quote inside a name, the reader splits a long file at the wrong lines. So
    # it reads quotes as text, and a quoted name is opened here.
    rows = pl.read_csv(edges, separator="\t", infer_schema_length=None, quote_char=None, new_columns=["source", "target", "weight"][: 2 + weighted])
    text = pl.col(pl.String)
    rows = rows.with_columns(pl.when(text.str.contains('^".*"$')).then(text.str.slice(1, text.str.len_chars() - 2).str.replace_all('""', '"', literal=True)).otherwise(text).name.keep())
    names = pl.concat([rows["source"], rows["target"]]).unique().sort().rename("node").to_frame().with_row_index("place")
    ends = [rows.select(pl.col(end)).join(names, left_on=end, right_on="node", how="left", maintain_order="left")["place"].to_numpy() for end in ("source", "target")]
    w = rows["weight"].to_numpy() if weighted else None
    proper = ends[0] != ends[1]
    Csr.from_rows(names.height, ends[0][proper], ends[1][proper], None if w is None else w[proper]).save(d)
    names.select("node").write_parquet(d / "names.parquet")


def known_groups(name: str, d: Path) -> list[np.ndarray] | None:
    """SNAP's 5,000 best groups of the graph `name`, as places of nodes."""
    if source(name).groups is None:
        return None
    file, sha256 = source(name).groups
    path = golden.default_cache() / file
    if not path.exists():
        path.parent.mkdir(parents=True, exist_ok=True)
        golden.download(SNAP_GROUPS + file, path)
    if golden.sha256_file(path) != sha256:
        raise SystemExit(f"{path}: SHA-256 {golden.sha256_file(path)}, expected {sha256}")
    names = pl.read_parquet(d / "names.parquet")["node"].to_numpy()
    order = np.argsort(names, kind="stable")
    with gzip.open(path, "rt") as f:
        groups = [np.array(line.split(), dtype=np.int64) for line in f]
    places = [order[np.minimum(np.searchsorted(names, g, sorter=order), len(names) - 1)] for g in groups]
    if any((names[p] != g).any() for p, g in zip(places, groups, strict=True)):
        raise SystemExit(f"{file}: a node that is not in {name}")
    return places
