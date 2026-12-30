# SPDX-License-Identifier: Apache-2.0 OR MIT
"""The questions about nodes, as a person asks them from Python: the answers of NetworkX, the
forms that nodes are given in, what an answer that is cut short says, and several threads."""

from __future__ import annotations

import collections
import datetime
import inspect
import json
import random
import signal
import threading
import time
import warnings

import networkx as nx
import numpy as np
import pyarrow as pa
import pyarrow.parquet as pq
import pytest

import everygraph as eg

DAY = datetime.datetime(2024, 3, 1, tzinfo=datetime.timezone.utc)


def at(days: int) -> datetime.datetime:
    return DAY + datetime.timedelta(days=days)


def payments(rng, nodes: int, edges: int):
    """Edges between `nodes` nodes, some pairs more than once: `(source, target, amount, day)`. The
    amounts are small whole numbers, so that every sum of them is exact."""
    rows = []
    while len(rows) < edges:
        u, v = rng.randrange(nodes), rng.randrange(nodes)
        rows += [(u, v, rng.randrange(1, 90), rng.randrange(300)) for _ in range(rng.choice((1, 1, 3))) if u != v]
    return rows


def opened(tmp_path, rows, directed: bool, name: str = "pay", **options):
    path = tmp_path / f"{name}.csv"
    lines = [f"{u},{v},{amount},{at(day):%Y-%m-%d}" for u, v, amount, day in rows]
    path.write_text("\n".join(["from,to,amount,day", *lines]) + "\n", encoding="utf-8")
    return eg.read(path, weight="amount", time="day", directed=directed, progress=False, **options)


def rows_of(table) -> list[dict]:
    return pa.table(table).to_pylist()


@pytest.fixture(scope="module", params=[True, False], ids=["directed", "undirected"])
def both(request, tmp_path_factory):
    """A graph of random payments, and the same as NetworkX has it."""
    rng = random.Random(11)
    rows = payments(rng, 40, 160)
    ref = (nx.MultiDiGraph if request.param else nx.MultiGraph)()
    for u, v, amount, day in rows:
        ref.add_edge(u, v, amount=amount, day=at(day))
    return opened(tmp_path_factory.mktemp("pay"), rows, request.param), ref


def told(events) -> dict:
    """What an answer says of the edges `events` of one pair."""
    return {"edges": len(events), "amount": float(sum(e["amount"] for e in events)),
            "first": min(e["day"] for e in events), "last": max(e["day"] for e in events)}


def pairs_of(ref, v, direction: str) -> dict:
    """The edges of `v` by neighbour, those that `direction` follows."""
    of = collections.defaultdict(list)
    if not ref.is_directed():
        direction = "out"
    if direction in ("out", "both"):
        for _, u, e in ref.edges(v, data=True):
            of[u].append(e)
    if direction in ("in", "both"):
        for u, _, e in ref.in_edges(v, data=True):
            of[u].append(e)
    return of


@pytest.mark.parametrize("direction", ["out", "in", "both"])
def test_neighbors_are_those_of_networkx(both, direction):
    g, ref = both
    order = {v: i for i, v in enumerate(pa.table(g.nodes())["node"].to_pylist())}
    blocks = []
    for v in ref:
        want = {u: told(events) for u, events in pairs_of(ref, v, direction).items()}
        got = rows_of(g.neighbors(v, direction=direction))
        assert {r.pop("neighbor"): r for r in map(dict, got)} == want, v
        assert [order[r["neighbor"]] for r in got] == sorted(order[u] for u in want), v
        blocks += [{"node": v, **r} for r in got] or [{"node": v, **dict.fromkeys(["neighbor", *told_names()])}]
    # Several nodes: a block for each, in the order given.
    several = [r for r in rows_of(g.neighbors(list(ref), direction=direction)) if r["neighbor"] is not None]
    assert several == [r for r in blocks if r["neighbor"] is not None]


