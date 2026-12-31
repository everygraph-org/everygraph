# SPDX-License-Identifier: Apache-2.0 OR MIT
"""The `Graph` methods made from the registry: one per operation, with the registry's
parameters and defaults, no code per operation, and a toy operation that becomes a
method with no code of its own."""

from __future__ import annotations

import ast
import functools
import inspect
import json
import pathlib
import re

import networkx as nx
import pyarrow as pa
import pytest
from conftest import write_edges

import everygraph as eg
from everygraph import _graph, _native, _operations

PACKAGE = pathlib.Path(eg.__file__).resolve().parent
CRATE = pathlib.Path(__file__).resolve().parents[1]
REPO = CRATE.parents[1]
RUN = [name for name, _, _ in _operations.RUN]


def listing(queries=False):
    """The operations on the whole graph, or the questions about nodes."""
    return [op for op in json.loads(_native.operations()) if op["query"] == queries]


def required(g, op):
    """Values for the parameters a call of `op` must give: the first node, and the number 1."""
    first = pa.table(g.nodes())["node"][0].as_py()
    return {p["name"]: first if p["type"] in ("node", "nodes") else 1 for p in op["params"] if p["required"]}


def test_every_operation_of_the_registry_is_a_method_with_its_parameters_and_defaults():
    names = [op["name"] for op in [*listing(), *listing(queries=True)]]
    assert {"communities", "khop"} <= set(names) and len(names) == len(set(names))
    for op in [*listing(), *listing(queries=True)]:
        sig = inspect.signature(getattr(eg.Graph, op["name"]))
        params = [p for p in sig.parameters.values() if p.name != "self"]
        nodes = ("node", "nodes")
        want = [p["name"] for p in op["params"] if p["required"] and p["type"] in nodes]
        want += [p["name"] for p in op["params"] if p["required"] and p["type"] not in nodes]
        want += [p["name"] for p in op["params"] if not p["required"]]
        want += [f for f, _ in op["flags"]]
        kept = [name for name, _, _ in _operations.KEEP] if _operations.keeps(op) else []
        assert [p.name for p in params] == [*want, *([] if op["query"] else [*RUN, *kept])], op["name"]
        for p in op["params"]:
            got = sig.parameters[p["name"]]
            if p["required"]:
                kind = got.POSITIONAL_OR_KEYWORD if p["type"] in nodes else got.KEYWORD_ONLY
                assert got.default is inspect.Parameter.empty and got.kind is kind
            else:
                expected = True if _operations.is_weight(p) else p["default"]
                kind = got.POSITIONAL_OR_KEYWORD if p["name"] == op["rows"] else got.KEYWORD_ONLY
                assert got.default == expected and got.kind is kind, (op["name"], p["name"])
            assert p["doc"] in getattr(eg.Graph, op["name"]).__doc__
        for flag, _ in op["flags"]:
            assert sig.parameters[flag].default is False
        assert getattr(eg.Graph, op["name"]).__doc__.startswith(op["doc"][:1].upper() + op["doc"][1:])


def test_every_operation_runs_with_its_columns_facts_and_run(tmp_path):
    for directed in (False, True):
        # With a weight and a pair that repeats, a result has all the columns that the listing names.
        path = write_edges(tmp_path / f"g{directed}.csv",
                           [(u, f"{v},2") for u, v in [*nx.barbell_graph(5, 2).edges(), (20, 21), (20, 21)]],
                           header="from,to,amount" if directed else "a,b,amount")
        g = eg.read(path, weight="amount", progress=False)
        # The module's allocator counts, so the read and every run say how much heap the
        # process held beyond its ledger (docs/ux-contract.md P-21).
        untracked = g._info["untracked_peak_bytes"]
        assert isinstance(untracked, int) and untracked >= 0
        for op in listing():
            t = getattr(g, op["name"])(**required(g, op), progress=False)
            columns = op["directed_columns"] if directed else op["columns"]
            assert t.columns == ["node", *(c for c, _ in columns)], op["name"]
            assert t.num_rows == g.num_nodes
            assert t.meta["operation"] == op["name"]
            assert t.meta["run"]["threads"] >= 1, op["name"]
            untracked = t.meta["run"]["untracked_peak_bytes"]
            assert isinstance(untracked, int) and untracked >= 0, op["name"]
            facts = [f for f, _ in op["facts"]]
            assert not facts or facts[0] in t.meta, op["name"]
            plan = g.explain(op["name"], **required(g, op))
            assert plan.to_dict()["operation"] == op["name"]


