#!/usr/bin/env python3
# SPDX-License-Identifier: Apache-2.0 OR MIT
"""Checks the geometry of the layouts stored in graph files, from the specification alone
(docs/spec/eg-layout.md, docs/spec/eg-communities.md section 6), through the independent
reader of the container, tools/eg_container.py.

    geometry.py FILE...

Every disc is inside its parent's, no two siblings and no two nodes of a leaf overlap, and
the areas of siblings are as their nodes. The stored values are taken exactly: where 64-bit
floats cannot tell, fractions do. Prints the number of discs checked; exits 1 at the first
file that breaks a rule or holds no layout.
"""

import array
import fractions
import importlib.util
import math
import pathlib
import struct
import sys

READER = pathlib.Path(__file__).resolve().parents[3] / "tools" / "eg_container.py"
TYPES = {1: "I", 2: "Q", 3: "f"}


def container():
    spec = importlib.util.spec_from_file_location("eg_container", READER)
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


def values(f, section):
    """The typed values of a section of kind 10."""
    if section is None or section[1] != 10:
        raise SystemExit("a part of the result is missing")
    f.seek(section[3])
    data = f.read(section[4])
    if data[:8] != b"EGRES\0\0\0":
        raise SystemExit(f"{section[0]}: not typed values")
    out = array.array(TYPES[struct.unpack_from("<I", data, 8)[0]])
    out.frombytes(data[16:])
    if sys.byteorder == "big":
        out.byteswap()
    return out


def least(terms):
    """The sign of a sum of products of two floats: of `[(1, x, x), (-1, r, r)]`, x² − r²."""
    near = math.fsum(s * a * b for s, a, b in terms)
    if abs(near) > 1e-12:
        return near
    return sum(s * fractions.Fraction(a) * fractions.Fraction(b) for s, a, b in terms)


def inside(x, y, r):
    # (1 − r)² − x² − y² ≥ 0
    return 0 < r <= 1 and least([(1, 1, 1), (-2, 1, r), (1, r, r), (-1, x, x), (-1, y, y)]) >= 0


def clear(p, q):
    # (x − x')² + (y − y')² − (r + r')² ≥ 0
    (x, y, r), (a, b, s) = p, q
    far = abs(x - a) > r + s + 1e-6 or abs(y - b) > r + s + 1e-6
    return far or least([(1, x, x), (-2, x, a), (1, a, a), (1, y, y), (-2, y, b), (1, b, b),
                         (-1, r, r), (-2, r, s), (-1, s, s)]) >= 0


def group(what, discs, sizes):
    """The discs that share a parent, against each rule."""
    for i, p in enumerate(discs):
        if not inside(*p):
            raise SystemExit(f"{what}: disc {i} {p} is not in its parent's")
        for j in range(i):
            if not clear(p, discs[j]):
                raise SystemExit(f"{what}: discs {j} and {i} overlap")
            a, b = p[2] ** 2 * sizes[j], discs[j][2] ** 2 * sizes[i]
            if abs(a - b) > 1e-6 * (a + b):
                raise SystemExit(f"{what}: the areas of {j} and {i} are not as their nodes")


def check(reader, path):
    checked = 0
    with open(path, "rb") as f:
        found = {e[0]: e for e in reader.open_container(f)[3]}
        layouts = [n for n, e in found.items() if e[1] == 10 and n.startswith("results/layout/") and n.count("/") == 2]
        if not layouts:
            raise SystemExit(f"{path}: no layout")
        for name in layouts:
            tree = reader.record(f, found[found[name][6]])["tree"]
            def part(result, name):
                return values(f, found.get(f"{result}/{name}"))
            regions, nodes = values(f, found[name])
            parent, sizes, leaf = (part(tree, p) for p in ("parent", "nodes", "membership"))
            discs, radius, places = (part(name, p) for p in ("discs", "radius", "places"))
            lengths = [len(x) for x in (parent, sizes, leaf, discs, radius, places)]
            if lengths != [regions, regions, nodes, 3 * regions, regions, 2 * nodes]:
                raise SystemExit(f"{path}: parts of the wrong lengths {lengths}")
            if tuple(discs[:3]) != (0, 0, 1):
                raise SystemExit(f"{path}: the root is not the unit disc")
            children, members = {}, {}
            for x in range(1, regions):
                children.setdefault(parent[x], []).append(x)
            for v, x in enumerate(leaf):
                members.setdefault(x, []).append(v)
            for p, xs in children.items():
                group(f"{path}: region {p}", [tuple(discs[3 * x:3 * x + 3]) for x in xs], [sizes[x] for x in xs])
            for x, vs in members.items():
                group(f"{path}: leaf {x}", [(places[2 * v], places[2 * v + 1], radius[x]) for v in vs], [1] * len(vs))
            checked += regions + nodes
    return checked


if __name__ == "__main__":
    if len(sys.argv) < 2:
        raise SystemExit(__doc__)
    reader = container()
    print(sum(check(reader, path) for path in sys.argv[1:]))
