# SPDX-License-Identifier: Apache-2.0 OR MIT
"""`eg.read`, `eg.open`, the graph's properties and `nodes()`."""

from __future__ import annotations

import base64
import gzip
import io
import itertools
import json
import os
import pathlib
import random
import re
import struct
import subprocess
import sys
import tempfile
import uuid

import pyarrow as pa
import pytest
from conftest import ROOT, write_edges

import everygraph as eg


def test_a_small_file_stays_in_memory_and_counts_match(small):
    g_nx, path = small
    g = eg.read(path, progress=False)
    assert g.file is None
    assert (g.num_nodes, g.num_edges, g.directed) == (g_nx.number_of_nodes(), g_nx.number_of_edges(), False)
    assert sorted(pa.table(g.nodes())["node"].to_pylist()) == sorted(g_nx.nodes())


def test_out_writes_a_file_that_open_reads_back(tmp_path):
    path = write_edges(tmp_path / "e.csv", [(1, 2), (2, 3), (3, 1), (7, 8)])
    g = eg.read(path, out=tmp_path / "e.eg", progress=False)
    assert g.file == tmp_path / "e.eg"
    h = eg.open(tmp_path / "e.eg")
    assert (h.num_nodes, h.num_edges, h.directed) == (5, 4, False)
    assert pa.table(h.nodes())["node"].to_pylist() == pa.table(g.nodes())["node"].to_pylist()
    assert not list(tmp_path.glob(".everygraph-*")), "scratch is removed on success"
    assert not list(tmp_path.glob("*.partial"))
    # What the build wrote, per edge and per phase, measured as it ran (ux-contract § 4.7).
    written = g._info["written"]
    phases = {p["phase"]: p for p in written["phases"]}
    assert list(phases) == ["identifiers", "building"]
    assert phases["building"]["bytes"] >= g.file.stat().st_size
    assert written["bytes"] == sum(p["bytes"] for p in phases.values())
    assert written["bytes_per_edge"] == pytest.approx(written["bytes"] / g.num_edges)
    for p in phases.values():
        assert p["bytes_per_second"] is None or p["bytes_per_second"] == pytest.approx(p["bytes"] / p["seconds"])


def test_the_budget_gives_large_buffers_pages_of_their_own(tmp_path):
    path = write_edges(tmp_path / "e.csv", [(1, 2)])
    eg.read(path, out=tmp_path / "e.eg", progress=False)
    for g in (eg.read(path, progress=False), eg.open(tmp_path / "e.eg")):
        name, is_pages = g._native.pages
        assert is_pages, name


def test_a_file_that_cannot_be_opened_is_never_replaced(tmp_path):
    path = write_edges(tmp_path / "e.csv", [(1, 2)])
    locked = tmp_path / "locked.eg"
    locked.write_text("the user's file", encoding="utf-8")
    locked.chmod(0)
    try:
        with pytest.raises(eg.OutputExists) as e:
            eg.read(path, out=locked, progress=False)
        assert e.value.holds == "not ours"
        assert str(e.value).endswith("Nothing was changed.")
    finally:
        locked.chmod(0o600)
    assert locked.read_text(encoding="utf-8") == "the user's file"
    (tmp_path / "dir.eg").mkdir()
    with pytest.raises(eg.OutputExists):
        eg.read(path, out=tmp_path / "dir.eg", progress=False)
    assert (tmp_path / "dir.eg").is_dir()


def test_a_changed_input_of_the_same_size_and_time_is_not_the_cache(tmp_path):
    import os

    path = tmp_path / "c.csv"
    path.write_text("1,2\n2,3\n", encoding="utf-8")
    eg.read(path, out=tmp_path / "c.eg", progress=False)
    stat = path.stat()
    path.write_text("1,2\n2,4\n", encoding="utf-8")
    os.utime(path, ns=(stat.st_atime_ns, stat.st_mtime_ns))
    with pytest.raises(eg.OutputExists):
        eg.read(path, out=tmp_path / "c.eg", progress=False)


def test_two_spellings_of_one_path_are_one_cache(tmp_path, capsys):
    (tmp_path / "d").mkdir()
    path = write_edges(tmp_path / "d" / "c.csv", [(1, 2)])
    eg.read(path, out=tmp_path / "d" / "c.eg", progress=False)
    eg.read(tmp_path / "d" / ".." / "d" / "c.csv", out=tmp_path / "d" / "c.eg")
    assert "c.eg is up to date with c.csv: opened, not rebuilt." in capsys.readouterr().err


def test_a_small_compressed_input_stays_in_memory(tmp_path):
    plain = write_edges(tmp_path / "e.csv", [(i, i + 1) for i in range(100)])
    packed = tmp_path / "e.csv.gz"
    packed.write_bytes(gzip.compress(plain.read_bytes()))
    g = eg.read(packed, progress=False)
    assert g.file is None and g.num_edges == 100
    assert not list(tmp_path.glob("*.eg")) and not list(tmp_path.glob(".everygraph-*"))


def test_the_same_read_again_opens_the_cache(tmp_path, capsys):
    path = write_edges(tmp_path / "e.csv", [(1, 2), (2, 3)])
    eg.read(path, out=tmp_path / "e.eg")
    # The read's summary, from the sample its build plans with, is printed once (P-3).
    assert capsys.readouterr().err.count("  ids       ") == 1
    stamp = (tmp_path / "e.eg").stat().st_mtime_ns
    g = eg.read(path, out=tmp_path / "e.eg")
    assert (tmp_path / "e.eg").stat().st_mtime_ns == stamp
    err = capsys.readouterr().err
    assert err.count("  ids       ") == 1, "a read that opens its cache prints its summary too"
    assert "e.eg is up to date with e.csv: opened, not rebuilt." in err
    assert f'reopen later: eg.open({json.dumps(str(tmp_path / "e.eg"))})' in err
    assert g.num_edges == 2


def test_another_graph_in_the_way_is_refused_then_replaced(tmp_path):
    path = write_edges(tmp_path / "e.csv", [(1, 2), (2, 3)])
    eg.read(path, out=tmp_path / "e.eg", progress=False)
    with pytest.raises(eg.OutputExists) as e:
        eg.read(path, out=tmp_path / "e.eg", directed=True, progress=False)
    assert isinstance(e.value, FileExistsError)
    assert e.value.holds == "other graph"
    assert "overwrite=True" in str(e.value)
    g = eg.read(path, out=tmp_path / "e.eg", directed=True, overwrite=True, progress=False)
    assert g.directed


def test_a_file_not_ours_is_never_replaced_without_overwrite(tmp_path, capsys):
    path = write_edges(tmp_path / "e.csv", [(1, 2)])
    (tmp_path / "e.eg").write_text("mine", encoding="utf-8")
    with pytest.raises(eg.OutputExists) as e:
        eg.read(path, out=tmp_path / "e.eg")
    assert e.value.holds == "not ours"
    assert (tmp_path / "e.eg").read_text(encoding="utf-8") == "mine"
    # Refused before its plan, the read still printed the summary of its input (P-3).
    assert capsys.readouterr().err.count("  ids       ") == 1


def test_direction_comes_from_the_column_names_or_the_caller(tmp_path):
    named = write_edges(tmp_path / "t.csv", [(1, 2), (2, 1)], header="from,to")
    assert eg.read(named, progress=False).directed
    assert not eg.read(named, directed=False, progress=False).directed
    assert eg.read(named, progress=False).num_edges == 2
    assert eg.read(named, directed=False, progress=False).num_edges == 2


def test_a_graph_says_how_its_first_line_and_its_direction_were_read(tmp_path, capfd):
    rows = "anna,bruno\nbruno,carla\n"
    path = tmp_path / "e.csv"
    for text, options, counts, header, edges in [
        ("sender,receiver\n" + rows, {}, (3, 2), "sender, receiver",
         "directed (from the column names)"),
        (rows, {}, (3, 2), "none: the first row is anna, bruno",
         "undirected (nothing says a direction)"),
        (rows, {"header": True, "directed": True}, (2, 1), "anna, bruno", "directed"),
    ]:
        path.write_text(text, encoding="utf-8")
        for g in (eg.read(path, progress=False, **options),
                  eg.read(path, progress=False, out=tmp_path / "e.eg", overwrite=True, **options),
                  eg.open(tmp_path / "e.eg")):
            assert (g.num_nodes, g.num_edges) == counts
            said = [line.strip() for line in repr(g).splitlines()]
            assert f"header    {header}" in said and f"edges     {edges}" in said, repr(g)
    # A refused column of a direction names the way back.
    path.write_text(rows, encoding="utf-8")
    g = eg.read(path, progress=False)
    assert "read it again with directed=True" in repr(g), repr(g)
    for name in ("in_degree", "out_degree"):
        with pytest.raises(ValueError, match=f"this graph is undirected, so there is no {name}.*directed=True"):
            g.top(name, 1)
    assert eg.read(path, progress=False, directed=True).top("in_degree", 1).num_rows == 1
    assert not capfd.readouterr().err


def test_a_weight_is_read_by_the_mark_that_is_said_and_its_figures_are_shown(tmp_path, capsys):
    path = tmp_path / "e.csv"
    path.write_text("from;to;w\na;b;1.500\nb;c;-2.250\n", encoding="utf-8")
    for decimal, figures in ((",", "sum -750, from -2,250 to 1,500"), (".", "sum -0.75, from -2.25 to 1.5")):
        eg.read(path, weight="w", decimal=decimal)
        assert f"weight w: {figures}\n" in capsys.readouterr().err
    # On an undirected graph each edge counts once; with its loops, only the range is known.
    path.write_text("a;b;1,5\nb;c;2,25\nc;c;9,5\n", encoding="utf-8")
    for loops, figures in (("drop", "sum 3.75, from 1.5 to 2.25"), ("keep", "from 1.5 to 9.5")):
        eg.read(path, weight=3, directed=False, self_loops=loops)
        assert f"weight column 3: {figures}\n" in capsys.readouterr().err
    for wrong in ({"separator": "ab"}, {"decimal": "'"}, {"time_format": "%Q"}, {"skip_lines": -1}):
        with pytest.raises((ValueError, OverflowError)):
            eg.read(path, progress=False, weight=1, time=2, **wrong)


