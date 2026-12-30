# SPDX-License-Identifier: Apache-2.0 OR MIT
"""A budget that a refusal names completes what was refused (`docs/ux-contract.md` P-14, P-22): each
operation of the registry, the opening of a graph and a read, from a budget that holds nothing."""

from __future__ import annotations

import functools
import gzip
import os
import random
import re
import struct
import subprocess
import sys

import pyarrow as pa
import pyarrow.parquet as pq
import pytest
from conftest import ROOT
from test_operations import listing

import everygraph as eg
from everygraph._operations import keeps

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
    (root / "e.csv").write_text(text, encoding="utf-8")
    (root / "e.csv.gz").write_bytes(gzip.compress(text.encode(), 1))
    pq.write_table(pa.table(dict(zip(("from", "to", "w"), zip(*rows, strict=True), strict=True))), root / "e.parquet")
    return root


@pytest.fixture(scope="module", params=[False, True], ids=["undirected", "directed"])
def graph(request, files):
    """A graph of those rows, with their weights."""
    out = files / f"{'directed' if request.param else 'undirected'}.eg"
    eg.read(files / "e.csv", out=out, weight="w", directed=request.param, progress=False)
    return out


@pytest.fixture(scope="module")
def names(tmp_path_factory):
    """A graph of 400,000 nodes that have names."""
    root = tmp_path_factory.mktemp("names")
    rows = "".join(f"name{v * 7919},name{(v + 1) * 7919}\n" for v in range(400_000))
    (root / "names.csv").write_text(rows, encoding="utf-8")
    eg.read(root / "names.csv", out=root / "names.eg", progress=False)
    return root / "names.eg"


def refused(call, memory):
    """The refusal of `call(memory)`, or `None` when it completes."""
    try:
        call(memory)
    except eg.InsufficientBudget as e:
        return e
    return None


def named(error) -> int:
    """The least budget that `error`, a refusal, names."""
    ways = [way.needs_bytes for way in error.ways_forward if way.needs_bytes is not None]
    return error.smallest_budget_bytes or min(ways)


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
        least = named(error)
        assert budget < least and tries < 8, f"{what}: {error}"
        if error.smallest_budget_bytes is not None:
            below = refused(call, least - 1)
            assert below is not None and below.smallest_budget_bytes == least, f"{what}: {below}"
        budget = least
    return tries


def calls(directed: bool):
    """Each call of each operation with a graph of `directed` edges: the operation and its keywords. A set of
    nodes and the rows of a result are given where they can be."""
    for op in listing():
        flags = [{}, *({flag: True} for flag, _ in op["flags"])]
        needed = {p["name"]: 0 for p in op["params"] if p["type"] == "node" and p["required"]}
        for flag in flags:
            yield op, needed | flag
        for p in op["params"]:
            if p["type"] == "nodes":
                yield op, needed | {p["name"]: list(range(0, NODES, 3))}
            if p["column"]:
                yield op, needed | {p["name"]: "w"}


def test_every_operation_completes_at_the_budget_that_its_refusal_names(graph):
    """Of its plan, and for one that counts what it needs, of what it counts: `communities` counts twice in
    each of its three iterations, and who takes the smallest budget each time is refused for each count."""
    g = eg.open(graph)
    cannot = set()
    for op, keywords in calls(g.directed):
        name = op["name"]
        what = f"{name} {sorted(keywords)}"
        # A result that the file kept would be read, and not computed.
        apart = {"keep": False} if keeps(op) else {}
        method = functools.partial(getattr(g, name), **keywords, **apart, threads=2, progress=False)
        plan = method(memory="1GB", dry_run=True)
        if plan.refusal is not None:
            assert plan.refusal["error"] == "Unsupported", what
            cannot.add(what)
            continue
        most = 7 if name == "communities" else 3
        assert 1 <= followed(lambda memory: method(memory=memory), what) <= most, what  # noqa: B023 - in this turn
    undefined = {"components ['strong']", "triangles ['use_direction']"}
    assert cannot == (set() if g.directed else undefined), cannot


_BESIDE_A_CALL = """
import sys

import everygraph as eg

path, smallest = sys.argv[1], int(sys.argv[2])
g, h = eg.open(path), eg.open(path, memory=smallest)


def beside(event):
    if event["event"] == "plan":
        print(h.pagerank(memory="1GB", keep=False, progress=False).num_rows)


try:
    g.pagerank(threads=1, keep=False, progress=beside)
except eg.InsufficientBudget as e:
    print(e.smallest_budget_bytes)
"""


