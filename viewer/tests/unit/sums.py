# SPDX-License-Identifier: Apache-2.0 OR MIT
"""How much of a graph the lines of a view show, counted link by link, to hold the viewer to it.

    python3 -I sums.py EGMAP_PY LINES_PY DIRECTORY

One line of JSON for each view of each map of the fixtures with links: `map`, `view` (`x`, `y`, `zoom`,
`width`, `height`), then the amounts of docs/spec/egmap.md § 3.8 in the main measure, `drawn`, `leftOut`
and `inside`, each a string where it is exact; `pairs` and `lines`, how many pairs of things in the view
are joined and drawn; and `dashes`. It is written from the specification alone, and takes what joins two
things from the links one by one: the viewer takes it from the matrix and the outer rows.
"""

import importlib.util
import json
import math
import pathlib
import random
import sys
from collections import defaultdict
from fractions import Fraction


def module(name, path):
    spec = importlib.util.spec_from_file_location(name, path)
    made = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(made)
    return made


egmap = module("egmap", sys.argv[1])
rule = module("lines", sys.argv[2])
MOST = 20_000  # nodes of a map that is counted
VIEWS = 60
NEVER = math.inf
ZMIN = 8  # the column of a region and of a node in a tile with the zoom from which it is drawn


class Map:
    def __init__(self, path):
        m = egmap.open_map(str(path))
        self.m, self.vals = m, m.values()
        v = self.vals
        self.measures = m.metadata.said["measures"]
        self.directed = m.metadata.said["source"]["directed"]
        self.pairs = next(q for q in self.measures if q["kind"] == "pairs")
        # A kind of a later format is not known, and then the pairs are said.
        self.main = self.measures[0] if self.measures[0]["kind"] in ("pairs", "events", "sum") else self.pairs
        least = [Fraction(q["least"]) for q in (self.main.get("between_regions"), self.main.get("between_nodes")) if q]
        self.negative = any(x < 0 for x in least)
        self.counted = self.pairs if self.negative else self.main
        self.parent, self.kind = v["regions.parent"], v["regions.kind"]
        self.disc = egmap.discs_of(v)
        self.span = [(a, a + n) for a, n in zip(v["regions.first"], v["regions.nodes"])]
        self.children = defaultdict(list)
        for i, p in enumerate(self.parent):
            if i:
                self.children[p].append(i)
        places = [egmap.f32(b, "positions") for b in v["positions"]]
        self.place = list(zip(places[::2], places[1::2]))
        self.zoom_of_region, self.zoom_of_node = {}, {}
        for t in m.tiles():
            for row in t["regions"]:
                self.zoom_of_region[row[0]] = row[ZMIN]
            for row in t["nodes"]:
                self.zoom_of_node[row[0]] = row[ZMIN]
        self.id = v["order.map"]
        off, to = v["adjacency.offsets"], v["adjacency.targets"]
        self.links = [(u, to[e], e) for u in range(len(off) - 1) for e in range(off[u], off[u + 1])]
        # Each drawn region: what is drawn in it.
        self.members, self.around = {}, {}
        self.home = {}
        self.fill(0)

    def fill(self, top):
        """The members of a drawn region, or of the root, and of those in it."""
        regions, nodes, todo = [], [], [top]
        limit = math.inf if top == 0 else self.disc[top][2]
        while todo:
            i = todo.pop()
            at = self.span[i][0]
            for c in self.children[i]:
                if (self.kind[c] == self.kind[i] == egmap.AGGREGATE) or 10 * self.disc[c][2] > 9 * limit:
                    todo.append(c)
                else:
                    regions.append(c)
                at = self.span[c][1]
            nodes += range(at, self.span[i][1])
        self.members[top] = (sorted(regions), sorted(nodes))
        for u in nodes:
            self.home[u] = top
        for c in regions:
            self.around[c] = top
            self.fill(c)

    def amount(self, measure, e):
        """What a link stands for, from its first node and back."""
        name = measure["name"]
        if measure["kind"] == "pairs":
            if not self.directed:
                return [1]
            code = self.vals["adjacency.dir"][e]
            return [code & 1, code >> 1]
        return [self.number(measure, self.vals[f"measures.{name}.links{way}"][e]) for way in ((".out", ".in") if self.directed else ("",))]

    @staticmethod
    def number(measure, value):
        return Fraction(egmap.f64(value, "an amount")) if measure["type"] == "float64" else value

    def of_region(self, measure, what, i):
        return self.number(measure, self.vals[f"measures.{measure['name']}.{what}"][i])

    @staticmethod
    def said(measure, ways):
        """The sum of each way, rounded as the file rounds it, and the ways added."""
        if measure["type"] != "float64":
            return sum(ways)
        return Fraction(float(sum(float(w) for w in ways)))

    def way_up(self, u):
        way = [("n", u)]
        i = self.home[u]
        while True:
            way.append(("r", i))
            if i == 0:
                return way
            i = self.around[i]

    def has_row(self, a, b):
        """Whether a list of the file says what joins two members (§ 5.3)."""
        if "n" in (a[0], b[0]):
            return True

        def above(i):
            while i:
                i = self.parent[i]
                yield i

        return self.parent[a[1]] in above(b[1]) or self.parent[b[1]] in above(a[1])

    def prepare(self):
        """The lines of every region."""
        joined = defaultdict(lambda: defaultdict(list))
        self.over = defaultdict(list)  # the links of a pair of members
        for u, w, e in self.links:
            if u >= w:
                continue
            up, down = self.way_up(u), self.way_up(w)
            while up[-2:-1] == down[-2:-1]:
                up.pop()
                down.pop()
            a, b, d = up[-2], down[-2], up[-1][1]
            back = (a[0] == "n", a[1]) > (b[0] == "n", b[1])
            joined[d][(b, a) if back else (a, b)].append((e, back))
            self.over[(b, a) if back else (a, b)].append((u, w, e))
        self.regions = {}
        for d, (regions, nodes) in self.members.items():
            keys = [("r", i) for i in regions] + [("n", u) for u in nodes]
            at = {k: i for i, k in enumerate(keys)}
            leaf = not regions
            r = self.disc[d][2]
            own = (6 if leaf else 14) * math.sqrt(2 * len(keys)) / r if keys else 0.0
            degree = defaultdict(int)
            volume = defaultdict(int)
            for u, _, e in self.links:
                if self.home[u] == d:
                    degree[u] += 1
                    volume[u] += self.said(self.counted, self.amount(self.counted, e))
            c = self.counted
            sides = ("out", "in") if self.directed else ("external",)
            size = [2 * self.of_region(c, "internal", i) + sum(self.of_region(c, s, i) for s in sides) for i in regions]
            places = [self.disc[i] for i in regions] + [(*self.place[u], None) for u in nodes]
            pairs, main, lost = [], {}, []
            for (a, b), links in joined[d].items():
                def total(measure):
                    ways = [0] * (2 if self.directed else 1)
                    for e, back in links:
                        for i, x in enumerate(self.amount(measure, e)[::-1 if back else 1]):
                            ways[i] += x
                    return self.said(measure, ways)
                if not self.has_row(a, b):
                    lost.append(total(self.main))
                    continue
                pairs.append((at[a], at[b], total(c), len(links)))
                main[at[a], at[b]] = total(self.main)
            pairs.sort()
            found = rule.lines(r, [(*p, v) for p, v in zip(places, [*size, *(volume[u] for u in nodes)])],
                               [(a, b, w, n) for a, b, w, n in pairs])
            self.regions[d] = {"keys": keys, "own": own, "lines": found, "main": main, "degree": degree, "lost": lost,
                               "pairs": len(pairs)}

    def open(self, d):
        own = self.regions[d]["own"]
        return own if d == 0 else max(own, self.open(self.around[d]))

    def all_open(self, d):
        return max([self.open(d), *(self.all_open(c) for c in self.members[d][0])])

    def sums(self, x, y, zoom, width, height):
        k = 256 * 2 ** zoom
        scale = 256 * 2 ** max(zoom, 0)
        box = x - width / 2 / k, y - height / 2 / k, x + width / 2 / k, y + height / 2 / k

        def is_in(key):
            kind, i = key
            px, py, r = (*self.place[i], 0) if kind == "n" else self.disc[i]
            if kind == "r" and self.span[i][1] - self.span[i][0] == 1:
                r = 0
            dx, dy = max(box[0] - px, px - box[2], 0), max(box[1] - py, py - box[3], 0)
            return dx * dx + dy * dy <= r * r

        def drawn_from(key):
            kind, i = key
            zmin = self.zoom_of_node.get(self.id[i]) if kind == "n" else self.zoom_of_region.get(i)
            return NEVER if zmin is None else 256 * 2 ** zmin

        def is_open(d):
            return d == 0 and self.open(0) <= scale or d != 0 and drawn_from(("r", d)) <= scale and self.open(d) <= scale

        pairs = lines = dashes = 0
        drawn = left = inside = 0
        for d, group in self.regions.items():
            if not is_open(d) or (d != 0 and not is_in(("r", d))):
                continue
            keys = group["keys"]
            here = [is_in(key) for key in keys]
            for key, there in zip(keys, here):
                if there and key[0] == "r" and not is_open(key[1]):
                    inside += self.of_region(self.main, "internal", key[1])
            if sum(here) > 1 and self.is_part(d):
                # All of it that no row says, a loop of a node too.
                left += self.of_region(self.main, "internal", d) - sum(group["main"].values()) \
                    - sum(self.of_region(self.main, "internal", i) for kind, i in keys if kind == "r")
            for a, b, room, links_room, _ in group["lines"]:
                first = max(self.open(d), drawn_from(keys[a]), drawn_from(keys[b]))
                until = NEVER
                ends = [i for kind, i in (keys[a], keys[b]) if kind == "r"]
                if links_room is not None and ends and sum(self.span[i][1] - self.span[i][0] for i in ends) <= 16384:
                    until = max(first, room, links_room, *(self.all_open(i) for i in ends))
                if scale >= until:
                    for u, w, e in self.over[keys[a], keys[b]]:
                        if is_in(("n", u)) and is_in(("n", w)):
                            pairs += 1
                            amount = self.said(self.main, self.amount(self.main, e))
                            if max(drawn_from(("n", u)), drawn_from(("n", w))) <= scale:
                                lines, drawn = lines + 1, drawn + amount
                            else:
                                left += amount
                    continue
                if not (here[a] and here[b]):
                    continue
                pairs += 1
                if room is not None and max(first, room) <= scale:
                    lines, drawn = lines + 1, drawn + group["main"][a, b]
                else:
                    left += group["main"][a, b]
                if room is None and first <= scale and 1 in (group["degree"][keys[a][1]], group["degree"][keys[b][1]]):
                    dashes += 1
        return {"pairs": pairs, "lines": lines, "dashes": dashes,
                **{name: self.plain(v) for name, v in (("drawn", drawn), ("leftOut", left), ("inside", inside))}}

    def is_part(self, d):
        """Two regions of one parent in it are never drawn, so some pairs may have no row."""
        never = [i for i in range(1, len(self.parent)) if i not in self.around and self.span[d][0] <= self.span[i][0]
                 and self.span[i][1] <= self.span[d][1] and self.nearest(i) == d]
        return len({self.parent[i] for i in never}) < len(never)

    def nearest(self, i):
        while i and i not in self.around:
            i = self.parent[i]
        return i

    def plain(self, v):
        return float(v) if self.main["type"] == "float64" else str(v)


