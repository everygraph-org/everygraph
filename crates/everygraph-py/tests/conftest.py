# SPDX-License-Identifier: Apache-2.0 OR MIT
"""Fixtures: edge lists written to a temporary directory, small random graphs, and the
JSON schemas of `docs/ux-contract.md`."""

from __future__ import annotations

import json
import os
import pathlib
import random
import re
import subprocess
import sys
import tempfile

import networkx as nx
import pytest

# What a test's own Python prints: on Windows a pipe has else the encoding of the system.
os.environ["PYTHONIOENCODING"] = "utf-8"

ROOT = pathlib.Path(__file__).resolve().parents[3]


def write_edges(path: pathlib.Path, edges, header: str | None = "a,b", sep: str = ",") -> pathlib.Path:
    lines = [] if header is None else [header]
    lines += [f"{u}{sep}{v}" for u, v in edges]
    path.write_text("\n".join(lines) + "\n", encoding="utf-8")
    return path


def random_graphs():
    """Small undirected graphs of several shapes, seeded."""
    rng = random.Random(7)
    graphs = [
        ("path", nx.path_graph(12)),
        ("star", nx.star_graph(9)),
        ("complete", nx.complete_graph(7)),
        ("barbell", nx.barbell_graph(5, 3)),
        ("grid", nx.grid_2d_graph(5, 6)),
        ("two-parts", nx.disjoint_union(nx.cycle_graph(5), nx.path_graph(4))),
    ]
    for i in range(6):
        graphs.append((f"gnm-{i}", nx.gnm_random_graph(rng.randint(20, 80), rng.randint(30, 300), seed=i)))
    out = []
    for name, g in graphs:
        g.remove_edges_from(list(nx.selfloop_edges(g)))
        g.remove_nodes_from(list(nx.isolates(g)))
        g = nx.convert_node_labels_to_integers(g)
        if g.number_of_edges():
            out.append((name, g))
    return out


@pytest.fixture(params=random_graphs(), ids=lambda p: p[0])
def small(request, tmp_path):
    """A NetworkX graph and the path of its edge list."""
    name, g = request.param
    rng = random.Random(name)
    edges = list(g.edges())
    rng.shuffle(edges)
    return g, write_edges(tmp_path / f"{name}.csv", edges)


@pytest.fixture
def on_a_small_disk(tmp_path, tmp_path_factory):
    """Runs a program in a process of its own, for its disk, of 256 KiB, is one that only that process sees: the disk
    is its first argument and `tmp_path` its second. On the disk that CI names, which its tests take one after the other,
    it is a directory that goes with the program. Gives the disk and the JSON that the program printed."""
    if sys.platform != "linux":
        pytest.skip("needs a small disk")

    def run(program: str):
        named = os.environ.get("EVERYGRAPH_TEST_SMALL_DISK")
        call = [sys.executable, "-c", program]
        with tempfile.TemporaryDirectory(dir=named or tmp_path_factory.mktemp("disk")) as disk:
            if named is None:
                mounted = 'mount -t tmpfs -o size=256k none "$1" || exit 77; shift; exec "$@"'
                call = ["unshare", "--user", "--map-root-user", "--mount", "sh", "-c", mounted, "sh", disk, *call]
            ran = subprocess.run([*call, disk, str(tmp_path)], capture_output=True, encoding="utf-8", check=False)
        if named is None and ran.returncode != 0 and "Traceback" not in ran.stderr:
            pytest.skip(f"no small disk here: {ran.stderr}")
        assert ran.returncode == 0, ran.stderr
        return disk, json.loads(ran.stdout)

    return run


@pytest.fixture(scope="session")
def schemas():
    """The schemas of `docs/ux-contract.md`, by `$id`, as a `referencing` registry."""
    from referencing import Registry, Resource

    text = (ROOT / "docs" / "ux-contract.md").read_text(encoding="utf-8")
    found = {}
    for block in re.findall(r"```json\n(.*?)```", text, flags=re.S):
        try:
            doc = json.loads(block)
        except json.JSONDecodeError:
            continue
        if isinstance(doc, dict) and str(doc.get("$id", "")).startswith("urn:everygraph:schema:"):
            found[doc["$id"]] = doc
    registry = Registry().with_resources((k, Resource.from_contents(v)) for k, v in found.items())
    return found, registry


@pytest.fixture
def validate(schemas):
    import jsonschema

    found, registry = schemas

    def check(document, schema_id):
        jsonschema.Draft202012Validator(found[schema_id], registry=registry).validate(document)

    return check
