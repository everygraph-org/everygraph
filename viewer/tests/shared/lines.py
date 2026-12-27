# SPDX-License-Identifier: Apache-2.0 OR MIT
"""Regions and the lines that they have, for every program that draws a map.

    python3 -I lines.py > lines.json

Written from docs/spec/egmap.md § 3.8 alone, with fractions for what is exact there. In the file a
whole amount is a string, and one of a `float64` measure a number; a node has the radius null. The
lines of a region are in their order: `[a, b, room, room of the links, bow]`, with null for never.
"""

import json
import math
import random
import struct
from fractions import Fraction


def f32(x):
    return struct.unpack("<f", struct.pack("<f", x))[0]


def lines(r, members, pairs):
    leaf = all(m[2] is None for m in members)

    def square(a, b):
        dx, dy = members[a][0] - members[b][0], members[a][1] - members[b][1]
        return dx * dx + dy * dy

    def length(a, b):
        long = math.sqrt(square(a, b))
        for m in (a, b):
            if members[m][2] is not None:
                long -= members[m][2]
        return max(long, 0.0)

    def coupling(a, b, w):
        if w == 0:
            return Fraction(0)
        va, vb = (max(Fraction(members[m][3]), Fraction(w)) for m in (a, b))
        return Fraction(w) / (va * vb)

    def nearer(p):
        return square(p[0], p[1]), p[0], p[1]

    first = sorted(pairs, key=lambda p: (-(Fraction(p[2]) if leaf else coupling(*p[:3])), *nearer(p)))
    # The parts that the pairs have joined so far, as sets.
    part = {m: {m} for m in range(len(members))}
    forest = set()
    for a, b, *_ in first:
        if b not in part[a]:
            forest.add((a, b))
            whole = part[a] | part[b]
            part.update(dict.fromkeys(whole, whole))
    order = sorted(pairs, key=lambda p: ((p[0], p[1]) not in forest, -Fraction(p[2]), *nearer(p)))

    has = [0] * len(members)
    kept = []
    for a, b, *_ in order:
        over = leaf and (has[a] >= 105 or has[b] >= 105)
        kept.append(not over)
        if not over:
            has[a] += 1
            has[b] += 1
    area = math.pi * (r * r)
    long = 0.0
    for a, b, *_ in order:
        long += length(a, b)
    out, so_far, links = [], 0.0, long
    for (a, b, _, n), here in zip(order, kept):
        if not here:
            out.append([a, b, None, None, None])
            continue
        so_far += length(a, b)
        links += n * math.sqrt(square(a, b)) - length(a, b)
        out.append([a, b, ((12.0 if leaf else 24.0) * so_far) / area, None if leaf else (12.0 * links) / area,
                    None if leaf else bow(members, a, b)])
    return out


def bow(members, a, b):
    (ax, ay, *_), (bx, by, *_) = members[a], members[b]
    dx, dy = bx - ax, by - ay
    others = [m[:3] for i, m in enumerate(members) if i not in (a, b) and m[2] is not None]
    costs = []
    for s in (0.12, -0.12, 0.04, -0.04, 0.2, -0.2):
        cx, cy = (ax + bx) / 2 - 2 * s * dy, (ay + by) / 2 + 2 * s * dx
        hits = 0
        for j in range(32):
            t = (2 * j + 1) / 64
            x = (1 - t) * (1 - t) * ax + 2 * t * (1 - t) * cx + t * t * bx
            y = (1 - t) * (1 - t) * ay + 2 * t * (1 - t) * cy + t * t * by
            hits += any((ox - x) * (ox - x) + (oy - y) * (oy - y) < o * o for ox, oy, o in others)
        costs.append((125 * hits + round(1400 * abs(s)), len(costs), s))
    return min(costs)[2]


def discs(rng, n, room=0.45):
    """`n` discs of several sizes in the middle of the map, none on another."""
    placed = []
    while len(placed) < n:
        r = room / math.sqrt(n) * rng.uniform(0.15, 0.9)
        x, y = rng.uniform(0.05 + r, 0.95 - r), rng.uniform(0.05 + r, 0.95 - r)
        if all(math.hypot(x - u, y - v) > r + s for u, v, s in placed):
            placed.append((f32(x), f32(y), f32(r * 0.999)))
    return placed


def with_volumes(places, pairs, inside):
    """The volume of each member: what its pairs have, and twice what is in it."""
    total = [2 * w for w in inside]
    for a, b, w, _ in pairs:
        total[a] += w
        total[b] += w
    return [(*place, volume) for place, volume in zip(places, total)]


def some(rng, n, count):
    every = [(a, b) for a in range(n) for b in range(a + 1, n)]
    return sorted(rng.sample(every, count))


