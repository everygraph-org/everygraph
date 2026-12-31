# SPDX-License-Identifier: Apache-2.0 OR MIT
"""The command line and Python on the same graph file, budget and threads: for every
operation of the registry, the same plan and the same result, bit for bit. The command
is the one `EVERYGRAPH_CLI` names, which `tools/check_python_package.sh` builds.

The plans are compared net of what only the command holds: it opens the graph for the
one call, so its plan has a stage `opening`, its `graph indexes` also count the
dictionary's resident part, and the rows it prints once the run is done are a stage
`result`, none of which a Python call holds (`docs/api-sketch.md` § 5.3). The reserve
beside the ledger follows those, so it is left out too."""

from __future__ import annotations

import bz2
import collections
import csv
import gzip
import itertools
import json
import lzma
import os
import pathlib
import random
import re
import shlex
import shutil
import subprocess
import tempfile
import uuid

import networkx as nx
import pyarrow as pa
import pyarrow.ipc
import pytest

import everygraph as eg

CLI = os.environ.get("EVERYGRAPH_CLI")
pytestmark = pytest.mark.skipif(not CLI, reason="EVERYGRAPH_CLI names no built command")

BUDGET, THREADS = "1GB", 2
# A triangle with a tail, a separate path and a node with a loop: more than one
# component; with its pairs repeated, a weight of `edges` differs from `pairs`.
EDGES = "a b\nb c\nc a\nc i\nd e\ne f\nh h\n"
REPEATED = EDGES + "b a\na b\nf e\n"
# The same rows with a value each, the weight column of the graph.
WEIGHTED = "from,to,w\n" + "".join(f"{row.replace(' ', ',')},{i % 5 + 0.5}\n" for i, row in
                                   enumerate(REPEATED.splitlines()))
ONLY_THE_COMMAND = {"graph indexes", "memory outside the ledger"}
# The opening of the file for the one call, and the rows printed after the run.
STAGES_OF_THE_COMMAND = {"opening", "result"}


def command(cwd: pathlib.Path, *args: str) -> subprocess.CompletedProcess[bytes]:
    env = {k: v for k, v in os.environ.items() if not k.startswith("EVERYGRAPH_")}
    return subprocess.run([CLI, *args], cwd=cwd, env=env, capture_output=True, check=False)


def net(plan: dict) -> dict:
    """The plan without what only the command holds, the paths, which name each
    surface's copy, and the free memory and disk, which change from one moment to the
    next."""

    def strip(value):
        if isinstance(value, dict):
            varies = ("path", "free_bytes", "memory_free_bytes")
            return {k: None if k in varies else strip(v) for k, v in value.items()}
        if isinstance(value, list):
            return [strip(v) for v in value]
        return value

    plan = strip(plan)
    # The peak and each stage's figure are what the holders of a stage add up to: the
    # holders are compared one by one, those that only the command holds left out, and
    # the stages by name, without those that only the command has.
    plan["estimate"].pop("peak_memory_bytes")
    plan["stages"] = [s["name"] for s in plan["stages"] if s["name"] not in STAGES_OF_THE_COMMAND]
    plan["holders"] = [h for h in plan["holders"]
                       if h["stage"] not in STAGES_OF_THE_COMMAND and h["name"] not in ONLY_THE_COMMAND]
    # A refusal for memory counts what only the command holds in what it needs and in
    # the budgets it offers: its class and its step are compared.
    if plan["refusal"] and plan["refusal"]["error"] == "InsufficientBudget":
        plan["refusal"] = {k: plan["refusal"][k] for k in ("error", "step")}
    return plan


def of_the_whole_graph(usage: dict) -> list[dict]:
    """The operations that `run` takes; the others are questions about nodes."""
    return [op for op in usage["operations"] if not op["query"]]


def calls(usage: dict):
    """Each call of each operation, and for one that takes a weight each way to give it: its
    name, the words of the command after the graph, and the keywords of the Python method."""
    for op in of_the_whole_graph(usage):
        flags = [(None, None)] + [(flag, form["option"]) for flag, form in op["flags"]]
        for flag, option in flags:
            words, keywords = [], {}
            for p in op["params"]:
                if "argument" in p:
                    words.append("a")
                    keywords[p["name"]] = "a"
            if flag is not None:
                words.append(option)
                keywords[flag] = True
            yield op["name"], words, keywords
            if any(p["column"] for p in op["params"]):
                yield op["name"], [*words, "--no-weight"], keywords | {"weight": False}
                yield op["name"], [*words, "--weight", "w"], keywords | {"weight": "w"}


def big(directed: bool) -> str:
    """20,000 nodes and 200,000 random pairs, the node `a` among them: large enough that
    the planner takes 2 threads, and that a small budget leaves the edges out of memory."""
    rng = random.Random(7)
    name = lambda i: "a" if i == 0 else f"n{i}"
    return "".join(f"{name(rng.randrange(20_000))} {name(rng.randrange(20_000))}\n"
                   for _ in range(200_000))


# What the run facts of `meta` hold that changes from one run to the next, or with
# what only the command holds.
MEASURED = {"reserved_bytes", "estimate_bytes", "peak_memory_bytes", "untracked_peak_bytes",
            "estimate_error", "fixed_ns", "wall_ns", "cpu_ns", "process_peak_bytes",
            "process_peak_kind", "system", "kernel_start"}
# What `meta` holds on both surfaces: each also has keys of its own (§ 5.3, § 2.6).
SHARED = {"operation", "parameters", "deterministic", "weight", "direction", "cached", "run"}


def net_meta(meta: dict) -> dict:
    """The `meta` of a result net of what is measured: the keys both surfaces hold,
    the facts of the kernel among them, and the run facts that describe the plan."""
    assert SHARED <= meta.keys(), meta.keys()
    facts = meta.keys() - SHARED - {"plan", "plan_text", "graph", "view", "engine", "seed",
                                    "precision", "took_seconds", "peak_memory_bytes",
                                    "truncated", "version"}
    meta = {k: meta[k] for k in SHARED | facts}
    meta["run"] = {k: v for k, v in meta["run"].items() if k not in MEASURED}
    return meta


def plans_of_both(tmp_path: pathlib.Path, edges: str, directed: bool,
                  budget: str) -> tuple[eg.Graph, list, list]:
    """The graph of `edges`, open; every call of every operation, whose plan is the same on both
    surfaces, as (name, words, keywords, plan); and how a call runs, for each surface."""
    weighted = edges is WEIGHTED
    given = "g.csv" if weighted else "g.txt"
    (tmp_path / given).write_text(edges, encoding="utf-8")
    built = command(tmp_path, "ingest", given, "--directed" if directed else "--undirected",
                    *(["--weight", "w"] if weighted else []))
    assert built.returncode == 0, built.stderr.decode()
    # Each surface computes in its own copy: neither serves the other's kept result.
    shutil.copy(tmp_path / "g.eg", tmp_path / "py.eg")
    g = eg.open(tmp_path / "py.eg")
    usage = json.loads(command(tmp_path, "--json-usage").stdout)
    settings = ["--memory", budget, "--threads", str(THREADS)]
    run = {"memory": budget, "threads": THREADS, "progress": False}
    # A call the graph cannot take has a refused plan.
    planned = []
    for name, words, keywords in calls(usage):
        what = f"{name} {words}"
        explained = command(tmp_path, "explain", name, "g.eg", *words, *settings, "--json")
        by_command = json.loads(explained.stdout)
        refusal = by_command["refusal"]
        status = 0 if refusal is None else 4 if refusal["error"] == "InsufficientBudget" else 2
        assert explained.returncode == status, f"{what}: {explained.stderr.decode()}"
        by_python = getattr(g, name)(**keywords, **run, dry_run=True).to_dict()
        assert net(by_command) == net(by_python), what
        planned.append((name, words, keywords, by_command))
    return g, planned, [settings, run]


