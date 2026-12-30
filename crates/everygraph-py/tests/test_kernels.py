# SPDX-License-Identifier: Apache-2.0 OR MIT
"""The whole-graph algorithms against NetworkX on small graphs, and what their tables
promise: one row per node in graph order, types, ties, zero copy."""

from __future__ import annotations

import inspect
import json
import os
import random
import re
import sys
import warnings

import networkx as nx
import pyarrow as pa
import pytest
from conftest import write_edges

import everygraph as eg
from everygraph import _operations


def by_node(table, column):
    t = pa.table(table)
    return dict(zip(t["node"].to_pylist(), t[column].to_pylist(), strict=True))


def test_pagerank_matches_networkx(small):
    g_nx, path = small
    g = eg.read(path, progress=False)
    pr = g.pagerank(tol=1e-13, max_iter=10_000, progress=False)
    want = nx.pagerank(g_nx, tol=1e-15, max_iter=10_000)
    got = by_node(pr, "pagerank")
    assert got.keys() == want.keys()
    assert max(abs(got[v] - want[v]) for v in want) < 1e-9
    assert abs(sum(got.values()) - 1) < 1e-12
    assert pr.meta["converged"] and pr.meta["iterations"] > 0


def test_pagerank_is_the_same_at_any_thread_count(small):
    _, path = small
    g = eg.read(path, progress=False)
    one = pa.table(g.pagerank(threads=1, progress=False))
    many = pa.table(g.pagerank(threads=8, progress=False))
    assert one.equals(many)


def test_pagerank_weighs_repeated_pairs_by_their_edges(tmp_path):
    edges = [(0, 1), (0, 1), (0, 1), (1, 2), (2, 3), (3, 0), (2, 0)]
    path = write_edges(tmp_path / "multi.csv", edges)
    g = eg.read(path, progress=False)
    multi = nx.MultiGraph(edges)
    weighted = by_node(g.pagerank(tol=1e-14, max_iter=10_000, progress=False), "pagerank")
    want = nx.pagerank(multi, tol=1e-15, max_iter=10_000)
    assert max(abs(weighted[v] - want[v]) for v in want) < 1e-9
    pairs = by_node(g.pagerank(weight=False, tol=1e-14, max_iter=10_000, progress=False), "pagerank")
    want = nx.pagerank(nx.Graph(edges), tol=1e-15, max_iter=10_000)
    assert max(abs(pairs[v] - want[v]) for v in want) < 1e-9


def test_pagerank_low_precision_is_float32_and_close(small):
    _, path = small
    g = eg.read(path, progress=False)
    low = pa.table(g.pagerank(precision="low", progress=False))
    assert low.schema.field("pagerank").type == pa.float32()
    full = by_node(g.pagerank(progress=False), "pagerank")
    for v, x in zip(low["node"].to_pylist(), low["pagerank"].to_pylist(), strict=True):
        assert abs(x - full[v]) < 1e-5


def test_personalized_pagerank_matches_networkx(small):
    g_nx, path = small
    seeds = sorted(g_nx.nodes())[:2]
    g = eg.read(path, progress=False)
    got = by_node(g.pagerank(personalize=seeds, tol=1e-13, max_iter=10_000, progress=False), "pagerank")
    want = nx.pagerank(g_nx, personalization={s: 1 for s in seeds}, tol=1e-15, max_iter=10_000)
    assert max(abs(got[v] - want[v]) for v in want) < 1e-9


def test_bfs_distances_and_parents(small):
    g_nx, path = small
    g = eg.read(path, progress=False)
    order = {v: i for i, v in enumerate(pa.table(g.nodes())["node"].to_pylist())}
    source = min(g_nx.nodes())
    t = pa.table(g.bfs(source, progress=False))
    assert t.schema.field("distance").type == pa.uint32()
    assert t.schema.field("parent").type == t.schema.field("node").type
    want = nx.single_source_shortest_path_length(g_nx, source)
    for v, d, p in zip(t["node"].to_pylist(), t["distance"].to_pylist(), t["parent"].to_pylist(), strict=True):
        assert d == want.get(v)
        if d is None or d == 0:
            assert p is None
        else:
            closer = [u for u in g_nx[v] if want.get(u) == d - 1]
            assert p == min(closer, key=order.__getitem__)


def test_bfs_max_hops_and_unknown_source(small):
    g_nx, path = small
    g = eg.read(path, progress=False)
    source = min(g_nx.nodes())
    t = pa.table(g.bfs(source, max_hops=1, progress=False))
    reached = {v for v, d in zip(t["node"].to_pylist(), t["distance"].to_pylist(), strict=True) if d is not None}
    assert reached == {source, *g_nx[source]}
    with pytest.raises(eg.UnknownNode) as e:
        g.bfs(10**9)
    assert isinstance(e.value, LookupError)


def test_numeric_columns_cross_without_a_copy(small):
    _, path = small
    pr = eg.read(path, progress=False).pagerank(progress=False)
    first = pa.table(pr)["pagerank"].chunk(0).buffers()[1].address
    again = pa.table(pr)["pagerank"].chunk(0).buffers()[1].address
    assert first == again, "both exports point at the engine's array"


def test_to_arrow_without_pyarrow_says_how_to_install_it(small, monkeypatch):
    _, path = small
    pr = eg.read(path, progress=False).pagerank(progress=False)
    monkeypatch.setitem(sys.modules, "pyarrow", None)
    for method in (pr.to_arrow, pr.to_pandas):
        with pytest.raises(ModuleNotFoundError) as e:
            method()
        assert e.value.name == "pyarrow"
        assert "pip install pyarrow" in str(e.value), str(e.value)


def test_meta_travels_with_the_arrow_schema(small):
    _, path = small
    pr = eg.read(path, progress=False).pagerank(progress=False)
    import json

    meta = json.loads(pa.table(pr).schema.metadata[b"everygraph"])
    assert meta["operation"] == "pagerank" and meta["deterministic"] is True
    assert set(pr.meta) >= {"operation", "parameters", "graph", "engine", "took_seconds",
                            "peak_memory_bytes", "cached", "truncated", "iterations"}
    assert pr.truncated is False


def test_top_orders_by_value_then_graph_order(tmp_path):
    path = write_edges(tmp_path / "star.csv", [(0, i) for i in range(1, 6)] + [(6, 7)])
    pr = eg.read(path, progress=False).pagerank(progress=False)
    full = pa.table(pr)
    rows = list(enumerate(zip(full["node"].to_pylist(), full["pagerank"].to_pylist(), strict=True)))
    want = [node for _, (node, _) in sorted(rows, key=lambda r: (-r[1][1], r[0]))]
    for n in (1, 4, 6, 8, 100):
        top = pa.table(pr.top(n))
        assert top["node"].to_pylist() == want[:n]
        assert top["rank"].to_pylist() == list(range(1, min(n, 8) + 1))
    assert len(pr.top(0)) == 0


def test_a_kernel_that_does_not_fit_is_refused_with_the_smallest_budget(small, validate):
    _, path = small
    g = eg.read(path, progress=False)
    events = []
    with pytest.raises(eg.InsufficientBudget) as e:
        g.pagerank(memory=64, progress=events.append)
    doc = e.value.to_dict()
    validate(doc, "urn:everygraph:schema:error:1")
    smallest = doc["smallest_budget_bytes"]
    assert doc["budget_bytes"] == 64 and smallest > 64
    assert doc["arithmetic"]["count"] == g.num_nodes
    # The data its words are written from is in the document, not an attribute (§ 2.7).
    assert doc["cause"]["code"] == "budget" and not hasattr(e.value, "cause")
    assert e.value.ways_forward[0].python.startswith('g.pagerank(memory="')
    assert e.value.ways_forward[0].needs_bytes == smallest
    text = str(e.value)
    # All it needs comes first, never less than the budget; then the state, its arithmetic.
    assert doc["needs_bytes"] == smallest > doc["budget_bytes"]
    # A small graph runs on one thread: what it needs is the smallest budget.
    assert text.startswith(f"pagerank() needs {eg._native.size(smallest)} on 1 thread: ")
    assert f"for per-node state ({g.num_nodes:,} nodes × {doc['arithmetic']['bytes_each']} bytes)" in " ".join(text.split())
    flat = " ".join(text.split())
    assert "; the budget is 64 B. The edges stay on disk either way." in flat
    assert text.splitlines()[-1] == "Nothing was changed."
    # One plan first, the error last (G-16); the plan is the refusal's.
    assert [x["event"] for x in events] == ["plan", "error"]
    assert events[0]["plan"]["refusal"]["smallest_budget_bytes"] == smallest
    assert events[1]["error"] == doc
    # The smallest budget runs; one byte less is refused before any work.
    assert g.pagerank(memory=smallest, progress=False).num_rows == g.num_nodes
    with pytest.raises(eg.InsufficientBudget):
        g.pagerank(memory=smallest - 1, progress=False)


