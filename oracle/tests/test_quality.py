# SPDX-License-Identifier: Apache-2.0 OR MIT
"""The quality routine against scikit-learn, igraph, NetworkX and leidenalg, on the
partitions of small graphs of several families."""

import itertools
import json
import math
import random
import statistics
import sys

import igraph as ig
import leidenalg
import networkx as nx
import numpy as np
import polars as pl
import pytest
from sklearn import metrics

from everygraph_oracle_ref.quality import csr, graphs as sources, measure, table, tools
from everygraph_oracle_ref.quality.csr import Csr


def graphs():
    """Name, nodes, rows with their weights: loops, repeated rows and nodes without a row."""
    rng = np.random.default_rng(5)
    skew = (rng.integers(0, 60, 400) * rng.random(400)).astype(int), rng.integers(0, 64, 400)
    families = {
        "path": (12, np.arange(11), np.arange(1, 12)),
        "winding": (200, *(lambda walk: (walk[:-1], walk[1:]))(rng.permutation(200))),
        "star": (30, np.zeros(29, int), np.arange(1, 30)),
        "grid": (100, *np.array(ig.Graph.Lattice([10, 10], circular=False).get_edgelist()).T),
        "random": (80, rng.integers(0, 78, 300), rng.integers(0, 78, 300)),
        "skewed": (66, *skew),
        "cliques": (24, *np.array([(6 * c + a, 6 * c + b) for c in range(4) for a in range(6) for b in range(a)] + [(0, 6), (12, 18)]).T),
        "empty": (5, np.zeros(0, int), np.zeros(0, int)),
    }
    for name, (n, u, v) in families.items():
        yield name, n, u, v, None
        yield f"{name}-weighted", n, u, v, rng.integers(1, 64, len(u)) / 16


def partitions(n, h):
    rng = np.random.default_rng(6)
    random.seed(6)
    yield np.zeros(n, int)
    yield np.arange(n) * 7 - 3
    yield rng.integers(0, 5, n)
    yield np.arange(n) // 6
    yield np.array(h.community_multilevel().membership)


CASES = [(name, *rest, i) for name, *rest in graphs() for i in range(5)]


def case(n, u, v, w, i):
    """The graph, the same graph in igraph, and its i-th partition."""
    pairs = {}
    for a, b, x in zip(u.tolist(), v.tolist(), np.ones(len(u)) if w is None else w):
        key = (min(a, b), max(a, b))
        pairs[key] = pairs.get(key, 0.0) + x if w is not None else 1.0
    h = ig.Graph(n=n, edges=list(pairs))
    h.es["weight"] = list(pairs.values())
    return Csr.from_rows(n, u, v, w), h, list(partitions(n, h))[i]


def quantile(ascending, q):
    """The value at q of the way from the least to the greatest, between two of them."""
    at = q * (len(ascending) - 1)
    low = ascending[math.floor(at)]
    return low + (at - math.floor(at)) * (ascending[math.ceil(at)] - low)


@pytest.mark.parametrize("name,n,u,v,w,i", CASES, ids=[f"{c[0]}-{c[-1]}" for c in CASES])
@pytest.mark.parametrize("block", [1, 1 << 26])
def test_a_partition_measures_as_igraph_networkx_and_leidenalg_say(monkeypatch, name, n, u, v, w, i, block):
    monkeypatch.setattr(csr, "BLOCK", block)
    g, h, labels = case(n, u, v, w, i)
    got = measure.measure(g, labels, resolution=0.7, cpm=0.3)
    sets = [np.flatnonzero(labels == c).tolist() for c in np.unique(labels)]
    member = measure.dense(labels).tolist()

    q = h.modularity(member, weights="weight", resolution=0.7)
    assert got["modularity"] == pytest.approx(0 if math.isnan(q) else q, abs=1e-12)
    if h.ecount():
        # leidenalg's value is twice ours, and counts a node with itself when the graph has a loop.
        p = leidenalg.CPMVertexPartition(h, initial_membership=member, weights="weight", resolution_parameter=0.3)
        loops = 0.3 * n if any(h.is_loop()) else 0
        assert got["cpm"] == pytest.approx(p.quality() / 2 + loops, abs=1e-9)
    assert got["communities"] == len(sets)
    assert got["singletons"] == sum(len(s) == 1 for s in sets)
    assert got["under_10"] == sum(len(s) < 10 for s in sets)
    sizes = sorted(map(len, sets))
    assert got["size_largest"] == sizes[-1]
    assert got["size_median"] == statistics.median(sizes)
    assert got["size_p90"] == pytest.approx(quantile(sizes, 0.9))
    parts = [h.induced_subgraph(s).simplify() for s in sets]
    assert got["disconnected"] == sum(not p.is_connected() for p in parts)

    several = [p.to_networkx() for p in parts if p.vcount() > 1]
    cuts = [nx.stoer_wagner(p)[0] if nx.is_connected(p) else 0 for p in several]
    if several:
        assert got["poorly_connected"] == np.mean([c <= math.log10(len(p)) for c, p in zip(cuts, several)])
    x = h.to_networkx()
    conductance = []
    for s in sets:
        if len(s) > 1:
            try:
                conductance.append(nx.conductance(x, s, weight="weight"))
            except ZeroDivisionError:
                pass  # no edge on one side
    assert got["conductance_median"] == (pytest.approx(np.median(conductance), abs=1e-12) if conductance else None)


