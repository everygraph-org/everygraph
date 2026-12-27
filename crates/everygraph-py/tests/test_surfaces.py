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

import gzip
import json
import os
import pathlib
import random
import shutil
import subprocess
import tempfile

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


def calls(usage: dict):
    """Each call of each operation, and for one that takes a weight each way to give it: its
    name, the words of the command after the graph, and the keywords of the Python method."""
    for op in usage["operations"]:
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


def both_surfaces(tmp_path: pathlib.Path, edges: str, directed: bool, budget: str) -> list[dict]:
    """Every call of every operation on both surfaces: the same plan, and for each
    admitted call the same result, bit for bit, and the same `meta`. Returns the plans."""
    weighted = edges is WEIGHTED
    given = "g.csv" if weighted else "g.txt"
    (tmp_path / given).write_text(edges)
    built = command(tmp_path, "ingest", given, "--directed" if directed else "--undirected",
                    *(["--weight", "w"] if weighted else []))
    assert built.returncode == 0, built.stderr.decode()
    # Each surface computes in its own copy: neither serves the other's kept result.
    shutil.copy(tmp_path / "g.eg", tmp_path / "py.eg")
    g = eg.open(tmp_path / "py.eg")
    usage = json.loads(command(tmp_path, "--json-usage").stdout)
    settings = ["--memory", budget, "--threads", str(THREADS)]
    run = {"memory": budget, "threads": THREADS, "progress": False}
    # Every plan first, while neither file keeps a result: a kept result changes the size
    # of the file the plan reads. A call the graph cannot take has a refused plan.
    plans, admitted = [], []
    for name, words, keywords in calls(usage):
        what = f"{name} {words}"
        explained = command(tmp_path, "explain", name, "g.eg", *words, *settings, "--json")
        by_command = json.loads(explained.stdout)
        refusal = by_command["refusal"]
        status = 0 if refusal is None else 4 if refusal["error"] == "InsufficientBudget" else 2
        assert explained.returncode == status, f"{what}: {explained.stderr.decode()}"
        by_python = getattr(g, name)(**keywords, **run, dry_run=True).to_dict()
        assert net(by_command) == net(by_python), what
        plans.append(by_command)
        if by_command["refusal"] is None:
            admitted.append((name, words, keywords))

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
    return plans


@pytest.mark.parametrize("edges", [EDGES, REPEATED, WEIGHTED], ids=["pairs", "repeated", "weighted"])
@pytest.mark.parametrize("directed", [False, True], ids=["undirected", "directed"])
def test_every_operation_gives_the_same_plan_and_bits_on_both_surfaces(tmp_path, directed, edges):
    plans = both_surfaces(tmp_path, edges, directed, BUDGET)
    usage = json.loads(command(tmp_path, "--json-usage").stdout)
    admitted = [p for p in plans if p["refusal"] is None]
    assert len(admitted) >= len(usage["operations"]), admitted


@pytest.mark.parametrize("directed", [False, True], ids=["undirected", "directed"])
def test_a_larger_graph_plans_the_same_threads_and_regime_on_both_surfaces(tmp_path, directed):
    """On 200,000 edges the plans take the 2 threads given, which the 8 nodes above do
    not: a surface that hands the planner other threads than its own is caught."""
    plans = both_surfaces(tmp_path, big(directed), directed, BUDGET)
    admitted = [p for p in plans if p["refusal"] is None]
    assert admitted and all(p["budget"]["threads"] == THREADS for p in admitted)


@pytest.mark.parametrize("directed", [False, True], ids=["undirected", "directed"])
def test_a_small_budget_plans_the_same_regime_on_both_surfaces(tmp_path, directed):
    """A budget below what every call needs on either surface: the plans read the edges
    from the file's map, not in memory, on the 2 threads given, the same on both. Where
    the system has more memory free than the graph, a plan that fits is always in
    memory, so a plan out of memory is a refused one; between this budget and the
    least that fits, the command's own holders make the two surfaces differ."""
    plans = both_surfaces(tmp_path, big(directed), directed, "18MB")
    assert all(p["refusal"] is not None for p in plans)
    budget = [p for p in plans if p["refusal"]["error"] == "InsufficientBudget"]
    assert budget and all(p["regime"]["name"] != "in_memory" for p in budget), \
        [(p["operation"], p["regime"]["name"]) for p in plans]
    assert all(p["budget"]["threads"] == THREADS for p in budget)