def test_self_loops_and_duplicates(tmp_path, capsys):
    path = write_edges(tmp_path / "e.csv", [(1, 1), (1, 2), (2, 1), (1, 2), (2, 3)])
    g = eg.read(path)
    assert "dropped: 1 self-loop" in capsys.readouterr().err
    assert (g.num_nodes, g.num_edges) == (3, 4)
    assert eg.read(path, duplicates="collapse", progress=False).num_edges == 2
    assert eg.read(path, self_loops="keep", progress=False).num_edges == 5


def test_text_identifiers_come_back_as_text(tmp_path):
    path = write_edges(tmp_path / "e.csv", [("alice", "bob"), ("bob", "carol")], header=None)
    t = pa.table(eg.read(path, progress=False).nodes())
    assert t.schema.field("node").type == pa.utf8()
    assert sorted(t["node"].to_pylist()) == ["alice", "bob", "carol"]


def test_negative_integer_identifiers_come_back_as_int64(tmp_path, capsys):
    path = write_edges(tmp_path / "e.csv", [(-1, 5), (5, 6)], header=None)
    g = eg.read(path)
    assert "ids       integers\n" in capsys.readouterr().err
    t = pa.table(g.nodes())
    assert t.schema.field("node").type == pa.int64()
    assert t["node"].to_pylist() == [-1, 5, 6]
    d = pa.table(g.degrees([-1, 6], progress=False))
    assert d["node"].to_pylist() == [-1, 6] and d["degree"].to_pylist() == [1, 1]


def test_integers_no_64_bit_type_holds_are_text_and_the_summary_says_why(tmp_path, capsys):
    path = write_edges(tmp_path / "e.csv", [(-1, 2**64 - 1), (2**64 - 1, 6)], header=None)
    g = eg.read(path)
    assert "ids       text (negative and above 2^63 - 1: no 64-bit integer type holds both)" in (
        capsys.readouterr().err
    )
    t = pa.table(g.nodes())
    assert t.schema.field("node").type == pa.utf8()
    assert t["node"].to_pylist() == ["-1", str(2**64 - 1), "6"]


def test_a_word_for_no_value_is_a_node_among_codes_and_the_summary_has_the_option(tmp_path, capsys):
    import pyarrow.parquet as pq

    path = write_edges(tmp_path / "e.csv", [("ZA", "NA"), ("BW", "ZA"), ("NA", "ZM")], header="from,to")
    assert eg.read(path).num_nodes == 4
    said = " ".join(capsys.readouterr().err.split())
    way = 'missing="NA", skip_invalid=True'
    assert f"ids: 2 such as NA were read as nodes; if NA means that there is no value: {way}" in said
    g = eg.read(path, missing="NA", skip_invalid=True, progress=False)
    assert sorted(pa.table(g.nodes())["node"].to_pylist()) == ["BW", "ZA"]
    # Among names it is none, and the refusal has a way for each meaning.
    path = write_edges(tmp_path / "f.csv", [("anna", "bruno"), ("carla", "NA")], header="from,to")
    with pytest.raises(eg.EverygraphError, match="to is NA, which stands for no value"):
        eg.read(path, progress=False)
    assert eg.read(path, ids="string", progress=False).num_nodes == 4
    assert eg.read(path, skip_invalid=True, progress=False).num_nodes == 2
    # No graph is made of no row.
    with pytest.raises(eg.EverygraphError, match="2 lines are not valid rows"):
        eg.read(write_edges(tmp_path / "g.csv", [(1, "x"), (2, "x")], header="from,to"), missing="x",
                skip_invalid=True, progress=False)
    # There the refusal has no way that leaves rows out, in a call that has it already or not.
    file = tmp_path / "g.parquet"
    pq.write_table(pa.table({"from": ["a", "b"], "to": pa.array([None, None], pa.string())}), file)
    for ask in ({}, {"skip_invalid": True}):
        with pytest.raises(eg.EverygraphError, match="2 rows are not valid") as e:
            eg.read(file, **ask, progress=False)
        assert "skip_invalid" not in str(e.value)
    # A wrong letter is seen; and the same call opens the file, where another value is another graph.
    for name, file in (("csv", path), ("parquet", tmp_path / "f.parquet")):
        if name == "parquet":
            pq.write_table(pa.table({"from": ["anna", "carla"], "to": ["bruno", "NA"]}), file)
        ask = {"out": tmp_path / f"{name}.eg", "skip_invalid": True}
        g = eg.read(file, missing="NA", **ask)
        assert "cells: 1 is NA and was read as empty" in " ".join(capsys.readouterr().err.split())
        assert g.num_nodes == 2 and not g._info.get("cached")
        assert eg.read(file, missing="NA", **ask, progress=False)._info["cached"]
        with pytest.raises(eg.OutputExists):
            eg.read(file, missing="Na", **ask, progress=False)
        eg.read(file, missing="Na", **ask, overwrite=True)
        said = " ".join(capsys.readouterr().err.split())
        assert "cells: 0 are Na, a value of missing=, in the columns that were read" in said
        # Several values are one set, and each has its count.
        g = eg.read(file, missing=["NA", "Na"], **ask, overwrite=True)
        said = " ".join(capsys.readouterr().err.split())
        assert "cells: 1 is NA and was read as empty" in said
        assert "cells: 0 are Na, a value of missing=, in the columns that were read" in said
        counts = {key: n for key, n in g._info["counts"].items() if key.startswith("missing")}
        assert counts == {"missing_cells.NA": 1, "missing_cells.Na": 0}
        assert eg.read(file, missing=("Na", "NA", "Na"), **ask, progress=False)._info["cached"]
    for wrong in ("", 9, ["NA", ""], ["NA", 9], b"NA"):
        with pytest.raises(ValueError, match="missing takes the word of a cell that has no value"):
            eg.read(path, missing=wrong)


def test_a_graph_file_is_not_read_as_a_table_and_the_refusal_opens_it(tmp_path):
    made = eg.read(write_edges(tmp_path / "e.csv", [(1, 2), (2, 3)], header="from,to"), out=tmp_path / "g.eg",
                   progress=False)
    with pytest.raises(eg.InvalidInput, match="it is a graph file of Everygraph") as raised:
        eg.read(tmp_path / "g.eg", progress=False)
    [way] = raised.value.ways_forward
    assert eval(way.python, {"eg": eg}).num_nodes == made.num_nodes == 3  # noqa: S307


@pytest.mark.parametrize("form", ["address", "UUID"])
def test_an_address_or_a_uuid_in_two_cases_is_one_node(tmp_path, capsys, form):
    import pyarrow.parquet as pq

    lower = [f"0x{i:040x}" if form == "address" else str(uuid.UUID(int=i << 80 | i)) for i in range(0xAB0, 0xAC0)]
    mixed = [i.upper().replace("0X", "0x") if at % 2 else i for at, i in enumerate(lower)]
    edges = list(zip(mixed, lower[1:] + lower[:1], strict=True))
    note = "ids: read in lowercase: one address in two cases is one node"
    path = write_edges(tmp_path / "e.csv", edges)
    pq.write_table(pa.table([list(ids) for ids in zip(*edges, strict=True)], ["a", "b"]), tmp_path / "e.parquet")
    for read in (path, tmp_path / "e.parquet"):
        g = eg.read(read)
        assert note in capsys.readouterr().err
        assert (g.num_nodes, g.num_edges) == (16, 16)
        assert sorted(pa.table(g.nodes())["node"].to_pylist()) == lower
        reached = pa.table(g.bfs(mixed[3], progress=False)).to_pylist()
        assert [row["node"] for row in reached if row["distance"] == 0] == [lower[3]]
        assert eg.read(read, ids="string", progress=False).num_nodes == 24
    # One name in one column, and the other says that all are addresses. With one in each, every
    # identifier is as it is written. None is refused.
    names = [("Exchange", lower[0]), (lower[0], "Exchange")]
    for named, is_joined, nodes in [(names[:1], True, {*lower}), (names, False, {*mixed, *lower})]:
        g = eg.read(write_edges(tmp_path / f"named_{len(named)}.csv", [*edges, *named]))
        assert (note in capsys.readouterr().err) == is_joined
        assert {*nodes, "Exchange"} == set(pa.table(g.nodes())["node"].to_pylist())


def test_an_identifier_that_starts_with_a_zero_is_text_or_refused(tmp_path, capsys, validate):
    # The words are those of the command line.
    path = write_edges(tmp_path / "zips.csv", [("00100", "20121"), ("20121", "100")], header="zip_from,zip_to")
    g = eg.read(path)
    assert "ids       text (00100 starts with a zero: as an integer it would be 100)" in capsys.readouterr().err
    assert pa.table(g.nodes())["node"].to_pylist() == ["00100", "20121", "100"]
    # After the lines that choose the type.
    late = write_edges(tmp_path / "late.csv", [(i, i + 1) for i in range(200)] + [("00100", 7)])
    with pytest.raises(eg.InvalidInput) as e:
        eg.read(late, progress=False)
    text = " ".join(str(e.value).split())
    assert "late.csv: some identifiers do not fit their column." in text
    assert "late.csv:202 00100 starts with a zero: as an integer it would be 100 1 identifier in all." in text
    assert 'ids="string")' in e.value.ways_forward[0].python, e.value.ways_forward
    assert e.value.problems[0]["line"] == 202 and e.value.invalid_rows == 1
    validate(e.value.to_dict(), "urn:everygraph:schema:error:1")
    assert eg.read(late, ids="string", progress=False).num_nodes == 202