def both_surfaces(tmp_path: pathlib.Path, edges: str, directed: bool, budget: str) -> list[dict]:
    """Every call of every operation on both surfaces: the same plan, and for each
    admitted call the same result, bit for bit, and the same `meta`. Returns the plans."""
    # Every plan first, while neither file keeps a result: a kept result changes the size
    # of the file the plan reads.
    g, planned, (settings, run) = plans_of_both(tmp_path, edges, directed, budget)
    admitted = [call for *call, plan in planned if plan["refusal"] is None]
    for i, (name, words, keywords) in enumerate(admitted):
        what, out = f"{name} {words}", f"{i}.arrow"
        ran = command(tmp_path, "run", name, "g.eg", *words, *settings, "--out", out, "--json")
        assert ran.returncode == 0, f"{what}: {ran.stderr.decode()}"
        with pa.ipc.open_file(tmp_path / out) as reader:
            by_command = reader.read_all()
        result = getattr(g, name)(**keywords, **run)
        by_python = result.to_arrow()
        assert by_command.column_names == by_python.column_names, what
        for column in by_command.column_names:
            assert by_command[column].combine_chunks().equals(by_python[column].combine_chunks()), \
                f"{what}: {column}"
        meta = json.loads(ran.stdout)["meta"]
        # The weight, the parameters, the regime and the threads the run took, among others.
        assert net_meta(meta) == net_meta(dict(result.meta)), what
    return [plan for *_, plan in planned]


@pytest.mark.parametrize("edges", [EDGES, REPEATED, WEIGHTED], ids=["pairs", "repeated", "weighted"])
@pytest.mark.parametrize("directed", [False, True], ids=["undirected", "directed"])
def test_every_operation_gives_the_same_plan_and_bits_on_both_surfaces(tmp_path, directed, edges):
    plans = both_surfaces(tmp_path, edges, directed, BUDGET)
    usage = json.loads(command(tmp_path, "--json-usage").stdout)
    admitted = [p for p in plans if p["refusal"] is None]
    assert len(admitted) >= len(of_the_whole_graph(usage)), admitted


# A question, as each surface takes it: the words of the command after the graph, and the call.
QUESTIONS = [
    ("neighbors", ["a"], lambda g: g.neighbors("a")),
    ("neighbors", ["a", "nobody", "c", "--direction", "both"], lambda g: g.neighbors(["a", "nobody", "c"], direction="both")),
    ("neighbors", ["--nodes-from", "nodes.txt", "--limit", "1"], lambda g: g.neighbors(["c", "a"], limit=1)),
    ("khop", ["a", "--k", "2"], lambda g: g.khop("a", k=2)),
    ("khop", ["a", "--k", "2", "--limit", "2"], lambda g: g.khop("a", k=2, limit=2)),
    ("has-edge", ["a", "b"], lambda g: g.has_edge("a", "b")),
    ("common-neighbors", ["a", "b"], lambda g: g.common_neighbors("a", "b")),
    ("edges-between", ["a", "b"], lambda g: g.edges_between("a", "b")),
    ("edges-between", ["a", "--nodes-from", "nodes.txt"], lambda g: g.edges_between("a", ["c", "a"])),
]


@pytest.mark.parametrize("edges", [EDGES, REPEATED, WEIGHTED], ids=["pairs", "repeated", "weighted"])
@pytest.mark.parametrize("directed", [False, True], ids=["undirected", "directed"])
@pytest.mark.filterwarnings("ignore::everygraph.TruncatedWarning")
def test_a_question_has_the_same_answer_on_both_surfaces(tmp_path, directed, edges):
    given = "g.csv" if edges is WEIGHTED else "g.txt"
    (tmp_path / given).write_text(edges, encoding="utf-8")
    (tmp_path / "nodes.txt").write_text("c\na\n", encoding="utf-8")
    built = command(tmp_path, "ingest", given, "--directed" if directed else "--undirected",
                    *(["--weight", "w"] if edges is WEIGHTED else []))
    assert built.returncode == 0, built.stderr.decode()
    g = eg.open(tmp_path / "g.eg")
    for i, (name, words, ask) in enumerate(QUESTIONS):
        ran = command(tmp_path, "query", name, "g.eg", *words, "--json")
        assert ran.returncode == 0, (name, ran.stderr.decode())
        document, by_python = json.loads(ran.stdout), ask(g)
        if isinstance(by_python, bool):
            assert document["rows"] == [[by_python]], (name, words)
            continue
        assert document["truncated"] == by_python.meta["truncated"], (name, words)
        assert document["meta"].get("unknown") == by_python.meta.get("unknown"), (name, words)
        for ending in ("csv", "arrow", "parquet"):
            out = tmp_path / f"{i}.{ending}"
            ran = command(tmp_path, "query", name, "g.eg", *words, "--out", out.name)
            assert ran.returncode == 0, (name, ran.stderr.decode())
            path = by_python.write(tmp_path / f"py.{ending}", overwrite=True)
            assert path.read_bytes() == out.read_bytes(), (name, words, ending)


@pytest.mark.parametrize("directed", [False, True], ids=["undirected", "directed"])
def test_a_table_writes_the_file_that_run_writes(tmp_path, directed):
    """`Table.write` of each call of each operation, in each format, on names that a format has
    to quote: byte for byte the file of `run --out`."""
    (tmp_path / "g.csv").write_text('from,to,w\n"a, b",a,1.5\na,c,2\nc,"a, b",0.25\nd,"\u00e9 ""q""",3\nh,h,1\n',
                                    encoding="utf-8")
    built = command(tmp_path, "ingest", "g.csv", "--weight", "w", "--directed" if directed else "--undirected")
    assert built.returncode == 0, built.stderr.decode()
    g = eg.open(tmp_path / "g.eg")
    written = 0
    for name, words, keywords in calls(json.loads(command(tmp_path, "--json-usage").stdout)):
        if command(tmp_path, "explain", name, "g.eg", *words).returncode != 0:
            continue
        table = getattr(g, name)(**keywords, progress=False)
        for ending in ("csv", "json", "arrow", "parquet"):
            ran = command(tmp_path, "run", name, "g.eg", *words, "--out", f"by-command.{ending}", "--overwrite")
            assert ran.returncode == 0, ran.stderr.decode()
            path = table.write(tmp_path / f"by-python.{ending}", overwrite=True)
            assert path.read_bytes() == (tmp_path / f"by-command.{ending}").read_bytes(), (name, words, ending)
            written += 1
    assert written >= 4 * 6


@pytest.mark.parametrize("directed", [False, True], ids=["undirected", "directed"])
def test_a_larger_graph_plans_the_same_threads_and_regime_on_both_surfaces(tmp_path, directed):
    """On 200,000 edges the plans take the 2 threads given, which the 8 nodes above do
    not: a surface that hands the planner other threads than its own is caught."""
    plans = both_surfaces(tmp_path, big(directed), directed, BUDGET)
    admitted = [p for p in plans if p["refusal"] is None]
    assert admitted and all(p["budget"]["threads"] == THREADS for p in admitted)


