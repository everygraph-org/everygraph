# SPDX-License-Identifier: Apache-2.0 OR MIT
"""The one routine that measures a partition, whatever tool made it.

`measure` scores a partition on its graph, `similarity` two partitions of the same nodes,
`spread` the partitions of several seeds, `agreement` a partition against known groups. A
partition is one label per node, of any integers.

The memory is a few arrays over the nodes and one block of the graph's entries
(`Csr.pairs`), so a graph of billions of edges is measured from its file.
"""

from __future__ import annotations

import itertools
import math

import igraph as ig
import numpy as np
from scipy import stats

from .csr import Csr

# A community of fewer nodes than this is counted as small.
SMALL = 10


def dense(labels) -> np.ndarray:
    """The labels as 0..k, k the number of communities."""
    return np.unique(np.asarray(labels), return_inverse=True)[1]


def measure(g: Csr, labels, resolution: float = 1.0, cpm: float | None = None, cuts: int | None = None) -> dict:
    """The numbers of one partition.

    - `modularity` at `resolution`; `cpm` the Constant Potts Model at the resolution `cpm`:
      the weight inside less the resolution times the pairs of nodes, as Everygraph and
      Traag, Van Dooren and Nesterov (2011) define it.
    - `disconnected`: the communities that are not connected inside.
    - `conductance_median`: over the communities of two nodes or more that have an edge out
      or in, the cut over the smaller of the two volumes (Yang and Leskovec 2012).
    - `poorly_connected`: the share of the communities of two nodes or more whose minimum
      edge cut is at most log10 of their nodes (Park et al. 2024, which counts edges, not
      weights). With `cuts`, of a sample of so many, drawn with seed 0.
    """
    labels = dense(labels)
    if len(labels) != g.n:
        raise ValueError(f"{len(labels)} labels for {g.n} nodes")
    k = int(labels.max(initial=-1)) + 1
    strength, inner = np.zeros(g.n), np.zeros(g.n, dtype=np.int64)
    internal = np.zeros(k)
    root = np.arange(g.n)
    for u, v, w in g.pairs():
        strength += np.bincount(u, w, g.n) + np.bincount(v, w, g.n)
        same = labels[u] == labels[v]
        u, v, w = u[same], v[same], None if w is None else w[same]
        internal += np.bincount(labels[u], w, k)
        inner += np.bincount(u, minlength=g.n) + np.bincount(v, minlength=g.n)
        root = _join(root, u, v)
    sizes = np.bincount(labels, minlength=k)
    volume = np.bincount(labels, strength, k)
    total = strength.sum()  # twice the weight of the graph
    parts = np.bincount(labels[root == np.arange(g.n)], minlength=k)
    smaller = np.minimum(volume, total - volume)
    cut = volume - 2 * internal
    scored = (sizes > 1) & (smaller > 0)
    out = {
        "modularity": float((2 * internal / total - resolution * (volume / total) ** 2).sum()) if total else 0.0,
        "resolution": resolution,
        "communities": k,
        "disconnected": int((parts > 1).sum()),
        "singletons": int((sizes == 1).sum()),
        f"under_{SMALL}": int((sizes < SMALL).sum()),
        "size_median": float(np.median(sizes)) if k else 0.0,
        "size_p90": float(np.quantile(sizes, 0.9)) if k else 0.0,
        "size_largest": int(sizes.max(initial=0)),
        "conductance_median": float(np.median(cut[scored] / smaller[scored])) if scored.any() else None,
        **_poorly_connected(g, labels, sizes, inner, cuts),
    }
    if cpm is not None:
        pairs = sizes * (sizes - 1) / 2
        out |= {"cpm": float((internal - cpm * pairs).sum()), "cpm_resolution": cpm}
    return out


def _join(root: np.ndarray, u: np.ndarray, v: np.ndarray) -> np.ndarray:
    """Union-find over arrays: `root` holds the root of each node, and holds it again once
    the pairs (u, v) are joined. A root is the smallest node of its set."""
    while len(u):
        a, b = root[u], root[v]
        apart = a != b
        u, v, a, b = u[apart], v[apart], a[apart], b[apart]
        np.minimum.at(root, np.maximum(a, b), np.minimum(a, b))
        while True:
            up = root[root]
            if np.array_equal(up, root):
                break
            root = up
    return root


def _poorly_connected(g: Csr, labels, sizes, inner, cuts: int | None) -> dict:
    several = np.flatnonzero(sizes > 1)
    if cuts is not None and cuts < len(several):
        several = np.sort(np.random.default_rng(0).choice(several, cuts, replace=False))
    if not len(several):
        return {"poorly_connected": None, "cuts": 0}
    order = np.argsort(labels, kind="stable")
    starts = np.append(0, np.cumsum(sizes))
    bound = np.log10(np.maximum(sizes, 1))
    # The edges of one node are a cut: the smallest degree (a loop only makes it larger)
    # settles most communities.
    poor = np.minimum.reduceat(inner[order], starts[:-1]) <= bound
    for c in several[~poor[several]]:
        nodes = order[starts[c] : starts[c + 1]]
        poor[c] = min_cut(len(nodes), *g.inside(nodes)) <= bound[c]
    return {"poorly_connected": float(poor[several].mean()), "cuts": len(several)}