@pytest.mark.parametrize(
    ("text", "reason", "way"),
    [
        (
            "%%MatrixMarket matrix coordinate real general\n4 9 3\n1 2 1\n2 3 1\n4 9 1\n",
            "it is a Matrix Market file, which is not read yet",
            "remove the lines that start with % and the line of sizes after them",
        ),
    ],
)
def test_a_format_that_looks_like_an_edge_list_is_refused(tmp_path, validate, text, reason, way):
    # The words are those of the command line.
    path = tmp_path / "edges"
    path.write_text(text, encoding="utf-8")
    with pytest.raises(eg.InvalidInput) as e:
        eg.read(path, progress=False)
    assert e.value.reason == reason and e.value.message == f"Cannot read {path}: {reason}."
    assert [w.python for w in e.value.ways_forward] == [way]
    validate(e.value.to_dict(), "urn:everygraph:schema:error:1")
    assert list(tmp_path.iterdir()) == [path]


def test_gzip_input(tmp_path):
    plain = write_edges(tmp_path / "e.csv", [(i, i + 1) for i in range(100)])
    packed = tmp_path / "e.csv.gz"
    packed.write_bytes(gzip.compress(plain.read_bytes()))
    g = eg.read(packed, out=tmp_path / "e.eg", progress=False)
    assert (g.num_nodes, g.num_edges) == (101, 100)
    assert not list(tmp_path.glob(".everygraph-*"))


def test_invalid_rows_are_reported_with_their_lines(tmp_path, validate):
    path = tmp_path / "bad.csv"
    path.write_text("a,b\n1,2\n3\n4,5\n", encoding="utf-8")
    with pytest.raises(eg.InvalidInput) as e:
        eg.read(path, progress=False)
    assert e.value.invalid_rows == 1
    assert e.value.problems[0]["line"] == 3
    assert str(e.value).endswith("Nothing was written.")
    validate(e.value.to_dict(), "urn:everygraph:schema:error:1")


def test_a_damaged_file_is_corrupt(tmp_path):
    path = write_edges(tmp_path / "e.csv", [(1, 2), (2, 3)])
    eg.read(path, out=tmp_path / "e.eg", progress=False)
    data = bytearray((tmp_path / "e.eg").read_bytes())
    data[5000] ^= 0xFF
    (tmp_path / "bad.eg").write_bytes(bytes(data))
    with pytest.raises(eg.CorruptFile):
        eg.open(tmp_path / "bad.eg")
    (tmp_path / "text.eg").write_text("not a graph", encoding="utf-8")
    with pytest.raises(eg.CorruptFile):
        eg.open(tmp_path / "text.eg")


# Each public attribute of `Graph`, as a test calls it: `n` is an identifier.
GRAPH = {
    "bfs": lambda g, n: g.bfs(n, progress=False),
    "communities": lambda g, n: g.communities(progress=False),
    "common_neighbors": lambda g, n: g.common_neighbors(n, n),
    "components": lambda g, n: g.components(strong=True, progress=False),
    "degrees": lambda g, n: g.degrees([n], progress=False),
    "directed": lambda g, n: g.directed,
    "edges_between": lambda g, n: g.edges_between([n], g.nodes()),
    "explain": lambda g, n: g.explain("bfs", source=n).operation,
    "file": lambda g, n: g.file,
    "has_edge": lambda g, n: g.has_edge(n, n),
    "kcore": lambda g, n: g.kcore(progress=False),
    "khop": lambda g, n: g.khop(n, k=2),
    "neighbors": lambda g, n: g.neighbors(n),
    "nodes": lambda g, n: g.nodes(),
    "num_edges": lambda g, n: g.num_edges,
    "num_nodes": lambda g, n: g.num_nodes,
    "pagerank": lambda g, n: g.pagerank(personalize=[n], progress=False),
    "top": lambda g, n: g.top("degree", progress=False),
    "triangles": lambda g, n: g.triangles(progress=False),
}


@pytest.mark.parametrize("name", [lambda i: i * 7919, lambda i: f"node-{i}"], ids=["integers", "texts"])
def test_each_method_on_a_damaged_file_gives_its_value_or_the_name_of_the_section(name, tmp_path, validate):
    """With a bit changed in each block of a section, for each section of a graph file: each
    method of `Graph` gives, and its table shows, what it does on the whole file, or
    `CorruptFile` with the path and the section, as often as it is called; a call that
    fails keeps nothing in the file. No section is one that no method checks."""
    sys.path.insert(0, str(ROOT / "tools"))
    from eg_container import open_container

    assert set(GRAPH) == {n for n in dir(eg.Graph) if not n.startswith("_")}, "a new method is called here too"
    rng = random.Random(1141)
    rows = [(name(i % 5000), f"{name(rng.randrange(5000))},{rng.randrange(1, 9)}") for i in range(20_000)]
    path = write_edges(tmp_path / "e.csv", rows, header="a,b,weight")
    eg.read(path, out=tmp_path / "e.eg", directed=True, progress=False)
    whole = (tmp_path / "e.eg").read_bytes()
    damaged = tmp_path / "damaged.eg"

    def opened(data: bytes) -> eg.Graph:
        # A new file each time: a graph of the one before may still map its bytes.
        damaged.unlink(missing_ok=True)
        damaged.write_bytes(data)
        return eg.open(damaged)

    values = {method: repr(call(opened(whole), name(4321))) for method, call in GRAPH.items()}
    for section, _, _, offset, length, *_ in open_container(io.BytesIO(whole))[3]:
        data = bytearray(whole)
        for at in range(offset, offset + length, 4096):
            data[at] ^= 1
        found = 0
        for method, call in GRAPH.items():
            errors = []
            for _ in range(2):
                value = None
                try:
                    value = call(eg.open(damaged) if errors else opened(data), name(4321))
                    assert repr(value) == values[method], (section, method)
                    break
                except eg.CorruptFile as e:
                    errors.append(e)
                    # A result whose identifiers cannot be shown is right, and is kept.
                    assert value is not None or damaged.read_bytes() == data, (section, method)
            assert len(errors) != 1, (section, method)
            for error in errors:
                document = error.to_dict()
                assert (document["path"], document["section"]) == (str(damaged), section), method
                assert "are not those that were written" in " ".join(str(error).split())
                validate(document, "urn:everygraph:schema:error:1")
            found += bool(errors)
        assert found, f"no method reads the section {section}"


def test_a_table_whose_identifiers_are_damaged_names_the_section_and_writes_no_file(tmp_path):
    """A table reads its identifiers when it is shown or written, long after its call."""
    sys.path.insert(0, str(ROOT / "tools"))
    from eg_container import open_container

    path = write_edges(tmp_path / "e.csv", [(f"n{i}", f"n{i + 1}") for i in range(100)])
    eg.read(path, out=tmp_path / "e.eg", progress=False)
    data = bytearray((tmp_path / "e.eg").read_bytes())
    at = next(offset for name, _, _, offset, *_ in open_container(io.BytesIO(bytes(data)))[3] if name == "ids.keys")
    data[at] ^= 1
    (tmp_path / "bad.eg").write_bytes(data)
    table = eg.open(tmp_path / "bad.eg").nodes()
    before = sorted(tmp_path.iterdir())
    for call in (repr, lambda table: table.write(tmp_path / "nodes.csv")):
        with pytest.raises(eg.CorruptFile) as refused:
            call(table)
        assert (refused.value.path, refused.value.section) == (str(tmp_path / "bad.eg"), "ids.keys")
    assert str(refused.value).endswith("Nothing was written.")
    assert sorted(tmp_path.iterdir()) == before


def test_a_file_of_another_version_is_refused_with_both_numbers(tmp_path, validate):
    """A graph file of another number of the format, earlier or later, is not called
    damaged: the error has both numbers and says to build it again."""
    sys.path.insert(0, str(ROOT / "tools"))
    from eg_container import blake3_pure

    path = write_edges(tmp_path / "e.csv", [(1, 2), (2, 3)])
    g = eg.read(path, out=tmp_path / "e.eg", progress=False)
    number = re.search(r"\n  format    (\d+)\.(\d+): a later version may not open this file; keep your data$", repr(g))
    major, minor = map(int, number.groups())
    whole = (tmp_path / "e.eg").read_bytes()
    for other, wrote in [((major, minor - 1), "an earlier"), ((major, minor + 1), "a later")]:
        data = bytearray(whole)
        for block in (0, 4096):
            if data[block]:
                struct.pack_into("<HH", data, block + 12, *other)
                data[block + 96:block + 128] = blake3_pure(bytes(data[block:block + 96]))
        (tmp_path / "t.eg").write_bytes(data)
        with pytest.raises(eg.CorruptFile) as refused:
            eg.open(tmp_path / "t.eg")
        text = str(refused.value)
        assert f"{wrote} version of Everygraph wrote it." in text
        assert "has format {}.{}".format(*other) in text and f"reads format {major}.{minor} only" in text
        assert "build it again" in text and "is damaged" not in text
        validate(refused.value.to_dict(), "urn:everygraph:schema:error:1")


def test_a_refused_variable_leaves_the_process_budget_unset(tmp_path):
    """`EVERYGRAPH_MEMORY` above the machine is refused before it becomes the process's
    budget (P-16), so the process gets the default once the variable is fixed. A child
    process, since the budget of this one is already set."""
    import os

    script = (
        "import os, sys, everygraph as eg\n"
        "from everygraph import _graph, _native\n"
        "try:\n"
        "    eg.read(sys.argv[1], progress=False)\n"
        "except ValueError as e:\n"
        "    assert 'more than this machine' in str(e), e\n"
        "del os.environ['EVERYGRAPH_MEMORY']\n"
        "print(_native.process_budget(None), _graph._machine()[2])\n"
    )
    path = write_edges(tmp_path / "e.csv", [(1, 2)])
    env = {**os.environ, "EVERYGRAPH_MEMORY": "900TB"}
    done = subprocess.run([sys.executable, "-c", script, str(path)], env=env, capture_output=True, encoding="utf-8")
    assert done.returncode == 0, done.stderr
    budget, default = done.stdout.split()
    assert budget != str(900 * 10**12) and abs(int(budget) - int(default)) < 1 << 30, done.stdout