@pytest.mark.parametrize("directed", [False, True], ids=["undirected", "directed"])
def test_a_small_budget_plans_the_same_regime_on_both_surfaces(tmp_path, directed):
    """A budget that opens the graph, and is below what every call but `degrees` needs on either
    surface: the plans read the edges from the file's map, not in memory, on the 2 threads
    given, the same on both. Where the system has more memory free than the graph, a plan that
    fits is always in memory, so a plan out of memory is a refused one; between this budget and
    the least that fits, the command's own holders make the two surfaces differ."""
    plans = [plan for *_, plan in plans_of_both(tmp_path, big(directed), directed, "19.2MB")[1]]
    assert {p["operation"] for p in plans if p["refusal"] is None} <= {"degrees"}
    budget = [p for p in plans if p["refusal"] and p["refusal"]["error"] == "InsufficientBudget"]
    assert budget and all(p["regime"]["name"] != "in_memory" for p in budget), \
        [(p["operation"], p["regime"]["name"]) for p in plans]
    assert all(p["budget"]["threads"] == THREADS for p in budget)


def test_each_error_is_the_same_error_on_both_surfaces(tmp_path):
    """A column the input lacks, a node the graph lacks, an operation the graph cannot
    run, a weight column that it does not have and one whose values cannot weigh a pair: the
    same class, the same particular keys and the same ways forward on both surfaces, from
    the one catalogue (`docs/api-sketch.md` § 2.7; `InvalidInput`, exit status 3, for a
    column that the input lacks or that cannot weigh)."""
    (tmp_path / "w.csv").write_text("a,b,w\na,b,1\nb,c,-2\n", encoding="utf-8")
    built = command(tmp_path, "ingest", "w.csv", "--weight", "w")
    assert built.returncode == 0, built.stderr.decode()
    g = eg.open(tmp_path / "w.eg")
    cases = [
        (["ingest", "w.csv", "--weight", "x", "--out", "x.eg"], 3,
         lambda: eg.read(tmp_path / "w.csv", weight="x", out=tmp_path / "x.eg", progress=False), ["column"]),
        (["run", "bfs", "w.eg", "zz"], 6, lambda: g.bfs("zz", progress=False), ["node"]),
        (["run", "components", "w.eg", "--strong"], 2, lambda: g.components(strong=True, progress=False),
         ["operation", "reason"]),
        (["run", "pagerank", "w.eg", "--weight", "x"], 2, lambda: g.pagerank(weight="x", progress=False),
         ["operation", "reason"]),
        (["run", "pagerank", "w.eg"], 3, lambda: g.pagerank(progress=False), ["column", "cause"]),
        (["run", "communities", "w.eg", "--weight", "w"], 3, lambda: g.communities(weight="w", progress=False),
         ["column", "cause"]),
    ]
    for words, status, call, keys in cases:
        done = command(tmp_path, *words, "--json")
        assert done.returncode == status, (words, done.stderr.decode())
        by_command = json.loads(done.stdout)
        with pytest.raises(eg.EverygraphError) as raised:
            call()
        by_python = raised.value.to_dict()
        assert by_command["error"] == by_python["error"], words
        assert [by_command[k] for k in keys] == [by_python[k] for k in keys], words
        assert [w["command"] for w in by_command["ways_forward"]] == \
            [w["command"] for w in by_python["ways_forward"]], words


def test_each_error_about_a_file_has_its_path_on_both_surfaces(tmp_path, monkeypatch):
    """The file that is damaged, that lacks what was asked for, or that is in the way: `path`
    of the error document and of the exception, an `OSError` too. The
    kind of an error of the file is never that of a wrong option, a `ValueError`."""
    monkeypatch.chdir(tmp_path)
    write = lambda name, content: pathlib.Path(name).write_bytes(content)  # noqa: E731
    write("d.csv", b"from,to\na,b\nb,c\n")
    write("w.csv", b"from,to,w\na,b,1\nb,c,-2\n")
    write("cut.csv.gz", gzip.compress(b"from,to\na,b\n")[:-9])
    write("damaged.parquet", b"PAR1" + bytes(4) + b"PAR1")
    write("empty.csv", b"")
    write("rows.csv", b"from,to\na,b\nb\n")
    write("taken.csv", b"mine")
    for args in (["d.csv", "--undirected"], ["w.csv", "--weight", "w"]):
        assert command(tmp_path, "ingest", *args).returncode == 0
    write("cut.eg", pathlib.Path("d.eg").read_bytes()[:9000])
    g, w = eg.open("d.eg"), eg.open("w.eg")
    quiet = {"progress": False}
    cases = [
        (eg.CorruptFile, "cut.csv.gz", "ingest cut.csv.gz --out x.eg", lambda: eg.read("cut.csv.gz", **quiet)),
        (eg.CorruptFile, "damaged.parquet", "ingest damaged.parquet --out x.eg",
         lambda: eg.read("damaged.parquet", **quiet)),
        (eg.CorruptFile, "cut.eg", "info cut.eg", lambda: eg.open("cut.eg")),
        (eg.CorruptFile, "d.csv", "info d.csv", lambda: eg.open("d.csv")),
        (eg.InvalidInput, "empty.csv", "ingest empty.csv --out x.eg", lambda: eg.read("empty.csv", **quiet)),
        (eg.InvalidInput, "rows.csv", "ingest rows.csv --out x.eg", lambda: eg.read("rows.csv", **quiet)),
        (eg.InvalidInput, "d.csv", "ingest d.csv --weight x --out x.eg",
         lambda: eg.read("d.csv", weight="x", **quiet)),
        (eg.InvalidInput, "w.eg", "run pagerank w.eg", lambda: w.pagerank(**quiet)),
        (eg.Unsupported, "d.eg", "run components d.eg --strong", lambda: g.components(strong=True, **quiet)),
        (eg.Unsupported, "d.eg", "run pagerank d.eg --weight x", lambda: g.pagerank(weight="x", **quiet)),
        (eg.UnknownNode, "d.eg", "run bfs d.eg zz", lambda: g.bfs("zz", **quiet)),
        (eg.OutputExists, "taken.csv", "run degrees d.eg --out taken.csv",
         lambda: g.degrees(**quiet).write("taken.csv")),
        (FileNotFoundError, "missing.csv", "ingest missing.csv", lambda: eg.read("missing.csv", **quiet)),
        (FileNotFoundError, "missing.eg", "info missing.eg", lambda: eg.open("missing.eg")),
        (FileNotFoundError, "no/such.csv", "run degrees d.eg --out no/such.csv",
         lambda: g.degrees(**quiet).write("no/such.csv")),
    ]
    for kind, path, words, call in cases:
        document = json.loads(command(tmp_path, *words.split(), "--json").stdout)
        with pytest.raises(kind) as raised:
            call()
        error = raised.value
        assert document["path"] == path, words
        # Python has the path as `pathlib` writes it: with `\\` on Windows.
        assert (pathlib.Path(error.path), isinstance(error, ValueError)) == (pathlib.Path(path), False), words
        if isinstance(error, eg.EverygraphError):
            assert (document["error"], error.to_dict()["path"]) == (kind.__name__, path)
    # A graph in memory is no file, and options that no file can satisfy are a wrong argument.
    with pytest.raises(eg.UnknownNode) as raised:
        eg.read("d.csv", **quiet).bfs("zz", **quiet)
    assert not hasattr(raised.value, "path")
    with pytest.raises(ValueError, match="source and as the target"):
        eg.read("d.csv", source="to", target=2, **quiet)