def views(rng, map_):
    most = map_.m.header["max_zoom"] + 4
    yield 0.5, 0.5, 0.0, 256, 256
    yield 0.5, 0.5, 1.0, 900, 700
    for _ in range(VIEWS):
        zoom = rng.uniform(-0.5, most)
        k = 256 * 2 ** zoom
        w, h = rng.choice(((900, 700), (400, 300), (1600, 1000)))
        # Near something: a view of nothing says nothing.
        px, py = rng.choice(map_.place)
        yield min(max(px + rng.uniform(-0.4, 0.4) * w / k, 0), 1), min(max(py + rng.uniform(-0.4, 0.4) * h / k, 0), 1), zoom, w, h


for path in sorted(pathlib.Path(sys.argv[3]).glob("*.egmap")):
    if path.name.startswith("refused-"):
        continue
    m = egmap.open_map(str(path))
    # The layout with coordinates is reserved: there a node may lie outside its region.
    if "adjacency.targets" not in m.arrays or not 0 < m.table["nodes"] <= MOST or m.metadata.layout != "nested-discs":
        continue
    counted = Map(path)
    counted.prepare()
    for x, y, zoom, width, height in views(random.Random(path.name), counted):
        print(json.dumps({"map": path.name, "view": {"x": x, "y": y, "zoom": zoom, "width": width, "height": height},
                          **counted.sums(x, y, zoom, width, height)}, separators=(",", ":")))