def test_system_errors_stay_python_errors(tmp_path):
    with pytest.raises(FileNotFoundError):
        eg.read(tmp_path / "missing.csv", progress=False)
    with pytest.raises(FileNotFoundError):
        eg.open(tmp_path / "missing.eg")


def test_wrong_arguments_are_type_and_value_errors(tmp_path, monkeypatch):
    path = write_edges(tmp_path / "e.csv", [(1, 2)])
    with pytest.raises(ValueError, match="duplicates"):
        eg.read(path, duplicates="many", progress=False)
    with pytest.raises(ValueError, match="ids takes 'auto' or 'uint64' or 'int64' or 'string', not 'hex'"):
        eg.read(path, ids="hex", progress=False)
    with pytest.raises(ValueError, match="time_unit takes 's' or 'ms' or 'us' or 'ns'"):
        eg.read(path, time=2, time_unit="h", progress=False)
    with pytest.raises(ValueError, match='time_unit="ms" is the unit of a time column: name it with time='):
        eg.read(path, time_unit="ms", progress=False)
    with pytest.raises(ValueError, match="not a size"):
        eg.read(path, memory="lots", progress=False)
    with pytest.raises(ValueError, match="more than this machine") as above:
        eg.read(path, memory="1000TB", progress=False)
    assert "memory='1000TB' asks for" in str(above.value) and "leave out memory=" in str(above.value)
    monkeypatch.setenv("EVERYGRAPH_MEMORY", "1000TB")
    with pytest.raises(ValueError, match="more than this machine") as above:
        eg.read(path, progress=False)
    # Its ways change the variable, where the budget was set.
    text = str(above.value)
    assert "EVERYGRAPH_MEMORY=1000TB asks for" in text and "leave out EVERYGRAPH_MEMORY" in text, text
    assert "memory=" not in text.replace("EVERYGRAPH_MEMORY=", ""), text
    # A variable that is not a size, in the words of the command line (`docs/ux-contract.md`, `UsageError`).
    monkeypatch.setenv("EVERYGRAPH_MEMORY", "lots")
    with pytest.raises(ValueError) as wrong:
        eg.read(path, progress=False)
    assert str(wrong.value) == "EVERYGRAPH_MEMORY=lots is not a size, such as 8GB.", wrong.value
    monkeypatch.delenv("EVERYGRAPH_MEMORY")
    with pytest.raises(ValueError, match="threads"):
        eg.read(path, threads=0, progress=False)
    with pytest.raises(TypeError):
        eg.read(path, progress="yes")
    for wrong in ({"source": 1.5}, {"weight": True}, {"comments": "no"}, {"skip_invalid": 1}):
        with pytest.raises(TypeError, match=f"^{next(iter(wrong))} takes .*, not "):
            eg.read(path, **wrong, progress=False)
    with pytest.raises(TypeError):
        eg.read(path, colour="blue")



def test_a_missing_column_is_invalid_input(tmp_path, validate):
    path = write_edges(tmp_path / "e.csv", [(1, 2)])
    with pytest.raises(eg.InvalidInput) as e:
        eg.read(path, weight="value", progress=False)
    # The text is wrapped at 80 columns, the path never cut.
    assert "it has no column named value." in " ".join(str(e.value).split())
    assert str(path) in str(e.value)
    assert not isinstance(e.value, ValueError) and e.value.column == "value"
    assert "The header has: a, b." in str(e.value)
    validate(e.value.to_dict(), "urn:everygraph:schema:error:1")


def test_a_folder_in_parquet_and_its_nodes_become_a_graph(tmp_path, capsys):
    # Written by the library that pandas writes with, in the style of Hive.
    import pyarrow as pa
    import pyarrow.parquet as pq

    rows = [("a", "b", 1.5, "2026-03-01"), ("b", "c", 2.0, "2026-03-01"), ("c", "a", 4.0, "2026-03-02")]
    source, target, value, day = (list(column) for column in zip(*rows))
    table = pa.table({"from": source, "to": target, "value": value, "day": day})
    pq.write_to_dataset(table, tmp_path / "moves", partition_cols=["day"])
    pq.write_table(pa.table({"kind": ["x", "y"], "id": ["lone", "b"]}), tmp_path / "people.parquet")
    text = tmp_path / "moves.csv"
    text.write_text("from,to,value,day\n" + "".join(",".join(map(str, row)) + "\n" for row in rows), encoding="utf-8")

    columns = {"weight": "value", "time": "day", "progress": False}
    g = eg.read(tmp_path / "moves", **columns)
    want = eg.read(text, **columns)
    assert g.num_edges == want.num_edges == 3
    assert g.pagerank(progress=False).to_arrow().equals(want.pagerank(progress=False).to_arrow())

    capsys.readouterr()
    g = eg.read(tmp_path / "moves", nodes=tmp_path / "people.parquet", node_id="id")
    assert (g.num_nodes, g.num_edges) == (4, 3)
    said = " ".join(capsys.readouterr().err.split())
    assert "2 Parquet files" in said and "2 rows of" in said, said
    degrees = g.degrees(progress=False).to_arrow().to_pydict()
    assert degrees["node"][0] == "lone" and degrees["degree"][0] == 0, degrees
    assert eg.read(f"{tmp_path}/moves/day=*-01/*.parquet", progress=False).num_edges == 2
    with pytest.raises(ValueError, match="give the table with nodes="):
        eg.read(tmp_path / "moves", node_id="id")


def test_rows_that_may_be_numbered_are_read_with_a_warning(tmp_path, validate):
    (tmp_path / "t.csv").write_text("source,target\n1,2,1217567877\n2,3,1217567878\n", encoding="utf-8")
    said = ("Column 1 was taken for row numbers: the first line has one name fewer. Ways forward: skip_lines=1, header=False, source=1, target=2, directed=True "
            "(if the last column has no name).")
    events = []
    for progress in [events.append, False]:
        with pytest.warns(RuntimeWarning) as caught:
            g = eg.read(tmp_path / "t.csv", progress=progress)
        assert [(str(w.message), w.filename) for w in caught] == [(said, __file__)]
        assert g.num_nodes == 4
    for event in events:
        validate(event, "urn:everygraph:schema:event:1")
    assert [(e["event"], e.get("code")) for e in events[:3]] == [
        ("plan", None), ("warning", "row-numbers"), ("phase", None)]
    note = {key: events[1][key] for key in ["code", "message", "why", "ways_forward", "continuing"]}
    assert events[0]["plan"]["detected"]["header"]["note"] == note
    # The options that it gives read the other table, with nothing said.
    g = eg.read(tmp_path / "t.csv", skip_lines=1, header=False, source=1, target=2, directed=True, progress=False)
    assert (g.num_nodes, g.num_edges, g.directed) == (3, 2, True)


@pytest.mark.parametrize(("codec", "name"), [("lz4", "LZ4"), ("brotli", "Brotli")])
def test_a_codec_that_is_not_read_has_the_way_to_write_it_again(tmp_path, validate, codec, name):
    import pyarrow as pa
    import pyarrow.parquet as pq

    path = tmp_path / "edges.parquet"
    pq.write_table(pa.table({"a": [1, 2], "b": [2, 3]}), path, compression=codec)
    with pytest.raises(eg.InvalidInput) as e:
        eg.read(path, progress=False)
    text = " ".join(str(e.value).split())
    assert f"its pages are compressed with {name}, which is not read" in text, text
    assert "(CODEC zstd)" in text, text
    validate(e.value.to_dict(), "urn:everygraph:schema:error:1")


def test_a_file_with_no_header_has_no_named_column(tmp_path, validate):
    # Naming a column does not make the first line of data a header.
    path = tmp_path / "h.txt"
    path.write_text("1 2 5\n2 3 6\n3 1 7\n", encoding="utf-8")
    with pytest.raises(eg.InvalidInput) as e:
        eg.read(path, weight="w", progress=False)
    text = " ".join(str(e.value).split())
    assert "it has no header, so there is no column named w." in text, text
    assert "The header has" not in text and "add a header line" in text, text
    validate(e.value.to_dict(), "urn:everygraph:schema:error:1")


def test_a_directory_is_no_graph(tmp_path):
    with pytest.raises(IsADirectoryError):
        eg.open(tmp_path)


@pytest.mark.skipif(sys.platform == "win32" or os.geteuid() == 0, reason="needs a user that a file's mode holds")
def test_system_errors_keep_their_class(tmp_path, validate):
    path = write_edges(tmp_path / "e.csv", [(1, 2)])
    eg.read(path, out=tmp_path / "e.eg", progress=False)
    # A scratch directory that cannot be written is refused before the work, as an output is:
    # the `error` event of the IoError document, not a stop (G-16).
    locked = tmp_path / "locked"
    locked.mkdir(mode=0o500)
    events = []
    with pytest.raises(PermissionError):
        eg.read(path, out=tmp_path / "other.eg", temp_dir=locked, progress=events.append)
    for event in events:
        validate(event, "urn:everygraph:schema:event:1")
    assert [event["event"] for event in events] == ["error"]
    assert events[0]["error"]["error"] == "IoError" and events[0]["error"]["path"] == str(locked)
    locked.rmdir()
    for locked in (path, tmp_path / "e.eg"):
        locked.chmod(0)
    with pytest.raises(PermissionError):
        eg.read(path, out=tmp_path / "other.eg", progress=False)
    with pytest.raises(PermissionError):
        eg.open(tmp_path / "e.eg")