# Tables as a user may have them: names of columns and nodes that are not UTF-8, wide, quoted
# or an instruction to a terminal, comments, positions, each option, and each way in which one
# is refused. What it holds, the arguments of `eg.read`, and whether it is read.
STRANGE = "\N{RIGHTWARDS ARROW}na\x1b[31mme"
TABLES = {
    "strange names": (f'{STRANGE},"wei,ght",{"w" * 100},to\n\x1b[2J,1,2,"a ""b"""\n007,3,4,c\n',
                      {"weight": "wei,ght", "source": 1, "target": "to"}, True),
    "latin-1": (b"from,to\ncaf\xe9,b\nna\xeff,\xe9\n", {}, True),
    "latin-1, compressed": (gzip.compress(b"from,to\ncaf\xe9,b\n"), {}, True),
    "positions": ("5 6 1.5 7\n6 7 9007199254740993 8\n", {"weight": 3, "time": 4}, True),
    "a name that is a number": ("4,a,b\n1,2,3\n", {"weight": 4}, True),
    "types of each row": ("source_type,source,target_type,target\nuser,1,film,1\nfilm,1,user,2\n", {}, True),
    "columns of types": ("k,a,l,b\nuser,1,film,1\nfilm,1,user,2\n",
                         {"source_type": "k", "target_type": 3, "source": 2, "target": "b"}, True),
    "no type": ("k,a,l,b\nuser,1,film:x,1\nfilm,1,,2\nuser,1,film,2\n",
                {"source_type": "k", "target_type": "l", "source": "a", "target": "b"}, False),
    "an end that may be none": ("user,score,item\n5,0.5,a\n6,0.7,b\n", {}, False),
    "a name that seldom has nodes": ("id,who,whom\n1,a,b\n2,b,c\n", {}, False),
    "too many types": ("k,a,l,b\n" + "".join(f"type{i},{i},film,1\n" for i in range(64)),
                       {"source_type": "k", "target_type": 3, "source": "a", "target": "b"}, False),
    "a unit": ("a,b,when\n1,2,1.5\n2,3,1.0000001\n", {"time": "when", "time_unit": "s"}, True),
    "comments": ("#ai,#ml\n% \x1b[2J" + "long " * 40 + "\na,b\n", {}, True),
    "no comments": ("#ai,#ml\na,b\n", {"comments": False}, True),
    "undirected graph": ("# Undirected graph: x\n# from to\n1 2\n", {}, True),
    "what is left out": ("from,to\n1,2\nx,3\n4,4\n1,2\n007,5\n",
                         {"ids": "int64", "skip_invalid": True, "duplicates": "collapse"}, True),
    "many columns": (",".join(f"c{i}" for i in range(30)) + "\n" + ",".join("1" * 30) + "\n", {}, True),
    "invalid rows": ("a,b,v\n1,2,3\n-1,2,3\n1,2,x\x1b[2J\n1,2\n", {"weight": "v", "ids": "uint64"}, False),
    "words for no value": ("from,to\nZA,NA\nBW,ZA\nNA,ZM\n", {}, True),
    "words for no value among names": ("from,to\nanna,bruno\ncarla,NA\n", {}, False),
    "a missing value": ("from,to\n1,999\n2,1\n", {"missing": "999", "skip_invalid": True}, True),
    "a missing value that is nowhere": ("from,to\n1,7\n2,1\n", {"missing": "999"}, True),
    "several missing values": ("from,to\n1,NA\n2,-\n3,1\n", {"missing": ["NA", "-", "na"], "skip_invalid": True}, True),
    "another word than the missing one": ("from,to\nZA,NA\nBW,ZA\n-,ZM\nZM,BW\n", {"missing": "-", "skip_invalid": True},
                                          True),
    "missing values and another problem": ("from,to,w\nanna,b,3\nNA,c,1\nd,e,x\n", {"missing": ["NA", "-"], "weight": "w"},
                                           False),
    "no row left": ("from,to\nanna,x\nbruno,x\n", {"missing": "x", "skip_invalid": True}, False),
    "a header alone": ("from,to\n", {}, True),
    "neighbours of many lengths": ("0 1 2 3\n" + "".join(f"{i} {i + 1}\n" for i in range(12)), {}, False),
    "neighbours": ("0 1 2 3\n1 2\n2 3\n", {}, False),
    "no table": ("".join(f"line {i}, of, a text\n" for i in range(30)), {"weight": 2}, False),
    "a fraction": ("a,b,when\n1,2,1764547200.123\n", {"time": "when"}, False),
    "a unit of dates": ("a,b,when\n1,2,2024-03-02\n", {"time": 3, "time_unit": "ms"}, False),
    "no such name": ("a,b\x1b[2J\n1,2\n", {"weight": "it's \"c\""}, False),
    "no header": ("1 2 3\n", {"weight": "w"}, False),
    "no such position": ("1 2 3\n", {"weight": 7}, False),
    "one column": ("a\nb\n", {}, False),
    "no column left": ("a,b\n1,2\n", {"weight": "a", "time": "b"}, False),
    "a weight that is the time": ("a,b,c\n1,2,3\n", {"weight": "c", "time": "c"}, False),
    "empty": ("", {}, False),
    "comments alone": ("#ai,#ml\n", {}, False),
    "a zip archive": (b"PK\x03\x04" + bytes(40), {}, False),
    "utf-16": ("1 2\n".encode("utf-16"), {}, False),
    "utf-16, compressed": (gzip.compress("1 2\n".encode("utf-16")), {}, False),
    "empty, compressed": (gzip.compress(b""), {}, False),
    "dimacs": ("c x\np sp 3 2\na 1 2 4\n", {}, False),
}


def table(name: str) -> tuple[pathlib.Path, dict, list[str]]:
    """The table `name` in a file of the working directory, with what is asked of it: the
    arguments of `eg.read`, and the words of the command."""
    content, asked, _ = TABLES[name]
    path = pathlib.Path("a table.csv" + ".gz" * name.endswith("compressed"))
    path.write_bytes(content if isinstance(content, bytes) else content.encode())
    words = (words.split() if isinstance(asked[k], list) else [words] for k, words in options(asked).items())
    return path, asked, ["ingest", str(path), *itertools.chain(*words)]


def same_words(command: str, python: str) -> None:
    """The words of the command are those of Python, in ASCII, but for the options, which each
    writes as its user does; and nothing of the table is an instruction to the terminal."""
    for symbol, plain in (("·", "|"), ("→", "->"), ("…", "..."), ("—", "-")):
        command, python = command.replace(symbol, plain), python.replace(symbol, plain)
    for option, keyword in (("--time-unit ms", 'time_unit="ms"'), ("--no-comments", "comments=False"),
                            ("--no-types", "types=False"),
                            ("--directed", "directed=True"), ("--undirected", "directed=False"),
                            ("--header yes", "header=True"), ("--header no", "header=False"),
                            ("--missing=- --missing NA --skip-invalid", 'missing=["-", "NA"], skip_invalid=True'),
                            ("--missing NA --skip-invalid", 'missing="NA", skip_invalid=True'),
                            ("--missing,", "missing=,"),
                            ("--source NAME --target NAME", 'source="NAME", target="NAME"')):
        command = command.replace(option, keyword)
    # A shell needs quotes around some names, such as `#ai`.
    command = re.sub(r"""--node-types (['"]?)([^\s'",]+),([^\s'",]+)\1""", r'node_types=("\2", "\3")', command)
    # `->` is wider than `→`: the lines break at other parts, and a break replaces a bar.
    ours, theirs = ([w for w in text.split() if w != "|"] for text in (command, python))
    assert ours == theirs
    assert not any(ord(c) < 32 and c != "\n" for c in command + python), (command, python)