def cases():
    rng = random.Random(73)
    # A leaf without weights: only the distance and the ids decide.
    nodes = [(x, y, None) for x, y, _ in discs(rng, 14)]
    pairs = [(a, b, 1, 1) for a, b in some(rng, 14, 40)]
    yield "a small graph", 0.5, with_volumes(nodes, pairs, [0] * 14), pairs
    # Many ways are of one length: the ids decide.
    grid = [(f32(0.25 + 0.125 * (i % 4)), f32(0.25 + 0.125 * (i // 4)), None) for i in range(16)]
    pairs = [(a, b, 1, 1) for a, b in some(rng, 16, 70)]
    yield "nodes on a grid", 0.5, with_volumes(grid, pairs, [0] * 16), pairs
    # Repeated pairs: the amount counts rows, and more than the pairs.
    nodes = [(x, y, None) for x, y, _ in discs(rng, 12)]
    pairs = [(a, b, rng.choice((1, 1, 2, 7, 40)), 1) for a, b in some(rng, 12, 45)]
    yield "a leaf with repeated pairs", 0.4, with_volumes(nodes, pairs, [0] * 12), pairs
    pairs = [(a, b, 0 if w == 40 else w, 1) for a, b, w, _ in pairs]
    yield "a leaf with amounts of 0", 0.4, with_volumes(nodes, pairs, [0] * 12), pairs
    # A star past the limit of one node, with a ring of a few of its leaves.
    angles = [2 * math.pi * i / 130 for i in range(130)]
    star = [(0.5, 0.5, None)] + [(f32(0.5 + (0.2 + 0.002 * (i % 7)) * math.cos(t)), f32(0.5 + 0.21 * math.sin(t)), None)
                                 for i, t in enumerate(angles)]
    pairs = [(0, i, 1, 1) for i in range(1, 131)] + [(i, i + 1, 1, 1) for i in range(1, 9)]
    yield "a star of 130 leaves", 0.25, with_volumes(star, pairs, [0] * 131), pairs
    # Regions: what is inside, loops too, makes a volume.
    places = discs(rng, 24)
    pairs = []
    for a, b in some(rng, 24, 170):
        links = rng.choice((1, 1, 2, 5, 60, 900))
        pairs.append((a, b, links, links))
    yield "regions", 0.5, with_volumes(places, pairs, [rng.randrange(1, 4000) for _ in range(24)]), pairs
    # Exact amounts past 2^53 that differ in the last digit.
    pairs = [(a, b, 10**30 + rng.randrange(3), 1 + rng.randrange(4)) for a, b, *_ in pairs]
    yield "regions with amounts of 30 digits", 0.5, with_volumes(places, pairs, [10**31] * 24), pairs
    # Couplings that no quotient of binary64 tells apart, and volumes that are rounded below an amount.
    pairs = [(a, b, 0.1 * (1 + rng.randrange(4)), 1 + rng.randrange(9)) for a, b, *_ in pairs]
    volumes = with_volumes(places, pairs, [0.0] * 24)
    volumes = [(x, y, r, v if i % 5 else 0.05) for i, (x, y, r, v) in enumerate(volumes)]
    yield "regions with amounts of float64", 0.5, volumes, pairs
    # Regions with nodes beside them, which no child holds.
    places = [(x, y, r if i < 9 else None) for i, (x, y, r) in enumerate(discs(rng, 15))]
    pairs = [(a, b, n := rng.randrange(1, 30), n) for a, b in some(rng, 15, 60)]
    yield "regions and nodes", 0.5, with_volumes(places, pairs, [50] * 9 + [0] * 6), pairs
    # The top of a large map.
    places = discs(rng, 64, 0.5)
    sizes = [int(1e6 / (i + 1)) for i in range(64)]
    pairs = []
    for a, b in some(rng, 64, 900):
        links = max(1, int(sizes[a] * sizes[b] / 1e7 * rng.uniform(0.01, 3)))
        pairs.append((a, b, links, links))
    yield "the top of a large map", 0.5, with_volumes(places, pairs, [8 * s for s in sizes]), pairs


def plain(amount):
    return amount if isinstance(amount, float) else str(amount)


if __name__ == "__main__":
    out = []
    for name, r, members, pairs in cases():
        r = f32(r)
        out.append(json.dumps({
            "name": name, "r": r, "members": [[x, y, m, plain(v)] for x, y, m, v in members],
            "pairs": [[a, b, plain(w), n] for a, b, w, n in pairs], "lines": lines(r, members, pairs),
        }, separators=(",", ":")))
    print("[\n" + ",\n".join(out) + "\n]")
