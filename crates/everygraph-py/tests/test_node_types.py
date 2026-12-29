# SPDX-License-Identifier: Apache-2.0 OR MIT
"""A table of two types of node: `node_types=`, and the names that go in and come out."""

from __future__ import annotations

import ast
import gzip
import random

import pyarrow as pa
import pyarrow.parquet as pq
import pytest
from conftest import write_edges

import everygraph as eg

RATINGS = [(1, 1), (1, 2), (2, 2), (3, 1)]
TYPES = ("user", "film")


def rows(table) -> list[tuple]:
    return [tuple(row.values()) for row in pa.table(table).to_pylist()]


@pytest.mark.parametrize("form", ["csv", "gz", "parquet"])
def test_two_types_that_share_their_numbers_are_two_sets_of_nodes(tmp_path, form):
    path = write_edges(tmp_path / "ratings.csv", RATINGS, header="user,film")
    if form == "gz":
        path = tmp_path / "ratings.csv.gz"
        path.write_bytes(gzip.compress((tmp_path / "ratings.csv").read_bytes()))
    elif form == "parquet":
        path = tmp_path / "ratings.parquet"
        pq.write_table(pa.table({"user": [u for u, _ in RATINGS], "film": [f for _, f in RATINGS]}), path)
    g = eg.read(path, node_types=TYPES, progress=False)
    assert (g.num_nodes, g.num_edges) == (5, 4)
    assert g._info["dropped"]["self_loops"] == 0
    named = pa.table(g.nodes())
    assert named.column_names[:2] == ["node_type", "node"]
    assert rows(named) == [("user", 1), ("user", 2), ("user", 3), ("film", 1), ("film", 2)]
    # The hops to each node, by its two names.
    assert {row[:3] for row in rows(g.bfs(("film", 1), progress=False))} == {
        ("film", 1, 0), ("user", 1, 1), ("user", 3, 1), ("film", 2, 2), ("user", 2, 3)}


@pytest.mark.parametrize("form", ["csv", "parquet"])
def test_the_types_are_those_of_the_columns_of_their_names(tmp_path, form):
    header = "film,user,rating"
    ratings = [(1, 7, 5), (2, 7, 4)]
    path = tmp_path / f"ratings.{form}"
    if form == "parquet":
        pq.write_table(pa.table(dict(zip(header.split(","), map(list, zip(*ratings)), strict=True))), path)
    else:
        path.write_text(f"{header}\n" + "".join(f"{f},{u},{r}\n" for f, u, r in ratings))

    def nodes(*types, **ends):
        g = eg.read(path, node_types=types, progress=False, **ends)
        return [row[:2] for row in rows(g.nodes())]

    assert nodes("user", "film") == [("user", 7), ("film", 1), ("film", 2)]
    assert nodes("film", "user") == [("film", 1), ("film", 2), ("user", 7)]
    assert nodes("film", "person") == [("film", 1), ("film", 2), ("person", 7)]
    assert nodes("user", "film", source="user") == nodes("user", "film")
    for types, ends, way in [(("user", "movie"), {}, ("movie", "user")),
                             (("user", "film"), {"source": "film"}, ("film", "user")),
                             (("user", "film"), {"target": "user"}, ("film", "user"))]:
        with pytest.raises(ValueError) as e:
            nodes(*types, **ends)
        assert f'node_types=("{way[0]}", "{way[1]}")' in str(e.value)
        assert nodes(*way, **ends)[-1] == ("user", 7)


@pytest.mark.parametrize("form", ["csv", "parquet"])
def test_the_groups_of_a_header_of_neo4j_admin_are_types(tmp_path, form):
    def write(name, table):
        path = tmp_path / f"{name}.{form}"
        if form == "parquet":
            pq.write_table(pa.table(table), path)
        else:
            path.write_text("\n".join(",".join(map(str, row)) for row in [table, *zip(*table.values(), strict=True)]))
        return path

    # The two groups may have two kinds of identifier.
    users = write("rated", {":START_ID(User)": [1, 2], "stars:int": [5, 4], ":END_ID(Film)": ["a", "b"]})
    g = eg.read(users, progress=False)
    assert g.directed
    assert [row[:2] for row in rows(g.nodes())] == [("User", "1"), ("User", "2"), ("Film", "a"), ("Film", "b")]
    knows = write("knows", {":END_ID(User)": [1, 2], ":START_ID(User)": [2, 3]})
    assert {row[:2] for row in rows(eg.read(knows, progress=False).bfs(3, progress=False))} == {(3, 0), (2, 1), (1, 2)}
    nodes = write("users", {"name": ["Ann", "Bo", "Cy", "Di"], "key:ID(User)": [1, 2, 3, 4]})
    with pytest.raises(eg.InvalidInput, match="it is a table of nodes"):
        eg.read(nodes, progress=False)
    if form == "parquet":
        assert eg.read(knows, nodes=nodes, progress=False).num_nodes == 4
        with pytest.raises(eg.InvalidInput) as e:
            eg.read(users, nodes=nodes, progress=False)
        said = " ".join(str(e.value).split())
        assert "does not say the type of each" in said and "nodes=" in said