def min_cut(n: int, u: np.ndarray, v: np.ndarray) -> int:
    """The fewest edges whose removal disconnects the graph."""
    return int(ig.Graph(n=n, edges=np.column_stack([u, v])).mincut_value())


class Overlap:
    """The nodes that each community of A shares with each of B, where they share any."""

    def __init__(self, a, b):
        a, b = dense(a), dense(b)
        if len(a) != len(b):
            raise ValueError(f"{len(a)} and {len(b)} labels")
        width = int(b.max(initial=0)) + 1
        cells, self.cell, self.shared = np.unique(a * width + b, return_inverse=True, return_counts=True)
        self.a, self.b = cells // width, cells % width
        self.sizes_a, self.sizes_b = np.bincount(a), np.bincount(b)


def similarity(a, b) -> dict:
    """How alike two partitions are.

    - `element_centric`: the mean over the nodes of `elements` (Gates et al. 2019).
    - `nmi`: the mutual information over the mean of the two entropies. It rises with the
      number of communities, so it is only beside the first.
    - `pairs_kept`: of the pairs of nodes that share a community in `a`, the share that
      still does in `b`.
    - `communities_kept`: of the communities of `a` of SMALL nodes or more, the share that
      has one of `b` with more than half of the nodes of their union (at most one can).
    """
    o = Overlap(a, b)
    n = o.shared.sum()
    size_a, size_b = o.sizes_a[o.a], o.sizes_b[o.b]
    entropy = lambda sizes: -float((sizes / n * np.log(sizes / n)).sum())  # noqa: E731
    mutual = float((o.shared / n * np.log(o.shared / size_a * (n / size_b))).sum())
    mean = (entropy(o.sizes_a) + entropy(o.sizes_b)) / 2
    together = (o.sizes_a * (o.sizes_a - 1)).sum()
    large = o.sizes_a >= SMALL
    kept = np.zeros(len(o.sizes_a), dtype=bool)
    kept[o.a[2 * o.shared > size_a + size_b - o.shared]] = True
    return {
        "element_centric": float((o.shared * _element(o)).sum() / n) if n else 1.0,
        "nmi": mutual / mean if mean > 0 else 1.0,
        "pairs_kept": float((o.shared * (o.shared - 1)).sum() / together) if together else None,
        "communities_kept": float(kept[large].mean()) if large.any() else None,
    }


def _element(o: Overlap) -> np.ndarray:
    # Equation 5 of the paper for partitions without overlap: a node in A of a nodes and in
    # B of b nodes, x of them shared, has the similarity x / max(a, b).
    return o.shared / np.maximum(o.sizes_a[o.a], o.sizes_b[o.b])


def elements(a, b) -> np.ndarray:
    """The element-centric similarity of each node in two partitions."""
    o = Overlap(a, b)
    return _element(o)[o.cell]


def spread(partitions: list) -> dict:
    """How far the partitions of several seeds agree, over each pair of them. The
    frustration of a node is one less its mean similarity (Gates et al. 2019, equation 8,
    which prints the mean itself): 0 where every seed groups it alike."""
    pairs = list(itertools.combinations(partitions, 2))
    if not pairs:
        return {}
    alike = [similarity(a, b) for a, b in pairs]
    frustration = 1 - sum(elements(a, b) for a, b in pairs) / len(pairs)
    return {
        **{key: _mean([s[key] for s in alike]) for key in alike[0]},
        "frustration_median": float(np.median(frustration)),
        "frustration_p90": float(np.quantile(frustration, 0.9)),
        "frustrated_nodes": float((frustration > 0.5).mean()),
    }


def _mean(values: list) -> float | None:
    values = [x for x in values if x is not None]
    return math.fsum(values) / len(values) if values else None


def chance(a: list, b: list) -> float:
    """The p of the difference between the means of two tools' values over their seeds: a
    two-sided permutation test, exact for 7 seeds each (its smallest p is then 0.0006). The
    last digits, which the order of a sum changes, are left out."""
    a, b = np.round(a, 9), np.round(b, 9)
    return float(stats.permutation_test((a, b), lambda x, y: x.mean() - y.mean(), n_resamples=10_000, rng=0).pvalue)


def agreement(labels, groups: list[np.ndarray]) -> dict:
    """The agreement with known groups, which may overlap and leave nodes out: each group
    against the community with the best F1 for it, the means over the groups. The groups
    are one kind of metadata, not the truth (Peel, Larremore and Clauset 2017)."""
    labels = dense(labels)
    sizes = np.bincount(labels)
    scores = []
    for group in groups:
        found, shared = np.unique(labels[group], return_counts=True)
        best = np.argmax(shared / (sizes[found] + len(group)))
        scores.append((shared[best] / sizes[found[best]], shared[best] / len(group)))
    precision, recall = np.mean(scores, axis=0)
    return {"groups": len(groups), "precision": float(precision), "recall": float(recall)}
