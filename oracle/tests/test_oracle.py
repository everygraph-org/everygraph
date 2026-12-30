# SPDX-License-Identifier: Apache-2.0 OR MIT
"""Tests of the Python side of the oracle: projection, comparators, runners."""

import http.server
import threading

import pytest

from everygraph_oracle_ref import golden
from everygraph_oracle_ref.compare import canonical_labels, close, compare, tolerance
from everygraph_oracle_ref.graph import Graph, project
from everygraph_oracle_ref.refs import compute


def graph(edges, n, directed=False, keep_loops=False, weight=None):
    return Graph(
        name="t",
        n=n,
        directed=directed,
        src=[u for u, _ in edges],
        dst=[v for _, v in edges],
        weight=weight,
        time=None,
        partition=None,
        keep_loops=keep_loops,
        kernels=[],
    )


def test_projection_counts_add_up():
    g = graph([(0, 1), (1, 0), (1, 1), (1, 2), (2, 1), (2, 1)], 4)
    p = project(g)
    assert p.self_loop_rows == 1
    assert p.duplicate_rows == 3
    assert len(p.arcs) == 2
    assert p.self_loop_rows + p.duplicate_rows + len(p.arcs) == len(g.src)


def test_weights_aggregate_in_row_order():
    g = graph([(0, 1), (1, 0), (0, 1)], 2, weight=[0.5, 2.0, 0.25])
    a = project(g).arcs[(0, 1)]
    assert (a.mult, a.wsum, a.wmin) == (3, 2.75, 0.25)


def test_labels_compare_by_class():
    assert canonical_labels([7, 7, 3, 7, 3]) == [0, 0, 2, 0, 2]
    assert compare("wcc", 3, {"labels": [5, 5, 9]}, {"labels": [0, 0, 2]}) is None
    assert compare("wcc", 3, {"labels": [5, 9, 9]}, {"labels": [0, 0, 2]}) is not None


def test_lists_compare_node_by_node():
    want = {"csr": {"offsets": [0, 1, 1, 3], "targets": [2, 0, 1]}}
    assert compare("common_neighbors", 3, want, want) is None
    moved = {"csr": {"offsets": [0, 0, 1, 3], "targets": [2, 0, 1]}}
    assert compare("common_neighbors", 3, moved, want) == "3 vs 3 lists; 2 differ, first at [0, 1]"


def test_tolerance_is_shared_with_rust():
    t = tolerance("pagerank")
    assert t["rel"] == 1e-9 and t["abs_over_n"] == 1e-9
    assert close(0.5, 0.5 + 1e-12, 2, t)
    assert not close(0.5, 0.5 + 1e-6, 2, t)


def test_libraries_agree_on_a_small_graph():
    g = graph([(0, 1), (1, 2), (2, 0), (2, 3)], 5)
    p = project(g)
    for kernel in [{"kernel": "triangles"}, {"kernel": "core_number"}, {"kernel": "wcc"}, {"kernel": "bfs", "source": 0}]:
        values = compute(p, None, kernel)
        first = next(iter(values.values()))
        assert len(values) >= 2
        for v in values.values():
            assert compare(kernel["kernel"], g.n, v, first) is None, (kernel, values)


@pytest.mark.parametrize("directed", [False, True])
def test_pairs_of_a_small_graph(directed):
    # The nodes 0 and 1 share 2; 3 hangs on 2, and 2 has a loop.
    p = project(graph([(0, 1), (1, 2), (2, 0), (3, 2), (2, 2)], 4, directed=directed, keep_loops=True))
    has = compute(p, None, {"kernel": "has_edge", "node": 2})
    want = [1, 0, 1, 0] if directed else [1, 1, 1, 1]
    assert has == {"networkx": {"ints": want}, "igraph": {"ints": want}}
    common = compute(p, None, {"kernel": "common_neighbors", "node": 0})
    # With itself, its neighbours; with 1, the node 2; with 2, the node 1; with 3, the node 2.
    want = {"csr": {"offsets": [0, 2, 3, 4, 5], "targets": [1, 2, 2, 1, 2]}}
    assert common == {"networkx": want, "igraph": want}
    between = compute(p, None, {"kernel": "edges_between", "a": 2, "b": 3})
    # The sets are {0, 2} and {0, 3}.
    lists = {"offsets": [0, 0, 0, 1, 2], "targets": [0, 2]} if directed else {"offsets": [0, 1, 1, 2, 2], "targets": [2, 3]}
    assert between == {"networkx": {"csr": lists}}