def test_a_graph_in_its_smallest_budget_runs_in_the_budget_of_the_call(files, tmp_path):
    """The events that a call counts are of the call: its graph has what its opening takes, and another
    call has all that the process has. It kills a run that holds them in the budget of the graph, which no
    `memory=` of the call makes larger, and one that holds them in what the process had before the call."""
    path = tmp_path / "events.eg"
    nodes = eg.read(files / "e.csv", out=path, progress=False).num_nodes
    with pytest.raises(eg.InsufficientBudget) as refusal:
        eg.open(path, memory=1)
    smallest = str(refusal.value.smallest_budget_bytes)

    def printed(process):
        done = subprocess.run([sys.executable, "-c", _BESIDE_A_CALL, str(path), smallest],
                              env={**os.environ, "EVERYGRAPH_MEMORY": process}, capture_output=True, encoding="utf-8")
        assert done.returncode == 0, done.stderr
        return done.stdout.split()

    # Room to open both graphs, and none for a call.
    both, needed = printed("20MB")
    assert (both, printed(needed)) == (str(nodes), [str(nodes)])


def test_a_graph_opens_at_the_budget_that_its_refusal_names(graph):
    """Its opening is refused once, for all of its pieces together."""
    assert followed(lambda memory: eg.open(graph, memory=memory), "open") == 1


def test_a_graph_of_names_opens_at_the_budget_that_its_refusal_names(names):
    """The names of 400,000 nodes take more than the statistics that are read before them. It kills a
    refusal that leaves them out."""
    assert followed(lambda memory: eg.open(names, memory=memory), "open") == 1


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


@pytest.mark.parametrize("ending", ["csv", "json", "arrow", "parquet"])
def test_a_table_is_written_in_the_budget_that_its_refusal_names(names, tmp_path, ending):
    """A table is written in the budget that its graph was opened with: that is refused for the opening,
    and then once for all that the file is written from. It kills a refusal for one buffer after the
    other."""
    write = lambda memory: eg.open(names, memory=memory).nodes().write(tmp_path / f"t.{ending}", overwrite=True)
    assert followed(write, ending) == 2
    assert (tmp_path / f"t.{ending}").stat().st_size > 0


def test_a_read_of_many_row_groups_is_refused_for_its_opening_once(tmp_path):
    """60,000 row groups of one row: their footer takes 14 MB, and with the walk over their pages 46 MB.
    One refusal names that, and the plan is refused once more at the most. It kills a refusal for each
    list that the opening makes."""
    ids = pa.array(range(60_000))
    pq.write_table(pa.table({"from": ids, "to": ids}), tmp_path / "e.parquet", row_group_size=1)
    asked = {"out": tmp_path / "e.eg", "threads": 2, "progress": False}
    read = lambda memory: eg.read(tmp_path / "e.parquet", **asked, memory=memory)
    assert followed(read, "row groups") <= 2


def test_a_read_opens_its_graph_in_a_process_that_has_the_least_of_the_read(files):
    """The budget of the build is all that this process has, and the lists of a Parquet file are held in it:
    both are given back before the graph is opened. It kills a reader that is kept until the read ends."""
    path = files / "e.parquet"
    script = "import sys, everygraph as eg; print(eg.read(sys.argv[1], threads=1, progress=False).num_edges)"
    budget = 1
    while error := refused(lambda memory: eg.read(path, threads=1, progress=False, memory=memory), budget):
        assert budget < named(error), error
        budget = named(error)
    done = subprocess.run([sys.executable, "-c", script, str(path)],
                          env={**os.environ, "EVERYGRAPH_MEMORY": str(budget)}, capture_output=True, encoding="utf-8")
    assert done.returncode == 0, done.stderr
    assert int(done.stdout) == eg.read(path, progress=False).num_edges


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
    done = subprocess.run([sys.executable, "-c", script, str(graph)], env=env, capture_output=True, encoding="utf-8")
    assert done.returncode == 0, done.stderr
    assert re.fullmatch(r"\d{8} True\n1000000\n", done.stdout), done.stdout