def told_names() -> list[str]:
    return ["edges", "amount", "first", "last"]


@pytest.mark.parametrize("direction", ["out", "in", "both"])
def test_khop_reaches_what_networkx_reaches(both, direction):
    g, ref = both
    walked = ref
    if ref.is_directed():
        walked = {"out": ref, "in": ref.reverse(), "both": ref.to_undirected()}[direction]
    for v in ref:
        for k in range(4):
            table = g.khop(v, k=k, direction=direction)
            got = [(r["node"], r["distance"]) for r in rows_of(table)]
            assert dict(got) == nx.single_source_shortest_path_length(walked, v, cutoff=k), (v, k)
            assert [d for _, d in got] == sorted(d for _, d in got) and got[0] == (v, 0)
            # The nearest first is the whole order: no rank is made of it.
            assert table.top(3).columns == table.columns and rows_of(table.top(3)) == rows_of(table)[:3]


def test_two_nodes_have_the_answers_of_networkx(both):
    g, ref = both
    for u in ref:
        for v in ref:
            has = g.has_edge(u, v)
            assert has is ref.has_edge(u, v), (u, v)
            near = [pairs_of(ref, x, "both") for x in (u, v)]
            want = {w: (len(near[0][w]), len(near[1][w])) for w in near[0].keys() & near[1].keys()}
            got = rows_of(g.common_neighbors(u, v))
            assert {r["neighbor"]: (r["edges_a"], r["edges_b"]) for r in got} == want, (u, v)


def test_edges_between_has_the_pairs_with_an_end_in_each_set(both):
    g, ref = both
    rng = random.Random(3)
    nodes = list(ref)
    for size in (1, 4, 15):
        a, b = rng.sample(nodes, size), rng.sample(nodes, size)
        want = collections.defaultdict(list)
        for u, v, e in ref.edges(data=True):
            if (u in a and v in b) or (v in a and u in b):
                want[(u, v) if ref.is_directed() else frozenset((u, v))].append(e)
        got = {}
        for r in rows_of(g.edges_between(a, b)):
            ends = (r.pop("source"), r.pop("target"))
            got[ends if ref.is_directed() else frozenset(ends)] = r
        assert got == {ends: told(events) for ends, events in want.items()}


def test_an_answer_is_a_table_as_the_others(both, tmp_path):
    g, ref = both
    v = max(ref, key=ref.degree)
    t = g.neighbors(v)
    first = pa.table(t).schema.field("first").type
    assert pa.types.is_timestamp(first) and first.tz == "UTC"
    assert not t.truncated and t.meta["truncated"] is None and t.meta["plan"] is None
    assert t.meta["parameters"] == {"nodes": v, "direction": "out", "limit": 100_000}
    assert t.meta["operation"] == "neighbors" and "unknown" not in t.meta
    # The highest weight first, with a rank, and a time as a date.
    top = rows_of(t.top(3))
    assert [r["rank"] for r in top] == [1, 2, 3][:len(top)]
    assert [r["amount"] for r in top] == sorted((r["amount"] for r in rows_of(t)), reverse=True)[:3]
    assert str(top[0]["first"].date()) in repr(t.top(3)) and "00:00" not in repr(t)
    # Every form of file has the rows.
    whole = pa.table(t)
    assert pq.read_table(t.write(tmp_path / "t.parquet", overwrite=True)).to_pylist() == whole.to_pylist()
    lines = t.write(tmp_path / "t.csv", overwrite=True).read_text(encoding="utf-8").splitlines()
    assert lines[0] == "neighbor,edges,amount,first,last" and len(lines) == 1 + len(whole)
    assert lines[1].split(",")[3] == str(whole["first"][0].as_py().date())