FLAGS = {"types": "--no-types", "comments": "--no-comments", "skip_invalid": "--skip-invalid", "overwrite": "--overwrite"}


def options(asked: dict) -> dict[str, str]:
    """The arguments of `eg.read` as the options of the command, each by its keyword."""
    words = {k: ("no", "yes")[v] if k == "header" else ",".join(v) if k == "node_types" else v
             for k, v in asked.items()}
    # Several values are in one order, whatever the one that they are given in.
    return {k: FLAGS.get(k) or " ".join(f"--{k.replace('_', '-')}={one}" for one in (sorted(v) if type(v) is list else [v]))
            for k, v in words.items()}


def keywords(words: list[str]) -> dict[str, str]:
    """The options `words` of a command, `--ids string` or `--ids=string`, as `options` has them."""
    found: dict[str, str] = {}
    for word in words:
        if word.startswith("--"):
            key = word[2:].split("=")[0].replace("-", "_").removeprefix("no_")
            found[key] = f"{found[key]} {word}" if key in found else word
        else:
            found[key] += f"={word}"
    return found


def follow(way: eg.Way, path: str, asked: dict) -> tuple[str, dict] | None:
    """The read that `way` offers after that of `path` with the arguments `asked`: its file and
    its arguments, the same on both surfaces, with all that was asked but what the way changes.
    `None` for one that a user must write; a form that is not known fails."""
    command, python = way.command, way.python
    if command.startswith("--"):
        file, kept = eval(python, {"eg": type("", (), {"read": lambda file, **kw: (file, kw)})})  # noqa: S307
        # `--no-types in place of --source-type k and --target-type l`
        command, _, left = command.partition(" in place of ")
        left = keywords(shlex.split(left.replace(" and ", " ")))
        assert left.items() <= options(asked).items(), way
        changed = {k: v for k, v in options(asked).items() if k not in left} | keywords(shlex.split(command))
        assert options({"duplicates": "events"} | kept) == options({"duplicates": "events"}) | changed, way
        return file, kept
    if left := re.fullmatch(r"(?:or )?leave out (--.*?)(?:: (?:line \d+ is|those rows are) then .*)?", command):
        text = re.fullmatch(r"(?:or )?leave out (.*?)(?:: .*)?", python)[1]
        out = eval(f"dict({text.replace(' and ', ', ')})")  # noqa: S307
        assert options(out) == keywords(shlex.split(left[1].replace(" and ", " "))), way
        assert out.items() <= asked.items(), way
        return path, {k: v for k, v in asked.items() if k not in out}
    if command.endswith(" > NEW"):
        assert python == command
        subprocess.run(["sh", "-c", command], check=True)
        return "NEW", asked
    words = r"(or,? )?(correct|write|name|check|rename|shorten|compress|unzip|give|add|if each line is) .*"
    assert re.fullmatch(words, command) and re.fullmatch(words, python), way
    return None


@pytest.mark.parametrize("name", [name for name, (*_, read) in TABLES.items() if not read])
def test_a_table_is_refused_in_the_same_words_on_both_surfaces(tmp_path, monkeypatch, validate, name):
    """The same error document, whose ways forward have both forms, and the same words."""
    monkeypatch.chdir(tmp_path)
    path, asked, words = table(name)
    printed = command(tmp_path, *words, "--out", "g.eg")
    assert printed.returncode == 3, printed.stderr
    document = json.loads(command(tmp_path, *words, "--out", "g.eg", "--json").stdout)
    validate(document, "urn:everygraph:schema:error:1")
    assert document["path"] == str(path)
    with pytest.raises(eg.InvalidInput) as raised:
        eg.read(path, **asked, out="g.eg", progress=False)
    said = raised.value.to_dict()
    said.pop("machine_memory_bytes")
    assert said == document and document["ways_forward"]
    by_command = printed.stderr.decode()
    same_words(by_command[by_command.index("error: ") + 7:].split("Ways forward")[0],
               str(raised.value).split("Ways forward")[0])
    # Each way can be followed: it reads the table, or says what else is wrong with it.
    for way in raised.value.ways_forward:
        read = follow(way, str(path), asked | {"out": "g.eg"})
        try:
            read and eg.read(read[0], **read[1], progress=False)
        except eg.InvalidInput as other:
            assert str(other) != str(raised.value), way
        pathlib.Path("g.eg").unlink(missing_ok=True)