def test_a_community_at_the_bound_is_poorly_connected():
    """A cut of 1 in 10 nodes is at log10 of them, in 9 nodes above it: on a path the ends
    have one edge, in two cliques joined by one edge no node has."""
    joined = [(a, b) for c in (0, 5) for a in range(c, c + 5) for b in range(c, a)] + [(4, 5)]
    for edges, n, poor in [([(i, i + 1) for i in range(9)], 10, 1), ([(i, i + 1) for i in range(8)], 9, 0), (joined, 10, 1)]:
        g = Csr.from_rows(n, *np.array(edges).T)
        assert measure.measure(g, np.zeros(n))["poorly_connected"] == poor


def test_a_sample_of_the_cuts_is_drawn_from_all_the_communities():
    """The first 20 communities are two nodes without an edge, the last 20 a triangle."""
    labels = np.append(np.repeat(np.arange(20), 2), np.repeat(np.arange(20, 40), 3))
    first = 40 + 3 * np.arange(20)
    g = Csr.from_rows(100, np.concatenate([first, first, first + 1]), np.concatenate([first + 1, first + 2, first + 2]))
    whole, sample = measure.measure(g, labels), measure.measure(g, labels, cuts=10)
    assert (whole["cuts"], whole["poorly_connected"]) == (40, 0.5)
    assert sample["cuts"] == 10
    assert 0 < sample["poorly_connected"] < 1


def element_centric(a, b):
    """The definition of Gates et al. 2019, equations 4 to 6, at their restart of 0.9."""
    def ranks(labels):
        same = np.equal.outer(labels, labels)
        return 0.9 * same / same.sum(1, keepdims=True) + 0.1 * np.eye(len(labels))

    return 1 - np.abs(ranks(a) - ranks(b)).sum(1) / (2 * 0.9)