def test_the_budget_refuses_before_any_work(tmp_path, validate):
    path = write_edges(tmp_path / "e.csv", [(i, i + 1) for i in range(1000)])
    events = []
    with pytest.raises(eg.InsufficientBudget) as e:
        eg.read(path, out=tmp_path / "e.eg", memory="1MB", progress=events.append)
    assert e.value.budget_bytes == 10**6
    # The build's estimate is not the exact smallest budget.
    assert e.value.smallest_budget_bytes is None
    assert not (tmp_path / "e.eg").exists()
    # The plan refused, then the refusal (G-16), of the same figures.
    for event in events:
        validate(event, "urn:everygraph:schema:event:1")
    assert [event["event"] for event in events] == ["plan", "error"]
    plan, error = events[0]["plan"], events[1]["error"]
    assert plan["operation"] == "ingest" and plan["fits"] is False
    assert error == e.value.to_dict()
    for key in ("needs_bytes", "budget_bytes", "smallest_budget_bytes"):
        assert plan["refusal"][key] == error[key]
    # The least on one thread first, then on all the threads when the two round apart
    # (P-14), each with the threads as they were asked. Each way reaches the build's cut,
    # where it completes, or is refused with the exact smallest budget (P-22), which works.
    for way in e.value.ways_forward:
        assert way.python.startswith("eg.read(") and "memory=" in way.python
        assert "threads" not in way.python
        assert way.needs_bytes > 10**6
        try:
            g = eg.read(path, memory=way.needs_bytes, progress=False)
        except eg.InsufficientBudget as at_cut:
            assert at_cut.when == "checkpoint"
            assert at_cut.smallest_budget_bytes > way.needs_bytes
            g = eg.read(path, memory=at_cut.smallest_budget_bytes, progress=False)
        assert g.num_edges == 1000


def test_threads_is_the_most_a_read_takes(tmp_path, validate):
    """`threads` is not a demand (P-14): a read in a budget that does not hold them all
    goes on with fewer, and its plan has both numbers with what all of them need, at which
    it takes them all."""
    path = write_edges(tmp_path / "e.csv", [(i, i + 1_000_000) for i in range(250_000)])

    def budget(memory):
        events = []
        g = eg.read(path, out=tmp_path / "e.eg", overwrite=True, memory=memory, threads=8, progress=events.append)
        assert g.num_edges == 250_000
        plan = next(e for e in events if e["event"] == "plan")
        validate(plan, "urn:everygraph:schema:event:1")
        return plan["plan"]["budget"]

    fewer = budget("40MB")
    assert 1 < fewer["threads"] < fewer["threads_asked"] == 8
    need = fewer["threads_asked_need_bytes"]
    assert need > 40 * 10**6
    all_of_them = budget(need)
    assert all_of_them["threads"] == all_of_them["threads_asked"] == 8
    assert "threads_asked_need_bytes" not in all_of_them