# Tables that a read refuses with ways to read them otherwise: what each holds, what is asked,
# the source and the target of that read, and the ways that change it, in their order. In the
# first three another read has other ends: it is no way of the same table.
LONG = "k" * 70_000
REFUSED = {
    "a time between the ends": ("user,time,item\n1,5,3\n2,x,4\n", {"time": "time"}, (1, 3), ["--skip-invalid"]),
    "a weight between the ends": ("one,score,two\n1,5,3\n2,x,4\n", {"weight": "score"}, (1, 3), ["--skip-invalid"]),
    "a fraction between the ends": ("user,time,item\n1,5.5,3\n2,6,4\n", {"time": "time"}, (1, 3), ["--time-unit s"]),
    "a header by its asked name": ("x,y,score\na,b,1\nc,d,z\n", {"weight": "score"}, (1, 2),
                                   ["leave out --weight score", "--skip-invalid"]),
    "a weight between known ends": ("src,score,dst\n1,5,3\n2,x,4\n", {"weight": "score"}, (1, 3),
                                    ["leave out --weight score", "--skip-invalid"]),
    "a weight after the ends": ("a,b,w\n1,2,5\n2,3,x\n", {"weight": "w"}, (1, 2),
                                ["leave out --weight w", "--skip-invalid"]),
    "a unit": ("a,b,t\n1,2,5\n2,3,x\n", {"time": "t", "time_unit": "ms"}, (1, 2),
               ["leave out --time t and --time-unit ms", "--skip-invalid"]),
    "a unit of dates": ("a,b,t\n1,2,2024-03-02\n", {"time": "t", "time_unit": "ms"}, (1, 2),
                        ["leave out --time-unit ms"]),
    "a fraction": ("a,b,t\n1,2,1.5\n2,3,4\n", {"time": "t"}, (1, 2), ["--time-unit s", "leave out --time t"]),
    "a row with two faults": ("a,b,w,t\n1,2,5,6\n2,3,x,y\n", {"weight": "w", "time": "t"}, (1, 2),
                              ["--skip-invalid"]),
    "two rows with a fault": ("a,b,w,t\n1,2,x,6\n2,3,5,y\n3,4,5,6\n", {"weight": "w", "time": "t"}, (1, 2),
                              ["leave out --weight w", "leave out --time t", "--skip-invalid"]),
    "a name that starts with a dash": ("a,b,-w\n1,2,5\n2,3,x\n", {"weight": "-w"}, (1, 2),
                                       ["leave out --weight=-w", "--skip-invalid"]),
    "a word among integers": ("1,2\n2,x\n", {"ids": "uint64"}, (1, 2), ["--ids string", "--skip-invalid"]),
    "a negative": ("1,2\n2,-3\n", {"ids": "uint64"}, (1, 2), ["--ids int64", "--skip-invalid"]),
    "zeros": ("".join(f"{i},{i + 1}\n" for i in range(1, 200)) + "200,0201\n", {}, (1, 2), ["--ids string"]),
    "a type that is missing": ("source_type,source,target_type,target\nuser,1,film,2\nuser,2,,3\n", {}, (2, 4),
                               ["--no-types", "--skip-invalid"]),
    "a long identifier": (f"a,b\n1,2\n{LONG},3\n", {}, (1, 2), ["--skip-invalid"]),
    "a long identifier of text": (f"a,b\n1,2\n{LONG},3\n", {"ids": "string"}, (1, 2), ["--skip-invalid"]),
    "no column left": ("a,b\n1,2\n", {"weight": "a", "time": "b", "time_unit": "s"}, (1, 2),
                       ["leave out --weight a and --time b and --time-unit s"]),
    "one column left": ("a,b,c\n1,2,3\n", {"weight": "a", "time": "b"}, None, []),
    "a weight that is the time": ("a,b,c\n1,2,3\n", {"weight": "c", "time": "c"}, (1, 2),
                                  ["leave out --weight c", "leave out --time c"]),
    "two columns of one name": ("a,b,c,c\n1,2,3,4\n", {"weight": 3, "time": 4}, (1, 2),
                                ["leave out --weight 3", "leave out --time 4"]),
    "a weight named as a column of the graph": ("a,b,edges\n1,2,3\n", {"weight": "edges", "duplicates": "sum"},
                                                (1, 2), ["--duplicates events"]),
    "thousands or decimals": ("a,b,w\n1,2,1.500\n", {"weight": "w"}, (1, 2),
                              ["--decimal ,", "--decimal ."]),
    "a date of a country": ("a,b,t\n1,2,03/04/2026\n", {"time": "t"}, (1, 2),
                            ["--time-format %d/%m/%Y", "--time-format %m/%d/%Y", "leave out --time t"]),
    "a title": ("Payments,,\n,,\nfrom,to,w\n1,2,3\n2,3,4\n", {"weight": 3}, (1, 2), ["--skip-lines 2"]),
    "another separator": ("1:2:3\n2:3:4\n3:4:5\n", {}, (1, 2), ["--separator :"]),
    "a title or an edge": ("anna,bruno,,\nbruno,carla,x,y\n", {}, (1, 2),
                           ["--skip-lines 1 --header no", "--header yes", "--header no"]),
    "two separators": ("x,1;2\ny,4;5\n", {}, (1, 2), ["--separator ,", "--separator ';'"]),
    "comments alone": ("#ai,#ml\n", {}, None, ["--no-comments"]),
    "utf-16": ("1 2\n".encode("utf-16"), {}, None, ["iconv -f UTF-16 -t UTF-8 'its table' > NEW"]),
    "utf-16, compressed": (gzip.compress("1 2\n".encode("utf-16")), {}, None,
                           ["gunzip -c < 'its table' | iconv -f UTF-16 -t UTF-8 > NEW"]),
    "carriage returns": ("1 2\r2 3\r", {}, None, ["tr '\\r' '\\n' < 'its table' > NEW"]),
    "bzip2": (bz2.compress(b"1 2\n"), {}, None, ["bunzip2 -c < 'its table' > NEW"]),
    "xz": (lzma.compress(b"1 2\n"), {}, None, ["unxz -c < 'its table' > NEW"]),
}

@pytest.mark.parametrize("name", REFUSED)
def test_every_way_forward_reads_the_same_edges(tmp_path, monkeypatch, name):
    """Each way of a refusal is followed on both surfaces. It keeps all that was asked, how the
    call runs included; its read has the source and the target of the one refused, and its graph
    the rows of the file, without those that a way leaves out; a line it says is then valid is."""
    monkeypatch.chdir(tmp_path)
    content, asked, ends, expected = REFUSED[name]
    path = "its table"
    pathlib.Path(path).write_bytes(content if isinstance(content, bytes) else content.encode())
    asked = asked | {"out": "g.eg", "threads": 1, "memory": "1GB", "temp_dir": ".", "overwrite": True}
    refused = command(tmp_path, "ingest", path, *options(asked).values(), "--json")
    assert refused.returncode == 3, refused.stderr
    document = json.loads(refused.stdout)
    with pytest.raises(eg.InvalidInput) as raised:
        eg.read(path, **asked, progress=False)
    assert raised.value.to_dict()["ways_forward"] == document["ways_forward"]
    ways = [(way, follow(way, path, asked)) for way in raised.value.ways_forward]
    stated = [way.command.removeprefix("or ").split(": ")[0] for way, read in ways if read]
    # The quotes are those of the shell of the system.
    assert [shlex.split(way) for way in stated] == [shlex.split(way) for way in expected]
    invalid = {p["line"]: p["column"] for p in document.get("problems", [])}
    for way, (file, then) in ((way, read) for way, read in ways if read):
        words = ["ingest", file, *options(then).values()]
        plan = json.loads(command(tmp_path, *words, "--dry-run", "--json").stdout)
        if ends:
            assert plan["parameters"]["positions"].split(",")[:2] == [str(end) for end in ends], way
        done = command(tmp_path, *words, "--json")
        if done.returncode == 3:
            still = {p["line"] for p in json.loads(done.stdout)["problems"]}
            gone = {line for line, column in invalid.items() if column not in then.values()}
            assert len(expected) > 1 and " then " in way.command and gone and not gone & still, way
            with pytest.raises(eg.InvalidInput):
                eg.read(file, **then, progress=False)
            continue
        assert done.returncode == 0, (way, done.stderr)
        by_command = pa.table(eg.open("g.eg").degrees())
        pathlib.Path("g.eg").unlink()
        assert pa.table(eg.read(file, **then, progress=False).degrees()).equals(by_command)
        rows = pathlib.Path(file).read_text(encoding="utf-8").splitlines()
        mark = then.get("separator", "[ ,:]")
        rows = [re.split(mark, row) for line, row in enumerate(rows, 1) if line > then.get("skip_lines", 0)
                and not (then.get("skip_invalid") and (line in invalid or LONG in row))]
        rows = rows[1:] if plan["parameters"]["header"] else rows
        source, target = ends or (1, 2)
        degrees = collections.Counter(end for row in rows for end in (row[source - 1], row[target - 1]))
        assert dict(zip(map(str, by_command["node"].to_pylist()), by_command["degree"].to_pylist())) == degrees, way


