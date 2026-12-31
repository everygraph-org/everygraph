# SPDX-License-Identifier: Apache-2.0 OR MIT
"""What a call does with its outputs, as the command line does (`docs/ux-contract.md`
§ 6.1, § 6.2): a read never writes over the file that it reads, and a result that did not
converge says so."""

from __future__ import annotations

import json
import os
import pathlib
import signal
import subprocess
import sys
import threading
import warnings
from collections.abc import Callable

import pytest

import everygraph as eg

EDGES = "a,b\n1,2\n2,3\n"


@pytest.fixture
def table(tmp_path: pathlib.Path) -> pathlib.Path:
    path = tmp_path / "s.csv"
    path.write_text(EDGES, encoding="utf-8")
    return path


def test_a_read_never_writes_over_its_input(table: pathlib.Path) -> None:
    """The output that is the input — by its path, by another spelling, by a link, or by
    the name it is first written under — is refused, also with `overwrite=True`: another
    name is the only way forward, and the file is as it was."""
    here = table.parent
    (here / "sub").mkdir()
    (here / "symbolic.eg").symlink_to(table)
    os.link(table, here / "hard.eg")
    os.link(table, here / "first.eg.partial")
    named = here / "graph.eg"
    named.write_text(EDGES, encoding="utf-8")
    cases = [(table, table), (table, here / "sub" / ".." / "s.csv"), (table, here / "symbolic.eg"),
             (table, here / "hard.eg"), (table, here / "first.eg"), (named, named)]
    for path, out in cases:
        for overwrite in (False, True):
            with pytest.raises(eg.OutputExists) as refused:
                eg.read(path, out=out, overwrite=overwrite, progress=False)
            error = refused.value
            assert error.holds == "the input", out
            assert f"the same file as the input, {path}." in error.message
            assert isinstance(error, FileExistsError)
            assert [way.note for way in error.ways_forward] == ["write it under another name"]
            assert 'out="FILE"' in error.ways_forward[0].python
            assert "overwrite=True" not in error.ways_forward[0].note
            assert str(error).endswith("Nothing was changed.")
            assert path.read_text(encoding="utf-8") == EDGES, out
    assert eg.read(table, out=here / "new.eg", progress=False).num_edges == 2


def test_a_name_that_is_not_utf_8_is_in_no_table(tmp_path: pathlib.Path) -> None:
    """Two names that are not UTF-8 would be one in a table: each way out refuses it, in the words of
    the command, before anything is written. What Python shows has each name apart, and a table
    without nodes leaves as before. The table of a shell has the bytes of each name."""
    edges = tmp_path / "names.csv"
    edges.write_bytes(b"from,to\nal\xff,bob\nal\xfe,bob\nal\\xff,bob\n")
    g = eg.read(edges, out=tmp_path / "names.eg", progress=False)
    degrees = g.degrees()
    for name in ("al\\xff ", "al\\xfe ", "al\\\\xff "):
        assert repr(degrees).count(f"│ {name}") == 1, name
    out = tmp_path / "degrees.csv"
    ways: list[Callable[[], object]] = [
        degrees.to_arrow, degrees.to_pandas, degrees.top(1).to_arrow, degrees.__arrow_c_stream__,
        lambda: degrees.write(out), g.nodes().to_arrow, lambda: g.neighbors("bob").to_arrow(),
    ]
    for way in ways:
        with pytest.raises(eg.Unsupported) as refused:
            way()
        error = refused.value
        assert "A table cannot hold the names of" in str(error)
        assert "2 nodes have a name that is not UTF-8, the first al\\xff." in str(error)
        convert = "to UTF-8, then read it again" if os.name == "nt" else "iconv -f CP1252 -t UTF-8 names.csv > NEW"
        assert convert in error.ways_forward[-1].python
    assert not out.exists()
    assert g.components().sizes().to_arrow().num_rows == 1

    # The command of a shell comes first, where the graph is in a file: it runs once it has the nodes
    # that the call has.
    for result, command, nodes in [
        (degrees, "run degrees", []),
        (g.bfs("bob"), "run bfs", ["NODE"]),
        (g.neighbors("bob"), "query neighbors", ["NODE..."]),
        (g.khop("bob", k=1), "query khop", ["NODE..."]),
        (g.common_neighbors(b"al\xff", b"al\xfe"), "query common-neighbors", ["NODE..."]),
        (g.edges_between("bob", b"al\xfe"), "query edges-between", ["NODE..."]),
    ]:
        with pytest.raises(eg.Unsupported) as refused:
            result.to_arrow()
        piped, last = refused.value.ways_forward
        words = piped.python.split()
        assert (" ".join(words[:3]), words[4:]) == (f"everygraph {command}", [*nodes, ">", "FILE"])
        assert ("with the nodes and the options" in piped.note) == bool(nodes)
        assert convert in last.python
    with pytest.raises(eg.Unsupported) as refused:
        eg.read(edges, progress=False).degrees().to_arrow()
    assert [convert in way.python for way in refused.value.ways_forward] == [True]
    assert [g.neighbors(name).num_rows for name in (b"al\xff", b"al\xfe")] == [1, 1]