_REFUSED_WITH_NODES = """
import gc
import sys
import weakref

import everygraph as eg

gc.disable()
g, other = eg.open(sys.argv[1]), eg.open(sys.argv[1])
kept, let_go = [], []


# A lambda that goes with its last reference: a CPython without the GIL frees a function in a
# collection only.
class Call:
    def __init__(self, run):
        self.run = run

    def __call__(self):
        return self.run()


def refused(call):
    let_go.append(weakref.ref(call))
    try:
        print(call().num_rows)
    except eg.InsufficientBudget as e:
        kept.append(e)
        let_go.append(weakref.ref(e))
        return e.to_dict()


for name, given in (("degrees", {"nodes": [0] * 1_000_000}),
                    ("pagerank", {"personalize": range(0, 20_000, 3), "keep": False})):
    budget, tries = 1, 0
    call = Call(lambda: getattr(g, name)(**given, memory=budget, threads=2, progress=False))
    while (error := refused(call)) is not None:
        tries += 1
        assert error == refused(call), error
        if error["cause"].get("named") != "nodes":
            planned = g.explain(name, **given, memory=budget, threads=2).refusal
            assert (planned["cause"], planned["ways_forward"]) == (error["cause"], error["ways_forward"]), planned
        budget = min(way["needs_bytes"] for way in error["ways_forward"] if "needs_bytes" in way)
    assert 1 < tries < 4, tries
refused(Call(lambda: g.nodes().write(sys.argv[1] + ".csv")))
kept.clear()
del call
print([e() for e in let_go].count(None) == len(let_go))
"""


def test_a_refused_call_gives_its_nodes_back(graph):
    """The nodes of a call that is refused go with it, whoever keeps the exception: the same call has the
    same refusal again, and completes at the budget that it names. A plan of the call alone says the
    same, and holds nothing. The exception, and what the frames of the call hold, go when the caller
    lets it go. No collection runs. It kills a list of nodes that the package holds, one that a plan
    alone counts as held, and a cycle through the exception or the one of the extension."""
    done = subprocess.run([sys.executable, "-c", _REFUSED_WITH_NODES, str(graph)],
                          env={**os.environ, "EVERYGRAPH_MEMORY": "20MB"}, capture_output=True, encoding="utf-8")
    assert done.returncode == 0, done.stderr
    assert done.stdout.split() == ["1000000", str(eg.open(graph).num_nodes), "True"], done.stdout


def test_a_plan_with_nodes_is_returned_whatever_its_budget(graph):
    """Of each operation that takes a set of nodes, in a budget that does not hold the set either: the plan
    says that it does not fit, for budgets that its run completes at. With more it is the plan that runs. A
    node that is not in the graph is told in both."""
    g = eg.open(graph)
    nodes = list(range(0, NODES, 3))
    for op in listing():
        for param in (p["name"] for p in op["params"] if p["type"] == "nodes"):
            apart = {"keep": False} if keeps(op) else {}
            method = functools.partial(getattr(g, op["name"]), threads=2, progress=False, **apart)
            planned = method(**{param: nodes}, memory=1, dry_run=True)
            explained = g.explain(op["name"], **{param: nodes}, memory=1, threads=2, **apart)
            assert planned.refusal == explained.refusal and planned.refusal["error"] == "InsufficientBudget"
            assert "nodes given" in str(planned.to_dict())
            for way in planned.refusal["ways_forward"]:
                assert "needs_bytes" not in way or method(**{param: nodes}, memory=way["needs_bytes"]).num_rows
            run = method(**{param: nodes}, memory="1GB")
            planned = method(**{param: nodes}, memory="1GB", dry_run=True).to_dict()
            # What is free on the machine changes from call to call.
            assert {**planned, "machine": 0, "scratch": 0} == {**run.meta["plan"], "machine": 0, "scratch": 0}
            for asked in ({}, {"dry_run": True}):
                call = functools.partial(method, **{param: [0, "none", 0]}, memory="1GB", **asked)
                if param == op["rows"]:
                    assert asked or call().meta["unknown"] == 1
                    continue
                with pytest.raises(eg.UnknownNode, match="none is not in"):
                    call()