def test_a_way_forward_of_a_call_with_its_arguments_replaces_the_one_it_changes(tmp_path, monkeypatch):
    """A graph in the way of a call that says `out=`, and a budget too small in one that says
    `memory=`: each argument is once in the call that the way writes, and that call works."""
    monkeypatch.chdir(tmp_path)
    file = "an 'it, (is)'" if os.name == "nt" else 'an "it, (is)"'  # no name on Windows has a `"`
    for name, row in (("other", "7 8\n"), (file, "1 2\n")):
        pathlib.Path(name).write_text(row, encoding="utf-8")
    asked = {"out": "g.eg", "memory": "1GB", "threads": 1}
    eg.read("other", **asked, progress=False)
    for error, asked, options_of_ways in (
        (eg.OutputExists, asked, ["--out FILE", "--overwrite"]),
        (eg.InsufficientBudget, asked | {"memory": "1MB", "out": "h.eg"}, ["--memory"]),
    ):
        done = command(tmp_path, "ingest", file, *options(asked).values(), "--json")
        with pytest.raises(error) as raised:
            eg.read(file, **asked, progress=False)
        ways = raised.value.ways_forward
        assert [w["command"] for w in json.loads(done.stdout)["ways_forward"]] == [w.command for w in ways]
        assert len(ways) >= len(options_of_ways)
        assert all(way.command.startswith(option) for way, option in zip(ways, options_of_ways))
        for way in ways:
            path, then = follow(way, file, asked)
            assert eg.read(path, **then, progress=False).num_nodes == 2
            pathlib.Path(then["out"]).unlink(missing_ok=then["out"] == "FILE")


def test_missing_values_that_no_graph_can_keep_are_refused_before_the_read(tmp_path):
    """The most values that are taken, each as short as it can be, are kept by the graph; with one
    more the call is refused, also of a file that is not there."""
    words = [chr(n) for n in range(1, 128)] + [chr(n) for n in range(128, 128 + 448)]
    assert len("".join(words).encode()) == 1023
    (tmp_path / "t.csv").write_text("from,to\nanna,bruno\ncarla,dario\n", encoding="utf-8")
    most = [f"--missing={word}" for word in words]
    done = command(tmp_path, "ingest", "t.csv", *most)
    assert done.returncode == 0, done.stderr[-500:]
    counts = eg.read(tmp_path / "t.csv", missing=words, out=tmp_path / "p.eg", progress=False)._info["counts"]
    assert len([key for key in counts if key.startswith("missing_cells.")]) == len(words)
    done = command(tmp_path, "ingest", "no.csv", *most, "--missing=NA")
    assert done.returncode == 2 and b"--missing takes words of 1,024 bytes in all at the most." in done.stderr
    for many in ([*words, "NA"], "x" * 1025):
        with pytest.raises(ValueError, match="missing= takes words of 1,024 bytes in all at the most"):
            eg.read(tmp_path / "no.csv", missing=many)


def test_two_columns_of_one_name_make_two_graphs(tmp_path, monkeypatch):
    """The key of a build has the positions of its columns: a read of the second column named `b`
    is not answered with the graph of the first."""
    monkeypatch.chdir(tmp_path)
    pathlib.Path("t.csv").write_text("a,b,b\n1,2,3\n", encoding="utf-8")
    nodes = lambda g: sorted(pa.table(g.nodes())["node"].to_pylist())  # noqa: E731
    for overwrite in ([], ["--overwrite"]):
        first, second = (command(tmp_path, "ingest", "t.csv", f"--target={n}", *overwrite) for n in (2, 3))
        assert first.returncode == 0
        assert second.returncode == (0 if overwrite else 1) and b"up to date" not in second.stderr
    assert nodes(eg.open("t.eg")) == [1, 3]
    with pytest.raises(eg.OutputExists):
        eg.read("t.csv", target=2, out="t.eg", progress=False)
    assert nodes(eg.read("t.csv", target=2, out="t.eg", overwrite=True, progress=False)) == [1, 2]


@pytest.mark.parametrize("name", [name for name, (*_, read) in TABLES.items() if read])
def test_a_table_is_read_in_the_same_words_on_both_surfaces(tmp_path, monkeypatch, capsys, validate, name):
    """What is understood of it, what was left out of it and what was changed: the same data in
    the plan and the counts, the same words, and the same graph."""
    monkeypatch.chdir(tmp_path)
    path, asked, words = table(name)
    printed = command(tmp_path, *words, "--out", "command.eg")
    assert printed.returncode == 0, printed.stderr
    eg.read(path, **asked, out="python.eg")
    by_command, by_python = printed.stderr.decode(), capsys.readouterr().err
    end = lambda text: text.index("\n\n", text.index("\n\n") + 2)  # noqa: E731
    same_words(by_command[:end(by_command)], by_python[:end(by_python)])
    # The lines under the result, before the next step, which is each surface's own.
    result = re.compile(r"\.eg\b.* [|·] [\d.]+ (ms|s|min|h)( \d+ (s|min))?$", re.M)
    under = lambda text: text[[*result.finditer(text)][-1].end():]  # noqa: E731
    same_words(under(by_command).split("  next: ")[0], under(by_python).split("  reopen later: ")[0])

    document = json.loads(command(tmp_path, *words, "--out", "json.eg", "--json").stdout)
    validate(document, "urn:everygraph:schema:file:1")
    plan = json.loads(command(tmp_path, *words, "--out", "new.eg", "--dry-run", "--json").stdout)
    events: list[dict] = []
    eg.read(path, **asked, out="events.eg", progress=events.append)
    for event in events:
        validate(event, "urn:everygraph:schema:event:1")
    first, last = events[0]["plan"], events[-1]
    assert (first["detected"], first["parameters"]) == (plan["detected"], plan["parameters"])
    assert last["counts"] == document["counts"]
    assert {k: v for k, v in last["dropped"].items() if v} == document["dropped"]
    graphs = [eg.open(file) for file in ("command.eg", "python.eg")]
    assert pa.table(graphs[0].degrees()).equals(pa.table(graphs[1].degrees()))
    infos = [json.loads(command(tmp_path, "info", file, "--json").stdout) for file in ("command.eg", "python.eg")]
    infos = [(i["graph"], [s for s in i["sections"] if s["kind"] != "provenance"]) for i in infos]
    assert infos[0] == infos[1]
    # The command that Python's plan names makes the same graph.
    again = subprocess.run(first["call"]["command"].replace("everygraph", CLI, 1), shell=True, cwd=tmp_path,
                           capture_output=True, check=False)
    assert again.returncode == 0 and b"up to date" in again.stderr, again.stderr


@pytest.mark.skipif(not pathlib.Path("/dev/shm").is_dir(), reason="needs a file system held in memory")
def test_a_read_with_scratch_in_memory_plans_the_same_on_both_surfaces(tmp_path):
    """P-18: the plain copy of a compressed input and the files of its build count against the
    budget where scratch is held in memory. From 1 MB, each budget a refusal names is refused
    or completes on both surfaces, with the same figures."""
    rng = random.Random(702)
    text = "".join(f"{rng.randrange(1 << 30)} {rng.randrange(1 << 30)}\n" for _ in range(500_000))
    (tmp_path / "e.txt.gz").write_bytes(gzip.compress(text.encode(), 1))
    memory, needs, checkpoints = 1_000_000, 0, 0
    with tempfile.TemporaryDirectory(dir="/dev/shm") as scratch:
        while memory:
            words = ["ingest", "e.txt.gz", "--threads", "1", "--temp-dir", scratch, "--memory", f"{memory}B",
                     "--overwrite", "--json"]
            ran = command(tmp_path, *words)
            try:
                g = eg.read(tmp_path / "e.txt.gz", out=tmp_path / "py.eg", threads=1, temp_dir=scratch,
                            memory=memory, progress=False, overwrite=True)
            except eg.InsufficientBudget as e:
                assert ran.returncode == 4, ran.stderr.decode()
                by_command, by_python = json.loads(ran.stdout), e.to_dict()
                figures = ("needs_bytes", "budget_bytes", "smallest_budget_bytes", "when")
                assert [by_command.get(k) for k in figures] == [by_python.get(k) for k in figures]
                assert [w["command"] for w in by_command["ways_forward"]] == \
                    [w["command"] for w in by_python["ways_forward"]]
                assert by_command["ways_forward"][0]["command"] == "--temp-dir DIR"
                checkpoints += by_command.get("when") == "checkpoint"
                memory, needs = by_command["ways_forward"][-1]["needs_bytes"], memory
                assert memory > needs
            else:
                assert ran.returncode == 0, ran.stderr.decode()
                run = json.loads(ran.stdout)["run"]
                assert run["peak_memory_bytes"] > len(text)
                assert g._info["peak_memory_bytes"] > len(text)
                memory = 0
        assert checkpoints and not list(pathlib.Path(scratch).iterdir())


