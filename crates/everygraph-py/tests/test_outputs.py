# SPDX-License-Identifier: Apache-2.0 OR MIT
"""What a call does with its outputs, as the command line does (`docs/ux-contract.md`
§ 6.1, § 6.2): a read never writes over the file that it reads, and a result that did not
converge says so."""

from __future__ import annotations

import os
import pathlib
import subprocess
import sys
import warnings

import pytest

import everygraph as eg

EDGES = "a,b\n1,2\n2,3\n"


@pytest.fixture
def table(tmp_path: pathlib.Path) -> pathlib.Path:
    path = tmp_path / "s.csv"
    path.write_text(EDGES)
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
    named.write_text(EDGES)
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
            assert path.read_text() == EDGES, out
    assert eg.read(table, out=here / "new.eg", progress=False).num_edges == 2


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
        with pytest.raises((eg.EverygraphError, OSError), match="directory|it has no Parquet file"):
            call(here)


@pytest.mark.skipif(not hasattr(os, "mkfifo"), reason="no named pipe on this system")
def test_a_pipe_is_refused_and_never_waited_for(tmp_path: pathlib.Path) -> None:
    """Neither as an input nor as an output in the way. The calls run in another process:
    one that waits does not end, and is killed."""
    os.mkfifo(tmp_path / "p")
    (tmp_path / "in.csv").write_text(EDGES)
    calls = """
import everygraph as eg
for call in (lambda: eg.open("p"), lambda: eg.read("p", progress=False),
             lambda: eg.read("in.csv", out="p", progress=False)):
    try:
        call()
    except (eg.EverygraphError, OSError) as refused:
        print(type(refused).__name__, "it is a pipe" in str(refused))
"""
    ran = subprocess.run([sys.executable, "-c", calls], cwd=tmp_path, capture_output=True, text=True, timeout=60)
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