def test_two_partitions_compare_as_scikit_learn_and_the_definition_say():
    rng = np.random.default_rng(7)
    n = 120
    several = [rng.integers(0, k, n) for k in (1, 2, 7, 40)] + [np.arange(n), np.arange(n) // 12, np.arange(n) // 12 + (np.arange(n) % 12 < 6) * 50, np.arange(n) // 10]
    for a in several:
        for b in several:
            got = measure.similarity(a, b)
            assert got["nmi"] == pytest.approx(metrics.normalized_mutual_info_score(a, b), abs=1e-12)
            assert got["element_centric"] == pytest.approx(element_centric(a, b).mean(), abs=1e-12)
            assert measure.elements(a, b) == pytest.approx(element_centric(a, b), abs=1e-12)
            (_, _), (apart, kept) = metrics.pair_confusion_matrix(a, b)
            assert got["pairs_kept"] == (pytest.approx(kept / (kept + apart)) if kept + apart else None)
            sets_a, sets_b = ([set(np.flatnonzero(x == c)) for c in np.unique(x)] for x in (a, b))
            large = [s for s in sets_a if len(s) >= 10]
            match = [any(2 * len(s & t) > len(s | t) for t in sets_b) for s in large]
            assert got["communities_kept"] == (np.mean(match) if large else None)
    alike = measure.spread(several[:3])
    pairs = [(0, 1), (0, 2), (1, 2)]
    frustration = 1 - np.mean([element_centric(several[i], several[j]) for i, j in pairs], axis=0)
    assert alike["element_centric"] == pytest.approx(1 - frustration.mean())
    assert alike["frustration_median"] == pytest.approx(np.median(frustration))
    assert alike["frustration_p90"] == pytest.approx(quantile(sorted(frustration), 0.9))
    assert alike["frustrated_nodes"] == pytest.approx((frustration > 0.5).mean())


def test_known_groups_take_the_community_that_fits_them_best():
    labels = np.array([4, 4, 4, 4, 9, 9, 1, 1, 1, 1, 7])
    # {0, 1, 4, 10}: community 4 shares 2 of its 4 nodes (F1 4/8), community 9 shares 1 of 2
    # (2/6), community 7 its one node (2/5).
    got = measure.agreement(labels, [np.array([0, 1, 4, 10]), np.array([6, 7, 8, 9])])
    assert got == {"groups": 2, "precision": pytest.approx((2 / 4 + 1) / 2), "recall": pytest.approx((2 / 4 + 1) / 2)}

    # Three of the four are in a community of 100 (F1 6/104), one is alone (2/5).
    got = measure.agreement(np.append(np.zeros(100, int), 1), [np.array([0, 1, 2, 100])])
    assert got == {"groups": 1, "precision": 1, "recall": 1 / 4}


def test_chance_is_the_share_of_the_splits_that_part_the_means_as_far():
    a, b = [0.1, 0.4, 0.2, 0.5], [0.3, 0.9, 0.8, 0.6]
    splits = [abs(2 * sum(x) - sum(a + b)) for x in itertools.combinations(a + b, 4)]
    assert measure.chance(a, b) == pytest.approx(np.mean([d >= abs(sum(a) - sum(b)) - 1e-9 for d in splits]))
    assert measure.chance([0.5] * 7, [0.5 + 1e-15] * 7) == 1
    assert measure.chance([1] * 7, [2] * 7) == pytest.approx(2 / math.comb(14, 7))


def test_the_numbers_do_not_depend_on_the_form_of_the_labels(tmp_path):
    name, n, u, v, w = next(c for c in graphs() if c[0] == "random-weighted")
    g, _, labels = case(n, u, v, w, 2)
    names = pl.Series([f"node {i:02}, é" for i in range(n)])
    shuffled = np.random.default_rng(8).permutation(n)
    table = pl.DataFrame({"node": names, "community": labels})[shuffled]
    table.write_parquet(tmp_path / "a.parquet")
    table.write_csv(tmp_path / "a.csv")
    np.save(tmp_path / "a.npy", labels)
    (tmp_path / "lines.txt").write_text("".join(f"{x}\n" for x in labels))
    (tmp_path / "pairs.txt").write_text("".join(f"{i} {labels[i]}\n" for i in shuffled))
    want = measure.measure(g, labels)
    for file, by in [("a.parquet", names), ("a.csv", names), ("a.npy", names), ("lines.txt", names), ("pairs.txt", None)]:
        assert measure.measure(g, tools.read_labels(tmp_path / file, by)) == want, file
    stranger = table[:1].with_columns(node=pl.lit("a stranger"))
    table[1:].write_csv(tmp_path / "short.csv")
    pl.concat([table, stranger]).write_csv(tmp_path / "long.csv")
    pl.concat([table[1:], stranger]).write_csv(tmp_path / "other.csv")
    pl.concat([table[1:], table[1:2]]).write_csv(tmp_path / "twice.csv")
    for file in ("short.csv", "long.csv", "other.csv", "twice.csv"):
        with pytest.raises(ValueError):
            tools.read_labels(tmp_path / file, names)


def test_the_graph_of_the_rows_is_igraphs():
    for name, n, u, v, w in graphs():
        g, h, _ = case(n, u, v, w, 0)
        for v in range(n):
            a, b = g.offsets[v], g.offsets[v + 1]
            assert g.targets[a:b].tolist() == sorted(set(h.neighbors(v))), name
            if w is not None:
                assert g.weights[a:b].tolist() == [h.es[h.get_eid(v, t)]["weight"] for t in g.targets[a:b].tolist()], name


def test_an_edge_list_is_read_by_place_with_its_quotes(tmp_path):
    (tmp_path / "edges.tsv").write_text('author\tpaper\tweight\nb\t"a ""c"""\t0.5\nb\tb\t9\n"a ""c"""\tb\t2\nz\tz\t1\n')
    sources._read(tmp_path / "edges.tsv", True, tmp_path)
    g = Csr.load(tmp_path)
    assert pl.read_parquet(tmp_path / "names.parquet")["node"].to_list() == ['a "c"', "b", "z"]
    assert (g.offsets.tolist(), g.targets.tolist(), g.weights.tolist()) == ([0, 1, 2, 2], [1, 0], [2.5, 2.5])


def test_a_quote_inside_a_name_is_text_in_a_file_of_many_lines(tmp_path):
    (tmp_path / "edges.tsv").write_text("author\tpaper\n" + "".join(f'{i} 5" disk\tp{i}\n' for i in range(2000)))
    sources._read(tmp_path / "edges.tsv", False, tmp_path)
    assert set(pl.read_parquet(tmp_path / "names.parquet")["node"]) == {f'{i} 5" disk' for i in range(2000)} | {f"p{i}" for i in range(2000)}


# In the place of the program: `ingest` makes an empty graph file, and `run communities`
# writes what `answers.json`, beside the graph file, holds for the seed.
STUB = """#!{python}
import json, sys
from pathlib import Path
import polars as pl
words = sys.argv[1:]
after = lambda option: words[words.index(option) + 1]
if words[0] == "--version":
    print("everygraph stub")
elif words[0] == "ingest":
    Path(after("--out")).touch()
else:
    d = Path(words[2]).parent
    answer = json.loads((d / "answers.json").read_text())[int(after("--seed"))]
    pl.read_parquet(d / "names.parquet").with_columns(community=pl.Series(answer["labels"])).write_parquet(after("--out"))
    assert after("--quality") == "normal"
    print(json.dumps({{"meta": {{"run": {{"wall_ns": 1}}, "modularity": answer["modularity"], "iterations": 2}}}}))
"""


@pytest.fixture
def run(tmp_path, monkeypatch):
    """`run` on two cliques joined by one edge, with the answers of each graph for each
    seed: labels, and the modularity said when it is not the true one."""
    stub = tmp_path / "everygraph"
    stub.write_text(STUB.format(python=sys.executable))
    stub.chmod(0o755)
    edges = [(a, b) for c in (0, 5) for a in range(c, c + 5) for b in range(c, a)] + [(4, 5)]
    planted = [0] * 10

    def write(files):
        return sources._planted(files, 10, *np.array(edges).T, {"sides": np.array(planted)}, {})

    monkeypatch.setitem(sources.SOURCES, "two", sources.Source("planted", write))

    def call(answers, truth=planted):
        planted[:] = truth
        work = tmp_path / f"work-{len(list(tmp_path.iterdir()))}"
        for name, by_seed in answers.items():
            d = sources.prepare(name, None, work, stub)
            place = np.load(d / "place.npy") if "@" in name else np.arange(10)
            given = []
            for labels, said in by_seed:
                labels = np.array(labels)[np.argsort(place)]
                true = measure.measure(Csr.load(d), labels)["modularity"]
                given.append({"labels": labels.tolist(), "modularity": true if said is None else said})
            (d / "answers.json").write_text(json.dumps(given))
        out = work / "rows.jsonl"
        seeds = len(next(iter(answers.values())))
        status = table.run(list(answers), ["everygraph"], seeds, 1, 1.0, None, None, work, stub, stub, out)
        return status, [json.loads(line) for line in out.read_text().splitlines()], work

    return call


SIDES, MIXED, APART = [0] * 5 + [1] * 5, [0] * 3 + [1] * 7, [0] * 4 + [1] * 5 + [0]


def test_a_run_writes_the_rows_of_each_seed_and_their_spread(run):
    status, rows, work = run({"two": [(SIDES, None), (MIXED, None), (SIDES, None)], "two@random": [(SIDES, None), (MIXED, None), (MIXED, None)]})
    assert status == 0
    said = [r["modularity"] for r in rows if r["row"] == "partition" and r["graph"] == "two"]
    tool = next(r for r in rows if r["row"] == "tool")
    assert said[0] == said[2] > said[1]
    assert (tool["modularity_min"], tool["modularity_mean"], tool["modularity_max"]) == (said[1], pytest.approx(sum(said) / 3), said[0])
    # The renumbered graph has the same edges, and the same partition at two seeds of three.
    g, h, place = Csr.load(work / "two"), Csr.load(work / "two@random"), np.load(work / "two@random" / "place.npy")
    edges = [{frozenset(e) for e in zip(*(end.tolist() for end in ends))} for ends in ((place[g.all_pairs()[0]], place[g.all_pairs()[1]]), h.all_pairs()[:2])]
    assert sorted(place) == list(range(10)) != place.tolist()
    assert edges[0] == edges[1]
    order = next(r for r in rows if r["row"] == "order")
    assert order["element_centric"] == pytest.approx((2 + measure.similarity(SIDES, MIXED)["element_centric"]) / 3)
    assert f"- everygraph against two: modularity {(said[1] - said[0]) / 3:+.5f}, p 1.0000" in table.report([work / "rows.jsonl"])


@pytest.mark.parametrize("answer", [(APART, None), (SIDES, 0.5)], ids=["disconnected", "modularity"])
def test_a_run_fails_on_a_wrong_answer_of_the_program(run, answer, capsys):
    assert run({"two": [(SIDES, None), answer]})[0] == 1
    assert "FAILED two, everygraph, seed 1" in capsys.readouterr().out


def test_a_run_refuses_planted_communities_that_are_not_connected(run):
    with pytest.raises(SystemExit, match="not connected"):
        run({"two": [(SIDES, None)]}, truth=APART)