_BESIDE = """
import sys

import everygraph as eg

graph, path, out = sys.argv[1:]
later = "run it again when another call has ended, or with fewer graphs open"
g, h = eg.open(graph), eg.open(graph)


def read(memory=None):
    return eg.read(path, out=f"{out}/{memory}.eg", memory=memory, threads=1, progress=False).num_edges


def communities(memory=None):
    return h.communities(memory=memory, threads=1, progress=False).num_rows


def beside(event):
    # The call has its memory from here to its end.
    if event["event"] != "plan":
        return
    for call in read, communities:
        budget, told = None, []
        while True:
            try:
                print(call(budget), *told)
                break
            except eg.InsufficientBudget as e:
                wait, *ways = e.ways_forward
                assert wait.command == wait.python == later, e
                assert "Other graphs and calls of this process hold" in " ".join(str(e).split()), e
                told.append(e.to_dict().get("when", "before"))
                assert len(told) < 8 and e.budget_bytes < min(way.needs_bytes for way in ways), e
                budget = min(way.needs_bytes for way in ways)


g.communities(threads=1, progress=beside)
# Its own budget is enough, once the other call has ended.
print(read())
"""


def test_a_call_that_other_calls_leave_too_little_is_offered_a_way_that_helps(graph, files, tmp_path):
    """Refused for what the calculation of the process holds, a read while it opens its input, and an
    operation at its count too: the budget that each refusal names works beside that, and the one it had
    works after. It kills a refusal for what the call needs alone, and one that does not say what the others
    hold."""
    plan = eg.open(graph).communities(threads=1, dry_run=True, progress=False)
    peak = plan.estimate["peak_memory_bytes"]["value"]
    env = {**os.environ, "EVERYGRAPH_MEMORY": str(peak + 20_000)}
    done = subprocess.run([sys.executable, "-c", _BESIDE, str(graph), str(files / "e.csv"), str(tmp_path)],
                          env=env, capture_output=True, encoding="utf-8")
    assert done.returncode == 0, done.stderr
    g = eg.open(graph)
    beside, counted, after = done.stdout.splitlines()
    assert (beside.split()[0], after) == (str(g.num_edges), str(g.num_edges)), done.stdout
    assert counted.startswith(f"{g.num_nodes} before checkpoint"), done.stdout


_AT_ONCE = """
import sys
import threading

import everygraph as eg

path, out, count, memory = sys.argv[1:]
start, refused, made = threading.Barrier(int(count)), [], []
later = "run it again when another call has ended, or with fewer graphs open"


def call(name):
    if path.endswith(".eg"):
        return eg.open(path, memory=memory).num_edges
    return eg.read(path, out=f"{out}/{name}.eg", memory=memory, threads=1, progress=False).num_edges


def one(name):
    start.wait()
    try:
        made.append(call(name))
    except eg.InsufficientBudget as e:
        refused.append((name, e))


threads = [threading.Thread(target=one, args=(name,)) for name in range(int(count))]
for thread in threads:
    thread.start()
for thread in threads:
    thread.join()
for name, e in refused:
    said = " ".join(str(e).split())
    assert "are left for it. Other graphs and calls of this process hold" in said, said
    assert e.ways_forward[0].python == later, said
    made.append(call(name))
print(len(made), len(set(made)))
"""


def test_calls_at_once_complete_or_say_what_the_others_hold(files, names, tmp_path):
    """Four reads in a process that does not hold two of them, and eight openings of a graph of names in
    one that holds a few: each completes, in what the others leave, or is refused for that before any
    work, and completes once they have ended."""
    with pytest.raises(eg.InsufficientBudget) as refusal:
        eg.open(names, memory=1)
    least = refusal.value.smallest_budget_bytes
    for path, count, memory, process in [(files / "e.csv", 4, "90MB", "150MB"),
                                         (names, 8, str(least), str(2 * least))]:
        done = subprocess.run([sys.executable, "-c", _AT_ONCE, str(path), str(tmp_path), str(count), memory],
                              env={**os.environ, "EVERYGRAPH_MEMORY": process}, capture_output=True, encoding="utf-8")
        assert done.returncode == 0, done.stderr
        assert done.stdout.split() == [str(count), "1"], done.stdout


_DEFAULT = """
import os
import sys

import everygraph as eg

graph, path = sys.argv[1:]
g = eg.open(graph)
del os.environ["EVERYGRAPH_MEMORY"]
calls = {
    "open": lambda: [eg.open(graph) for _ in range(100)],
    "read": lambda: eg.read(path, progress=False),
    "pagerank": lambda: g.pagerank(keep=False, progress=False),
}
for name, call in calls.items():
    try:
        call()
        print(name, "completed")
    except eg.InsufficientBudget as e:
        beside = e.to_dict()["cause"].get("elsewhere")
        print(name, beside["process_budget_bytes"] if beside else e.budget_bytes)
eg.open(graph, memory="1GB")
print(calls["read"]().num_edges)
"""