def test_a_refusal_at_a_checkpoint_says_when(small, validate):
    """A refusal for memory that comes during the run says `when: "checkpoint"` in its
    document and on the exception (`docs/ux-contract.md` P-22): a reservation the ledger
    refused, and a plan that does not fit with what its run counted. One that comes
    before any work says nothing: absent means before (M-5)."""
    import json

    from everygraph import _errors, _native

    _, path = small
    g = eg.read(path, progress=False)
    with pytest.raises(eg.InsufficientBudget) as before:
        g.pagerank(memory=64, progress=False)
    assert "when" not in before.value.to_dict()
    step = {"step": "pairs found", "needs_bytes": 4096, "available_bytes": 1024, "budget_bytes": 1 << 20}
    with pytest.raises(eg.InsufficientBudget) as e:
        with _errors.translated("components", "g.components()"):
            raise _native.NativeError("InsufficientBudget", {**step, "when": "checkpoint"})
    doc = e.value.to_dict()
    validate(doc, "urn:everygraph:schema:error:1")
    assert (doc["when"], e.value.when, doc["changed"]) == ("checkpoint", "checkpoint", False)
    assert str(e.value).splitlines()[-1] == "Nothing was changed."
    # In the run of a plan with a bound, it says what the run held against what its plan
    # counted. Where the statistics of the file are wrong it offers `verify --deep` on it, else a report.
    overrun = {"step": "pairs found", "needs_bytes": 4096, "available_bytes": 1024, "budget_bytes": 1 << 20,
               "kind": "overrun", "counted_bytes": 1 << 19, "path": "web.eg"}
    with pytest.raises(eg.InsufficientBudget) as e:
        with _errors.translated("components", "g.components()"):
            raise _native.NativeError("InsufficientBudget", {**overrun, "by_wrong_statistics": 0})
    assert " ".join(str(e.value).split()).startswith(
        "components() needs at least 1.1 MB, more than its plan counted (524 kB); the budget is 1.0 MB.")
    assert "verify" not in str(e.value) and "report it at" in str(e.value)
    with pytest.raises(eg.InsufficientBudget) as e:
        with _errors.translated("components", "g.components()"):
            raise _native.NativeError("InsufficientBudget", {**overrun, "by_wrong_statistics": 1})
    doc = e.value.to_dict()
    validate(doc, "urn:everygraph:schema:error:1")
    assert (doc["when"], doc["step"], doc["needs_bytes"], doc["smallest_budget_bytes"]) == (
        "checkpoint", "components", (1 << 20) - 1024 + 4096, None)
    assert " ".join(str(e.value).split()).startswith(
        "components() needs at least 1.1 MB, more than its plan counted (524 kB): the graph's statistics "
        "do not match its data; the budget is 1.0 MB.")
    assert [w["command"] for w in doc["ways_forward"]][1:] == ["everygraph verify web.eg --deep"]
    # As the engine writes it at a checkpoint: what the run counted, with no parts.
    refusal = g.explain("pagerank", memory=64).refusal
    cause = {key: value for key, value in refusal["cause"].items() if key != "parts"}
    document = {**refusal, "when": "checkpoint", "cause": cause}
    needs = f"needs {eg._native.size(document['smallest_budget_bytes'])}, now counted exactly"
    fields = {"document": json.dumps(document), "needs": needs, "on_disk": 1, "beyond_machine": 0}
    counted = _errors.from_plan(fields, "pagerank", "this graph")
    validate(counted.to_dict(), "urn:everygraph:schema:error:1")
    assert counted.to_dict()["when"] == "checkpoint"
    assert counted.smallest_budget_bytes == document["smallest_budget_bytes"]
    assert " ".join(str(counted).split()).startswith(f"pagerank() cannot go on: it {needs}; the budget is 64 B.")


def test_no_budget_on_the_machine_is_enough_when_the_engine_says_so(small):
    """Whether no budget on this machine is enough is the engine's verdict, on the least
    the plan needs: a plan without a bound has no smallest budget in its document, and
    what it needs on all its threads may be more than the machine while the least is not."""
    import json

    from everygraph import _errors

    _, path = small
    g = eg.read(path, progress=False)
    document = {**g.explain("pagerank", memory=64).refusal, "smallest_budget_bytes": None}
    document["machine_memory_bytes"] = document["needs_bytes"] - 1
    for beyond in (0, 1):
        fields = {"document": json.dumps(document), "needs": "needs it", "on_disk": 0, "beyond_machine": beyond}
        text = " ".join(str(_errors.from_plan(fields, "pagerank", "this graph")).split())
        assert ("so no budget on it is enough" in text) == bool(beyond), text


def test_a_refusal_of_any_class_becomes_its_exception_never_a_key_error():
    """A plan's refusal that is a `UsageError` (P-16) is a `ValueError`, an `IoError` is
    Python's own `OSError`, and a class the package does not know is an
    `EverygraphError`; each keeps its error document for the `error` event."""
    import json

    from everygraph import _errors

    usage = {"schema": 1, "error": "UsageError", "message": "A budget of 1 TB is more than this machine has.",
             "why": "The machine has 8.0 GB.", "ways_forward": [], "changed": False}
    refused = _errors.from_plan({"document": json.dumps(usage)}, "read", "n.txt")
    assert type(refused) is ValueError and str(refused).startswith(usage["message"])
    assert _errors.to_dict(refused)["error"] == "UsageError"
    io = {"schema": 1, "error": "IoError", "message": "No such file: n.txt", "path": "n.txt",
          "ways_forward": [], "changed": False}
    os_error = _errors.from_document(io, written=False, machine_memory=None)
    assert isinstance(os_error, OSError) and os_error.path == "n.txt"
    assert _errors.to_dict(os_error)["error"] == "IoError"
    unknown = {**usage, "error": "SomethingNew", "message": "A new kind of failure."}
    error = _errors.from_document(unknown, written=False, machine_memory=None)
    assert type(error) is eg.EverygraphError and error.message == "A new kind of failure."


def directed_graphs():
    """Small directed graphs with sinks, cycles, reciprocal pairs, repeated edges and a
    loop, seeded."""
    rng = random.Random(11)
    graphs = [("cycle", nx.cycle_graph(9, create_using=nx.MultiDiGraph))]
    for i in range(4):
        g = nx.gnm_random_graph(30, 70, seed=rng.randrange(10**6), directed=True)
        multi = nx.MultiDiGraph(g)
        multi.add_edges_from(list(g.edges())[:5])
        multi.add_edge(3, 3)
        graphs.append((f"gnm{i}", multi))
    return graphs


@pytest.mark.parametrize("name,multi", directed_graphs())
def test_a_directed_graph_matches_networkx_through_its_in_edges(tmp_path, name, multi):
    multi = nx.MultiDiGraph(list(multi.edges()))  # the nodes of the edge list only
    path = write_edges(tmp_path / f"{name}.csv", list(multi.edges()), header="from,to")
    g = eg.read(path, self_loops="keep", progress=False)
    assert g.directed
    simple = nx.DiGraph(multi)
    got = by_node(g.pagerank(tol=1e-13, max_iter=10_000, progress=False), "pagerank")
    want = nx.pagerank(multi, tol=1e-15, max_iter=10_000)
    assert max(abs(got[v] - want[v]) for v in want) < 1e-9
    pairs = by_node(g.pagerank(weight=False, tol=1e-13, max_iter=10_000, progress=False), "pagerank")
    want = nx.pagerank(simple, tol=1e-15, max_iter=10_000)
    assert max(abs(pairs[v] - want[v]) for v in want) < 1e-9
    source = min(simple.nodes())
    for direction, view in [("out", simple), ("in", simple.reverse()), ("both", simple.to_undirected())]:
        want = nx.single_source_shortest_path_length(view, source)
        got = by_node(g.bfs(source, direction=direction, progress=False), "distance")
        assert got == {v: want.get(v) for v in simple.nodes()}, direction
    projection = nx.Graph(simple.to_undirected())
    projection.remove_edges_from(nx.selfloop_edges(projection))
    assert by_node(g.kcore(progress=False), "core") == nx.core_number(projection)
    t = pa.table(g.degrees(progress=False))
    edges = ["in_edges", "out_edges"] if len(simple.edges) < len(multi.edges) else []
    assert t.column_names == ["node", *edges[:1], "in_degree", *edges[1:], "out_degree", "degree"]
    for column, of in zip(edges, (multi.in_degree, multi.out_degree), strict=False):
        assert by_node(t, column) == dict(of()), column
    for column, want in [
        ("in_degree", dict(simple.in_degree())),
        ("out_degree", dict(simple.out_degree())),
        ("degree", dict(simple.to_undirected().degree())),
    ]:
        assert by_node(t, column) == want, column
    assert g.top("in_degree", 1).num_rows == 1
    strong = g.components(strong=True, progress=False)
    order = {v: i for i, v in enumerate(pa.table(strong)["node"].to_pylist())}
    parts = sorted(nx.strongly_connected_components(simple), key=lambda c: (-len(c), min(order[v] for v in c)))
    got = by_node(strong, "component")
    assert [{got[v] for v in part} for part in parts] == [{number} for number in range(len(parts))]
    assert strong.meta["components"] == len(parts)