def test_explain_after_a_run_shows_what_the_run_measured(tmp_path, validate):
    # The plan of a result the file keeps carries the facts of the run that made it
    # (docs/ux-contract.md P-20), read from the file by a graph opened again.
    grid = nx.convert_node_labels_to_integers(nx.grid_2d_graph(30, 30))
    path = write_edges(tmp_path / "grid.csv", list(grid.edges()))
    g = eg.read(path, out=tmp_path / "grid.eg", progress=False)
    for name in ("pagerank", "components"):
        before = g.explain(name)
        assert before.measured is None and before.to_dict()["measured"] is None
        assert "measured" not in str(before) and "elapsed" not in str(before)
        run = getattr(g, name)(progress=False).meta["run"]
        assert run["passes"] >= 1 and 0 <= run["fixed_ns"] <= run["wall_ns"], run
        after = eg.open(tmp_path / "grid.eg").explain(name)
        validate(after.to_dict(), "urn:everygraph:schema:plan:1")
        m = after.measured
        assert m["passes"] == run["passes"]
        # In memory nothing is read by a stream: no bytes, no read rate, no compute per byte.
        assert (m["bytes_read"], m["read_bytes_per_second"], m["compute_seconds_per_gb"]) == (
            run.get("bytes_read"), run.get("read_bytes_per_second"), run.get("compute_seconds_per_gb"))
        assert m["fixed_seconds"] == run["fixed_ns"] / 1e9 and m["elapsed_seconds"] == run["wall_ns"] / 1e9
        assert m["changes"] == []
        lines = str(after).splitlines()
        assert f"  measured {m['passes']} pass" in lines[-2] and lines[-1].startswith("  elapsed  "), lines


def test_a_call_s_time_starts_once_it_holds_the_graph(tmp_path):
    # A call that waits for another call on the same graph does not count the wait, and
    # the user's progress function on the plan event is not its fixed cost (P-20). The
    # first call holds the graph from before `held` until after it returns. The second
    # call starts while it does, and its own plan event takes `progress` ns.
    import threading
    import time

    grid = nx.convert_node_labels_to_integers(nx.grid_2d_graph(30, 30))
    g = eg.read(write_edges(tmp_path / "grid.csv", list(grid.edges())), progress=False)
    marks, runs = {}, {}

    def second_call():
        def on(event):
            if event["event"] == "plan":
                t = time.perf_counter_ns()
                time.sleep(0.2)
                marks["progress"] = time.perf_counter_ns() - t

        runs["second"] = g.components(progress=on).meta["run"]
        marks["returned"] = time.perf_counter_ns()

    second = threading.Thread(target=second_call)

    def first(event):
        if event["event"] == "plan" and "held" not in marks:
            second.start()
            time.sleep(0.2)
            marks["held"] = time.perf_counter_ns()

    g.pagerank(progress=first)
    second.join(60)
    run = runs["second"]
    # Not a margin: the second call's span lies after `held`, before it returned, and
    # leaves out its progress function. Counted from its own start it would not fit.
    assert run["fixed_ns"] <= run["wall_ns"] <= marks["returned"] - marks["held"] - marks["progress"], (run, marks)


def test_communities_runs_leiden_from_its_entry(tmp_path):
    cliques = nx.disjoint_union(nx.complete_graph(6), nx.complete_graph(5))
    cliques.add_edge(0, 6)
    path = write_edges(tmp_path / "c.csv", list(cliques.edges()))
    g = eg.read(path, progress=False)
    t = g.communities(progress=False)
    got = dict(zip(pa.table(t)["node"].to_pylist(), pa.table(t)["community"].to_pylist(), strict=True))
    assert pa.table(t).schema.field("community").type == pa.uint32()
    assert len({got[v] for v in range(6)}) == 1 and len({got[v] for v in range(6, 11)}) == 1
    assert got[0] != got[6]
    assert t.meta["iterations"] >= 1 and t.meta["parameters"]["resolution"] == 1.0
    # Its parameters are checked as the entry declares them.
    with pytest.raises(ValueError, match="quality takes 'low' or 'normal' or 'high', not 'best'"):
        g.communities(quality="best")
    with pytest.raises(ValueError, match="resolution=9000: a number, between 0 and 8191"):
        g.communities(resolution=9000)