def test_a_query_is_a_method_without_the_parameters_of_a_run():
    kinds = {name: [(p.name, p.kind.name[0], p.default if p.default is not p.empty else ...) for p in
                    list(inspect.signature(getattr(eg.Graph, name)).parameters.values())[1:]]
             for name in ("neighbors", "khop", "has_edge", "common_neighbors", "edges_between")}
    direction, limit = ("direction", "K", "out"), ("limit", "K", 100_000)
    assert kinds == {
        "neighbors": [("nodes", "P", ...), direction, limit],
        "khop": [("node", "P", ...), ("k", "K", ...), direction, limit, ("timeout", "K", 10.0)],
        "has_edge": [("source", "P", ...), ("target", "P", ...)],
        "common_neighbors": [("a", "P", ...), ("b", "P", ...), limit],
        "edges_between": [("a", "P", ...), ("b", "P", ...), limit],
    }
    for name in kinds:
        assert "keeps the result" not in getattr(eg.Graph, name).__doc__
        assert "dry_run" not in getattr(eg.Graph, name).__doc__


def test_a_query_is_not_explained(both):
    g, ref = both
    with pytest.raises(ValueError, match="operation takes"):
        g.explain("neighbors", nodes=next(iter(ref)))


# --- cut short ------------------------------------------------------------


@pytest.fixture(scope="module")
def star(tmp_path_factory):
    """Node 0 pays 1 to 30, and each of those the next one: a hub, whose highest amounts come last."""
    rows = [(0, i, i, i) for i in range(1, 31)] + [(i, i + 1, 1, 0) for i in range(1, 30)]
    return opened(tmp_path_factory.mktemp("star"), rows, True)


def test_an_answer_cut_by_its_limit_says_so_everywhere(star, tmp_path):
    line = inspect.currentframe().f_lineno + 2
    with pytest.warns(eg.TruncatedWarning) as warned:
        t = star.neighbors(0, limit=4)
    assert [(w.filename, w.lineno) for w in warned] == [(__file__, line)]
    assert str(warned[0].message) == (
        "cut short: neighbors stopped at its limit of 4 rows. There are 30. These are the highest by amount, "
        "a tie in the order of the graph. To go further: limit=30.")
    cut = {"by": "limit", "limit": 4, "rows": 4, "where": None, "total": 30}
    assert t.truncated and t.meta["truncated"] == cut
    assert [r["neighbor"] for r in rows_of(t)] == [27, 28, 29, 30]
    assert repr(t).splitlines()[-1] == "cut short at limit=4"
    # What another tool reads says it too: the schema of Arrow, and with it a file of Parquet.
    for schema in (pa.table(t).schema, pq.read_schema(t.write(tmp_path / "cut.parquet"))):
        assert json.loads(schema.metadata[b"everygraph"])["truncated"] == cut
    # The rows of a part of it are of an answer that was cut short.
    assert t.top(2).truncated and repr(t.head(1)).splitlines()[-1] == "cut short at limit=4"


def test_a_limit_that_all_the_rows_meet_cuts_nothing(star):
    with warnings.catch_warnings():
        warnings.simplefilter("error")
        assert not star.neighbors(0, limit=30).truncated
        assert not star.khop(0, k=1, limit=31).truncated


def test_a_search_says_the_hop_that_it_stopped_in(star):
    with pytest.warns(eg.TruncatedWarning, match="part of the way through hop 1") as warned:
        t = star.khop(0, k=2, limit=5)
    assert t.meta["truncated"] == {"by": "limit", "limit": 5, "rows": 5, "where": "hop 1", "total": None}
    assert repr(t).splitlines()[-1] == "cut short at limit=5, in hop 1"
    assert str(warned[0].message).endswith("To go further: limit=50.")
    with pytest.warns(eg.TruncatedWarning, match="stopped at its timeout of 0 s"):
        t = star.khop(0, k=2, timeout=0)
    assert t.meta["truncated"]["by"] == "timeout" and t.meta["truncated"]["timeout_seconds"] == 0


