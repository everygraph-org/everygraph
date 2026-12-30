# SPDX-License-Identifier: Apache-2.0 OR MIT
"""Steps of the user stories of `docs/api-sketch.md` § 1, as written there, on small
stand-ins for their data sets. Steps that need what is not built yet (Parquet, views,
point queries, `from_edges`) are left out."""

from __future__ import annotations

import random

import pyarrow as pa
import pytest
from conftest import write_edges

import everygraph as eg


@pytest.fixture
def friends(tmp_path):
    """`friends.csv`: a header `user,friend`, one friendship per line, a few self-loops."""
    rng = random.Random(1)
    edges = [(rng.randrange(300), rng.randrange(300)) for _ in range(2000)]
    return write_edges(tmp_path / "friends.csv", edges, header="user,friend")


def test_story_1_read_says_what_it_made(friends, capsys):
    g = eg.read(friends)  # columns found: user, friend
    err = capsys.readouterr().err
    loops = sum(1 for line in friends.read_text(encoding="utf-8").splitlines()[1:] if len(set(line.split(","))) == 1)
    assert f"✓ friends.csv · in memory · {g.num_nodes:,} nodes · {g.num_edges:,} edges" in err
    assert f"dropped: {loops:,} self-loop" in err
    assert not g.directed  # nothing says a direction
    assert "nothing says a direction" in err


def test_story_2_pagerank_top_and_reopen(friends, tmp_path):
    g = eg.read(friends, out=tmp_path / "friends.eg", progress=False)
    pr = g.pagerank()
    top = pr.top(5)
    text = repr(top)
    assert text.splitlines()[-1] == f"top 5 of {g.num_nodes:,} rows by pagerank"
    assert "│ node │ pagerank" in text and "│ rank │" in text
    again = eg.open(tmp_path / "friends.eg").pagerank()
    assert pa.table(again).equals(pa.table(pr)) and again.meta["cached"]


def test_story_3_the_hubs_by_degree(friends):
    g = eg.read(friends, progress=False)
    hubs = g.top("degree", 10)
    assert list(hubs.columns)[-1] == "rank" and len(hubs) == 10


def test_story_6_joined_with_my_table(friends):
    pl = pytest.importorskip("polars")
    duckdb = pytest.importorskip("duckdb")
    g = eg.read(friends, progress=False)
    labels = pl.DataFrame({"address": list(range(0, 300, 3)), "label": [f"l{i}" for i in range(100)]})
    pr = g.pagerank()
    top = pl.DataFrame(pr.top(50)).join(labels, left_on="node", right_on="address", how="left")
    assert top.height == 50 and top["label"].null_count() < 50
    ranks = duckdb.sql("select count(*) as n, sum(pagerank) as total from pr").fetchall()[0]
    assert ranks[0] == g.num_nodes and abs(ranks[1] - 1) < 1e-9


def test_story_8_an_operation_that_does_not_fit(friends):
    g = eg.read(friends, progress=False)
    plan = g.explain("pagerank", memory="1kB")  # look before running: a Plan
    assert not plan.fits
    with pytest.raises(eg.InsufficientBudget) as refused:
        g.pagerank(memory="1kB")  # or just try: it is refused first
    text = str(refused.value)
    # The state of this dense multigraph is mostly its pair weights, one per entry: the
    # sentence names its largest holders.
    assert text.startswith("pagerank() needs ") and " for the pair weights " in " ".join(text.split())
    assert "Ways forward:" in text and text.endswith("Nothing was changed.")
    smallest = refused.value.smallest_budget_bytes
    assert smallest == plan.refusal["smallest_budget_bytes"]
    assert refused.value.ways_forward[0].note == "the smallest budget that works"
    assert g.pagerank(memory=smallest, progress=False).num_rows == g.num_nodes


def test_story_10_the_command_line_equivalent_of_a_tiny_graph(tmp_path):
    tiny = tmp_path / "tiny.csv"
    tiny.write_text("a,b\n0,1\n0,2\n1,2\n2,3\n2,4\n3,4\n", encoding="utf-8")
    g = eg.read(tiny, progress=False)
    assert repr(g) == ("Graph in memory · 5 nodes · 6 edges\n  header    a, b\n"
                       "  edges     undirected (nothing says a direction)\n"
                       "            to change: read it again with directed=True")
    assert repr(g.nodes()).splitlines()[-1] == "5 rows · in graph order"