def test_a_value_outside_its_type_or_range_is_refused_before_any_work(small):
    _, path = small
    g = eg.read(path, progress=False)
    for op in [*listing(), *listing(queries=True)]:
        method = functools.partial(getattr(g, op["name"]), **required(g, op), **({} if op["query"] else {"progress": False}))
        for p in op["params"]:
            if p["type"] in ("count", "int", "real"):
                low, high = p["range"] or (0, None)
                outside = [v for v in (low - 1 if low not in (None, float("-inf")) else None,
                                       high + 1 if high is not None and high < 2**62 else None) if v is not None]
                for value in outside:
                    with pytest.raises(ValueError, match=re.escape(f"{p['name']}=")):
                        method(**{p["name"]: value})
                with pytest.raises(ValueError):
                    method(**{p["name"]: "1"})
            if p["type"] == "choice" and not _operations.is_weight(p):
                with pytest.raises(ValueError, match=f"{p['name']} takes"):
                    method(**{p["name"]: "none of these"})
            if p["type"] == "node":
                with pytest.raises(eg.UnknownNode):
                    method(**{p["name"]: 10**12})
        with pytest.raises(TypeError):
            method(no_such_parameter=1)


class _Recorder:
    """A native graph whose `run` records its call and runs `kcore` instead."""

    def __init__(self, native):
        self.native = native
        self.calls = []

    def __getattr__(self, name):
        return getattr(self.native, name)

    def run(self, name, params, run, on_event, typed=None):
        self.calls.append((name, params))
        return self.native.run("kcore", {}, run, on_event, typed)


TOY = {
    "name": "toy",
    "doc": "a toy that scores each node",
    "domain": "nodes",
    "query": False,
    "params": [
        {"name": "rounds", "type": "count", "choices": [], "column": False, "required": False, "default": 3,
         "doc": "rounds to run", "range": (1, 2**63 - 1), "range_text": "at least 1"},
        {"name": "start", "type": "node", "choices": [], "column": False, "required": True, "default": None,
         "doc": "where it starts", "range": None, "range_text": None},
        {"name": "mode", "type": "choice", "choices": ["slow", "quick"], "column": False, "required": False, "default": "slow",
         "doc": "how it runs", "range": None, "range_text": None},
        {"name": "scale", "type": "real", "choices": [], "column": False, "required": False, "default": 0.5,
         "doc": "how much", "range": (0.0, 1.0), "range_text": "between 0 and 1"},
    ],
    "rows": None,
    "flags": [("other", {"name": "toy", "doc": "the other toy", "domain": "nodes", "params": [], "rows": None,
                         "flags": [],
                         "columns": [("other", "the node's other score")],
                         "directed_columns": [("other", "the node's other score")], "facts": [],
                         "kept": [False, False], "words": []})],
    "columns": [("score", "the node's score")],
    "directed_columns": [("score", "the node's score")], "kept": [False, False], "words": [],
    "facts": [("rounds", "the rounds run")],
}


def test_a_toy_operation_of_the_registry_becomes_a_method_with_no_code(small):
    _, path = small

    class Toyed(eg.Graph):
        __slots__ = ()

    _operations.attach(Toyed, [TOY])
    sig = inspect.signature(Toyed.toy)
    assert [p.name for p in sig.parameters.values()] == ["self", "start", "rounds", "mode", "scale", "other", *RUN]
    assert sig.parameters["rounds"].default == 3 and sig.parameters["mode"].default == "slow"
    assert Toyed.toy.__doc__.startswith("A toy that scores each node.")
    assert "rounds: rounds to run; at least 1" in Toyed.toy.__doc__
    assert "score: the node's score" in Toyed.toy.__doc__
    assert "other: the other toy" in Toyed.toy.__doc__
    assert ("With `other=True`:\n    Columns: `node`, `other`.\n        other: the node's other score\n"
            "    `meta` has none of the facts above.") in Toyed.toy.__doc__

    g = eg.read(path, progress=False)
    native = _Recorder(g._native)
    toyed = Toyed(native, memory=None, threads=None, temp_dir=None)
    first = pa.table(g.nodes())["node"][2].as_py()
    t = toyed.toy(first, rounds=7, other=True, progress=False)
    assert native.calls == [("toy", {"rounds": 7, "start": first, "mode": "slow", "scale": 0.5, "other": True})]
    assert t.meta["parameters"] == {"rounds": 7, "start": first, "mode": "slow", "scale": 0.5, "other": True}
    with pytest.raises(ValueError, match="scale=2: a number, between 0 and 1"):
        toyed.toy(first, scale=2)
    with pytest.raises(ValueError, match="mode takes 'slow' or 'quick'"):
        toyed.toy(first, mode="fast")
    with pytest.raises(TypeError):
        toyed.toy()
    assert len(native.calls) == 1, "a refused value reaches no native call"


