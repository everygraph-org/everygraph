# SPDX-License-Identifier: Apache-2.0 OR MIT
"""A budget that a refusal names completes what was refused (`docs/ux-contract.md` P-14, P-22): each
operation of the registry, the opening of a graph and a read, from a budget that holds nothing."""

from __future__ import annotations

import functools
import gzip
import os
import random
import re
import subprocess
import sys

import pyarrow as pa
import pyarrow.parquet as pq
import pytest

import everygraph as eg
from everygraph._operations import LISTING, keeps

NODES = 20_000


@pytest.fixture(scope="module")
def rows():
    """200,000 rows on 20,000 nodes, each with a value; every fourth leaves node 0."""
    rng = random.Random(7)
    return [(0 if i % 4 == 0 else rng.randrange(NODES), rng.randrange(NODES), i % 5 + 0.5) for i in range(200_000)]


@pytest.fixture(scope="module")
def files(tmp_path_factory, rows):
    """The rows as text, compressed text and Parquet."""
    root = tmp_path_factory.mktemp("budgets")
    text = "from,to,w\n" + "".join(f"{a},{b},{w}\n" for a, b, w in rows)
    (root / "e.csv").write_text(text)
    (root / "e.csv.gz").write_bytes(gzip.compress(text.encode(), 1))
    pq.write_table(pa.table(dict(zip(("from", "to", "w"), zip(*rows, strict=True), strict=True))), root / "e.parquet")
    return root


@pytest.fixture(scope="module", params=[False, True], ids=["undirected", "directed"])
def graph(request, files):
    """A graph of those rows, with their weights."""
    out = files / f"{'directed' if request.param else 'undirected'}.eg"
    eg.read(files / "e.csv", out=out, weight="w", directed=request.param, progress=False)
    return out


def refused(call, memory):
    """The refusal of `call(memory)`, or `None` when it completes."""
    try:
        call(memory)
    except eg.InsufficientBudget as e:
        return e
    return None


def followed(call, what: str) -> int:
    """How many budgets were refused from one byte until `call`, a function of its `memory`, completed.
    Each refusal names it, in its document and in its text; there the call goes on, and is refused at
    most at a later step, for more; and a byte below the smallest, it is refused. A budget that is
    enough for sure completes."""
    budget, tries = 1, 0
    while (error := refused(call, budget)) is not None:
        tries += 1
        ways = [way for way in error.ways_forward if way.needs_bytes is not None]
        for way in ways:
            typed = re.search(r'memory="([^"]+)"', way.python)[1]
            assert f'"{typed}"' in str(error) and eg._graph._parse_size(typed) >= way.needs_bytes, f"{what}: {error}"
            if way.note.startswith("enough"):
                assert refused(call, way.needs_bytes) is None, f"{what}: {error}"
        named = error.smallest_budget_bytes or min(way.needs_bytes for way in ways)
        assert budget < named and tries < 6, f"{what}: {error}"
        if error.smallest_budget_bytes is not None:
            below = refused(call, named - 1)
            assert below is not None and below.smallest_budget_bytes == named, f"{what}: {below}"
        budget = named
    return tries


def calls(directed: bool):
    """Each call of each operation with a graph of `directed` edges: its name and its keywords. A set of
    nodes and the rows of a result are given where they can be."""
    for op in LISTING.values():
        flags = [{}, *({flag: True} for flag, _ in op["flags"])]
        needed = {p["name"]: 0 for p in op["params"] if p["type"] == "node" and p["required"]}
        for flag in flags:
            yield op["name"], needed | flag
        for p in op["params"]:
            if p["type"] == "nodes":
                yield op["name"], needed | {p["name"]: list(range(0, NODES, 3))}
            if p["column"]:
                yield op["name"], needed | {p["name"]: "w"}


def test_every_operation_completes_at_the_budget_that_its_refusal_names(graph):
    """Of its plan, and for one that counts what it needs, of what it counts."""
    g = eg.open(graph)
    cannot = set()
    for name, keywords in calls(g.directed):
        what = f"{name} {sorted(keywords)}"
        # A result that the file kept would be read, and not computed.
        apart = {"keep": False} if keeps(LISTING[name]) else {}
        method = functools.partial(getattr(g, name), **keywords, **apart, threads=2, progress=False)
        plan = method(memory="1GB", dry_run=True)
        if plan.refusal is not None:
            assert plan.refusal["error"] == "Unsupported", what
            cannot.add(what)
            continue
        assert 1 <= followed(lambda memory: method(memory=memory), what) <= 3, what  # noqa: B023 - in this turn
    undefined = {"components ['strong']", "triangles ['use_direction']"}
    assert cannot == (set() if g.directed else undefined), cannot


def test_a_graph_opens_at_the_budget_that_its_refusal_names(graph):
    """Its opening is refused once, for all of its pieces together."""
    assert followed(lambda memory: eg.open(graph, memory=memory), "open") == 1


@pytest.mark.parametrize("name", ["e.csv", "e.csv.gz", "e.parquet"])
@pytest.mark.parametrize("out", ["none.eg", None], ids=["a file", "memory"])
def test_a_read_completes_at_the_budgets_that_are_named(files, tmp_path, name, out):
    """Into a file, and into a graph in memory; then the read that the file serves."""
    asked = {"directed": True, "threads": 2, "progress": False}
    if out is not None:
        asked["out"] = tmp_path / out
    read = lambda memory: eg.read(files / name, **asked, memory=memory)
    assert followed(read, name) >= 1
    if out is not None:
        assert followed(read, f"{name}, served") >= 1
        assert read("1GB")._info["cached"]


def test_the_nodes_of_a_call_are_held_in_the_budget_of_the_call(graph):
    """A process of 20 MB, 16.8 of them its own: 1,000,000 nodes take 4 MB. They fit a call of more,
    whatever ran before; without one they are refused, for a budget that works."""
    script = (
        "import sys, everygraph as eg\n"
        "g = eg.open(sys.argv[1])\n"
        "nodes = [0] * 1_000_000\n"
        "try:\n"
        "    g.degrees(nodes=nodes)\n"
        "except eg.InsufficientBudget as e:\n"
        "    print(e.smallest_budget_bytes or e.ways_forward[0].needs_bytes, 'nodes given' in str(e))\n"
        "print(g.degrees(nodes=nodes, memory='1GB').num_rows)\n"
    )
    env = {**os.environ, "EVERYGRAPH_MEMORY": "20MB"}
    done = subprocess.run([sys.executable, "-c", script, str(graph)], env=env, capture_output=True, text=True)
    assert done.returncode == 0, done.stderr
    assert re.fullmatch(r"\d{8} True\n1000000\n", done.stdout), done.stdout