def test_the_first_rows_are_those_of_one_type(tmp_path):
    g = eg.read(write_edges(tmp_path / "ratings.csv", RATINGS, header="user,film"), node_types=TYPES, progress=False)
    pr = g.pagerank(progress=False)
    films = [row[:3] for row in rows(pr.top(5)) if row[0] == "film"]
    assert rows(pr.top(10, node_type="film")) == [(*row, at) for at, row in enumerate(films, 1)]
    assert rows(g.top("pagerank", 1, node_type="film")) == rows(pr.top(1, node_type="film"))
    # Of a table whose rows are some of the nodes, in an order of their own.
    assert rows(pr.top(4).top(9, node_type="film")) == rows(pr.top(4, node_type="film"))
    assert "of film" in repr(pr.top(1, node_type="film"))
    for table, name in [(pr, "films"), (g.components(progress=False), "film")]:
        with pytest.raises(ValueError):
            table.top(node_type=name)
    with pytest.raises(TypeError):
        pr.top(node_type=("film",))
    plain = eg.read(tmp_path / "ratings.csv", out=tmp_path / "plain.eg", progress=False)
    with pytest.raises(ValueError, match="node_types="):
        plain.pagerank(progress=False).top(node_type="film")


def test_an_identifier_of_two_types_is_refused_with_both(tmp_path):
    path = write_edges(tmp_path / "ratings.csv", RATINGS, header="user,film")
    g = eg.read(path, node_types=TYPES, progress=False)
    with pytest.raises(ValueError) as e:
        g.bfs(1, progress=False)
    assert 'has a user 1 and a film 1' in str(e.value)
    assert '("user", 1)' in str(e.value) and '("film", 1)' in str(e.value)
    assert rows(g.bfs(3, progress=False)) == rows(g.bfs(("user", 3), progress=False))
    for unknown in (("film", 9), 9):
        with pytest.raises(eg.UnknownNode):
            g.bfs(unknown, progress=False)
    films = g.pagerank(personalize=[("film", 1), ("film", 2)], progress=False)
    assert rows(films) == rows(g.pagerank(personalize=[("film", "1"), ("film", "2")], progress=False))


def test_an_integer_is_the_text_of_its_digits_in_every_type(tmp_path):
    """Of users with integers and films with text, `1` and `"1"` name the same: both."""
    path = write_edges(tmp_path / "mixed.csv", [(1, 2), (2, 1), (1, "m"), (3, "m")], header="user,film")
    g = eg.read(path, node_types=TYPES, progress=False)
    for node in (1, "1", b"1"):
        with pytest.raises(ValueError) as e:
            g.bfs(node, progress=False)
        assert f"has a user {node} and a film {node}" in str(e.value)
        assert all(repr(node) in line for line in str(e.value).splitlines() if line.strip().startswith("("))
        with pytest.raises(ValueError, match="has a user .* and a film "):
            g.pagerank(personalize=[node], progress=False)
    for of_type, key in (("user", 1), ("film", 1), ("user", 3)):
        walks = [rows(g.bfs((of_type, name), progress=False)) for name in (key, str(key))]
        assert walks[0] == walks[1] and (of_type, str(key), 0) in {row[:3] for row in walks[0]}, walks
    assert rows(g.bfs(3, progress=False)) == rows(g.bfs("3", progress=False))


@pytest.mark.parametrize("types", [("Film noir", "person"), ("Città", "电影"), ('the "best"', "a\\b")])
def test_a_type_has_any_name(tmp_path, types):
    csv = write_edges(tmp_path / "ratings.csv", RATINGS, header="user,film")
    parquet = tmp_path / "ratings.parquet"
    pq.write_table(pa.table({"user": [u for u, _ in RATINGS], "film": [f for _, f in RATINGS]}), parquet)
    for path in (csv, parquet):
        g = eg.read(path, node_types=types, progress=False)
        assert [row[0] for row in rows(g.nodes())] == [types[0]] * 3 + [types[1]] * 2
        # Each way of the refusal names a node.
        with pytest.raises(ValueError) as e:
            g.bfs(1, progress=False)
        lines = map(str.strip, str(e.value).splitlines())
        ways = [ast.literal_eval(line) for line in lines if line.startswith("(")]
        assert ways == [(types[0], 1), (types[1], 1)]
        assert [g.bfs(way, progress=False).num_rows for way in ways] == [5, 5]