# What the native module and `Graph` have besides the operations: a method named after
# an operation, however its source is written, adds a name here.
NATIVE = {"NativeError", "Graph", "Table", "open", "operations", "process_budget", "read", "inspect",
          "machine_memory", "default_threads", "job_id",
          # The text of the renderer the command line shares.
          "plan_text", "needs_text", "long", "phase_line", "running", "redrawn", "stop_text", "error_text", "disk_read", "made_text", "counted", "size", "format_of_file",
          "weighted_by",
          "duration", "parse_size", "message", "unkept",
          "budget_above_machine", "budget_on_machine", "nearest", "are_missing", "are_node_types", "is_separator", "is_time_format"}
NATIVE_GRAPH = {"num_nodes", "num_edges", "directed", "file", "pages", "bytes", "nodes", "node_types", "query", "run", "reading"}
GRAPH = {"num_nodes", "num_edges", "directed", "file", "nodes", "top", "explain"}


def test_the_native_module_and_graph_have_no_method_per_operation():
    public = lambda names: {n for n in names if not n.startswith("_")}  # noqa: E731
    assert public(dir(_native)) - {"__version__"} == NATIVE
    assert public(dir(_native.Graph)) == NATIVE_GRAPH
    assert public(vars(eg.Graph)) == GRAPH
    assert public(vars(_operations.Operations)) == {op["name"] for op in [*listing(), *listing(queries=True)]}


def _names(tree):
    """The identifiers and the strings of `tree` that are code, not docstrings."""
    docs = {id(n.body[0].value) for n in ast.walk(tree)
            if isinstance(n, (ast.Module, ast.ClassDef, ast.FunctionDef)) and n.body
            and isinstance(n.body[0], ast.Expr) and isinstance(n.body[0].value, ast.Constant)}
    for n in ast.walk(tree):
        if isinstance(n, ast.Constant) and isinstance(n.value, str) and id(n) not in docs:
            yield n, n.value
        elif isinstance(n, ast.Name):
            yield n, n.id
        elif isinstance(n, ast.Attribute):
            yield n, n.attr
        elif isinstance(n, (ast.FunctionDef, ast.ClassDef)):
            yield n, n.name
        elif isinstance(n, ast.arg):
            yield n, n.arg


def test_the_crate_has_no_code_per_operation():
    names = {op["name"] for op in [*listing(), *listing(queries=True)]}
    word = re.compile(r"\b(" + "|".join(sorted(names)) + r")\b")
    found = []
    for path in sorted((CRATE / "src").rglob("*.rs")):
        for i, line in enumerate(path.read_text(encoding="utf-8").splitlines(), 1):
            found += [(path.name, i, m) for m in word.findall(line.split("//")[0])]
    for path in sorted([*PACKAGE.rglob("*.py"), *PACKAGE.rglob("*.pyi")]):
        if path.name == "_operations.pyi":
            continue
        tree = ast.parse(path.read_text(encoding="utf-8"))
        found += [(path.name, n.lineno, s) for n, s in _names(tree)
                  if any(w in names for w in re.split(r"\W+", s))]
    assert found == []


def test_the_measures_of_top_are_those_of_the_docs(tmp_path):
    """`g.top` takes the columns that the registry gives it, which are those that
    `docs/api-sketch.md` lists, and each ranks the nodes by its values."""
    sketch = (REPO / "docs" / "api-sketch.md").read_text(encoding="utf-8")
    literal = re.search(r"^Measure\s*= (Literal\[.*?\])", sketch, re.M | re.S).group(1)
    measures = ast.literal_eval(re.sub(r"#.*", "", literal).removeprefix("Literal"))
    assert set(_graph._MEASURES) == set(measures)
    path = tmp_path / "w.csv"
    path.write_text("from,to,w\n0,1,2\n1,2,3\n0,1,1\n2,0,5\n2,3,4\n3,4,9\n", encoding="utf-8")
    # Pairs that repeat and a weight: the graph of one kind or the other has each column.
    directed, undirected = (eg.read(path, weight="w", directed=d, progress=False) for d in (True, False))
    for by in measures:
        g = undirected if by in ("weight", "edges") else directed
        ranked = pa.table(g.top(by, 5, progress=False)).to_pydict()
        whole = pa.table(getattr(g, _graph._MEASURES[by])(progress=False)).to_pydict()
        values = dict(zip(whole["node"], whole[by], strict=True))
        assert ranked[by] == sorted(values.values(), reverse=True)
        assert [values[n] for n in ranked["node"]] == ranked[by]


