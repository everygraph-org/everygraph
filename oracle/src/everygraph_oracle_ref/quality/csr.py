# SPDX-License-Identifier: Apache-2.0 OR MIT
"""The graph that every tool and every measure of the quality protocol reads.

A directory with `offsets.u64` (n + 1), `targets.u32` (each list strictly increasing, both
ways of a pair) and, for a weighted graph, `weights.f64`: the raw CSR of
`everygraph-bench export` (bench/README.md, "Inputs") plus weights. It is the undirected
projection of docs/spec/graph-semantics.md: a pair once, its weight the sum over its rows.
A self-loop is one entry.
"""

from __future__ import annotations

from collections.abc import Iterator
from dataclasses import dataclass
from pathlib import Path

import numpy as np

# Entries read at a time: bounds the memory of a scan, not a tuning of the result.
BLOCK = 1 << 26


@dataclass
class Csr:
    offsets: np.ndarray
    targets: np.ndarray
    weights: np.ndarray | None = None

    @property
    def n(self) -> int:
        return len(self.offsets) - 1

    @classmethod
    def load(cls, d: Path) -> Csr:
        w = d / "weights.f64"
        return cls(
            np.fromfile(d / "offsets.u64", dtype=np.uint64).astype(np.int64),
            np.memmap(d / "targets.u32", dtype=np.uint32, mode="r"),
            np.memmap(w, dtype=np.float64, mode="r") if w.exists() else None,
        )

    def save(self, d: Path) -> None:
        self.offsets.astype(np.uint64).tofile(d / "offsets.u64")
        self.targets.tofile(d / "targets.u32")
        if self.weights is not None:
            self.weights.tofile(d / "weights.f64")

    @classmethod
    def from_rows(cls, n: int, u: np.ndarray, v: np.ndarray, w: np.ndarray | None = None) -> Csr:
        """The graph of the rows {u, v}: repeated rows, either way round, are one pair."""
        lo, hi = np.minimum(u, v).astype(np.uint64), np.maximum(u, v).astype(np.uint64)
        shift, low = np.uint64(32), np.uint64(0xFFFFFFFF)
        key = lo << shift | hi
        del lo, hi
        if w is None:
            key.sort()
        else:
            order = np.argsort(key, kind="stable")
            key, w = key[order], np.asarray(w, dtype=np.float64)[order]
        first = np.ones(len(key), dtype=bool)
        first[1:] = key[1:] != key[:-1]
        if w is not None:
            w = np.add.reduceat(w, np.flatnonzero(first)) if len(w) else w
        key = key[first]
        # The list of a node is its smaller neighbours, then itself and its larger ones: the
        # pairs sorted by their larger end, then those sorted by their smaller end.
        up = np.bincount((key >> shift).astype(np.int64), minlength=n)
        back = (key & low) << shift | key >> shift
        off = back >> shift != back & low
        back = back[off]
        if w is None:
            back.sort()
        else:
            order = np.argsort(back)
            back, wb = back[order], w[off][order]
        down = np.bincount((back >> shift).astype(np.int64), minlength=n)
        ups, downs = np.append(0, np.cumsum(up)), np.append(0, np.cumsum(down))
        at_up = np.arange(len(key)) + np.repeat(downs[1:], up)
        at_down = np.arange(len(back)) + np.repeat(ups[:-1], down)
        targets = np.empty(len(key) + len(back), dtype=np.uint32)
        targets[at_up], targets[at_down] = key & low, back & low
        weights = None
        if w is not None:
            weights = np.empty(len(targets))
            weights[at_up], weights[at_down] = w, wb
        return cls(ups + downs, targets, weights)

    def pairs(self) -> Iterator[tuple[np.ndarray, np.ndarray, np.ndarray | None]]:
        """Each pair once, as (u, v, weight) with u <= v, in blocks."""
        start = 0
        while start < self.n:
            end = int(np.searchsorted(self.offsets, self.offsets[start] + BLOCK, side="right")) - 1
            end = min(max(end, start + 1), self.n)
            a, b = self.offsets[start], self.offsets[end]
            u = np.repeat(np.arange(start, end, dtype=np.uint32), np.diff(self.offsets[start : end + 1]))
            v = np.asarray(self.targets[a:b])
            once = u <= v
            yield u[once], v[once], None if self.weights is None else np.asarray(self.weights[a:b])[once]
            start = end

    def all_pairs(self) -> tuple[np.ndarray, np.ndarray, np.ndarray | None]:
        """Each pair once, for a tool that takes them whole."""
        u, v, w = zip(*self.pairs()) if self.n else ((), (), ())
        join = lambda x: np.concatenate(x) if x else np.zeros(0, np.uint32)  # noqa: E731
        return join(u), join(v), None if self.weights is None else join(w)

    def inside(self, nodes: np.ndarray) -> tuple[np.ndarray, np.ndarray]:
        """The pairs inside the sorted `nodes`, loops left out, as places in `nodes`."""
        starts, sizes = self.offsets[nodes], self.offsets[nodes + 1] - self.offsets[nodes]
        at = np.repeat(starts - np.append(0, np.cumsum(sizes)[:-1]), sizes) + np.arange(sizes.sum())
        u, v = np.repeat(np.arange(len(nodes)), sizes), self.targets[at]
        place = np.minimum(np.searchsorted(nodes, v), len(nodes) - 1)
        keep = (nodes[place] == v) & (u < place)
        return u[keep], place[keep]