def test_a_read_reports_the_peak_of_its_build(tmp_path):
    # The build reserves from its own budget, admitted beside the read's. It holds a count
    # and an index entry per node together, 16 bytes: the plan's least holder of its
    # counting stage. The plan's least itself holds the memory outside the ledger too,
    # which no ledger's peak counts.
    nodes = 40_000
    path = write_edges(tmp_path / "e.csv", [(i, i + nodes // 2) for i in range(nodes // 2)])
    events = []
    g = eg.read(path, out=tmp_path / "e.eg", memory="1GB", progress=events.append)
    assert g.num_nodes == nodes
    phases = [e for e in events if e["event"] == "phase"]
    assert phases[-1]["peak_memory_bytes"] >= 16 * nodes, phases[-1]
    assert g._info["peak_memory_bytes"] >= phases[-1]["peak_memory_bytes"]


def test_a_stopped_call_ends_its_events_with_a_stop(tmp_path, validate):
    path = write_edges(tmp_path / "e.csv", [(1, 2), (2, 3)])
    events = []

    def fail(event):
        events.append(event)
        if event["event"] == "phase" and event["state"] == "done":
            raise RuntimeError("stop here")

    with pytest.raises(RuntimeError):
        eg.read(path, progress=fail)
    assert events[-1]["event"] == "stopped" and events[-1]["stopped"]["reason"] == "exception"
    for event in events:
        validate(event, "urn:everygraph:schema:event:1")


def test_progress_events_follow_the_event_schema(tmp_path, validate):
    path = write_edges(tmp_path / "e.csv", [(i, (i * 7) % 50) for i in range(1, 200)])
    events = []
    g = eg.read(path, out=tmp_path / "e.eg", progress=events.append)
    assert events, "the build reports its phases"
    for event in events:
        validate(event, "urn:everygraph:schema:event:1")
    finals = [e["name"] for e in events if e.get("state") == "done"]
    assert finals == ["reading", "identifiers", "building", "checking"]
    # A phase's time runs from the end of the one before it: the lines add up.
    done = [e for e in events if e.get("state") == "done"]
    for before, after in zip(done, done[1:]):
        assert after["elapsed_seconds"] == after["t"] - before["t"], (before, after)
    assert len({e["job"] for e in events}) == 1
    # The plan admitted first, with the build's own holders; the result last (G-16).
    assert (events[0]["event"], events[-1]["event"]) == ("plan", "result")
    plan = events[0]["plan"]
    assert [p["name"] for p in plan["phases"]] == finals
    assert {h["stage"] for h in plan["holders"]} == {"identifiers", "counting", "filling", "writing"}
    assert plan["input"]["rows"] == {"value": 199, "low": 199, "high": 199, "basis": "exact"}
    assert plan["output"]["path"] == str(tmp_path / "e.eg") and plan["fits"] is True
    result = events[-1]
    assert result["output"] == {"path": str(g.file), "kind": "graph", "bytes": g.file.stat().st_size}
    assert (result["counts"]["nodes"], result["counts"]["edges"]) == (g.num_nodes, g.num_edges)


@pytest.mark.parametrize("compressed", [False, True])
def test_each_phase_of_a_read_counts_to_its_end_in_its_unit(tmp_path, validate, compressed):
    """G-17, G-21: `reading` counts the bytes of the input, and of its plain text where it is
    compressed; `checking` those that it reads of the graph file; `identifiers` its identifiers. The sources of
    truth are the sizes of the files and the nodes of the graph. It fails when a phase says another
    unit, goes back, or ends before its total."""
    text = "".join(f"name-{i % 40_000} name-{i * 7 % 40_000}\n" for i in range(200_000)).encode()
    path = tmp_path / ("e.txt.gz" if compressed else "e.txt")
    path.write_bytes(gzip.compress(text) if compressed else text)
    events = []
    g = eg.read(path, out=tmp_path / "e.eg", threads=1, progress=events.append)
    for event in events:
        validate(event, "urn:everygraph:schema:event:1")
    phases = {}
    for event in events:
        if event["event"] == "phase":
            phases.setdefault(event["name"], []).append(event)
    units = {name: {event["unit"] for event in told} for name, told in phases.items()}
    assert units == {"reading": {"bytes"}, "identifiers": {"identifiers"}, "building": {"parts"}, "checking": {"bytes"}}
    for name, told in phases.items():
        done = [event["done"] for event in told]
        assert done == sorted(done) and done[0] == 0, (name, done)
        assert all(event["fraction"] is None or event["fraction"] < 1 for event in told[:-1]), name
    ends = {name: told[-1] for name, told in phases.items()}
    read = len(text) + (path.stat().st_size if compressed else 0)
    assert (ends["reading"]["done"], ends["reading"]["total"]) == (read, read)
    checked = ends["checking"]
    assert g.file.stat().st_size <= checked["done"] == checked["total"] < 2 * g.file.stat().st_size
    assert ends["identifiers"]["done"] == g.num_nodes <= ends["identifiers"]["total"] <= 1.07 * g.num_nodes


def test_a_read_that_its_disk_cannot_take_is_refused_before_it(on_a_small_disk, tmp_path, validate):
    """P-5: the weights of a graph take no less than 8 bytes each, twice, and here that is more than the disk of its
    file has. The class, the attributes and the document are those of the command, the plan says that it does not fit,
    and nothing is written. The sources of truth are the free bytes that the system says and the size of the graph on
    a disk that has room. It fails when a read has no check of its disk, or makes its scratch before it."""
    rows = [f"{i % 700},{i * 37 % 701},{i % 9}.5" for i in range(20_000)]
    (tmp_path / "e.csv").write_text("source,target,weight\n" + "\n".join(rows) + "\n", encoding="utf-8")
    disk, (free, whole, events, refused, left) = on_a_small_disk("""
import json, pathlib, shutil, sys
import everygraph as eg
disk, home = map(pathlib.Path, sys.argv[1:])
ask = {"weight": "weight", "directed": True}
whole = eg.read(home / "e.csv", out=home / "e.eg", progress=False, **ask).file.stat().st_size
events = []
try:
    eg.read(home / "e.csv", out=disk / "e.eg", temp_dir=home, progress=events.append, **ask)
except eg.InsufficientDisk as e:
    print(json.dumps([shutil.disk_usage(disk).free, whole, events, e.to_dict() | {"text": str(e)},
                      [p.name for at in (disk, home) for p in at.iterdir()]]))
""")
    assert (refused["error"], refused["step"], refused["path"]) == ("InsufficientDisk", "ingest", f"{disk}/e.eg")
    assert free == refused["available_bytes"] < refused["needs_bytes"] <= whole
    said = refused["text"]
    assert "e.eg takes at least " in said and 'out="FILE"' in said and said.endswith("Nothing was written.")
    for event in events:
        validate(event, "urn:everygraph:schema:event:1")
    assert [event["event"] for event in events] == ["plan", "error"]
    assert events[0]["plan"]["fits"] is False
    assert events[0]["plan"]["refusal"]["needs_bytes"] == refused["needs_bytes"]
    assert sorted(name for name in left if name != "disk") == ["e.csv", "e.eg"]


def test_a_long_read_of_a_compressed_input_says_twice_what_it_needs(tmp_path, monkeypatch, capsys):
    """P-7: before its plain copy is there its plan is a guess and says so, and then the line is said again, with what
    the same rows in a plain file need: that plan is the source of truth, but for the scratch, which has the copy. It
    fails when a guess is said as a measurement, or when the figures of the second plan are not said."""
    from everygraph import _progress

    monkeypatch.setattr(_progress._native, "long", lambda _: True)
    # Rows that come again: they compress to less than the guess has it.
    text = "".join(f"{i % 97} {i % 89}\n" for i in range(20_000)).encode()
    (tmp_path / "e.txt").write_bytes(text)
    (tmp_path / "e.txt.gz").write_bytes(gzip.compress(text))
    needs = {}
    for name in ("e.txt", "e.txt.gz"):
        eg.read(tmp_path / name, out=tmp_path / f"{name}.eg")
        lines = capsys.readouterr().err.splitlines()
        needs[name] = [(re.split(" [·|] ", line), after) for line, after in itertools.pairwise(lines)
                       if line.startswith("  needs ")]
    [(plain, _)] = needs["e.txt"]
    (guess, says_so), (known, after) = needs["e.txt.gz"]
    assert says_so == "            a guess until the input is decompressed"
    assert after.startswith("  reading "), after
    assert [known[0], known[2]] == [plain[0], plain[2]] != [guess[0], guess[2]]
    assert "about" in known[1] and known[1] not in (plain[1], guess[1])


def test_a_read_refused_at_its_cut_ends_its_events_with_the_refusal(tmp_path, validate):
    """P-22, G-16: a budget that admits a read, and cannot hold what the read counted at its
    cut, ends its events with the refusal at the checkpoint, which has the exact smallest
    budget, of a directed graph too: the cut counted both directions. That budget works."""
    # The first rows show no node with many edges, and 1,500,000 rows of node 0 follow:
    # only the cut knows its list, the longest.
    rows = [(i % 100_000, (i * 7_919 + 1) % 100_000) for i in range(250_000)]
    rows += [(0, i % 100_000) for i in range(1_500_000)]
    path = write_edges(tmp_path / "hub.csv", rows)
    for directed in (False, True):

        def read(memory):
            events = []
            try:
                eg.read(path, directed=directed, memory=memory, threads=1, progress=events.append)
            except eg.InsufficientBudget as e:
                return e, events
            return None, events

        # Refused before any work, and at the cut in the least admitted.
        refused, _ = read(10**6)
        assert "when" not in refused.to_dict()
        budget = refused.ways_forward[-1].needs_bytes
        refused, events = read(budget)
        assert refused.when == "checkpoint"
        for event in events:
            validate(event, "urn:everygraph:schema:event:1")
        assert (events[0]["event"], events[-1]["event"]) == ("plan", "error")
        assert events[0]["plan"]["fits"] is True
        error = events[-1]["error"]
        assert error == refused.to_dict() and error["when"] == "checkpoint"
        assert error["smallest_budget_bytes"] == error["needs_bytes"] > budget
        assert read(error["smallest_budget_bytes"])[0] is None


def test_a_reservation_refused_during_a_read_is_a_refusal_at_a_checkpoint(tmp_path, validate):
    """P-22, M-5: memory that the ledger refuses once the read has begun has the document of
    a refusal at a checkpoint, of the operation `ingest`: what the build held and asked for,
    and no smallest budget, which the run does not know. Nothing is written."""
    from everygraph import _errors, _native

    fields = {"step": "item counts", "needs_bytes": 4_000_000, "available_bytes": 1_000_000,
              "budget_bytes": 40_000_000, "kind": "overrun", "operation": "ingest"}
    with pytest.raises(eg.InsufficientBudget) as e:
        with _errors.translated("read", 'eg.read("e.csv")', written=True):
            raise _native.NativeError("InsufficientBudget", fields)
    document = e.value.to_dict()
    validate(document, "urn:everygraph:schema:error:1")
    assert e.value.when == document["when"] == "checkpoint"
    assert (document["step"], document["needs_bytes"], document["budget_bytes"]) == ("ingest", 43_000_000, 40_000_000)
    assert document["smallest_budget_bytes"] is None and document["changed"] is False
    assert document["message"] == "read() needs at least 43.0 MB; the budget is 40.0 MB."
    (way,) = e.value.ways_forward
    assert way.python == 'eg.read("e.csv", memory="100MB")' and way.needs_bytes >= 43_000_000
    assert str(e.value).splitlines()[-1] == "Nothing was written."


@pytest.mark.skipif(not pathlib.Path("/dev/shm").is_dir(), reason="needs a file system held in memory")
def test_a_plain_copy_in_scratch_held_in_memory_is_in_every_plan_and_in_the_peak(tmp_path, validate):
    """P-18, P-22: scratch in memory counts against the budget. The plain copy of a compressed
    input is known only once it is written, so a read that cannot hold it beside its build is
    refused then, with a disk as the first way forward, and leaves nothing there. The budgets
    named lead to the graph, and the copy is in what the read held."""
    path, text = tmp_path / "repeated.csv.gz", b"1,2\n" * 10_000_000
    path.write_bytes(gzip.compress(text))
    refusals, memory = [], 1_000_000
    with tempfile.TemporaryDirectory(dir="/dev/shm") as scratch:
        while True:
            events = []
            try:
                g = eg.read(path, memory=memory, threads=1, temp_dir=scratch, progress=events.append)
            except eg.InsufficientBudget as e:
                validate(events[-1], "urn:everygraph:schema:event:1")
                error = events[-1]["error"]
                assert error == e.to_dict() and error["budget_bytes"] == memory
                assert "temp_dir=" in error["ways_forward"][0]["python"]
                assert not list(pathlib.Path(scratch).iterdir())
                refusals.append(error)
                memory = error["ways_forward"][-1]["needs_bytes"]
                assert memory > error["budget_bytes"]
            else:
                break
        assert not list(pathlib.Path(scratch).iterdir())
    before, copied = refusals
    assert "when" not in before and copied["when"] == "checkpoint"
    assert copied["needs_bytes"] > len(text) and copied["cause"]["copy"]["bytes"] == len(text)
    assert g._info["peak_memory_bytes"] > len(text)


def test_a_read_alone_does_not_say_that_others_hold_its_header(tmp_path):
    """ADR 0031, "The guarantee of memory": what others hold of the process's budget is none of
    this read's own, whose header is in its budget from the opening on."""
    path = tmp_path / "wide.csv"
    path.write_text(f"source,target,{'n' * 300_000}\n1,2,3\n", encoding="utf-8")
    script = (
        "import sys, everygraph as eg\n"
        "try:\n"
        "    eg.read(sys.argv[1], memory='18MB', threads=1, progress=False)\n"
        "except eg.InsufficientBudget as e:\n"
        "    print(e)\n"
    )
    said = subprocess.run([sys.executable, "-c", script, str(path)], capture_output=True, encoding="utf-8",
                          check=True).stdout
    assert "the budget is 18.0 MB" in " ".join(said.split()) and "Other graphs" not in said, said


def test_ctrl_c_is_a_plain_keyboard_interrupt_and_leaves_no_file(tmp_path, monkeypatch, capsys):
    import _thread

    from everygraph import _progress

    path = write_edges(tmp_path / "big.csv", [(i, (i * 7919) % 200_000) for i in range(400_000)])
    events = []

    def interrupt(event):
        events.append(event)
        if event.get("name") == "building" and event.get("state") == "running":
            _thread.interrupt_main()

    with pytest.raises(KeyboardInterrupt):
        eg.read(path, out=tmp_path / "big.eg", progress=interrupt)
    assert not (tmp_path / "big.eg").exists()
    stop = events[-1]["stopped"]
    assert (stop["reason"], stop["during"], stop["kept"]) == ("interrupt", "building", ["reading", "identifiers"])
    assert stop["discard"] == [stop["scratch"]["path"]]
    # What finished phases kept stays for the same call, which continues from it and
    # leaves nothing (docs/ux-contract.md § 5.1, C-3, C-9).
    events.clear()

    def fail(event):
        events.append(event)
        if event.get("name") == "building" and event.get("state") == "running":
            raise RuntimeError("stop here")

    with pytest.raises(RuntimeError, match="stop here"):
        eg.read(path, out=tmp_path / "big.eg", progress=fail)
    assert [e["name"] for e in events if e.get("state") == "kept"] == ["reading", "identifiers"]
    # Printed, the headline is followed by the line that says it continues, in place of
    # the summary and the plan block of a long read (§ 5.4, "On continuing").
    monkeypatch.setattr(_progress._native, "long", lambda _: True)
    capsys.readouterr()
    g = eg.read(path, out=tmp_path / "big.eg")
    said = capsys.readouterr().err.splitlines()
    assert said[0].startswith("big.csv · "), said
    assert said[1].startswith("  Continuing the run stopped "), said
    assert said[1].endswith(": the input has not changed since."), said
    assert not [line for line in said if line.startswith(("  ids", "  machine"))], said
    assert g.num_edges == 400_000 - 2  # rows 0 and 100,000 are loops
    assert sorted(p.name for p in tmp_path.iterdir()) == ["big.csv", "big.eg"]


def test_two_ctrl_c_end_the_process_at_once(tmp_path):
    """C-5. The first is raised in the progress function, with the second already pending:
    the call takes that one while it holds the first."""
    path = write_edges(tmp_path / "e.csv", [(1, 2), (2, 3)])
    script = (
        "import _thread, functools, signal, everygraph as eg\n"
        f"g = eg.read({str(path)!r}, progress=False)\n"
        # Two calls with no Python code between them, which would take the pending signal.
        "pending = functools.partial(_thread.interrupt_main)\n"
        "ctrl_c = functools.partial(signal.default_int_handler, signal.SIGINT, None)\n"
        "def twice(event):\n"
        "    if event['event'] == 'phase':\n"
        "        list(map(functools.partial.__call__, (pending, ctrl_c)))\n"
        "try:\n"
        "    g.pagerank(progress=twice)\n"
        "finally:\n"
        "    print('went on', flush=True)\n"
    )
    ran = subprocess.run([sys.executable, "-c", script], capture_output=True, encoding="utf-8")
    assert (ran.returncode, ran.stdout, ran.stderr) == (130, "", "")


def test_an_exception_of_the_progress_function_stops_the_call(tmp_path):
    path = write_edges(tmp_path / "e.csv", [(1, 2), (2, 3)])

    def fail(event):
        raise RuntimeError("stop here")

    with pytest.raises(RuntimeError, match="stop here"):
        eg.read(path, out=tmp_path / "e.eg", progress=fail)
    assert not (tmp_path / "e.eg").exists()
    eg.read(path, out=tmp_path / "e.eg", progress=False)
    before = (tmp_path / "e.eg").read_bytes()
    with pytest.raises(RuntimeError, match="stop here"):
        eg.read(path, out=tmp_path / "e.eg", directed=True, overwrite=True, progress=fail)
    assert (tmp_path / "e.eg").read_bytes() == before, "a stopped call changes nothing"
    assert sorted(p.name for p in tmp_path.iterdir()) == ["e.csv", "e.eg"]


def test_a_read_stopped_at_any_event_leaves_only_what_its_stop_names(tmp_path, validate):
    """C-2, C-3, G-18: stopped by its progress function at each event in turn, a read
    keeps the phases that ended up to that event (`reading` alone keeps nothing), leaves
    the graph in the way as it was and nothing beside it but what the stop event names,
    and the same call then continues from what was kept and leaves only its graph."""
    path = write_edges(tmp_path / "e.csv", [(i, (i * 7) % 300) for i in range(1, 3000)])
    out = tmp_path / "e.eg"
    eg.read(path, out=out, progress=False)
    before = out.read_bytes()
    stops = 0
    while True:
        events = []

        def stop_at(event, k=stops + 1):
            events.append(event)
            if len(events) == k:
                raise RuntimeError(k)

        try:
            eg.read(path, out=out, directed=True, overwrite=True, progress=stop_at)
        except RuntimeError:
            # Raised at the result event, the last, the read has ended (G-16).
            if events[-1]["event"] == "result":
                break
            stops += 1
        for event in events:
            validate(event, "urn:everygraph:schema:event:1")
        stop = events[-1]["stopped"]
        ended = [e["name"] for e in events[:stops] if e["event"] == "phase" and e["state"] == "done"]
        kept = [p for p in ended if p != "checking"] if "identifiers" in ended else []
        assert stop["kept"] == kept, f"event {stops}: {events[stops - 1]}"
        assert out.read_bytes() == before, f"event {stops}"
        left = sorted(pathlib.Path(p).name for p in stop["discard"])
        assert sorted(p.name for p in tmp_path.iterdir()) == sorted(["e.csv", "e.eg", *left]), f"event {stops}"
        assert (stop["partial"] is not None) == ("building" in kept), f"event {stops}"

        events.clear()
        eg.read(path, out=out, directed=True, overwrite=True, progress=events.append)
        assert [e["name"] for e in events if e.get("state") == "kept"] == kept, f"event {stops}"
        # The plan the run is admitted with comes first, and names the phases it keeps
        # (G-16, P-12).
        assert [p["name"] for p in events[0]["plan"]["phases"] if p["kept"]] == kept, f"event {stops}"
        assert sorted(p.name for p in tmp_path.iterdir()) == ["e.csv", "e.eg"], f"event {stops}"
        out.write_bytes(before)
    assert stops >= 8, "a begin and an end of each phase"


def test_weight_and_time_columns_are_read_and_part_of_the_graph(tmp_path, capsys):
    path = tmp_path / "t.csv"
    path.write_text("a,b,value,at\n1,2,0.5,3\n2,3,1.5,1\n1,2,2.0,2\n", encoding="utf-8")
    g = eg.read(path, out=tmp_path / "t.eg", weight="value", time="at")
    printed = capsys.readouterr().err
    assert "value → weight\n            at → time (whole numbers, as written; a unit: time_unit=\"ms\")\n" in printed
    assert (g.num_nodes, g.num_edges) == (3, 3)
    # The same input and options open the file; another weight column is another graph.
    again = eg.read(path, out=tmp_path / "t.eg", weight="value", time="at", progress=False)
    assert again._info.get("cached")
    with pytest.raises(eg.OutputExists):
        eg.read(path, out=tmp_path / "t.eg", weight="at", progress=False)


def test_a_weight_column_named_like_a_stored_one_is_refused(tmp_path):
    path = tmp_path / "s.csv"
    path.write_text("a,b,edges\n1,2,0.5\n", encoding="utf-8")
    with pytest.raises(eg.InvalidInput) as e:
        eg.read(path, weight="edges", duplicates="sum", progress=False)
    assert "two stored columns would be named edges" in " ".join(str(e.value).split())


def test_every_read_sends_its_plan_first_and_one_final_event(tmp_path, validate):
    """G-16 for every read: its events start with one `plan` and end with `result` or
    `error`, also for a compressed input, whose plan (the model's guess) comes before
    its `reading` phase, and for a read that its graph file serves, whose plan keeps
    every phase: it runs nothing, so it fits at every budget that opens the file, with
    the figures of the opening (§ 3.6, P-9). A refusal after the plan is at a
    checkpoint (P-22). A read that fails before it has a plan sends only its `error`."""
    plain = write_edges(tmp_path / "e.csv", [(i, (i * 7) % 50) for i in range(1, 200)])
    packed = tmp_path / "p.csv.gz"
    packed.write_bytes(gzip.compress(plain.read_bytes()))
    phases = ["reading", "identifiers", "building", "checking"]

    def read(*args, **keywords):
        events = []
        try:
            made = eg.read(*args, progress=events.append, **keywords)
        except eg.EverygraphError as e:
            made = e
        for event in events:
            validate(event, "urn:everygraph:schema:event:1")
        kinds = [event["event"] for event in events]
        assert kinds.count("plan") <= 1 and len({event["job"] for event in events}) == 1
        assert sum(kinds.count(last) for last in ("result", "error", "stopped")) == 1
        return made, events, [(e["event"], e.get("name"), e.get("state")) for e in events]

    # A compressed input: its plan first, then the copy of its plain text, part of `reading`.
    # Without `out` a small one stays in memory, as the model's guess of its plain size says.
    small = tmp_path / "q.csv.gz"
    small.write_bytes(packed.read_bytes())
    for source, out in ((packed, tmp_path / "p.eg"), (small, None)):
        g, events, kinds = read(source, out=out)
        assert kinds[0] == ("plan", None, None) and kinds[1] == ("phase", "reading", "running")
        assert kinds[-1] == ("result", None, None)
        assert [name for _, name, state in kinds if state == "done"] == phases
        plan = events[0]["plan"]
        assert plan["input"]["compression"] == "gzip" and plan["input"]["rows"]["basis"] == "model"
        assert plan["fits"] is True and plan["output"]["path"] == (None if out is None else str(out))
        assert events[-1]["output"]["path"] == plan["output"]["path"]
        assert (g.num_nodes, g.num_edges) == (events[-1]["counts"]["nodes"], events[-1]["counts"]["edges"])
    # Refused before any work: the plan refused, then the error.
    refused, events, kinds = read(packed, out=tmp_path / "r.eg", memory="1MB")
    assert isinstance(refused, eg.InsufficientBudget) and [k[0] for k in kinds] == ["plan", "error"]
    assert events[0]["plan"]["fits"] is False and not (tmp_path / "r.eg").exists()
    assert "when" not in events[-1]["error"]
    least = events[-1]["error"]["needs_bytes"]
    # The same read again: the file serves it. Its plan keeps every phase, and no phase runs:
    # it fits also below the least of the build, and its figures are exact, those of the opening.
    exact = {key: {"relative": 0.0, "absolute": 0} for key in ("peak_memory_bytes", "scratch_bytes", "output_bytes")}
    for source in (packed, plain):
        first = eg.read(source, out=tmp_path / "c.eg", overwrite=True, progress=False)
        size = (tmp_path / "c.eg").stat().st_size
        for memory in (None, least - 1):
            g, events, kinds = read(source, out=tmp_path / "c.eg", memory=memory)
            assert g._info["cached"] and kinds == [("plan", None, None), *[("phase", p, "kept") for p in phases],
                                                   ("result", None, None)]
            plan, result = events[0]["plan"], events[-1]
            assert [(p["name"], p["kept"]) for p in plan["phases"]] == [(p, True) for p in phases]
            assert plan["output"]["path"] == str(tmp_path / "c.eg") == result["output"]["path"]
            assert result["output"]["bytes"] == size
            assert result["counts"] == {"nodes": first.num_nodes, "edges": first.num_edges}
            assert result["scratch_bytes"] == 0 and result["dropped"] == {}
            assert plan["fits"] is True and plan["refusal"] is None
            peak, scratch, output = (plan["estimate"][key] for key in exact)
            assert {e["basis"] for e in (peak, scratch, output)} == {"exact"}
            assert (scratch["value"], output["value"]) == (0, size)
            assert peak["value"] == sum(h["least_bytes"] for h in plan["holders"]) <= plan["budget"]["memory_bytes"]
            assert result["estimate_error"] == exact and 0 < result["peak_memory_bytes"] < peak["value"]
    # Refused after its plan: the copy of the plain text holds identifiers that the model's
    # guess does not count, so the build does not fit the least the plan named.
    keys = tmp_path / "keys.csv.gz"
    keys.write_bytes(gzip.compress("".join(f"node-{i:030},node-{i + 1:030}\n" for i in range(3000)).encode()))
    refused, events, kinds = read(keys, out=tmp_path / "k.eg", memory="1MB", threads=1)
    least = events[-1]["error"]["needs_bytes"]
    refused, events, kinds = read(keys, out=tmp_path / "k.eg", memory=least, threads=1)
    assert isinstance(refused, eg.InsufficientBudget) and events[0]["plan"]["fits"] is True
    assert kinds[1] == ("phase", "reading", "running") and kinds[-1] == ("error", None, None)
    error = events[-1]["error"]
    assert error["when"] == "checkpoint" and error["needs_bytes"] > least == error["budget_bytes"]
    # Its plan is of a sample of the copy, with its parts: what the copy showed against the
    # model's guess, then the words of P-13.
    copy, guessed = error["cause"]["copy"], 4 * keys.stat().st_size
    assert copy == {"input": str(keys), "bytes": len(gzip.decompress(keys.read_bytes())),
                    "guessed_bytes": guessed, "rows": 3000, "guessed_rows": guessed // 15}, copy
    assert error["message"].startswith(f"read() cannot go on: the plain copy of {keys} holds "), error["message"]
    assert ", so it needs " in error["message"] and error["cause"]["parts"]["holders"]
    assert error == refused.to_dict() and not (tmp_path / "k.eg").exists()
    # What it keeps, in its last line.
    last = " ".join(str(refused).split())
    assert re.search(r"Kept the plain copy in \S*\.everygraph-\w+: once there is room, make the same call "
                     r"again\.$", last), last
    # The job keeps the copy for the read that follows the way forward (C-8), which removes it.
    [scratch] = tmp_path.glob(".everygraph-*")
    assert sorted(f.name for f in scratch.iterdir() if f.name != "holder") == ["lock", "manifest.json", "plain"]
    assert (scratch / "plain").read_bytes() == gzip.decompress(keys.read_bytes())
    written = (scratch / "plain").stat().st_mtime_ns

    # A stop while the copy is looked at keeps it too, and says so.
    def stop(event):
        events.append(event)
        if event.get("name") == "reading":
            raise RuntimeError("stop here")
    events = []
    with pytest.raises(RuntimeError, match="stop here"):
        eg.read(keys, out=tmp_path / "k.eg", threads=1, progress=stop)
    assert events[-1]["stopped"]["kept"] == ["the plain copy"], events[-1]
    times = []

    def look(event):
        times.extend(p.stat().st_mtime_ns for p in tmp_path.glob(".everygraph-*/plain"))
    assert eg.read(keys, out=tmp_path / "k.eg", memory=error["ways_forward"][0]["needs_bytes"], threads=1,
                   progress=look).num_edges == 3000
    assert times and set(times) == {written}, "the copy is not written again"
    assert not list(tmp_path.glob(".everygraph-*"))
    # A row that does not parse fails the build: the plan first, the error last.
    bad = tmp_path / "bad.csv"
    bad.write_text("a,b\n1,2\n3\n4,5\n", encoding="utf-8")
    invalid, events, kinds = read(bad)
    assert isinstance(invalid, eg.InvalidInput) and (kinds[0][0], kinds[-1][0]) == ("plan", "error")
    assert events[-1]["error"] == invalid.to_dict()
    # No plan yet: an output in the way sends only its error.
    (tmp_path / "other.eg").write_text("not a graph", encoding="utf-8")
    in_the_way, events, kinds = read(plain, out=tmp_path / "other.eg")
    assert isinstance(in_the_way, eg.OutputExists) and [k[0] for k in kinds] == ["error"]
    # No job yet: an input that cannot be understood sends no event.
    events = []
    with pytest.raises(eg.InvalidInput):
        eg.read(bad, source="no such column", progress=events.append)
    assert events == []


def test_a_compressed_read_decides_its_output_once_before_its_plan(tmp_path):
    """Without `out`, a compressed input is built into `NAME.eg` when the model's guess
    of its plain text (4 times its size) is at least 100 MB, else in memory. The plan
    names that output, and the read keeps it whatever the plain text turns out to be
    (G-16: the event is the plan that runs)."""
    rng = random.Random(1)

    def read(name, rows):
        packed = tmp_path / f"{name}.csv.gz"
        text = "".join(f"{i},{i + 1},{pad}\n" for i, pad in enumerate(rows))
        packed.write_bytes(gzip.compress(f"a,b,pad\n{text}".encode(), 1))
        events = []
        g = eg.read(packed, temp_dir=tmp_path, progress=events.append)
        return g, events[0]["plan"], events[-1], len(text), packed.stat().st_size

    # More text than the guess: 100 MB of it in a small file. The graph stays in memory, and
    # what has the name of the file the read does not write is not in its way.
    (tmp_path / "low.eg").write_text("the user's file", encoding="utf-8")
    g, plan, result, plain, packed = read("low", ["x" * 1000] * 100_000)
    assert packed * 4 < 100_000_000 <= plain
    assert plan["output"]["path"] is None and result["output"]["path"] is None and g.file is None
    assert (tmp_path / "low.eg").read_text(encoding="utf-8") == "the user's file" and g.num_edges == 100_000
    # Less text than the guess: under 100 MB of it in a file of 25 MB or more. The graph is
    # written to the file the plan names.
    rows = [base64.b64encode(rng.randbytes(750)).decode() for _ in range(36_000)]
    g, plan, result, plain, packed = read("high", rows)
    assert plain < 100_000_000 <= packed * 4
    assert plan["output"]["path"] == result["output"]["path"] == str(tmp_path / "high.eg")
    assert g.file == tmp_path / "high.eg" and eg.open(g.file).num_edges == 36_000


def test_the_result_of_a_read_compares_its_peak_with_what_the_read_builds(tmp_path):
    """P-9: the estimate and the actual of a read's peak count the same memory, the
    build's own budget. The estimate is what the build's plans counted for that budget
    once the build counted (the most it held at its last cut, or what the plan made there
    counts ahead), not the budget: the same bytes at 200 MB and at 2 GB, where the build
    holds the same bytes, never below the peak, and below the budget less the memory
    outside the ledger, which the plan's own figure counts."""
    path = write_edges(tmp_path / "e.csv", [(i, (i * 7) % 500) for i in range(1, 5000)])
    figures = {}
    for memory, whole in (("200MB", 200_000_000), ("2GB", 2_000_000_000)):
        for threads in (1, 4):
            events = []
            eg.read(path, out=tmp_path / f"{memory}-{threads}.eg", memory=memory, threads=threads,
                    progress=events.append)
            plan, result = events[0]["plan"], events[-1]
            error = result["estimate_error"]["peak_memory_bytes"]
            said = plan["estimate"]["peak_memory_bytes"]
            assert said["value"] < said["high"] == whole and said["basis"] == "sampled"
            peak = result["peak_memory_bytes"]
            estimate = error["absolute"] + peak
            # On more threads, more memory is outside the ledger.
            ledger = whole - (16 + 2 * threads) * 2**20
            assert 0 < peak <= estimate < ledger, (memory, threads)
            assert error["relative"] == pytest.approx((peak - estimate) / peak)
            figures[memory, threads] = (peak, estimate)
    for threads in (1, 4):
        assert figures["200MB", threads] == figures["2GB", threads], threads


def test_a_served_read_that_cannot_open_its_file_offers_the_same_read(tmp_path):
    """A read that its graph file serves, in a budget that does not hold the open graph:
    the error names the budget as it was given, not the 0 B that the reserve leaves, and
    its way forward is the same read with more memory, `out`, the threads and every option
    included, which, evaluated as written, opens the file: the first refusal has the whole
    opening. Tried at the reserve of the process and about it, and at one byte below the
    budget that it names."""
    path = write_edges(tmp_path / "e.csv", [(i, (i * 7) % 5000) for i in range(1, 50_000)])
    out = tmp_path / "e.eg"
    eg.read(path, out=out, directed=True, duplicates="collapse", progress=False)
    stamp = out.stat().st_mtime_ns
    asked = dict(out=out, directed=True, duplicates="collapse")

    def refused(budget, threads):
        events = []
        with pytest.raises(eg.InsufficientBudget) as e:
            eg.read(path, **asked, memory=budget, threads=threads, progress=events.append)
        e = e.value
        assert [ev["event"] for ev in events] == ["error"], "no plan was sent"
        assert e.budget_bytes == budget and f"the budget is {eg._native.size(budget)}." in str(e)
        assert "the budget is 0 B" not in str(e)
        assert max(len(line) for line in str(e).splitlines()[:2]) <= 80
        return e

    for threads in (1, 4):
        call = (f'eg.read({json.dumps(str(path))}, directed=True, duplicates="collapse", '
                f'out={json.dumps(str(out))}, threads={threads}, memory=')
        # One thread opens the file.
        reserve = (16 + 2) * 2**20
        named = {refused(budget, threads).smallest_budget_bytes for budget in (reserve - 1, reserve, reserve + 1)}
        assert len(named) == 1, f"the smallest budget of one opening is one: {named}"
        smallest = named.pop()
        assert smallest > reserve + 1, "the file opened at the reserve"
        e = refused(smallest - 1, threads)
        way = e.ways_forward[0]
        assert way.python.startswith(call) and way.note == "the smallest budget that works", str(e)
        assert smallest <= way.needs_bytes and e.smallest_budget_bytes == smallest
        again = eval(way.python, {"eg": eg})  # noqa: S307 - the way as a user types it
        assert again._info["cached"] and again.num_nodes == 50_000
        for budget in (smallest, smallest + 1, 2 * smallest, 10**9):
            assert eg.read(path, **asked, memory=budget, threads=threads, progress=False)._info["cached"]
    assert out.stat().st_mtime_ns == stamp


def test_a_served_read_prints_its_input_and_its_notice_only(tmp_path, capsys):
    """A read that its graph file serves reads no input: it is short (P-3)."""
    path = write_edges(tmp_path / "e.csv", [(1, 2), (2, 3)])
    eg.read(path, out=tmp_path / "e.eg", progress=False)
    capsys.readouterr()
    eg.read(path, out=tmp_path / "e.eg")
    lines = capsys.readouterr().err.splitlines()
    assert not any(line.split()[-1:] == ["kept"] for line in lines), lines
    assert lines[-2] == "e.eg is up to date with e.csv: opened, not rebuilt."
    assert lines[-1].startswith("  reopen later: eg.open(")