def test_an_empty_graph_gives_typed_empty_tables(tmp_path):
    path = tmp_path / "empty.csv"
    path.write_text("from,to\n", encoding="utf-8")
    g = eg.read(path, directed=False, progress=False)
    assert (g.num_nodes, g.num_edges) == (0, 0)
    for table, column, kind in [
        (g.pagerank(progress=False), "pagerank", pa.float64()),
        (g.components(progress=False), "component", pa.uint32()),
        (g.kcore(progress=False), "core", pa.uint32()),
        (g.degrees(progress=False), "degree", pa.uint32()),
        (g.nodes(), "node", pa.uint64()),
    ]:
        t = pa.table(table)
        assert t.num_rows == 0 and t.schema.field(column).type == kind
        assert len(table.head(3)) == 0
        assert repr(table).splitlines()[-1] == "0 rows · in graph order"
        assert repr(table.head(3)).splitlines()[-1].startswith("0 rows")
        assert column == "node" or len(table.top(3, by=column)) == 0
    assert len(g.components(progress=False).sizes()) == 0


def test_degrees_of_unknown_identifiers_are_null_rows(small):
    g_nx, path = small
    g = eg.read(path, progress=False)
    known = min(g_nx.nodes())
    t = g.degrees([known, 10**9, known], progress=False)
    rows = pa.table(t).to_pylist()
    assert rows[0] == rows[2] == {"node": known, "degree": g_nx.degree(known)}
    assert rows[1] == {"node": None, "degree": None}
    assert t.meta["unknown"] == 1
    assert repr(t).endswith("3 rows · in the order of the nodes given · 1 given not in the graph")
    known_only = g.degrees([known], progress=False)
    assert known_only.meta["unknown"] == 0 and "not in the graph" not in repr(known_only)
    assert len(g.degrees([], progress=False)) == 0


def test_a_set_with_an_unknown_node_stops_the_call(small):
    """The scores for other nodes than the ones asked for would be another result. A plan
    says that a set was given, and not the numbers that the graph has for its nodes."""
    g_nx, path = small
    g = eg.read(path, progress=False)
    known = sorted(g_nx.nodes())[0]
    with pytest.raises(eg.UnknownNode, match="2 of the 3 given") as e:
        g.pagerank(personalize=["zz", known, "yy"], progress=False)
    assert e.value.node == "zz"
    assert g.pagerank(personalize=[known], dry_run=True).to_dict()["parameters"]["personalize"] is True


@pytest.mark.parametrize("node", ["zz", 10**9, -1, 2**70, b"\xff", "\udc80"])
def test_a_node_that_the_graph_does_not_have_ends_the_events_with_its_error(small, node):
    """An argument that the engine refuses, alone or in a set (`docs/ux-contract.md` G-16)."""
    _, path = small
    g = eg.read(path, progress=False)
    for call in (g.bfs, lambda node, progress: g.pagerank(personalize=[node], progress=progress)):
        events = []
        with pytest.raises(eg.UnknownNode) as e:
            call(node, progress=events.append)
        assert [event["event"] for event in events] == ["error"]
        shown = str(node).encode(errors="surrogatepass").decode(errors="replace")
        assert events[0]["error"] == e.value.to_dict() and e.value.node == shown


def test_a_set_of_nodes_is_held_once(tmp_path):
    """The run holds no more beyond its ledger with a set of every node, each given twice,
    than with one node, and the ranks are those of the set."""
    n = 400_000
    (tmp_path / "g.csv").write_text("a,b\n" + "".join(f"{v},{v + 1}\n" for v in range(0, n, 2)), encoding="utf-8")
    g = eg.read(tmp_path / "g.csv", directed=False, progress=False, threads=1)

    def ranks(nodes):
        t = g.pagerank(personalize=nodes, tol=1e-12, max_iter=1000, progress=False, threads=1)
        return pa.table(t)["pagerank"].to_pylist(), t.meta["run"]["untracked_peak_bytes"]

    (_, one), (every, all_) = ranks([7]), ranks([*range(n), *range(n)])
    assert all(abs(score - 1 / n) < 1e-12 for score in every)
    assert all_ <= one + 512 * 1024 < one + 4 * n / 2, (one, all_)
    plan = g.pagerank(personalize=range(n), dry_run=True, threads=1).to_dict()
    assert "nodes given" in json.dumps(plan)
    few, _ = ranks(range(1000, 3000))
    assert [round(score * 2000, 8) for score in few] == [float(1000 <= v < 3000) for v in range(n)]


def test_weights_of_a_node_set_are_refused(small):
    """`personalize={node: weight}` asks for shares that no operation takes: it is refused
    before any work, and never read as the nodes alone."""
    g_nx, path = small
    g = eg.read(path, progress=False)
    weights = dict.fromkeys(sorted(g_nx.nodes())[:2], 0.5)
    with pytest.raises(TypeError, match="takes no weights"):
        g.pagerank(personalize=weights, progress=False)
    assert len(g.pagerank(personalize=list(weights), progress=False)) == len(g_nx)


def test_negative_integers_are_found_as_integers(tmp_path):
    path = write_edges(tmp_path / "n.csv", [(-1, 5), (5, 6)], header=None)
    g = eg.read(path, progress=False)
    assert pa.table(g.bfs(-1, progress=False))["distance"].to_pylist().count(None) == 0
    assert len(g.bfs(5, progress=False)) == 3


def test_top_of_a_bfs_is_the_nearest_nodes(small):
    """The source first, and without `by` only: `by` ranks the largest first."""
    g_nx, path = small
    source = min(g_nx.nodes())
    t = eg.read(path, progress=False).bfs(source, progress=False)
    near = t.top(3)
    assert near.columns == ["node", "distance", "parent", "rank"]
    distance = nx.single_source_shortest_path_length(g_nx, source)
    assert pa.table(near)["node"][0].as_py() == source
    assert pa.table(near)["distance"].to_pylist() == sorted(distance.values())[:3]
    assert "by distance, the smallest first" in repr(near)
    far = pa.table(t.top(1, by="distance"))["distance"].to_pylist()
    assert far == [max(distance.values())]


def test_kernel_events_follow_the_event_schema(small, validate):
    _, path = small
    events = []
    pr = eg.read(path, progress=False).pagerank(progress=events.append)
    kinds = [(e["event"], e.get("state")) for e in events]
    # The phase begins, tells what it did, and ends (G-21).
    assert kinds == [("plan", None), ("phase", "running"), ("phase", "running"), ("phase", "done"), ("result", None)]
    for event in events:
        validate(event, "urn:everygraph:schema:event:1")
    assert events[0]["plan"] == pr.meta["plan"]
    result = events[-1]
    assert result["counts"] == {"nodes": pr.num_rows, "rows": pr.num_rows}
    assert result["peak_memory_bytes"] == pr.meta["peak_memory_bytes"]
    assert result["peak_memory_bytes"] <= events[0]["plan"]["estimate"]["peak_memory_bytes"]["value"]
    assert len({e["job"] for e in events}) == 1


def test_explain_is_the_plan_of_a_dry_run(small, validate):
    _, path = small
    g = eg.read(path, progress=False)
    events = []
    plan = g.explain("pagerank", memory="1GB")
    assert isinstance(plan, eg.Plan) and plan.fits and plan.refusal is None
    dry = g.pagerank(memory="1GB", dry_run=True, progress=events.append)
    # Free memory is read at each plan (P-2); the rest is the same.
    same = [{k: v for k, v in p.to_dict().items() if k != "machine"} for p in (dry, plan)]
    assert same[0] == same[1]
    assert [e["event"] for e in events] == ["plan", "result"]
    validate(plan.to_dict(), "urn:everygraph:schema:plan:1")
    doc = plan.to_dict()
    assert doc["budget"]["memory_bytes"] == 10**9 and doc["budget"]["memory_from"] == "argument"
    assert doc["estimate"]["peak_memory_bytes"]["value"] == plan.estimate["peak_memory_bytes"]["value"]
    # The step table (`docs/ux-contract.md` § 3.4).
    lines = repr(plan).splitlines()
    # Only the parameters set away from their defaults.
    assert lines[0] == "Plan for pagerank() on the graph"
    assert repr(g.explain("pagerank", damping=0.9)).startswith("Plan for pagerank() on the graph — damping 0.9\n")
    # Where the budget came from, as Python takes it; the regime and its reason (P-6).
    assert lines[1].startswith("  fits     peak ") and lines[1].endswith(" of 1.0 GB budget (memory=)")
    assert lines[2] == "  plan     in memory — the graph fits the memory budget"
    assert lines[3] == "" and lines[4].startswith("  1  keep per-node state") and "memory" in lines[4]
    # Work in passes over the edges (ux-contract P-8): the iterations bound them.
    assert lines[5].startswith("  2  compute ranks") and lines[5].endswith("passes")
    assert " at most 10" in lines[5]
    assert lines[6:8] == ["", "  stages"] and lines[8].startswith("    pagerank, at its peak ")
    why = next(line for line in lines if line.startswith("  why "))
    assert why.startswith(f"  why      {g.num_nodes:,} nodes × ") and why.endswith(" of state")
    assert lines[-1].startswith("  threads  ")
    assert "seconds" not in plan.to_dict()["phases"][0] and "seconds" not in plan.estimate
    # A plan that does not fit is returned, not raised.
    small_budget = g.explain("pagerank", memory=64)
    assert not small_budget.fits and small_budget.refusal["error"] == "InsufficientBudget"
    # Its ways forward are Python calls.
    assert repr(small_budget).split("Ways forward:\n")[1].startswith('    g.pagerank(memory="')
    with pytest.raises(ValueError, match="operation"):
        g.explain("no_such_operation")