def test_a_result_that_did_not_converge_warns(table: pathlib.Path) -> None:
    """The ranks of a path with damping 1 swing for ever. The warning has its own category,
    is attributed to the caller's line, whatever `progress` says, also when the result is
    read from the file, and Python's filters apply; the table says it under its rows. One
    that converged, and a plan, say nothing."""
    g = eg.read(table, out=table.parent / "s.eg", progress=False)
    for progress in (False, lambda event: None):
        with warnings.catch_warnings(record=True) as caught:
            warnings.simplefilter("always")
            ranks = g.pagerank(damping=1.0, progress=progress)
        assert [w.category for w in caught] == [eg.ConvergenceWarning]
        assert caught[0].filename == __file__
        assert str(caught[0].message) == (
            "pagerank: 100 iterations, not converged. The last iteration still changed the values by tol "
            "(0.000001) or more: they are not the final ones. Ways forward: damping=0.85 (the default: the "
            "values always settle).")
        assert ranks.meta["converged"] is False
        assert "3 rows" in repr(ranks) and "not converged" in repr(ranks)
        assert "not converged" in repr(ranks.top(2))
    assert ranks.meta["cached"] is True
    with warnings.catch_warnings():
        warnings.simplefilter("error", eg.ConvergenceWarning)
        with pytest.raises(eg.ConvergenceWarning):
            g.pagerank(damping=1.0, progress=False)
        assert "converged" not in repr(g.pagerank(progress=False))
        g.pagerank(damping=1.0, dry_run=True)
    assert issubclass(eg.ConvergenceWarning, UserWarning)


def test_the_line_of_a_run_that_did_not_converge_says_so(table: pathlib.Path, capfd) -> None:
    """The line of the calculation, also of a kept one, as the command line prints it."""
    g = eg.read(table, out=table.parent / "s.eg", progress=False)
    with warnings.catch_warnings():
        warnings.simplefilter("ignore", eg.ConvergenceWarning)
        g.pagerank(damping=1.0, progress=False)
        g.pagerank(damping=1.0)
    assert "100 iterations, not converged" in capfd.readouterr().err


def test_a_run_of_a_given_number_of_iterations_does_not_warn(table: pathlib.Path, capfd) -> None:
    """A tolerance of 0 asks for a number of iterations: they ran as asked, computed or
    kept, so nothing warns and the table says nothing; `meta` keeps the fact."""
    g = eg.read(table, out=table.parent / "s.eg", progress=False)
    with warnings.catch_warnings():
        warnings.simplefilter("error", eg.ConvergenceWarning)
        for tol in (0, 0.0):
            ranks = g.pagerank(tol=tol, max_iter=7)
            assert ranks.meta["converged"] is False
            assert "converged" not in repr(ranks)
    said = capfd.readouterr().err
    assert "7 iterations, as asked" in said and "converged" not in said