def test_only_a_budget_that_is_given_raises_that_of_the_process(files, graph):
    """The default of a call may be more than the process has, as when its variable is gone: the call has
    what the process has. A budget that is given raises it for all."""
    with pytest.raises(eg.InsufficientBudget) as refusal:
        eg.open(graph, memory=1)
    process = str(refusal.value.smallest_budget_bytes)
    done = subprocess.run([sys.executable, "-c", _DEFAULT, str(graph), str(files / "e.csv")],
                          env={**os.environ, "EVERYGRAPH_MEMORY": process}, capture_output=True, encoding="utf-8")
    assert done.returncode == 0, done.stderr
    told = [f"{name} {process}" for name in ("open", "read", "pagerank")]
    assert done.stdout.splitlines() == [*told, str(eg.open(graph).num_edges)], done.stdout


def replace_section(path, name, data):
    """Writes what `data` returns of the bytes there as the section `name` of a graph file, in its
    place and with every hash over it (`docs/spec/eg-container.md`)."""
    sys.path.insert(0, str(ROOT / "tools"))
    from eg_container import blake3, checks, entries, header, values, xxh3

    with open(path, "r+b") as f:
        blocks = []
        for at in (0, 1):
            f.seek(4096 * at)
            blocks.append(header(f.read(128), at))
        _, at, _, toc_offset, toc_len, _ = max(block for block in blocks if block)
        f.seek(toc_offset)
        toc = bytearray(f.read(toc_len))
        found = entries(toc, toc_offset)
        i = [entry[0] for entry in found].index(name)
        offset, length = found[i][3:5]
        f.seek(offset)
        data = data(f.read(length))
        first = values(data)
        start, _, end, padded = checks(offset, len(data))
        assert padded == checks(offset, length)[3], "the section takes other pages"
        f.seek(offset)
        f.write(data.ljust(start - offset, b"\0") + first + values(first) + bytes(padded - end))
        entry = 32 + 80 * i
        struct.pack_into("<Q", toc, entry + 16, len(data))
        toc[entry + 24:entry + 56] = blake3(data)
        struct.pack_into("<Q", toc, entry + 72, xxh3(values(first)))
        f.seek(toc_offset)
        f.write(toc)
        f.seek(4096 * at)
        block = bytearray(f.read(128))
        block[64:96] = blake3(bytes(toc))
        block[96:128] = blake3(bytes(block[:96]))
        f.seek(4096 * at)
        f.write(block)


def test_a_run_that_needs_more_than_its_plan_counted_blames_the_statistics(tmp_path):
    """A star with the statistics of a path of as many nodes and edges: the plan counts lists of 2, and
    the hub's has every other node. It kills a refusal that does not get the bytes that the plan counted."""
    records = []
    for name, line in [("path", "{0} {1}\n"), ("star", "0 {1}\n")]:
        text = tmp_path / f"{name}.txt"
        text.write_text("".join(line.format(v - 1, v) for v in range(1, 300_001)), encoding="utf-8")
        eg.read(text, out=tmp_path / f"{name}.eg", directed=False, progress=False)
    # The words 16..48 bind a record to the lists that it was counted from.
    replace_section(tmp_path / "path.eg", "adjacency.out.stats", lambda path: records.append(path) or path)
    replace_section(tmp_path / "star.eg", "adjacency.out.stats",
                    lambda star: records[0][:16] + star[16:48] + records[0][48:])
    g = eg.open(tmp_path / "star.eg")
    counted = refused(lambda memory: g.pagerank(memory=memory, keep=False, progress=False), 1)
    beyond = refused(lambda memory: g.pagerank(memory=memory, keep=False, progress=False),
                     counted.smallest_budget_bytes)
    size = eg._native.size
    said = f"pagerank() needs at least {size(beyond.needs_bytes)}, more than its plan counted " \
           f"({size(counted.smallest_budget_bytes)}): the graph's statistics do not match its data;"
    assert " ".join(str(beyond).split()).startswith(said), beyond
    assert (beyond.when, beyond.smallest_budget_bytes) == ("checkpoint", None)
    assert beyond.ways_forward[1].command == f"everygraph verify {tmp_path / 'star.eg'} --deep"