def test_a_plan_says_where_its_budget_was_set_and_the_node_as_given(tmp_path, small, monkeypatch):
    # The place to change the budget; the headline gives a node as the call gave it, not by
    # its number in the graph.
    _, path = small
    read = eg.read(path, out=tmp_path / "g.eg", memory="1GB", progress=False)
    opened = eg.open(tmp_path / "g.eg", memory="1GB")
    fits = lambda plan: repr(plan).splitlines()[1]  # noqa: E731
    assert fits(read.explain("pagerank")).endswith(" of 1.0 GB budget (eg.read)")
    assert fits(opened.explain("pagerank")).endswith(" of 1.0 GB budget (eg.open)")
    assert opened.explain("pagerank").to_dict()["budget"]["memory_from"] == "graph"
    monkeypatch.setenv("EVERYGRAPH_MEMORY", "2GB")
    assert fits(eg.open(tmp_path / "g.eg").explain("pagerank")).endswith(" of 2.0 GB budget (EVERYGRAPH_MEMORY)")
    # A node whose number in the graph is not its identifier.
    source = next((n for i, n in enumerate(pa.table(opened.nodes())["node"].to_pylist()) if i != n), 0)
    plan = opened.explain("bfs", source=source)
    assert repr(plan).splitlines()[0] == f"Plan for bfs() on g.eg — source {source}"
    assert plan.to_dict()["parameters"]["source"] == source


def test_a_result_on_a_file_is_kept_and_served_from_it(tmp_path, small, validate):
    _, path = small
    g = eg.read(path, out=tmp_path / "g.eg", progress=False)
    first = g.pagerank(progress=False)
    assert first.meta["cached"] is False
    assert g.explain("pagerank").to_dict()["steps"][0]["step"] == "read the kept result"
    events = []
    again = g.pagerank(progress=events.append)
    assert again.meta["cached"] is True and pa.table(again).equals(pa.table(first))
    # The facts of the run that made it are read back from the file with it.
    assert (again.meta["iterations"], again.meta["converged"]) == (first.meta["iterations"], first.meta["converged"])
    assert [(e["event"], e.get("state")) for e in events] == [("plan", None), ("phase", "kept"), ("result", None)]
    for event in events:
        validate(event, "urn:everygraph:schema:event:1")
    # Other parameters are another result; a search is never kept.
    assert g.pagerank(damping=0.5, progress=False).meta["cached"] is False
    assert eg.open(tmp_path / "g.eg").pagerank(progress=False).meta["cached"] is True
    source = pa.table(g.nodes())["node"][0].as_py()
    g.bfs(source, progress=False)
    assert g.bfs(source, progress=False).meta["cached"] is False


@pytest.mark.skipif(sys.platform == "win32", reason="the writer's lock is flock(2), which Windows has not")
def test_a_result_is_returned_at_once_when_another_writer_holds_the_file(tmp_path):
    """A second writer on a graph file is refused, and nothing waits (`docs/api-sketch.md`
    § 2.9): the result is returned with a warning, and kept by a later call."""
    import fcntl
    import threading

    path = write_edges(tmp_path / "e.csv", [(0, 1), (1, 2), (2, 0), (2, 3)])
    g = eg.read(path, out=tmp_path / "g.eg", progress=False)
    events, got = [], {}

    def call():
        with warnings.catch_warnings(record=True) as caught:
            warnings.simplefilter("always")
            got["result"] = g.kcore(progress=events.append)
        got["caught"] = caught

    with open(tmp_path / "g.eg", "rb") as other:
        fcntl.flock(other, fcntl.LOCK_EX | fcntl.LOCK_NB)
        # The lock is held until the call returns or a minute has passed: a writer that
        # waited for it would not have returned.
        worker = threading.Thread(target=call)
        worker.start()
        worker.join(60)
        assert not worker.is_alive(), "the call waits for the other writer"
    result, caught = got["result"], got["caught"]
    [warned] = [w for w in caught if issubclass(w.category, RuntimeWarning)]
    assert warned.filename == __file__, "the warning names the caller's line"
    assert re.match(r"The result could not be kept in .*g\.eg: .*; run again once it has finished\.", str(warned.message))
    assert [e["code"] for e in events if e["event"] == "warning"] == ["read-only"]
    assert result.num_rows == 4 and result.meta["cached"] is False
    last = "not kept in g.eg: the next call computes it again"
    assert [repr(t).splitlines()[-1] for t in (result, result.top(2))] == [last, last]
    assert g.kcore(progress=False).meta["cached"] is False
    assert g.kcore(progress=False).meta["cached"] is True


@pytest.mark.skipif(sys.platform == "win32" or os.geteuid() == 0, reason="needs a user that a file's mode holds")
def test_a_file_that_cannot_keep_a_result_is_said_before_the_work(tmp_path, validate):
    path = write_edges(tmp_path / "e.csv", [(0, 1), (1, 2), (2, 0), (2, 3)])
    eg.read(path, out=tmp_path / "g.eg", progress=False)
    # A result that no file keeps is said under its table.
    last = "not kept in g.eg: the next call computes it again"
    g = eg.open(tmp_path / "g.eg")
    assert repr(g.communities(progress=False)).splitlines()[-1] == last
    assert last not in repr(g.kcore(progress=False)) and last not in repr(g.kcore(progress=False))
    assert last not in repr(eg.read(path, progress=False).communities(progress=False))
    before = (tmp_path / "g.eg").read_bytes()
    (tmp_path / "g.eg").chmod(0o444)
    g, events = eg.open(tmp_path / "g.eg"), []
    line = "The result will not be kept in g.eg: the file cannot be written."
    with pytest.warns(RuntimeWarning) as caught:
        result = g.pagerank(progress=events.append)
    assert [(str(w.message), w.filename) for w in caught] == [(line, __file__)]
    for event in events:
        validate(event, "urn:everygraph:schema:event:1")
    assert [(e["event"], e.get("message")) for e in events[:3]] == [("plan", None), ("warning", line), ("phase", None)]
    assert result.num_rows == 4 and repr(result).splitlines()[-1] == last
    assert (tmp_path / "g.eg").read_bytes() == before
    # A plan says it and warns of nothing; a result served from the file has none to keep.
    assert g.explain("pagerank").to_dict()["output"]["unkept"]["code"] == "read_only"
    assert g.kcore(progress=False).meta["cached"] is True


def test_communities_say_at_each_count_what_they_need(tmp_path, validate):
    """P-22: a refusal with a count ahead has both figures, what is enough first, and no
    smallest budget; a run that may still need more warns at the caller's line. The budgets are
    those that each refusal names."""
    rng = random.Random(1)
    edges = {(rng.randrange(4000), rng.randrange(4000)) for _ in range(160_000)}
    g = eg.read(write_edges(tmp_path / "g.csv", edges), directed=False, out=tmp_path / "g.eg", progress=False)

    def at(memory):
        events = []
        with warnings.catch_warnings(record=True) as caught:
            warnings.simplefilter("always")
            try:
                got = g.communities(quality="low", memory=memory, threads=1, progress=events.append)
            except eg.InsufficientBudget as refused:
                got = refused.to_dict()
        for event in events:
            validate(event, "urn:everygraph:schema:event:1")
        assert {w.filename for w in caught} <= {__file__}, "a warning names the caller's line"
        said = [e for e in events if e["event"] == "warning"]
        assert all(str(w.message).startswith(f"{e['message']} {e['why']} ") for w, e in zip(caught, said, strict=True))
        return got, said, [str(w.message) for w in caught]

    before, _, _ = at(16 * 2**20 + 100_000)
    enough, least = (w["needs_bytes"] for w in before["ways_forward"])
    assert [w["note"] for w in before["ways_forward"]] == \
        ["enough for sure", "at least this; it may be refused again once it has counted"]
    assert before["smallest_budget_bytes"] is None and "when" not in before
    assert "Once it is counted, it needs at most" in before["why"]

    first, _, _ = at(least)
    assert (first["when"], first["cause"]["named"], first["smallest_budget_bytes"]) == ("checkpoint", "first_count", None)
    assert [w["note"] for w in first["ways_forward"]] == \
        ["enough, whatever the size of the second quotient graph", "at least this; it may be refused again at the second quotient graph"]
    safe, goes_on = (w["needs_bytes"] for w in first["ways_forward"])
    assert least < goes_on < safe <= enough

    second, [event], [text] = at(goes_on)
    assert event["code"] == "memory-open"
    assert event["message"] == "communities may need more than its budget, late in the run."
    assert [w["note"] for w in event["ways_forward"]] == ["enough, whatever the size of the second quotient graph"]
    assert f"To be sure: {event['ways_forward'][0]['python']}" in text
    assert second["when"] == "checkpoint" and "now counted exactly" in second["message"]
    smallest = second["smallest_budget_bytes"]
    assert goes_on < smallest <= safe
    want, codes, _ = at(safe)
    assert codes == []
    ends, [event], _ = at(smallest)
    assert event["code"] == "memory-open" and pa.table(ends).equals(pa.table(want))


