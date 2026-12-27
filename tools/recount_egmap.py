#!/usr/bin/env python3
# SPDX-License-Identifier: Apache-2.0 OR MIT
"""Counts a map again from its graph file: every array of `MAP.egmap` against the lists, the
columns, the map tree and the layout of `GRAPH.eg`.

Written from the specifications alone (`docs/spec/egmap.md`, `eg-adjacency.md`,
`eg-columns.md`, `eg-communities.md`, `eg-layout.md`), over the two independent readers beside
it, `egmap.py` and `eg_container.py`. Each amount is a sum over the pairs that its definition
names, in exact integers; the main members come from bounds of 512 bits, not from the steps in
binary64 of the specification. `egmap.py` checks the whole file first, the tiles against the
arrays.

Usage: python3 -I tools/recount_egmap.py [MAP.egmap GRAPH.eg]...
Prints what was compared of each map, as one line of JSON. The first difference prints
{"error": "<what>"} and exits with status 1.
"""

import array
import importlib.util
import itertools
import json
import pathlib
import struct
import sys
from collections import defaultdict
from fractions import Fraction

BITS = 512


def beside(name):
    path = pathlib.Path(__file__).resolve().parent / f"{name}.py"
    spec = importlib.util.spec_from_file_location(name, path)
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


eg, egmap = beside("eg_container"), beside("egmap")


class Different(Exception):
    """The map does not say what the graph does."""


def need(condition, what):
    if not condition:
        raise Different(what)


class Graph:
    """A graph file: its sections, whole."""

    def __init__(self, path):
        self.f = open(path, "rb")
        self.found = {e[0]: e for e in eg.open_container(self.f)[3]}

    def bytes(self, name):
        entry = self.found.get(name)
        need(entry is not None, f"the graph file has no {name}")
        self.f.seek(entry[3])
        return self.f.read(entry[4])

    def record(self, name):
        return eg.record(self.f, self.found[self.found[name][6]])

    def values(self, name):
        """The typed values of a part of a result (eg-container.md § 6)."""
        data = self.bytes(name)
        need(data[:8] == b"EGRES\0\0\0", f"{name}: not typed values")
        return little({1: "I", 2: "Q", 3: "f"}[struct.unpack_from("<I", data, 8)[0]], data[16:])


def little(code, data):
    out = array.array(code)
    out.frombytes(data)
    if sys.byteorder == "big":
        out.byteswap()
    return out