def test_the_limit_of_several_nodes_is_for_each(star):
    with pytest.warns(eg.TruncatedWarning, match="for 1 of 3 nodes"):
        t = star.neighbors([5, 0, 6], limit=2)
    assert [(r["node"], r["neighbor"]) for r in rows_of(t)] == [(5, 6), (0, 29), (0, 30), (6, 7)]
    assert t.meta["truncated"]["where"] == "1 of 3 nodes"


def test_the_warning_is_silent_or_an_error_as_the_caller_asks(star):
    with warnings.catch_warnings(record=True) as seen:
        warnings.simplefilter("ignore", eg.TruncatedWarning)
        star.neighbors(0, limit=1)
        assert seen == []
        warnings.simplefilter("error", eg.TruncatedWarning)
        with pytest.raises(eg.TruncatedWarning):
            star.neighbors(0, limit=1)


# --- the forms of nodes ---------------------------------------------------


def forms(nodes: list) -> dict:
    """`nodes` in every form that a set of them has."""
    import pandas as pd

    asked = pa.table({"other": [0.5] * len(nodes), "node": nodes})
    all_forms = {
        "list": nodes, "tuple": tuple(nodes), "generator": (n for n in nodes), "keys": dict.fromkeys(nodes).keys(),
        "numpy": np.array(nodes), "numpy of objects": np.array(nodes, dtype=object),
        "pandas column": pd.Series(nodes), "pandas": pd.DataFrame({"node": nodes, "x": 1.0}),
        "arrow": pa.array(nodes), "arrow of chunks": pa.chunked_array([nodes[:1], nodes[1:]]),
        "arrow table": asked, "arrow batch": asked.to_batches()[0],
    }
    try:
        import duckdb
        import polars as pl
    except ImportError:  # no wheel of them for a free-threaded Python
        return all_forms
    return all_forms | {"polars column": pl.Series(nodes), "polars": pl.DataFrame({"node": nodes}),
                        "duckdb": duckdb.sql("SELECT * FROM asked")}


@pytest.mark.parametrize("text", [False, True], ids=["integers", "text"])
def test_nodes_are_given_in_every_form(tmp_path, text):
    name = (lambda i: f"n{i}") if text else (lambda i: i)
    path = tmp_path / "g.csv"
    rows = "".join(f"{name(i)},{name(j)}\n" for i in range(6) for j in range(i))
    path.write_text("from,to\n" + rows, encoding="utf-8")
    g = eg.read(path, progress=False)
    nodes = [name(i) for i in (4, 2, 5)]
    want = rows_of(g.neighbors(nodes))
    assert [r["node"] for r in want] == [nodes[0]] * 4 + [nodes[1]] * 2 + [nodes[2]] * 5
    between, ranks = rows_of(g.edges_between(nodes, nodes)), rows_of(g.pagerank(personalize=nodes, progress=False))
    kinds = list(forms(nodes))
    assert len(kinds) >= 12
    for kind in kinds:
        given = lambda: forms(nodes)[kind]  # noqa: B023, E731 - each call takes a generator of its own
        assert rows_of(g.neighbors(given())) == want, kind
        assert rows_of(g.edges_between(given(), given())) == between, kind
        assert rows_of(g.pagerank(personalize=given(), progress=False)) == ranks, kind
        assert [r["node"] for r in rows_of(g.degrees(given(), progress=False))] == nodes, kind
    # A table of the graph itself, and a column of it.
    asked = g.khop(nodes[0], k=1)
    near = [r["node"] for r in rows_of(asked)]
    assert rows_of(g.neighbors(asked)) == rows_of(g.neighbors(near)) == rows_of(g.neighbors(pa.table(asked)["node"]))
    with pytest.raises(ValueError, match="has a column node, and this one has a, b"):
        g.neighbors(pa.table({"a": [1], "b": [2]}))
    # What holds no nodes yet, or no set of them, says what to give.
    with pytest.raises(TypeError, match=r"no dimension .* give the node that its \.item\(\) is"):
        g.neighbors(np.array(nodes[0]))
    try:
        import polars as pl
    except ImportError:
        return
    with pytest.raises(TypeError, match=r"a LazyFrame has no rows yet: give the table that its \.collect\(\) makes"):
        g.neighbors(pl.LazyFrame({"node": nodes}))