def test_an_output_that_cannot_be_created_is_refused_before_the_work(tmp_path):
    path, out = write_edges(tmp_path / "e.csv", [(0, 1), (1, 2)]), tmp_path / "d.eg"
    out.mkdir()
    events = []
    with pytest.raises(OSError, match="d.eg"):
        eg.read(path, out=out, overwrite=True, progress=events.append)
    assert not [e for e in events if e["event"] == "phase"]
    assert sorted(p.name for p in tmp_path.iterdir()) == ["d.eg", "e.csv"]


def test_the_default_budget_follows_the_memory_the_system_states(tmp_path, monkeypatch):
    """P-11: the default budget is at most the share of the memory the process may use and
    what it can take now, and a call's default is within the process's. Where the system
    reports no memory figure, a read asks for a budget and an open needs none."""
    from everygraph import _graph

    monkeypatch.delenv("EVERYGRAPH_MEMORY", raising=False)
    path = write_edges(tmp_path / "e.csv", [(0, 1), (1, 2), (2, 0), (2, 3)])
    total, free, default = eg._native.machine_memory()
    assert 0 < default <= min(total * 4 // 5, free)
    budget, origin = _graph._memory(None)
    assert origin == "default" and 0 < budget <= total * 4 // 5
    g = eg.read(path, out=tmp_path / "g.eg", progress=False)
    planned = g.explain("kcore").to_dict()["budget"]
    assert planned["memory_from"] == "default"
    assert planned["memory_bytes"] <= eg._native.process_budget(None)

    monkeypatch.setattr(_graph, "_machine", lambda: None)
    with pytest.raises(ValueError, match="no memory figure") as refused:
        eg.read(path, out=tmp_path / "h.eg", progress=False)
    assert 'memory="SIZE"' in str(refused.value) and not (tmp_path / "h.eg").exists()
    assert eg.read(path, out=tmp_path / "h.eg", memory="1GB", progress=False).num_nodes == 4
    assert eg.open(tmp_path / "g.eg").kcore(progress=False).num_rows == 4


def test_a_budget_above_the_limit_by_less_than_a_page_is_the_limit(monkeypatch):
    """P-16: a container's limit is cut down to whole pages, so its owner's figure may be
    above it. One page above is refused."""
    from everygraph import _graph

    page = 1 if sys.platform == "win32" else os.sysconf("SC_PAGE_SIZE")
    limit = 400_000_000 // page * page
    monkeypatch.setattr(_graph, "_machine", lambda: (limit, limit, limit // 2))
    monkeypatch.setattr(_graph, "_process", lambda: None)
    for asked in (limit, limit + page - 1):
        assert _graph._memory(asked) == (limit, "argument")
    monkeypatch.setenv("EVERYGRAPH_MEMORY", str(limit + page - 1))
    assert _graph._memory(None) == (limit, "environment")
    with pytest.raises(ValueError, match="more than this machine has"):
        _graph._memory(limit + page)


def test_threads_and_memory_say_where_they_came_from(small, tmp_path, monkeypatch):
    _, path = small
    g = eg.read(path, out=tmp_path / "g.eg", progress=False)
    budget = g.explain("kcore").to_dict()["budget"]
    assert (budget["memory_from"], budget["threads_from"]) == ("default", "default")
    cores = g.explain("kcore").to_dict()["machine"]["cores"]
    assert cores == eg._native.default_threads() and budget["threads"] <= cores
    # Both below the budget of the process on a small machine: at that, a plan leaves out what
    # the other graphs hold.
    asked = g.explain("kcore", threads=3, memory="1GB").to_dict()["budget"]
    assert (asked["memory_from"], asked["threads_from"], asked["memory_bytes"]) == ("argument", "argument", 10**9)
    assert asked["threads"] <= 3
    opened = eg.open(tmp_path / "g.eg", memory="500MB", threads=2).explain("kcore").to_dict()["budget"]
    assert (opened["memory_from"], opened["threads_from"], opened["memory_bytes"]) == ("graph", "graph", 5 * 10**8)
    monkeypatch.setenv("EVERYGRAPH_MEMORY", "1GB")
    assert g.explain("kcore").to_dict()["budget"]["memory_from"] == "environment"
    events = []
    with pytest.raises(ValueError, match="more than this machine has"):
        g.kcore(memory="1000TB", progress=events.append)
    assert [e["event"] for e in events] == ["error"] and events[0]["error"]["error"] == "UsageError"


def test_components_match_networkx_and_are_numbered_by_size(small):
    g_nx, path = small
    g = eg.read(path, progress=False)
    wcc = g.components(progress=False)
    t = pa.table(wcc)
    assert t.schema.field("component").type == pa.uint32()
    order = {v: i for i, v in enumerate(t["node"].to_pylist())}
    got = by_node(wcc, "component")
    parts = sorted(nx.connected_components(g_nx), key=lambda c: (-len(c), min(order[v] for v in c)))
    for number, part in enumerate(parts):
        assert {got[v] for v in part} == {number}
    sizes = pa.table(wcc.sizes())
    assert sizes.column_names == ["component", "nodes"]
    assert sizes["nodes"].to_pylist() == [len(p) for p in parts]
    first = pa.table(wcc.top(2))
    assert first.column_names == ["component", "nodes", "rank"]
    assert first["nodes"].to_pylist() == [len(p) for p in parts][:2]
    assert wcc.meta["components"] == len(parts)
    with pytest.raises(eg.Unsupported) as e:
        g.components(strong=True, progress=False)
    assert [(w.command, w.python) for w in e.value.ways_forward] == [("leave out --strong", "g.components()")]


def test_components_of_a_directed_graph_are_weak(tmp_path):
    path = write_edges(tmp_path / "d.csv", [(0, 1), (2, 1), (3, 4)], header="from,to")
    got = by_node(eg.read(path, progress=False).components(progress=False), "component")
    assert got[0] == got[1] == got[2] != got[3] == got[4]


def test_kcore_matches_networkx(small):
    g_nx, path = small
    got = by_node(eg.read(path, progress=False).kcore(progress=False), "core")
    assert got == nx.core_number(g_nx)


def test_degrees_count_distinct_neighbors(tmp_path, small):
    g_nx, path = small
    g = eg.read(path, progress=False)
    assert by_node(g.degrees(progress=False), "degree") == dict(g_nx.degree())
    some = sorted(g_nx.nodes())[:3][::-1]
    t = pa.table(g.degrees(some, progress=False))
    assert t["node"].to_pylist() == some
    assert t["degree"].to_pylist() == [g_nx.degree(v) for v in some]
    repeated = write_edges(tmp_path / "r.csv", [(0, 1), (1, 0), (0, 1), (1, 2)])
    degree = by_node(eg.read(repeated, progress=False).degrees(progress=False), "degree")
    assert degree == {0: 1, 1: 2, 2: 1}


def test_a_pair_counts_its_edges_by_default_whatever_its_file_holds(tmp_path):
    """The rows that `duplicates="sum"` adds up, and on a directed graph the arcs of both
    directions (`docs/spec/graph-semantics.md` § 3, § 4.1). `a`, whose edge to `b` is there
    four times, has the rank of its rows kept one by one; the ring with one arc back has the
    modularity 4/7 - (6² + 4² + 4²)/14². It fails when the default asks for pairs that weigh 1
    on a file without events."""
    path = write_edges(tmp_path / "rows.csv", [("a", "b")] * 4 + [("b", "c")], header=None)
    summed, events = (eg.read(path, duplicates=d, out=tmp_path / f"{d}.eg", progress=False) for d in ("sum", "events"))
    ring = eg.read(write_edges(tmp_path / "ring.csv", ["ab", "bc", "cd", "de", "ef", "fa", "ba"], header=None),
                   directed=True, progress=False)
    for weight, declared, rank, modularity in [(True, "edges", 0.3808, 0.2245), (False, None, 0.2568, 0.1667)]:
        ranks = summed.pagerank(weight=weight, progress=False)
        first = pa.table(ranks).to_pylist()[0]
        assert first == {"node": "a", "pagerank": pytest.approx(rank, abs=5e-5)}
        if weight:
            assert pa.table(ranks).to_pydict() == pa.table(events.pagerank(progress=False)).to_pydict()
        found = ring.communities(weight=weight, progress=False)
        assert found.meta["modularity"] == pytest.approx(modularity, abs=5e-5)
        assert (ranks.meta["weight"], found.meta["weight"]) == (declared, declared)


@pytest.mark.parametrize("directed", [False, True], ids=["undirected", "directed"])
def test_a_weight_column_is_the_weight_until_it_is_turned_off(tmp_path, directed):
    """D-17: the column that a graph was read with is the weight of its pairs, the sum over
    their edges, in `pagerank` as NetworkX computes it, and `degrees` adds it up, a kept loop
    twice; `weight=False` ignores it."""
    rows = [("a", "b", 1.0), ("b", "c", 3.0), ("c", "a", 2.0), ("c", "d", 5.0), ("d", "c", 0.5), ("a", "b", 0.5),
            ("d", "d", 4.0)]
    path = tmp_path / "g.csv"
    path.write_text("from,to,amount\n" + "".join(f"{u},{v},{w}\n" for u, v, w in rows), encoding="utf-8")
    g = eg.read(path, weight="amount", directed=directed, self_loops="keep", progress=False)
    multi = nx.MultiDiGraph() if directed else nx.MultiGraph()
    multi.add_weighted_edges_from(rows)
    pairs = {}
    for u, v, w in rows:
        pair = (u, v) if directed else tuple(sorted((u, v)))
        pairs[pair] = pairs.get(pair, 0.0) + w
    settings = {"tol": 1e-12, "max_iter": 1000}
    for weight, name in [(True, "amount"), ("amount", "amount"), (False, None)]:
        ranks = g.pagerank(weight=weight, progress=False, **settings)
        # An undirected pair is an arc each way, so a loop is two arcs.
        arcs = nx.MultiDiGraph()
        for (u, v), w in pairs.items():
            of_pair = w if name else 1.0
            arcs.add_edge(u, v, weight=of_pair)
            if not directed:
                arcs.add_edge(v, u, weight=of_pair)
        assert by_node(ranks, "pagerank") == pytest.approx(nx.pagerank(arcs, **settings), abs=1e-9)
        found = g.communities(weight=weight, progress=False)
        degrees = g.degrees(weight=weight, progress=False)
        assert [t.meta["weight"] for t in (ranks, found, degrees)] == [name] * 3
        assert [t.meta["parameters"]["weight"] for t in (ranks, found, degrees)] == [weight] * 3
        if name:
            sums = {"in_weight": multi.in_degree, "out_weight": multi.out_degree} if directed else {"weight": multi.degree}
            for column, of in sums.items():
                assert by_node(degrees, column) == dict(of(weight="weight"))
            # The first rows are those of the largest sum, that of what comes in.
            assert pa.table(degrees.top(1))["node"].to_pylist() == ["d"]
            assert pa.table(degrees.top(1, by="degree"))["node"].to_pylist() == ["c"]
            assert pa.table(g.top(next(iter(sums)), 1))["node"].to_pylist() == ["d"]
        else:
            assert not [name for name in pa.table(degrees).column_names if name.endswith("weight")]
        # The footer and the plan name the column, the graph's own too.
        footer = repr(ranks.head(2)).splitlines()[-1]
        assert footer.endswith(" · weighted by amount") if name else "weight" not in footer
        headline = repr(g.explain("pagerank", weight=weight)).splitlines()[0]
        assert headline.endswith(" — weighted by amount" if name else " — weight pairs")
    column, of = ("out_weight", multi.out_degree) if directed else ("weight", multi.degree)
    with pytest.raises(ValueError, match=f"no column {column}: its columns are node, "):
        g.top(column, weight=False, progress=False)
    some = pa.table(g.degrees(["d", "zz"], progress=False))
    assert some[column].to_pylist() == [of("d", weight="weight"), None]


@pytest.mark.parametrize("directed", [True, False], ids=["directed", "undirected"])
def test_the_degrees_of_payments_are_the_group_by_of_duckdb(tmp_path, directed):
    """Who receives most, and how much: each column of `degrees` on a table of payments, with
    repeated ones and some to oneself, is what a group-by of DuckDB gives on the same file, and
    `top` ranks by each. The amounts are quarters, whose sums are exact in any order.

    It fails when a direction is taken for the other, when a pair counts once where it has several
    edges, and when a payment to oneself is not on both sides of an undirected graph."""
    duckdb = pytest.importorskip("duckdb")
    draw = random.Random(1178)
    path = tmp_path / "payments.csv"
    path.write_text("sender,receiver,amount\n" + "".join(
        f"a{draw.randrange(200)},a{int(200 * draw.random() ** 3)},{draw.randrange(1, 10**6) / 4}\n"
        for _ in range(5000)), encoding="utf-8")
    g = eg.read(path, weight="amount", directed=directed, self_loops="keep", progress=False)
    db = duckdb.connect()
    db.execute(f"create view p as select * from read_csv('{path}')")
    side = "select {0} as node, sum(amount) as weight, count(*) as edges, count(distinct {1}) as degree from {2} group by 1"
    # Both sides of each payment: one to oneself is there twice.
    db.execute("create view ends as select sender as node, receiver as other, amount from p"
               " union all select receiver, sender, amount from p")
    if directed:
        db.execute(f"create view received as {side.format('receiver', 'sender', 'p')}")
        db.execute(f"create view paid as {side.format('sender', 'receiver', 'p')}")
        columns = ["in_weight", "in_edges", "in_degree", "out_weight", "out_edges", "out_degree", "degree"]
        values = ("coalesce(r.weight, 0), coalesce(r.edges, 0), coalesce(r.degree, 0),"
                  " coalesce(s.weight, 0), coalesce(s.edges, 0), coalesce(s.degree, 0)")
        tables = "both_ways b left join received r using (node) left join paid s using (node)"
    else:
        columns = ["weight", "edges", "degree"]
        values, tables = "b.weight, b.edges", "both_ways b"
    # In the degree, a kept loop counts twice.
    db.execute("create view both_ways as select node, sum(amount) as weight, count(*) as edges,"
               " count(distinct other) + max((node = other)::int) as degree from ends group by 1")
    want = {row[0]: row[1:] for row in db.sql(f"select node, {values}, b.degree from {tables}").fetchall()}
    table = g.degrees(progress=False)
    assert table.columns == ["node", *columns]
    got = pa.table(table).to_pydict()
    assert {node: row for node, *row in zip(*got.values(), strict=True)} == {node: list(row) for node, row in want.items()}
    for i, column in enumerate(columns):
        highest = sorted((row[i] for row in want.values()), reverse=True)[:20]
        assert pa.table(g.top(column, 20, progress=False))[column].to_pylist() == highest
    assert pa.table(table.top(5)).to_pydict() == pa.table(table.top(5, by=columns[0])).to_pydict()


@pytest.mark.parametrize("name,multi", directed_graphs()[:3])
def test_the_plan_bounds_what_a_call_reserves(tmp_path, name, multi):
    path = write_edges(tmp_path / f"{name}.csv", list(multi.edges()), header="from,to")
    g = eg.read(path, self_loops="keep", progress=False)
    source = pa.table(g.nodes())["node"][0].as_py()
    # The projection of a directed graph is merged in a phase of its own, and planned.
    kcore = g.explain("kcore").to_dict()
    assert [p["name"] for p in kcore["phases"]] == ["merging", "kcore"]
    assert "merge both directions into memory" in repr(g.explain("kcore"))
    calls = [("pagerank", {}), ("pagerank", {"weight": False, "precision": "low"}), ("components", {}),
             ("kcore", {}), ("degrees", {}), ("bfs", {"source": source}),
             ("bfs", {"source": source, "direction": "in"}), ("bfs", {"source": source, "direction": "both"})]
    for operation, parameters in calls:
        plan = g.explain(operation, **parameters)
        result = getattr(g, operation)(**parameters, progress=False)
        assert result.meta["peak_memory_bytes"] <= plan.estimate["peak_memory_bytes"]["value"], operation
    # The graph's session keeps the projection it merged for later calls.
    kcore = g.explain("kcore").to_dict()
    assert [p["name"] for p in kcore["phases"]] == ["kcore"]
    assert "kept from an earlier call" in repr(g.explain("kcore"))
    # Strong components are bounded: a refusal names the smallest budget, and it runs.
    with pytest.raises(eg.InsufficientBudget) as e:
        g.components(strong=True, memory=64, progress=False)
    smallest = e.value.smallest_budget_bytes
    assert smallest is not None
    assert e.value.ways_forward[0].python.startswith("g.components(strong=True, memory=")
    g.components(strong=True, memory=smallest, progress=False)


def test_an_exception_of_the_progress_function_ends_the_events_with_a_stop(small, validate):
    _, path = small
    g = eg.read(path, progress=False)
    events = []

    def third(event):
        events.append(event)
        if len(events) == 3:
            raise RuntimeError("stop here")

    with pytest.raises(RuntimeError, match="stop here"):
        g.pagerank(progress=third)
    assert events[0]["event"] == "plan" and events[-1]["event"] == "stopped"
    assert events[-1]["stopped"]["reason"] == "exception"
    for event in events:
        validate(event, "urn:everygraph:schema:event:1")
    assert g.pagerank(progress=False).num_rows == g.num_nodes, "the graph still answers"


def test_a_long_call_prints_its_plan_block_first(small, monkeypatch, capsys):
    from everygraph import _progress

    _, path = small
    g = eg.read(path, progress=False)
    monkeypatch.setattr(_progress._native, "long", lambda _: True)
    g.kcore(memory="2GB")
    lines = capsys.readouterr().err.splitlines()
    assert lines[0] == f"the graph · {eg._native.size(g._native.bytes)} · {g.num_nodes:,} nodes · {g.num_edges:,} edges"
    assert [line[:12] for line in lines[2:6]] == ["  machine   ", "  budget    ", "  plan      ", "  needs     "]
    assert lines[3] == "  budget    2.0 GB memory (memory=)"
    assert lines[4] == "  plan      in memory — the graph fits the memory budget"
    # A plan asked for on its own is returned, and nothing is printed (ux-contract § 2.1).
    g.kcore(memory="2GB", dry_run=True)
    g.explain("kcore", memory="2GB")
    assert capsys.readouterr().err == ""


def test_the_plan_block_leaves_out_what_the_platform_does_not_report(small, validate):
    from everygraph import _native

    _, path = small
    doc = eg.read(path, progress=False).explain("kcore", memory="2GB").to_dict()
    # A platform that reports no memory figure and no free space: the keys are absent,
    # never 0 (ux-contract § 3.6).
    for key in ("memory_bytes", "memory_free_bytes"):
        doc["machine"].pop(key, None)
    doc["scratch"].pop("free_bytes", None)
    doc["output"].pop("free_bytes", None)
    doc["budget"]["above_free"] = False
    validate(doc, "urn:everygraph:schema:plan:1")
    lines = _native.plan_text(json.dumps(doc), True).splitlines()
    assert lines[2] == f"  machine   {doc['machine']['cores']} cores", lines[2]
    assert lines[3:5] == ["  budget    2.0 GB memory (memory=)", lines[4]] and lines[4].startswith("  plan ")
    # There the default budget is the smallest that fits, and its line says why (P-11).
    doc["budget"]["memory_from"] = "default"
    lines = _native.plan_text(json.dumps(doc), True).splitlines()
    assert lines[3:5] == ["  budget    2.0 GB memory (default)",
                          "            the smallest that fits: the system reports no memory figure"]


def test_a_stop_prints_the_stop_block(capsys, tmp_path, monkeypatch):
    from everygraph._progress import Progress

    phases = ["reading", "identifiers", "building", "checking"]
    p = Progress("ingest", phases, "0" * 16, True)
    p("begin", "reading", None, 0.0, 0)
    p("end", "reading", 3, 1.0, 0)
    p("begin", "identifiers", None, 1.0, 0)
    p.stopped("interrupt", "run the same call again", "nothing: there is no e.eg yet")
    block = capsys.readouterr().err.splitlines()[-7:]
    assert block == [
        "Stopped at your request, during identifiers.",
        "",
        "  kept      nothing",
        "  dropped   identifiers — that phase starts again from its beginning",
        "  written   nothing: there is no e.eg yet",
        "",
        "  continue:  run the same call again",
    ]
    # Stopped once `building` ended, before the graph took its name.
    monkeypatch.chdir(tmp_path)
    p = Progress("ingest", phases, "0" * 16, True)
    for phase in phases[:3]:
        p("begin", phase, None, 0.0, 0)
        p("end", phase, 1, 1.0, 0)
    real = tmp_path.resolve()  # the engine names canonical paths
    scratch, partial = str(real / ".everygraph-7c1e"), str(real / "e.eg.partial")
    p.left(phases[:3], scratch, 31_000_000_000, partial)
    p.stopped("interrupt", "run the same call again", "nothing: there is no e.eg yet")
    block = capsys.readouterr().err.splitlines()[-8:]
    assert block == [
        "Stopped at your request, during checking.",
        "",
        "  kept      reading, identifiers, building · 31.0 GB of scratch in .everygraph-7c1e",
        "  dropped   checking — that phase starts again from its beginning",
        "  written   nothing: there is no e.eg yet",
        "",
        "  continue:  run the same call again",
        "  discard:   delete the directory .everygraph-7c1e and e.eg.partial",
    ]


def test_edges_beyond_the_budget_are_read_from_the_page_cache(tmp_path):
    # Edges that do not fit beside the state in the budget stay in memory when the page
    # cache can keep them (ADR 0031, step 2): the plan says so, keeps its threads, and the
    # run reserves no more than it. A stream needs less memory than the page cache can
    # give, which a test cannot ask of this machine; the Rust planner tests cover it.
    n = 200_000
    path = write_edges(tmp_path / "path.csv", [(i, i + 1) for i in range(n - 1)])
    g = eg.read(path, out=tmp_path / "path.eg", progress=False)
    held = g.explain("pagerank", threads=4).to_dict()
    assert held["regime"]["name"] == "in_memory"
    budget = held["estimate"]["peak_memory_bytes"]["value"] + held["regime"]["working_bytes"] - 1
    plan = g.explain("pagerank", threads=4, memory=budget).to_dict()
    assert plan["regime"]["name"] == "in_memory" and plan["fits"], plan["regime"]
    assert plan["regime"]["reason"].startswith("the page cache "), plan["regime"]
    assert plan["budget"]["threads"] == held["budget"]["threads"]
    run = g.pagerank(threads=4, memory=budget, progress=False)
    assert run.meta["plan"]["regime"]["name"] == "in_memory"
    assert run.meta["peak_memory_bytes"] <= plan["estimate"]["peak_memory_bytes"]["value"] <= budget
    reference = eg.read(path, progress=False).pagerank(progress=False)
    assert pa.table(run).equals(pa.table(reference))


def test_a_forced_stream_reads_the_file_and_gives_the_same_bits(tmp_path):
    # The streamed path end to end (`Shared::stream`, the claim of a streamed plan, the
    # facts `read_mode` and `bytes_read`), which no budget reaches on a test machine: a
    # test forces it with the private `_force`, in no signature. The run gives the bits of
    # the run in memory.
    n = 200_000
    path = write_edges(tmp_path / "path.csv", [(i, i + 1) for i in range(n - 1)])
    reference = eg.read(path, out=tmp_path / "reference.eg", progress=False).pagerank(progress=False)
    g = eg.read(path, out=tmp_path / "path.eg", progress=False)
    plan = g.explain("pagerank", _force={"regime": "streamed", "threads": 2}).to_dict()
    assert (plan["regime"]["name"], plan["budget"]["threads"]) == ("streamed", 2), plan["regime"]
    run = g.pagerank(_force={"regime": "streamed", "read_mode": "buffered"}, progress=False)
    assert run.meta["plan"]["regime"]["name"] == "streamed"
    facts = run.meta["run"]
    assert facts["read_mode"] == "buffered" and facts["bytes_read"] >= plan["regime"]["working_bytes"], facts
    assert pa.table(run).equals(pa.table(reference))
    assert "_force" not in str(inspect.signature(g.pagerank)) and "_force" not in g.pagerank.__doc__
    with pytest.raises(ValueError, match='_force: regime="fast" is not a value it can take'):
        g.explain("pagerank", _force={"regime": "fast"})
    with pytest.raises(ValueError, match="_force: colour is not a choice"):
        g.explain("pagerank", _force={"colour": "red"})
    with pytest.raises(TypeError, match="_force must be a dict"):
        g.explain("pagerank", _force="streamed")


def test_an_error_during_a_run_closes_its_phase(small, validate):
    from everygraph._progress import Progress

    _, path = small
    with pytest.raises(eg.InsufficientBudget) as refused:
        eg.read(path, progress=False).kcore(memory=64, progress=False)
    events = []
    p = Progress("kcore", ["kcore"], "0" * 16, events.append)
    p("begin", "kcore", None, 0.0, 0)
    p.error(refused.value.to_dict())
    assert [(e["event"], e.get("state")) for e in events] == [("phase", "running"), ("phase", "stopped"), ("error", None)]
    for event in events:
        validate(event, "urn:everygraph:schema:event:1")


def test_calls_from_two_threads_share_the_session_in_turn(small):
    import threading

    _, path = small
    g = eg.read(path, progress=False)
    source = pa.table(g.nodes())["node"][0].as_py()
    want = pa.table(g.bfs(source, progress=False))
    got, failed = [], []

    def search():
        try:
            for _ in range(10):
                got.append(pa.table(g.bfs(source, progress=False)))
        except Exception as e:  # noqa: BLE001 - reported below
            failed.append(e)

    workers = [threading.Thread(target=search) for _ in range(4)]
    for w in workers:
        w.start()
    for w in workers:
        w.join(timeout=60)
    assert not failed and len(got) == 40 and all(t.equals(want) for t in got)


_ONE_LEDGER = """
import sys
import threading

import everygraph as eg

g1, g2 = eg.open(sys.argv[1]), eg.open(sys.argv[2])
case = sys.argv[3]
seen = []


def call(g, progress):
    try:
        return g.pagerank(threads=1, progress=progress)
    except eg.InsufficientBudget as e:
        return e


def same_plan(events, outcome):
    # One `plan` event, first: the plan the call ran on, or the plan that was refused.
    plans = [e["plan"] for e in events if e["event"] == "plan"]
    assert events[0]["event"] == "plan" and len(plans) == 1, events
    if isinstance(outcome, eg.InsufficientBudget):
        refusal = plans[0]["refusal"]
        assert not plans[0]["fits"], plans[0]
        assert refusal["budget_bytes"] == outcome.budget_bytes, (refusal, outcome.to_dict())
    else:
        assert plans[0] == outcome.meta["plan"], plans[0]


first, second = [], []
if case == "planned":
    # The second call is made while the first runs, its plan claimed: refused when it
    # plans.
    def progress(event):
        first.append(event)
        if event["event"] == "phase" and event["state"] == "running" and not seen:
            seen.append(call(g2, second.append))

    seen.insert(0, call(g1, progress))
else:
    # The first call's `plan` event comes after its claim. The second call is made on
    # another thread when that event arrives: it plans in what the first left, and is
    # refused before any work. Were the event sent before the claim, the second call
    # would take the memory and hold it, and the first would be refused on a plan its
    # event never showed.
    claimed, done = threading.Event(), threading.Event()

    def hold(event):
        second.append(event)
        if event["event"] == "phase" and event["state"] == "running":
            claimed.set()
            done.wait(60)

    def other():
        seen.append(call(g2, hold))
        claimed.set()

    worker = threading.Thread(target=other)

    def progress(event):
        first.append(event)
        if event["event"] == "plan":
            worker.start()
            claimed.wait(60)

    ran = call(g1, progress)
    done.set()
    worker.join(60)
    seen.insert(0, ran)
same_plan(first, seen[0])
same_plan(second, seen[1])
assert not isinstance(seen[0], eg.InsufficientBudget), seen[0]
assert isinstance(seen[1], eg.InsufficientBudget), seen
print(seen[1])
# What the first call claimed beyond its result is given back when it ends.
for g in (g1, g2):
    g.pagerank(threads=1, progress=False)
"""


@pytest.mark.parametrize("case", ["planned", "claimed"])
def test_graphs_and_calls_of_a_process_share_one_ledger(tmp_path, case):
    """Two graphs and two calls at once in one process reserve from the one ledger of the
    process (ADR 0031, "The guarantee of memory"). With a process budget that holds one call's
    plan and not two, the second call is refused before any work, whether it is made while the
    first runs (`planned`) or when the first's `plan` event arrives (`claimed`): a call
    claims its memory before it sends its plan, so the `plan` event of each call is the
    plan it ran on or was refused with (`docs/ux-contract.md` § 3.6, G-16). The refusal
    says what the others hold."""
    import os
    import subprocess

    n = 200_000
    edges = [(i, (i * 7919 + 1) % n) for i in range(n)] + [(i, i + 1) for i in range(n - 1)]
    paths = []
    for name in ("one", "two"):
        g = eg.read(write_edges(tmp_path / f"{name}.csv", edges), out=tmp_path / f"{name}.eg", progress=False)
        paths.append(str(g.file))
    plan = eg.open(paths[0]).pagerank(threads=1, dry_run=True, progress=False)
    peak = plan.estimate["peak_memory_bytes"]["value"]
    # The process holds its own part of the reserve once; each call needs the rest.
    process = 16 << 20
    call = peak - process
    assert call > 4 << 20, "the graph's state, not the reserve, must make the plan"
    env = {**os.environ, "EVERYGRAPH_MEMORY": str(process + call * 3 // 2)}
    done = subprocess.run(
        [sys.executable, "-c", _ONE_LEDGER, *paths, case], env=env, capture_output=True, encoding="utf-8"
    )
    assert done.returncode == 0, done.stderr
    words = r"Other\s+graphs\s+and\s+calls\s+of\s+this\s+process\s+hold\s+(\S+)\s+(\S+)\s+of\s+its\s+budget"
    held = re.search(words, done.stdout)
    assert held, done.stdout
    # What the first call holds: its graph and its claim, shown rounded.
    from everygraph import _graph

    assert _graph._parse_size(held[1] + held[2]) >= call * 0.9, (held[0], call)


def test_a_process_budget_below_the_process_s_own_memory_is_refused(tmp_path):
    """The process holds 16 MiB of its own beside every call (P-21): a smaller process
    budget is refused before any work, with the smallest that works."""
    import os
    import subprocess

    script = (
        "import sys, everygraph as eg\n"
        "try:\n"
        "    eg.read(sys.argv[1], progress=False)\n"
        "except eg.InsufficientBudget as e:\n"
        "    print(e.smallest_budget_bytes); print(e)\n"
    )
    path = write_edges(tmp_path / "e.csv", [(0, 1), (1, 2)])
    env = {**os.environ, "EVERYGRAPH_MEMORY": "8MB"}
    done = subprocess.run([sys.executable, "-c", script, str(path)], env=env, capture_output=True, encoding="utf-8")
    assert done.returncode == 0, done.stderr
    smallest, text = done.stdout.split("\n", 1)
    assert int(smallest) == 16 << 20, done.stdout
    assert "EVERYGRAPH_MEMORY=" in text, text


def test_a_call_in_a_process_above_its_budget_gives_no_memory_note(tmp_path):
    """The command line says under a result that the rest of the process's peak beyond its
    budget is pages of the graph file (`docs/ux-contract.md` § 6.3). A call in Python
    does not: the interpreter's memory is outside its ledger, so the words would be false
    of it. Here the interpreter alone holds more than a budget of 24 MB."""
    import os
    import subprocess

    path = write_edges(tmp_path / "e.csv", [(i, (i * 7 + 1) % 1000) for i in range(1000)])
    g = eg.read(path, out=tmp_path / "e.eg", progress=False)
    script = (
        "import sys, everygraph as eg\n"
        "print('memory_note' in eg.open(sys.argv[1]).components(threads=1).meta)\n"
    )
    env = {**os.environ, "EVERYGRAPH_MEMORY": "24MB"}
    done = subprocess.run([sys.executable, "-c", script, str(g.file)], env=env, capture_output=True, encoding="utf-8")
    assert done.returncode == 0, done.stderr
    assert done.stdout == "False\n", done.stdout
    assert "peaked" not in done.stderr, done.stderr


def test_the_result_event_compares_the_peak_with_what_the_plan_counted_for_it(tmp_path, small):
    """P-9: in the `result` event of a call, the estimate and the actual of the peak
    count the same memory, the run's own budget, as `meta["run"]` records them. The
    plan's peak also counts the open graph and the memory outside the ledger."""
    _, path = small
    g = eg.read(path, out=tmp_path / "g.eg", progress=False)
    source = pa.table(g.nodes())["node"][0].as_py()
    calls = {"pagerank": g.pagerank, "components": g.components, "kcore": g.kcore,
             "bfs": lambda **keywords: g.bfs(source, **keywords)}
    for name, call in calls.items():
        events = []
        table = call(progress=events.append)
        plan, result, run = events[0]["plan"], events[-1], table.meta["run"]
        error = result["estimate_error"]["peak_memory_bytes"]
        assert error["absolute"] == run["estimate_bytes"] - run["peak_memory_bytes"] >= 0, name
        assert error == run["estimate_error"], name
        assert error["absolute"] < plan["estimate"]["peak_memory_bytes"]["value"] - result["peak_memory_bytes"], name
        # The same call again is served from the file where its result is kept: the
        # figures are then of the lookup, not of the run that made the result.
        events = []
        again = call(progress=events.append)
        if not again.meta["cached"]:
            continue
        plan, served = events[0]["plan"], events[-1]["estimate_error"]["peak_memory_bytes"]
        assert again.meta["run"] == run, name
        whole = plan["estimate"]["peak_memory_bytes"]["value"] - events[-1]["peak_memory_bytes"]
        assert 0 <= served["absolute"] < whole, name


def test_a_call_that_keeps_nothing_leaves_the_file_as_it_is(tmp_path):
    """`keep=False` neither reads nor writes a kept result; `recompute=True` computes the one
    that the file has again."""
    path = write_edges(tmp_path / "k.csv", [(0, 1), (1, 2), (2, 0), (2, 3)], header=None)
    g = eg.read(path, out=tmp_path / "k.eg", progress=False)
    kept = [op for op in _operations.LISTING.values() if op["kept"][0]]
    assert len(kept) >= 4
    for op in kept:
        call = getattr(g, op["name"])
        computed = []
        for _ in ("without the result", "with it"):
            before = g.file.read_bytes()
            table = call(keep=False, progress=False)
            assert table.meta["cached"] is False
            assert repr(table).endswith("not kept in k.eg, as asked")
            assert g.file.read_bytes() == before
            computed.append(pa.table(table).to_pydict())
            assert call(progress=False).meta["cached"] is (g.file.read_bytes() == before)
        assert computed[0] == computed[1]
        assert call(progress=False).meta["cached"] is True
        before = g.file.read_bytes()
        again = call(recompute=True, progress=False)
        assert again.meta["cached"] is False and "not kept" not in repr(again)
        assert g.file.read_bytes() != before
        assert pa.table(again).to_pydict() == computed[0]
    with pytest.raises(ValueError, match="not both"):
        g.kcore(keep=False, recompute=True)
    with pytest.raises(TypeError):
        g.bfs(0, keep=False)