def elias_fano(data, at, count, most):
    """The sequence of `count` values up to `most` (eg-adjacency.md § 2), and where it ends."""
    low_bits = max((most // count).bit_length() - 1, 0)
    low_words = -(-count * low_bits // 64)
    high_words = -(-(count + (most >> low_bits)) // 64)
    low = int.from_bytes(data[at:at + 8 * low_words], "little")
    at += 8 * low_words
    high = data[at:at + 8 * high_words]
    out, mask = [], (1 << low_bits) - 1
    lows = low.to_bytes(8 * low_words + 16, "little")
    for i, byte in enumerate(high):
        while byte:
            bit = byte & -byte
            k = len(out)
            start = k * low_bits
            part = int.from_bytes(lows[start >> 3:(start >> 3) + 10], "little") >> (start & 7) & mask
            out.append((8 * i + bit.bit_length() - 1 - k) << low_bits | part)
            byte ^= bit
    need(len(out) == count, "an Elias-Fano sequence of another length")
    return out, at + 8 * high_words


def adjacency(graph, name):
    """The offsets of the entries, and the neighbour of each (eg-adjacency.md § 1, § 3)."""
    index, data = graph.bytes(f"{name}.index"), graph.bytes(f"{name}.data")
    magic, _version, _flags, n, entries, size, blocks = struct.unpack_from("<8sIIQQQQ", index)
    need(magic == b"EGADJIDX" and size == len(data), f"{name}: not an adjacency")
    at = 48 + -(-(4 * (blocks + 1)) // 8) * 8 + -(-blocks // 8) * 8
    where, at = elias_fano(index, at, n + 1, size)
    offsets, _ = elias_fano(index, at, n + 1, entries)
    targets = array.array("I")
    for v in range(n):
        degree = offsets[v + 1] - offsets[v]
        control, at, last = where[v], where[v] + -(-degree // 4), None
        for j in range(degree):
            width = (data[control + (j >> 2)] >> 2 * (j & 3) & 3) + 1
            word = int.from_bytes(data[at:at + width], "little")
            at += width
            last = (v + (word >> 1 ^ -(word & 1))) & 0xFFFFFFFF if last is None else last + word + 1
            targets.append(last)
        need(at == where[v + 1], f"{name}: the record of {v}")
    return offsets, targets


def events(graph, name, entries):
    """How many events each entry has (eg-adjacency.md § 3.1)."""
    if f"{name}.events" not in graph.found:
        return None
    data = graph.bytes(f"{name}.events")
    magic, _version, _flags, count, all_events = struct.unpack_from("<8sIIQQ", data)
    need(magic == b"EGADJEVT" and count == entries, f"{name}: not its events")
    ends, _ = elias_fano(data, 32, entries + 1, all_events)
    return [b - a for a, b in zip(ends, ends[1:])]


def column(graph, scope, name):
    """The values of a column of numbers (eg-columns.md § 4): integers, those of floats in the
    unit that comes second, a power of two."""
    layout, data = graph.bytes(f"{scope}/layout/{name}"), graph.bytes(f"{scope}/arrow/{name}")
    batches = struct.unpack_from("<Q", layout, 32)[0]
    code, p2 = layout[48], struct.unpack_from("<I", layout, 56)[0]
    at = 80 + -(-struct.unpack_from("<I", layout, 60)[0] // 8) * 8
    raw = b""
    for i in range(batches):
        start, length = struct.unpack_from("<2Q", layout, at + 40 * i + 24)
        raw += data[start:start + length]
    rows = struct.unpack_from("<Q", layout, 16)[0]
    width = len(raw) // rows if rows else 1
    if code == FLOATS:
        ratios = [x.as_integer_ratio() for x in little("f" if width == 4 else "d", raw)]
        unit = max((den for _, den in ratios), default=1)
        return [num * (unit // den) for num, den in ratios], unit
    signed = not (code == 1 and p2 == 0)
    raw = memoryview(raw)
    return [int.from_bytes(raw[i:i + width], "little", signed=signed) for i in range(0, len(raw), width)], 1


def stands_out(d, n, s):
    """Whether a node of degree `d` stands out among `n` whose degrees add up to `s`
    (egmap.md § 5.3): `(n − 1) · Σ_{i ≥ d} t(i) < Σ_{i < d} t(i)`, from a bound below and one
    above of each sum over `t(d)`, in units of `2^-BITS`."""
    if d * n < s or d == 0:
        return False
    low, high, least, most, i = [1 << BITS] * 4 + [d]
    # Until what is left is below a geometric sum of ratio 1/2.
    while most > 2 or 2 * s > i * n:
        i += 1
        least, most = least * s // (i * n), -(-most * s // (i * n))
        low, high = low + least, high + most
    high += 4
    below, above, least, most = 0, 0, 1 << BITS, 1 << BITS
    for i in range(d, 0, -1):
        least, most = least * i * n // s, -(-most * i * n // s)
        below, above = below + least, above + most
        if below > (n - 1) * high:
            return True
    need(above < (n - 1) * low, f"a degree of {d} among {n} of {s} in all: too near to tell")
    return False


class Tree:
    """The map tree (eg-communities.md § 6), in the order of the map (egmap.md § 5.5)."""

    def __init__(self, graph, name):
        self.parent, self.nodes, kind, self.home = (
            graph.values(f"{name}/{part}") for part in ("parent", "nodes", "kind", "membership"))
        self.internal, self.volume = graph.values(f"{name}/internal"), graph.values(f"{name}/volume")
        self.kind = [KINDS[k] for k in kind]
        regions = len(self.parent)
        self.children = [[] for _ in range(regions)]
        for r in range(1, regions):
            self.children[self.parent[r]].append(r)
        self.rank = [0] * regions
        for kids in self.children:
            for i, r in enumerate(kids):
                self.rank[r] = i + 1
        members = [[] for _ in range(regions)]
        for v, r in enumerate(self.home):
            members[r].append(v)
        self.order, self.first, self.depth = [], [0] * regions, [0] * regions
        stack = [0] if regions else []
        while stack:
            r = stack.pop()
            self.first[r] = len(self.order)
            self.order += members[r]
            for c in reversed(self.children[r]):
                self.depth[c] = self.depth[r] + 1
                stack.append(c)
        self.position = [0] * len(self.order)
        for p, v in enumerate(self.order):
            self.position[v] = p

    def path(self, r):
        """The regions from the child of the root around `r` to `r`."""
        out = []
        while r:
            out.append(r)
            r = self.parent[r]
        return out[::-1]

    def merged(self):
        out = [0] * len(self.parent)
        for r in range(len(self.parent) - 1, 0, -1):
            if self.kind[self.parent[r]] == egmap.AGGREGATE:
                out[self.parent[r]] += out[r] if self.kind[r] == egmap.AGGREGATE else 1
        return out

    def levels(self):
        """The modularity of the partition of each level, from the weights that Leiden read."""
        total, out = self.volume[0], []
        for level in range(1, max(self.depth) + 1):
            of = [r for r, d in enumerate(self.depth) if d == level or d < level and not self.children[r]]
            inside, squares = sum(self.internal[r] for r in of), sum(self.volume[r] ** 2 for r in of)
            out.append((2 * inside * total - squares) / total ** 2 if total else 0.0)
        return out


class Pairs:
    """The pairs of the graph, a pair of an undirected one once, and what each has of every
    measure of the map."""

    def __init__(self, graph, measures):
        self.offsets, self.targets = adjacency(graph, "adjacency.out")
        params = graph.record("adjacency.out.index")
        self.directed = params["directed"] != "false"
        entries, scope = len(self.targets), "adjacency.out.pair"
        self.repeats = events(graph, "adjacency.out", entries)
        if params.get("duplicates") == "sum":
            self.repeats = column(graph, scope, "edges")[0]
        self.amounts, self.units = [], []
        for m in measures:
            values, unit = {"pairs": lambda: ([1] * entries, 1), "events": lambda: (self.repeats or [1] * entries, 1),
                            "sum": lambda: column(graph, scope, m["column"])}[m["kind"]]()
            self.amounts.append(values)
            self.units.append(unit)

    def __iter__(self):
        """Each pair: its two nodes, and its entry."""
        for u, (at, end) in enumerate(itertools.pairwise(self.offsets)):
            for e in range(at, end):
                if self.directed or u <= self.targets[e]:
                    yield u, self.targets[e], e


def recount(path, graph):
    need(egmap.dump(path)["popping"] == 0, "an entity that a deeper zoom has lost")
    m = egmap.open_map(path)
    said = m.metadata.said
    vals = m.values()
    # The bits of the floats as the numbers that they are.
    for name, a in m.arrays.items():
        if a.element in (egmap.F32, egmap.F64):
            code = "fI" if a.element == egmap.F32 else "dQ"
            vals[name] = struct.unpack(f"<{a.count}{code[0]}", struct.pack(f"<{a.count}{code[1]}", *vals[name]))

    def same(name, expected):
        found, expected = vals.pop(name, None), list(expected)
        need(found is not None, f"the map has no {name}")
        need(len(found) == len(expected), f"{name}: {len(found)} values, not {len(expected)}")
        for i, (a, b) in enumerate(zip(found, expected)):
            need(a == b, f"{name}[{i}] is {a}, not {b}")

    source, measures = said["source"], said["measures"]
    name = f"results/map/{source['hierarchy']['key']}"
    tree, pairs = Tree(graph, name), Pairs(graph, measures)
    n, regions = len(tree.order), len(tree.parent)
    need(source["graph"] == eg.identity(graph.f, list(graph.found.values())), "the identity of the graph")
    digests = eg.column_digests(graph.f, list(graph.found.values()))
    for of in measures:
        if of["kind"] == "sum":
            scopes = ("adjacency.out.event", "adjacency.out.pair", "edges")
            section = next(s for s in (f"{scope}/arrow/{of['column']}" for scope in scopes) if s in graph.found)
            need(of["digest"] == digests.get(section), f"the digest of {of['column']}")

    # The regions (§ 5.3) and the order (§ 5.5).
    same("regions.parent", tree.parent)
    same("regions.kind", tree.kind)
    same("regions.nodes", tree.nodes)
    same("regions.merged", tree.merged())
    if n:
        same("regions.first", tree.first)
        same("order.map", tree.order)
        same("order.inverse", tree.position)

    # What each pair adds: to the regions that hold both ends, to those that hold one, to the
    # row between the siblings where the two part, and to the rows of what is inside these.
    ways = 1 + pairs.directed
    kinds = range(len(measures))
    zero = lambda: [0] * (ways * len(measures))
    inside, leaves, enters = (defaultdict(lambda: [0] * len(measures)) for _ in range(3))
    rows, links, loops = defaultdict(zero), [{} for _ in range(n)], []
    paths = [tree.path(r) for r in range(regions)]

    def add(to, amounts):
        for i in kinds:
            to[i] += amounts[i]

    all_events = 0
    for u, v, e in pairs:
        amounts = [values[e] for values in pairs.amounts]
        all_events += pairs.repeats[e] if pairs.repeats else 1
        if u == v:
            loops.append(tree.position[u])
        else:
            # For each end: what leaves it, then what enters it.
            p, q = tree.position[u], tree.position[v]
            links[p].setdefault(q, [None, None])[0] = e
            links[q].setdefault(p, [None, None])[pairs.directed] = e
        a, b = paths[tree.home[u]], paths[tree.home[v]]
        k = 0
        while k < len(a) and k < len(b) and a[k] == b[k]:
            k += 1
        for r in (0, *a[:k]):
            add(inside[r], amounts)
        for r in a[k:]:
            add(leaves[r], amounts)
        for r in b[k:]:
            add(enters[r], amounts)
        if k == len(a):
            continue
        back = zero()
        there = amounts + [0] * (len(back) - len(amounts))
        back[len(back) - len(amounts):] = amounts
        for side, other, sums in ((a, b[k], there), (b, a[k], back)):
            for r in side[k:]:
                row = rows[r, other]
                for i, x in enumerate(sums):
                    row[i] += x

    # The nodes and the links.
    degrees = [len(row) for row in links]
    for p in loops:
        degrees[p] += 2
    if n:
        same("adjacency.offsets", itertools.accumulate(map(len, links), initial=0))
        same("adjacency.targets", (q for row in links for q in sorted(row)))
        if pairs.directed:
            same("adjacency.dir", ((row[q][0] is not None) + 2 * (row[q][1] is not None)
                                   for row in links for q in sorted(row)))
        if loops:
            same("adjacency.loops", sorted(loops))
        members = []
        for r in range(regions):
            held = range(tree.first[r], tree.first[r] + tree.nodes[r])
            best = sorted(held, key=lambda p: (-degrees[p], tree.order[p]))[:3]
            total = sum(degrees[p] for p in held)
            named = tree.kind[r] != egmap.AGGREGATE
            keep = itertools.takewhile(lambda p: 10 * degrees[p] >= degrees[best[0]]
                                       and stands_out(degrees[p], len(held), total), best if named else [])
            members += (list(keep) + [egmap.NO_MEMBER] * 3)[:3]
        same("regions.main", members)

    # The rows: those of the matrix by the rank of the two, the others by region.
    matrix, outer = [[] for _ in range(regions)], [[] for _ in range(regions)]
    for a, b in rows:
        if tree.parent[a] != tree.parent[b]:
            outer[a].append(b)
        elif a < b:
            matrix[tree.parent[a]].append((a, b))
    matrix = [sorted(of) if len(tree.children[p]) <= egmap.MAX_RANK else [] for p, of in enumerate(matrix)]
    outer = [sorted(of) for of in outer]
    siblings = [pair for of in matrix for pair in of]
    around = [(r, g) for r, of in enumerate(outer) for g in of]
    if n:
        same("matrix.offsets", itertools.accumulate(map(len, matrix), initial=0))
        same("matrix.pairs", (tree.rank[a] << 16 | tree.rank[b] for a, b in siblings))
        same("outer.offsets", itertools.accumulate(map(len, outer), initial=0))
        same("outer.regions", (g for _, g in around))

    # The amounts of every measure, a float rounded once, and once more for two directions.
    for i, of in enumerate(measures):
        unit, real = pairs.units[i], of["type"] == "float64"
        shown = (lambda x: x / unit) if real else (lambda x: x)
        name = f"measures.{of['name']}"
        between = lambda a, b, way: shown(rows[a, b][way * len(measures) + i])
        of_link = lambda e: 0 if e is None else shown(pairs.amounts[i][e])
        cells = [link for row in links for _, link in sorted(row.items())]
        same(f"{name}.internal", (shown(inside[r][i]) for r in range(regions)))
        if pairs.directed:
            same(f"{name}.out", (shown(leaves[r][i]) for r in range(regions)))
            same(f"{name}.in", (shown(enters[r][i]) for r in range(regions)))
        else:
            same(f"{name}.external", (shown(leaves[r][i] + enters[r][i]) for r in range(regions)))
        parts = [("out", 0), ("in", 1)] if pairs.directed else [(None, 0)]
        for part, way in parts if n else []:
            array_of = lambda what: f"{name}.{what}" + (f".{part}" if part else "")
            same(array_of("matrix"), (between(a, b, way) for a, b in siblings))
            same(array_of("outer"), (between(a, b, way) for a, b in around))
            if i == 0 and of["kind"] != "pairs":
                same(array_of("links"), (of_link(link[way]) for link in cells))
        joined = [sum(between(a, b, way) for _, way in parts) for a, b in siblings + around]
        extent(of, "between_regions", joined, real)
        extent(of, "between_nodes", [sum(of_link(link[way]) for _, way in parts) for link in cells], real)
        if i == 0:
            exact = lambda a, b: sum(Fraction(between(a, b, way)) for _, way in parts)
            partner = [0] * regions
            for r in range(1, regions):
                joined = [g for g in tree.children[tree.parent[r]] if (r, g) in rows]
                partner[r] = min(joined, key=lambda g: (-exact(r, g), g), default=0)
            same("regions.partner", partner)

    places(graph, name_of_layout(graph, source), tree, vals)
    need(not vals, f"arrays that nothing gives: {sorted(vals)}")
    count = sum(1 for _ in pairs)
    need(m.table["edges"] == count and source["edges"] == all_events, "the pairs, or the stored edges")
    need(source["directed"] == pairs.directed, "whether the graph is directed")
    for level, q in zip(said["levels"], tree.levels(), strict=True):
        need(abs(level["modularity"] - q) < 1e-12, f"a level's modularity is {level['modularity']}, not {q}")
    m.close()
    return {"nodes": n, "regions": regions, "pairs": count, "links": sum(map(len, links)),
            "matrix": len(siblings), "outer": len(around), "measures": [of["kind"] for of in measures]}


def extent(measure, key, amounts, real):
    said = measure[key]
    found = said and [float(said[k]) if real else int(said[k]) for k in ("least", "most")]
    need(found == ([min(amounts), max(amounts)] if amounts else None), f"measure {measure['name']}: {key}")


def name_of_layout(graph, source):
    """The layout of the map's tree."""
    tree = f"results/map/{source['hierarchy']['key']}"
    for name, entry in graph.found.items():
        if name.startswith("results/layout/") and name.count("/") == 2 and entry[1] == 10:
            if graph.record(name)["tree"] == tree:
                return name
    raise Different("the graph file has no layout of the map's tree")


def places(graph, name, tree, vals):
    """The discs and the places on the map, from those of the layout in the disc around each."""
    own, radius, places = (graph.values(f"{name}/{part}") for part in ("discs", "radius", "places"))
    at = [(0.5, 0.5, 0.5)]
    found = vals.pop("regions.disc")
    for r in range(len(tree.parent)):
        if r:
            x, y, size = at[tree.parent[r]]
            at.append((x + size * own[3 * r], y + size * own[3 * r + 1], size * own[3 * r + 2]))
        need(all(abs(a - b) < NEAR for a, b in zip(found[3 * r:3 * r + 3], at[r])), f"the disc of region {r}")
    if not tree.order:
        return
    found = vals.pop("positions")
    for p, v in enumerate(tree.order):
        x, y, size = at[tree.home[v]]
        want = x + size * places[2 * v], y + size * places[2 * v + 1]
        need(all(abs(a - b) < NEAR for a, b in zip(found[2 * p:2 * p + 2], want)), f"the place of node {v}")


# The type codes of eg-columns.md § 2.
FLOATS = 2
# The kinds of eg-communities.md § 6 as those of egmap.md § 3.2.
KINDS = {0: egmap.ROOT, 1: egmap.SUPER, 2: egmap.COMMUNITY, 3: egmap.SUBCOMMUNITY, 4: egmap.AGGREGATE}
# How far binary32 may move a disc from its exact place, one step of rounding a level.
NEAR = 1e-6


def main():
    files = sys.argv[1:]
    if not files or len(files) % 2:
        raise SystemExit(__doc__)
    for path, graph in zip(files[::2], files[1::2]):
        try:
            out = recount(path, Graph(graph))
        except (Different, eg.Bad, egmap.EgmapError) as e:
            print(json.dumps({"map": path, "error": str(e)}))
            raise SystemExit(1) from None
        print(json.dumps(out))


if __name__ == "__main__":
    main()