def test_two_types_keep_identifiers_of_their_own_type(tmp_path):
    # In a text and in Parquet: numbers and names.
    text = write_edges(tmp_path / "mixed.csv", [(1, "007"), (2, "7"), (1, "7")], header="user,film")
    parquet = tmp_path / "mixed.parquet"
    pq.write_table(pa.table({"user": [1, 2, 1], "film": ["007", "7", "7"]}), parquet)
    for path in (text, parquet):
        g = eg.read(path, node_types=TYPES, progress=False)
        assert rows(g.nodes()) == [("user", "1"), ("user", "2"), ("film", "007"), ("film", "7")]
        assert g.bfs(("user", 1), progress=False).num_rows == 4


def test_the_names_and_the_columns_are_checked_before_the_read(tmp_path):
    path = write_edges(tmp_path / "ratings.csv", RATINGS, header="user,film")
    for names in (("user", "user"), ("user", " film"), ("a:b", "film"), ("a,b", "film"), ("", "film"),
                  ("user", "é" * 128)):
        with pytest.raises(ValueError, match="node_types="):
            eg.read(path, node_types=names, progress=False)
    for names in ("user", ("user",), ("user", 1)):
        with pytest.raises(TypeError, match="node_types"):
            eg.read(path, node_types=names, progress=False)
    with pytest.raises(ValueError, match="give one of node_types= and nodes="):
        eg.read(path, node_types=TYPES, nodes=path, progress=False)
    with pytest.raises(TypeError, match="join them into one text column first"):
        eg.read(path, source=["user", "film"], progress=False)


@pytest.mark.parametrize("seed", range(12))
def test_a_graph_of_two_types_is_that_of_prefixed_identifiers(tmp_path, seed):
    # A digit before each number keeps the order of the nodes, so that every value is the same to
    # the last bit; a word before it is the usual prefix.
    draw = random.Random(seed)
    users, films = draw.randint(1, 60), draw.randint(1, 60)
    edges = [(draw.randint(1, users), draw.randint(1, films)) for _ in range(draw.randint(1, 300))]
    typed = eg.read(write_edges(tmp_path / "typed.csv", edges), node_types=TYPES, progress=False)
    digit = [(1000 + u, 2000 + f) for u, f in edges]
    digit = eg.read(write_edges(tmp_path / "digit.csv", digit), progress=False)
    word = [(f"user:{u}", f"film:{f}") for u, f in edges]
    word = eg.read(write_edges(tmp_path / "word.csv", word), progress=False)
    for g in (digit, word):
        assert (g.num_nodes, g.num_edges) == (typed.num_nodes, typed.num_edges)

    def of(table, name) -> dict:
        return {name(row): row[-1] for row in rows(table)}

    def of_typed(row):
        return row[0], row[1]

    def of_digit(row):
        return TYPES[row[0] // 1000 - 1], row[0] % 1000

    def of_word(row):
        kind, number = row[0].split(":")
        return kind, int(number)

    names = [of_typed(row) for row in rows(typed.nodes())]
    assert names == [of_digit(row) for row in rows(digit.nodes())]
    assert names == sorted({("user", u) for u, _ in edges}) + sorted({("film", f) for _, f in edges})
    for call in ("pagerank", "communities", "components", "kcore", "degrees"):
        table = getattr(typed, call)(progress=False)
        same = getattr(digit, call)(progress=False)
        assert pa.table(table).column_names == ["node_type", *pa.table(same).column_names]
        assert [(of_typed(row), row[2:]) for row in rows(table)] == [(of_digit(row), row[1:]) for row in rows(same)]
        if call == "pagerank":
            other = of(getattr(word, call)(progress=False), of_word)
            assert of(table, of_typed) == pytest.approx(other, rel=1e-9)
        elif call in ("kcore", "degrees"):
            assert of(table, of_typed) == of(getattr(word, call)(progress=False), of_word)
        elif call == "components":
            # A component is known by its nodes: its number follows the order of the nodes.
            def parts(values: dict) -> set:
                return {frozenset(n for n in values if values[n] == part) for part in set(values.values())}

            assert parts(of(table, of_typed)) == parts(of(word.components(progress=False), of_word))