def test_a_long_operation_prints_the_same_plan_block_on_both_surfaces(tmp_path, capsys):
    """An operation whose counted work reaches `B_PLAN` (here a bound of 10^8
    passes over the edges) prints its plan block, then its phase line, on both surfaces;
    a short one prints neither (P-3). The free figures, read at two moments, are left
    out."""
    (tmp_path / "g.txt").write_text(EDGES, encoding="utf-8")
    assert command(tmp_path, "ingest", "g.txt").returncode == 0
    for copy in ("py.eg", "short.eg"):
        shutil.copy(tmp_path / "g.eg", tmp_path / copy)
    labels = ["  machine   ", "  budget    ", "  plan      ", "  needs     "]

    def block(text: str) -> tuple[list[str], list[str]]:
        """The `plan` and `needs` lines in the symbols of the plain rendering, and the
        labels of the plan block."""
        lines = text.replace(" | ", " · ").replace(" - ", " — ").splitlines()
        return [line for line in lines if line[:12] in labels[2:]], [line[:12] for line in lines if line[:12] in labels]

    short = command(tmp_path, "run", "pagerank", "short.eg", "--memory", BUDGET)
    assert short.returncode == 0 and block(short.stderr.decode())[1] == [], short.stderr.decode()
    by_command = command(tmp_path, "run", "pagerank", "g.eg", "--max-iter", "100000000", "--memory", BUDGET)
    assert by_command.returncode == 0, by_command.stderr.decode()
    text = by_command.stderr.decode()
    assert block(text)[1] == labels and "pagerank " in text.splitlines()[6], text
    capsys.readouterr()
    eg.open(tmp_path / "py.eg").pagerank(max_iter=100_000_000, memory=BUDGET)
    python = capsys.readouterr().err
    assert block(python)[1] == labels, python
    assert block(text)[0] == [line.replace("py.eg", "g.eg") for line in block(python)[0]]


def test_a_result_of_a_replaced_file_is_not_kept_in_the_one_that_replaced_it(tmp_path):
    """A graph that Python holds open, whose file the command writes again with the same
    pairs and other counts of their rows, which is another graph: Python ranks the rows that
    it holds, and says that it could not keep the result; the ranks of the new file are its
    own, on both surfaces."""
    (tmp_path / "old.csv").write_text("a,b\n" * 4 + "b,c\n", encoding="utf-8")
    (tmp_path / "new.csv").write_text("a,b\nb,c\n", encoding="utf-8")
    ingest = ("--undirected", "--duplicates", "sum", "--out", "g.eg")
    assert command(tmp_path, "ingest", "old.csv", *ingest).returncode == 0
    held = eg.open(tmp_path / "g.eg")
    assert command(tmp_path, "ingest", "new.csv", *ingest, "--overwrite").returncode == 0

    def first(table) -> dict:
        return pa.table(table).slice(0, 1).to_pylist()[0]

    with pytest.warns(RuntimeWarning, match="was replaced by another graph"):
        ranks = held.pagerank(progress=False)
    assert first(ranks) == {"node": "a", "pagerank": pytest.approx(0.38081, abs=5e-6)}
    ran = command(tmp_path, "run", "pagerank", "g.eg", "--json")
    assert ran.returncode == 0, ran.stderr.decode()
    assert json.loads(ran.stdout)["cached"] is False
    again = eg.open(tmp_path / "g.eg").pagerank(progress=False)
    assert again.meta["cached"] is True
    assert first(again) == {"node": "a", "pagerank": pytest.approx(0.25676, abs=5e-6)}


def test_a_column_of_uuids_is_shown_and_exported_as_text(tmp_path):
    import pyarrow.parquet as pq

    ids = [uuid.UUID(int=(i * 0x0123_4567_89AB_CDEF) << 32 | i) for i in range(1, 7)]
    column = pa.array([i.bytes for i in ids], pa.uuid())
    pq.write_table(pa.table({"a": column[:5], "b": column[1:]}), tmp_path / "u.parquet")
    g = eg.read(tmp_path / "u.parquet", out=tmp_path / "u.eg", progress=False)
    assert "not_utf8" not in json.dumps(g._info["counts"]) or g._info["counts"]["not_utf8"] == 0
    assert pa.table(g.nodes())["node"].to_pylist() == [str(i) for i in ids]
    reached = pa.table(g.bfs(str(ids[0]).upper(), progress=False)).to_pylist()
    assert [row["node"] for row in reached if row["distance"] == 0] == [str(ids[0])]
    exported = command(tmp_path, "export", "u.eg", "--out", "back.csv")
    assert exported.returncode == 0, exported.stderr.decode()
    rows = (tmp_path / "back.csv").read_text(encoding="utf-8").splitlines()
    assert rows[1:] == [f"{a},{b}" for a, b in zip(ids, ids[1:])]


@pytest.mark.parametrize("nodes", [[1, 2, 3], ["anna", "bruno", "carla"]])
@pytest.mark.parametrize(
    "attributes",
    [[], ["weight"], ["weight", "year"], ["weight", "year", "note"], None],
)
def test_an_edge_list_of_networkx_gives_its_edges(tmp_path, nodes, attributes):
    """As `write_edgelist` writes it, each edge with these attributes, or with another number of
    them (`None`)."""
    values = {"weight": 1.5, "year": 2020, "note": "a, b; {c} | d"}
    a, b, c = nodes
    written = nx.DiGraph()
    for number, ends in enumerate([(a, b), (b, c), (c, a), (a, c)]):
        names = list(values)[:number] if attributes is None else attributes
        written.add_edge(*ends, **{name: values[name] for name in names})

    def edges(name, **asked):
        eg.read(tmp_path / name, out=tmp_path / f"{name}.eg", directed=True, progress=False, **asked)
        out = command(tmp_path, "export", f"{name}.eg", "--out", f"{name}.edges.csv")
        assert out.returncode == 0, out.stderr
        return sorted(csv.reader((tmp_path / f"{name}.edges.csv").open(newline="", encoding="utf-8")))[:-1]

    expected = sorted([str(source), str(target)] for source, target in written.edges())
    nx.write_edgelist(written, tmp_path / "blanks")
    assert edges("blanks") == expected
    if attributes is None:
        # By a comma its rows are of different lengths.
        return
    for name, mark in [("commas", ","), ("tabs", "\t")]:
        nx.write_edgelist(written, tmp_path / name, delimiter=mark)
        assert edges(name) == expected
    if attributes == ["weight"]:
        nx.write_weighted_edgelist(written, tmp_path / "weights")
        assert edges("weights", weight=3) == expected