def test_a_file_that_is_no_whole_graph_is_said_as_what_it_is(table: pathlib.Path) -> None:
    """A graph file that was cut, a text under the name of a graph, and a directory are
    refused by what they are, with the way that fits."""
    here = table.parent
    eg.read(table, out=here / "s.eg", progress=False)
    whole = (here / "s.eg").read_bytes()
    (here / "cut.eg").write_bytes(whole[:len(whole) // 2])
    with pytest.raises(eg.CorruptFile):
        eg.open(here / "cut.eg")
    with pytest.raises(eg.EverygraphError) as refused:
        eg.open(table)
    assert refused.value.message == f"{table} is not a graph file."
    assert any("eg.read(" in way.python for way in refused.value.ways_forward)
    for call in (eg.open, eg.read):
        # A folder is read when it has Parquet files.
        with pytest.raises((eg.EverygraphError, OSError), match=r"directory|it\s+has\s+no\s+Parquet\s+file"):
            call(here)


@pytest.mark.skipif(not hasattr(os, "mkfifo"), reason="no named pipe on this system")
def test_a_pipe_is_refused_and_never_waited_for(tmp_path: pathlib.Path) -> None:
    """Neither as an input nor as an output in the way. The calls run in another process:
    one that waits does not end, and is killed."""
    os.mkfifo(tmp_path / "p")
    (tmp_path / "in.csv").write_text(EDGES, encoding="utf-8")
    calls = """
import everygraph as eg
for call in (lambda: eg.open("p"), lambda: eg.read("p", progress=False),
             lambda: eg.read("in.csv", out="p", progress=False)):
    try:
        call()
    except (eg.EverygraphError, OSError) as refused:
        print(type(refused).__name__, "it is a pipe" in str(refused))
"""
    ran = subprocess.run([sys.executable, "-c", calls], cwd=tmp_path, capture_output=True, encoding="utf-8", timeout=60)
    assert ran.stdout.split("\n") == ["OSError True", "OSError True", "OutputExists False", ""], ran.stderr


def test_a_call_that_takes_one_node_says_what_it_was_given(table: pathlib.Path) -> None:
    g = eg.read(table, progress=False)
    for value, kind in (([1, 2], "a list"), (None, "None"), (1.5, "a float")):
        with pytest.raises(TypeError) as refused:
            g.bfs(value, progress=False)
        assert str(refused.value) == f"bfs() takes one node, not {kind}."


def test_a_name_that_is_almost_right_is_answered_with_the_one_that_was_meant(table: pathlib.Path) -> None:
    g = eg.read(table, progress=False)
    with pytest.raises(ValueError, match="not 'pagernk': did you mean 'pagerank'\\?$"):
        g.explain("pagernk")
    with pytest.raises(ValueError, match="not 'frobnicate'$"):
        g.explain("frobnicate")


@pytest.mark.skipif(sys.platform != "linux", reason="needs /dev/full")
def test_a_disk_that_fills_under_a_table_is_a_refusal(table: pathlib.Path) -> None:
    """The class, the text and the attributes of the command, and no `OSError`: here a device that
    is always full under the temporary name of the file."""
    ranks = eg.read(table, progress=False).pagerank(progress=False)
    (table.parent / "ranks.csv.partial").symlink_to("/dev/full")
    with pytest.raises(eg.InsufficientDisk) as refused:
        ranks.write(table.parent / "ranks.csv")
    assert "write() could not write ranks.csv: its disk is full." in str(refused.value)
    assert (refused.value.step, refused.value.path) == ("write()", str(table.parent / "ranks.csv"))
    assert not (table.parent / "ranks.csv").exists()
    ranks.write(table.parent / "ranks.csv")


ON_A_SMALL_DISK = """
import json, pathlib, shutil, sys, warnings
import everygraph as eg
disk, home = map(pathlib.Path, sys.argv[1:])
g = eg.read(home / "path.csv", progress=False)
ranks = g.pagerank(progress=False)
free = shutil.disk_usage(disk).free
# So many rows that their file fits, and the most that it may take does not.
most = ranks.write(home / "ranks.csv").stat().st_size
fits = ranks.head(len(ranks) * free * 95 // 100 // most)
seen = {}
for table, name in ((ranks, "ranks.csv"), (ranks, "ranks.json"), (g.nodes(), "nodes.csv"), (fits, "fits.csv")):
    whole = table.write(home / name, overwrite=True).read_bytes()
    with warnings.catch_warnings(record=True) as told:
        warnings.simplefilter("always")
        try:
            is_whole = table.write(disk / name).read_bytes() == whole
            said = None
        except eg.InsufficientDisk as refused:
            is_whole, said = False, refused.to_dict() | {"text": str(refused)}
    warned = [(w.category.__name__, w.filename, str(w.message)) for w in told]
    seen[name] = [len(whole), is_whole, said, warned, [p.name for p in disk.iterdir()]]
    (disk / name).unlink(missing_ok=True)
print(json.dumps([free, seen]))
"""


def test_a_table_is_written_where_its_disk_may_have_no_room(on_a_small_disk, tmp_path: pathlib.Path) -> None:
    """P-5: `write` compares the most bytes that its file takes with the disk. Where they do not fit it warns, at the
    line of its call, and writes: a file that fits after all is whole, and one that does not is refused once the disk
    is full, with no part of it left. The sources of truth are the free bytes that the system says, and each file on a
    disk that has room. It fails when an estimate refuses a table, when `write` does not warn, or when it warns of a
    file that surely fits."""
    rows = 10_000
    (tmp_path / "path.csv").write_text("a,b\n" + "".join(f"{v},{v + 1}\n" for v in range(rows)), encoding="utf-8")
    disk, (free, seen) = on_a_small_disk(ON_A_SMALL_DISK)
    size, is_whole, said, warned, _ = seen.pop("nodes.csv")
    assert (is_whole, said, warned) == (True, None, []) and size < free
    for name, (size, is_whole, said, warned, left) in seen.items():
        [(kind, file, text)] = warned
        assert (kind, file) == ("RuntimeWarning", "<string>") and f"{name} takes up to " in text, name
        assert "stops if the disk fills" in " ".join(text.split())
        if name == "fits.csv":
            assert (is_whole, said) == (True, None) and size <= free
            continue
        assert size > free and left == [], name
        assert (said["error"], said["step"], said["path"]) == ("InsufficientDisk", "write()", f"{disk}/{name}")
        assert f"write() could not write {name}: its disk is full." in said["text"]


def test_a_table_writes_what_it_shows(tmp_path: pathlib.Path, monkeypatch: pytest.MonkeyPatch,
                                      capsys: pytest.CaptureFixture[str]) -> None:
    """`write` takes every table: a result, its first rows with their rank, its groups, and
    rows of nulls. It prints nothing, returns the path, and needs no other package."""
    for package in ("pyarrow", "pandas", "polars"):
        monkeypatch.setitem(sys.modules, package, None)
    (tmp_path / "w.csv").write_text("a,b,w\nx,y,1.5\ny,z,2\np,q,1\n", encoding="utf-8")
    g = eg.read(tmp_path / "w.csv", weight="w", directed=False, progress=False)
    capsys.readouterr()
    parts, strength = g.components(progress=False), g.degrees(["y", "zz"], weight="w", progress=False)
    cases = [
        (g.nodes(), "node\nx\ny\nz\np\nq\n"),
        (parts, "node,component\nx,0\ny,0\nz,0\np,1\nq,1\n"),
        (parts.head(2), "node,component\nx,0\ny,0\n"),
        (parts.sizes(), "component,nodes\n0,3\n1,2\n"),
        (parts.top(1), "component,nodes,rank\n0,3,1\n"),
        # The rank of the rows as they are now, once.
        (g.degrees(progress=False).top(3).top(2), "node,weight,degree,rank\ny,3.5,2,1\nz,2,1,2\n"),
        (parts.head(0), "node,component\n"),
        (strength, "node,weight,degree\ny,3.5,2\n,,\n"),
    ]
    for table, text in cases:
        path = table.write(tmp_path / "t.csv", overwrite=True)
        assert path == tmp_path / "t.csv" and path.read_text(encoding="utf-8") == text
    assert strength.write(str(tmp_path / "t.JSON")).name == "t.JSON"
    assert json.loads((tmp_path / "t.JSON").read_text(encoding="utf-8"))[1] == dict.fromkeys(strength.columns)
    assert capsys.readouterr() == ("", "")
    assert not list(tmp_path.glob("*.partial"))


def test_a_table_is_never_written_over_what_is_there(tmp_path: pathlib.Path) -> None:
    """A file there stays without `overwrite`, the graph's own file with it too; a name of no
    format and a directory that is not there are refused; and no part of a file is left."""
    (tmp_path / "s.csv").write_text(EDGES, encoding="utf-8")
    g = eg.read(tmp_path / "s.csv", out=tmp_path / "g.eg", progress=False)
    table = g.degrees(progress=False)
    taken = tmp_path / "taken.csv"
    taken.write_text("mine", encoding="utf-8")
    with pytest.raises(eg.OutputExists) as refused:
        table.write(taken)
    assert refused.value.holds == "a file" and taken.read_text(encoding="utf-8") == "mine"
    assert [way.python for way in refused.value.ways_forward] == [
        'table.write(path="FILE")', f"table.write(path={str(taken)!r}, overwrite=True)"]
    linked = tmp_path / "linked.csv"
    linked.symlink_to(tmp_path / "g.eg")
    before = (tmp_path / "g.eg").read_bytes()
    with pytest.raises(eg.OutputExists) as refused:
        table.write(linked, overwrite=True)
    assert refused.value.holds == "the input"
    assert [way.python for way in refused.value.ways_forward] == ['table.write(path="FILE")']
    assert (tmp_path / "g.eg").read_bytes() == before
    with pytest.raises(ValueError, match=r"its\s+name\s+ends\s+in\s+.txt"):
        table.write(tmp_path / "t.txt")
    with pytest.raises(FileNotFoundError):
        table.write(tmp_path / "none" / "t.csv")
    with pytest.raises(TypeError, match="overwrite must be True or False"):
        table.write(tmp_path / "t.csv", overwrite=1)  # type: ignore[arg-type]
    assert table.write(taken, overwrite=True).read_text(encoding="utf-8").startswith("node,")
    assert sorted(p.name for p in tmp_path.iterdir()) == ["g.eg", "linked.csv", "s.csv", "taken.csv"]


def test_a_write_that_does_not_end_leaves_no_file(tmp_path: pathlib.Path) -> None:
    """Ctrl-C while the rows are written raises `KeyboardInterrupt`, and a batch that the
    budget of the graph does not hold is an `InsufficientBudget`: neither leaves a part."""
    rows = "".join(f"name-{i},name-{i + 1}\n" for i in range(300_000))
    (tmp_path / "s.csv").write_text("a,b\n" + rows, encoding="utf-8")
    g = eg.read(tmp_path / "s.csv", out=tmp_path / "g.eg", progress=False)
    out = tmp_path / "t.csv"

    def interrupt() -> None:
        while not (tmp_path / "t.csv.partial").exists():
            pass
        signal.raise_signal(signal.SIGINT)

    waiting = threading.Thread(target=interrupt)
    waiting.start()
    with pytest.raises(KeyboardInterrupt):
        g.nodes().write(out)
    waiting.join()
    assert sorted(p.name for p in tmp_path.iterdir()) == ["g.eg", "s.csv"]
    with pytest.raises(eg.InsufficientBudget) as refused:
        eg.open(tmp_path / "g.eg", memory=1)
    small = eg.open(tmp_path / "g.eg", memory=refused.value.smallest_budget_bytes)
    with pytest.raises(eg.InsufficientBudget, match="Nothing was written") as refused:
        small.nodes().write(tmp_path / "t.parquet")
    assert refused.value.ways_forward[0].python.startswith("eg.open(")
    assert sorted(p.name for p in tmp_path.iterdir()) == ["g.eg", "s.csv"]