def test_every_phase_line_fits_80_columns(tmp_path, monkeypatch, capsys):
    from everygraph import _progress

    monkeypatch.setattr(_progress._native, "long", lambda _: True)
    for directed in (False, True):
        path = write_edges(tmp_path / f"w{directed}.csv", list(nx.barbell_graph(5, 2).edges()),
                           header="from,to" if directed else "a,b")
        g = eg.read(path, out=tmp_path / f"w{directed}.eg", progress=False)
        for op in listing():
            for _ in range(2):  # computed, then kept where the file keeps it
                getattr(g, op["name"])(**required(g, op))
    lines = capsys.readouterr().err.splitlines()
    assert any("█" in line for line in lines)
    assert [line for line in lines if len(line) > 80] == []


def test_a_column_name_in_a_way_forward_does_not_control_the_terminal(tmp_path):
    """The name of a column comes from the graph file: the way forward writes it as a string
    of Python, with no control character, and that string is the name."""
    name = "my \x1b[31mcol\x07\\'s"
    (tmp_path / "odd.csv").write_text(f"from,to,{name}\na,b,1\nb,c,2\n", encoding="utf-8")
    g = eg.read(tmp_path / "odd.csv", weight=name, progress=False)
    with pytest.raises(eg.Unsupported) as e:
        g.pagerank(weight="zzz")
    assert not [c for c in str(e.value) if c != "\n" and not c.isprintable()]
    assert r"it has my \u{1b}[31mcol\u{7}\'s." in " ".join(str(e.value).split())
    call = e.value.ways_forward[0].python
    assert ast.literal_eval(call.removeprefix("g.pagerank(weight=").removesuffix(")")) == name


def test_a_weight_column_that_cannot_be_used_is_refused_in_these_words(tmp_path):
    for value, holds in (("-3", "negative"), ("NaN", "NaN"), ("inf", "infinite")):
        path = tmp_path / f"{holds}.csv"
        path.write_text(f"from,to,amount\na,b,1\nb,c,{value}\n", encoding="utf-8")
        g = eg.read(path, weight="amount", progress=False)
        with pytest.raises(eg.InvalidInput) as e:
            g.pagerank()
        assert " ".join(str(e.value).split()) == (
            f"Cannot use amount as a weight: it has {holds} values. Ways forward: "
            "g.pagerank(weight=False) each pair weighs 1 Nothing was changed.")
    path = tmp_path / "good.csv"
    path.write_text("from,to,amount\na,b,1\n", encoding="utf-8")
    with pytest.raises(eg.Unsupported) as e:
        eg.read(path, weight="amount", progress=False).pagerank(weight="amunt")
    assert " ".join(str(e.value).split()) == (
        "pagerank() cannot be done on this graph. The graph has no column amunt that can be "
        'a weight; it has amount. Ways forward: g.pagerank(weight="amount") Nothing was changed.')


def test_weight_is_a_bool_or_a_column_name(tmp_path):
    path = write_edges(tmp_path / "m.csv", [(0, 1), (0, 1), (1, 2)])
    g = eg.read(path, progress=False)
    for value in (1, 0, None, 1.0):
        with pytest.raises(TypeError, match="weight must be"):
            g.pagerank(weight=value)


def test_numpy_scalars_are_numbers(tmp_path):
    np = pytest.importorskip("numpy")
    g = eg.read(write_edges(tmp_path / "p.csv", list(nx.path_graph(5).edges())), progress=False)
    base = pa.table(g.pagerank(damping=0.5, max_iter=50, progress=False))
    for damping, max_iter in ((np.float32(0.5), np.int64(50)), (np.float64(0.5), np.uint8(50))):
        assert pa.table(g.pagerank(damping=damping, max_iter=max_iter, progress=False)).equals(base)
    with pytest.raises(ValueError):
        g.pagerank(max_iter=np.bool_(True))


def test_what_help_shows_cites_no_design_document():
    """A user reads the docstrings with `help()`: they say what a name does, and never
    send the reader to a section of a design document of this repository."""
    said = [(eg.__name__, eg.__doc__)]
    for name in eg.__all__:
        obj = getattr(eg, name)
        said.append((name, obj.__doc__))
        if inspect.isclass(obj):
            said += [(f"{name}.{member}", getattr(obj, member).__doc__)
                     for member in dir(obj) if not member.startswith("_")]
    cited = [name for name, doc in said if doc and re.search(r"§|docs/|\b[A-Z]-\d+\b", doc)]
    assert not cited, cited