def test_kept_loop_adds_two_to_the_degree_once():
    g = graph([(0, 0), (0, 0), (0, 1)], 2, keep_loops=True)
    values = compute(project(g), None, {"kernel": "degree"})
    assert {k: v["ints"] for k, v in values.items()} == {"networkx": [3, 1], "igraph": [3, 1], "scipy": [3, 1]}


def test_kept_loop_pagerank_and_modularity_agree_across_libraries():
    # Triangle with a loop of weight 3 at 0 (docs/spec/graph-semantics.md S1, S5).
    g = graph([(0, 0), (0, 1), (1, 2), (2, 0)], 3, keep_loops=True, weight=[3.0, 1.0, 1.0, 1.0])
    p = project(g)
    pr = compute(p, None, {"kernel": "pagerank", "damping": 0.85, "weighted": True})
    for v in pr.values():
        assert compare("pagerank", 3, v, {"reals": [38 / 63, 25 / 126, 25 / 126]}) is None, pr
    q = compute(p, [0, 0, 1], {"kernel": "modularity", "resolution": 1.0, "weighted": True})
    assert {k: round(v["real"], 12) for k, v in q.items()} == {"networkx": round(-1 / 18, 12), "igraph": round(-1 / 18, 12)}


def test_duplicates_modes_and_the_ingest_report():
    edges = [(0, 1), (0, 1), (1, 0), (2, 2), (2, 2)]
    w = [4.0, 1.0, 2.0, 3.0, 5.0]
    seen = {}
    for mode in ("events", "collapse", "sum"):
        g = graph(edges, 4, keep_loops=True, weight=w)
        g.duplicates = mode
        p = project(g)
        a = p.arcs[(0, 1)]
        seen[mode] = (a.mult, a.wsum, a.wmin, p.loops[2].wsum)
        r = compute(p, None, {"kernel": "ingest_report"})["python"]["counts"]
        assert r["counts.rows"] == r["dropped.self_loops"] + r["dropped.duplicates"] + r["counts.merged"] + r["counts.edges"]
        assert r["counts.edges"] == r["counts.pairs"] + r["counts.repeated"]
        assert (r["counts.pairs"], r["counts.isolates"]) == (2, 1)
    assert seen == {"events": (3, 7.0, 1.0, 8.0), "collapse": (1, 4.0, 4.0, 3.0), "sum": (3, 7.0, 7.0, 8.0)}


def test_a_refused_download_is_tried_again(tmp_path, monkeypatch):
    waits = []
    monkeypatch.setattr(golden.time, "sleep", waits.append)
    # The status and the declared length of a body of 2 bytes: 9 is a body cut short.
    answers = [(503, 2), (429, 2), (200, 9), (200, 2), (404, 2), (503, 2), (503, 2), (200, 2)]

    class Host(http.server.BaseHTTPRequestHandler):
        def do_GET(self):
            status, length = answers.pop(0)
            self.send_response(status)
            self.send_header("Content-Length", str(length))
            self.end_headers()
            self.wfile.write(b"ok")

        def log_message(self, *_):
            pass

    with http.server.HTTPServer(("127.0.0.1", 0), Host) as server:
        threading.Thread(target=server.serve_forever, daemon=True).start()
        url = f"http://127.0.0.1:{server.server_port}/f"
        golden.download(url, tmp_path / "f")
        assert (tmp_path / "f").read_bytes() == b"ok" and waits == [1, 2, 4]
        # A 404 does not pass; two tries that both fail name the host.
        for tries in [6, 2]:
            with pytest.raises(SystemExit, match="127.0.0.1 did not send"):
                golden.download(url, tmp_path / "g", tries=tries)
        # A file that cannot be written is not the host's failure: one request, no wait.
        with pytest.raises(SystemExit, match="cannot write .*absent/f"):
            golden.download(url, tmp_path / "absent" / "f")
        assert answers == [] and waits == [1, 2, 4, 1]
        server.shutdown()