def test_a_node_of_two_types_comes_from_a_table_with_its_type(tmp_path):
    path = tmp_path / "ratings.csv"
    path.write_text("user,film\n1,1\n1,2\n2,1\n", encoding="utf-8")
    g = eg.read(path, node_types=("user", "film"), progress=False)
    assert rows_of(g.neighbors(("film", 1))) == [
        {"neighbor_type": "user", "neighbor": 1, "edges": 1}, {"neighbor_type": "user", "neighbor": 2, "edges": 1}]
    films = pa.table({"node_type": ["film", "film"], "node": [2, 1]})
    got = rows_of(g.neighbors(films))
    assert [(r["node_type"], r["node"], r["neighbor"]) for r in got] == [("film", 2, 1), ("film", 1, 1), ("film", 1, 2)]
    # What a call gives names the same nodes to the next one.
    assert rows_of(g.neighbors(g.khop(("film", 2), k=0))) == got[:1]
    assert g.has_edge(("user", 1), ("film", 2)) and not g.has_edge(("user", 2), ("film", 2))
    # The nearest nodes of a type, in the order of the search.
    near = g.khop(("film", 2), k=3, direction="both")
    assert [r["node"] for r in rows_of(near.top(9, node_type="user"))] == [
        r["node"] for r in rows_of(near) if r["node_type"] == "user"]
    with pytest.raises(ValueError, match="node_type"):
        g.common_neighbors(("film", 1), ("film", 2)).top(1, node_type="user")


def test_an_unknown_node_of_many_is_a_row_of_nulls_and_alone_an_error(both):
    g, ref = both
    v = next(iter(ref))
    nothing = {"node": None, "neighbor": None, "edges": None, "amount": None, "first": None, "last": None}
    for given in ([10**9, v, None], pa.array([10**9, v, None])):
        t = g.neighbors(given)
        assert t.meta["unknown"] == 2 and not t.truncated
        got = rows_of(t)
        assert (got[0], got[-1]) == (nothing, nothing)
        assert [r["neighbor"] for r in got[1:-1]] == [r["neighbor"] for r in rows_of(g.neighbors(v))]
        assert "2 given not in the graph" in repr(t)
    # A set of pairs has no row for it: it is counted.
    assert rows_of(g.edges_between([v, 10**9], list(ref))) == rows_of(g.edges_between(v, list(ref)))
    assert g.edges_between([v, 10**9], list(ref)).meta["unknown"] == 1
    for ask in (lambda: g.neighbors(10**9), lambda: g.khop(10**9, k=1), lambda: g.has_edge(v, 10**9),
                lambda: g.common_neighbors(10**9, v), lambda: g.edges_between(v, 10**9)):
        with pytest.raises(eg.UnknownNode, match="1000000000 is not in"):
            ask()
    with pytest.raises(TypeError, match=r"neighbors\(\) takes a node or several, not None"):
        g.neighbors(None)
    with pytest.raises(TypeError, match=r"khop\(\) takes one node, not a list"):
        g.khop([v], k=1)
    assert g.neighbors([]).num_rows == 0


# --- memory, signals and threads ------------------------------------------


def test_a_query_within_too_small_a_budget_is_refused(both, tmp_path):
    g, ref = both
    path = tmp_path / "small.eg"
    eg.read(_edges(tmp_path, 200_000), directed=True, out=path, progress=False)
    with pytest.raises(eg.InsufficientBudget):
        eg.open(path, memory="1MB").khop(0, k=2)


def _edges(tmp_path, count: int, nodes: int = 100_000):
    rng = np.random.default_rng(5)
    path = tmp_path / "random.parquet"
    ends = {name: rng.integers(0, nodes, count, dtype=np.int64) for name in ("from", "to")}
    ends["from"][0] = 0
    pq.write_table(pa.table(ends), path)
    return path