def test_each_error_is_the_same_error_on_both_surfaces(tmp_path):
    """A column the input lacks, a node the graph lacks, an operation the graph cannot
    run, a weight column that it does not have and one whose values cannot weigh a pair: the
    same class, the same particular keys and the same ways forward on both surfaces, from
    the one catalogue (`docs/api-sketch.md` § 2.7; `InvalidInput`, exit status 3, for a
    column that the input lacks or that cannot weigh)."""
    (tmp_path / "w.csv").write_text("a,b,w\na,b,1\nb,c,-2\n")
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
    "a unit": ("a,b,when\n1,2,1.5\n2,3,1.0000001\n", {"time": "when", "time_unit": "s"}, True),
    "comments": ("#ai,#ml\n% \x1b[2J" + "long " * 40 + "\na,b\n", {}, True),
    "no comments": ("#ai,#ml\na,b\n", {"comments": False}, True),
    "undirected graph": ("# Undirected graph: x\n# from to\n1 2\n", {}, True),
    "what is left out": ("from,to\n1,2\nx,3\n4,4\n1,2\n007,5\n",
                         {"ids": "int64", "skip_invalid": True, "duplicates": "collapse"}, True),
    "many columns": (",".join(f"c{i}" for i in range(30)) + "\n" + ",".join("1" * 30) + "\n", {}, True),
    "invalid rows": ("a,b,v\n1,2,3\n-1,2,3\n1,2,x\x1b[2J\n1,2\n", {"weight": "v", "ids": "uint64"}, False),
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
    "one column twice": ("a,b\n1,2\n", {"source": "a", "target": 1}, False),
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
    flags = {"comments": "--no-comments", "skip_invalid": "--skip-invalid"}
    options = [w for k, v in asked.items()
               for w in ([flags[k]] if k in flags else [f"--{k.replace('_', '-')}", str(v)])]
    return path, asked, ["ingest", str(path), *options]


def same_words(command: str, python: str) -> None:
    """The words of the command are those of Python, in ASCII, but for the options, which each
    writes as its user does; and nothing of the table is an instruction to the terminal."""
    for symbol, plain in (("·", "|"), ("→", "->"), ("…", "..."), ("—", "-")):
        command, python = command.replace(symbol, plain), python.replace(symbol, plain)
    for option, keyword in (("--time-unit ms", 'time_unit="ms"'), ("--no-comments", "comments=False")):
        command = command.replace(option, keyword)
    assert command.split() == python.split()
    assert not any(ord(c) < 32 and c != "\n" for c in command + python), (command, python)


@pytest.mark.parametrize("name", [name for name, (*_, read) in TABLES.items() if not read])
def test_a_table_is_refused_in_the_same_words_on_both_surfaces(tmp_path, monkeypatch, validate, name):
    """The same error document, whose ways forward have both forms, and the same words."""
    monkeypatch.chdir(tmp_path)
    path, asked, words = table(name)
    printed = command(tmp_path, *words, "--out", "g.eg")
    assert printed.returncode == 3, printed.stderr
    document = json.loads(command(tmp_path, *words, "--out", "g.eg", "--json").stdout)
    validate(document, "urn:everygraph:schema:error:1")
    with pytest.raises(eg.InvalidInput) as raised:
        eg.read(path, **asked, out="g.eg", progress=False)
    said = raised.value.to_dict()
    said.pop("machine_memory_bytes")
    assert said == document and document["ways_forward"]
    by_command = printed.stderr.decode()
    same_words(by_command[by_command.index("error: ") + 7:].split("Ways forward")[0],
               str(raised.value).split("Ways forward")[0])
    # A call among the ways is one that can be made: it reads the table, or says what else is
    # wrong with it.
    for way in (w.python for w in raised.value.ways_forward if w.python.startswith("eg.read(")):
        try:
            eval(way, {"eg": eg})  # noqa: S307
        except eg.InvalidInput as other:
            assert str(other) != str(raised.value), way
        pathlib.Path("g.eg").unlink(missing_ok=True)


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
    under = lambda text: text[text.index("\n", text.rindex(".eg", 0, text.rindex(" ms"))):]  # noqa: E731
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
    (tmp_path / "g.txt").write_text(EDGES)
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
    (tmp_path / "old.csv").write_text("a,b\n" * 4 + "b,c\n")
    (tmp_path / "new.csv").write_text("a,b\nb,c\n")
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