@pytest.mark.skipif(not hasattr(signal, "setitimer"), reason="a timer of the system is needed")
def test_ctrl_c_stops_a_query(tmp_path):
    g = eg.read(_edges(tmp_path, 4_000_000, 1_000_000), directed=True, progress=False)

    class Asked(Exception):
        pass

    def raised(*_):
        raise Asked

    before = signal.signal(signal.SIGALRM, raised)
    try:
        began = time.monotonic()
        with pytest.raises(Asked):
            signal.setitimer(signal.ITIMER_REAL, 0.02)
            for _ in range(200):
                g.khop(0, k=30, limit=10**9, timeout=60.0)
        assert time.monotonic() - began < 30
    finally:
        signal.setitimer(signal.ITIMER_REAL, 0)
        signal.signal(signal.SIGALRM, before)
    # The graph answers as before.
    assert g.khop(0, k=0).num_rows == 1


def test_threads_that_ask_together_have_the_same_answers(both):
    """Several threads in a loop of queries on one graph, one of them beside a whole-graph call: on a
    free-threaded Python they run at once."""
    g, ref = both
    nodes = list(ref)

    def ask(order):
        return {v: (rows_of(g.neighbors(v, direction="both")), rows_of(g.khop(v, k=2)),
                    rows_of(g.common_neighbors(v, nodes[0])), g.has_edge(nodes[0], v),
                    rows_of(g.edges_between(v, nodes))) for v in order}

    want, got, failed = ask(nodes), [], []

    def loop(seed: int):
        try:
            for i in range(5):
                order = random.Random(seed + i).sample(nodes, len(nodes))
                got.append(ask(order) == want)
                if seed == 0:
                    g.pagerank(progress=False, keep=False)
        except BaseException as e:  # noqa: BLE001 - a thread has nobody else to tell
            failed.append(e)

    threads = [threading.Thread(target=loop, args=(100 * i,)) for i in range(8)]
    for thread in threads:
        thread.start()
    for thread in threads:
        thread.join(120)
    assert failed == [] and got == [True] * 40


def test_an_answer_fits_in_the_budget_that_its_refusal_names(tmp_path):
    """The rows of an answer become its table where they are, with nothing beside the plan: a graph
    opened in the budget that the refusal of a question names answers it, and the way forward is a
    call that opens it so."""
    n = 20_000
    rows = [(hub, v, v % 89 + 1, v % 300) for hub in (0, 1) for v in range(2, n)]
    path = tmp_path / "hubs.eg"
    opened(tmp_path, rows, True, "hubs", out=path)
    asked = [
        lambda g: g.neighbors(0),
        lambda g: g.neighbors([0, 1, *range(-n, 0)]),
        lambda g: g.neighbors(0, limit=n // 3),
        lambda g: g.edges_between([0, 1], range(n), limit=n),
        lambda g: g.common_neighbors(0, 1),
        lambda g: g.khop(0, k=1),
    ]
    with pytest.raises(eg.InsufficientBudget) as least:
        eg.open(path, memory="1B")
    with warnings.catch_warnings():
        warnings.simplefilter("ignore")
        for ask in asked:
            whole = rows_of(ask(eg.open(path)))
            bytes_, refusals = least.value.smallest_budget_bytes, 0
            while True:
                try:
                    assert rows_of(ask(eg.open(path, memory=f"{bytes_}B"))) == whole
                    break
                except eg.InsufficientBudget as refused:
                    refusals += 1
                    way = refused.ways_forward[0]
                    assert refusals < 4 and way.needs_bytes > bytes_, refused
                    bytes_ = way.needs_bytes
                    last = eval(way.python, {"eg": eg})  # noqa: S307 - the way as a user types it
            assert refusals > 0 and rows_of(ask(last)) == whole
