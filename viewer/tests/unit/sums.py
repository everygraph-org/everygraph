# SPDX-License-Identifier: Apache-2.0 OR MIT
"""How much of a graph the lines of a view show, counted link by link, to hold the viewer to it.

    python3 -I sums.py EGMAP_PY LINES_PY DIRECTORY

One line of JSON for each view of each map of the fixtures with links: `map`, `view` (`x`, `y`, `zoom`,
`width`, `height`), then the amounts of docs/spec/egmap.md § 3.8 in the main measure, `drawn`, `leftOut`
and `inside`, each a string where it is exact; `pairs` and `lines`, how many pairs of things in the view
are joined and drawn; `dashes`; and `isFar`, whether the root is closed. It is written from the specification alone, and takes what joins two
things from the links one by one: the viewer takes it from the matrix and the outer rows.

The first views of a map have two more: `marks`, the pairs of things with a line, each with its depth
(null above all), its width, its ink and what it has at its two ends, and `things`, what the
links of some regions and nodes lead to (§ 3.8, "The links of one thing"). And each map has a line with
`overview`: the groups at the top, how much is in them, in the region that stands for the small ones and
between what is drawn there, how many links each of these is, the pairs of groups with the most between them, and what a sentence says a part of: how
much is in the groups and in all, and for each group what it is joined to most.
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
MANY = egmap.AGGREGATE, egmap.OTHER, egmap.UNGROUPED
DEPTH, ZMIN = 7, 8  # the columns of a region in a tile; a node has its zoom in the same one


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
        self.zoom_of_region, self.zoom_of_node, self.depth = {}, {}, {0: 0}
        for t in m.tiles():
            for row in t["regions"]:
                self.zoom_of_region[row[0]], self.depth[row[0]] = row[ZMIN], row[DEPTH]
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

    def form(self, amount, ways, smallest, largest, has_circle):
        """The width and the ink of a line, and what is at its two ends."""
        extents = [q for q in (self.counted.get("between_regions"), self.counted.get("between_nodes")) if q]
        least, most = min(Fraction(q["least"]) for q in extents), max(Fraction(q["most"]) for q in extents)
        width = 1.5
        if least < most:
            top = min(0.8 * math.log10(most / least), 4.5) if least > 0 else 4.5
            width += top * float((amount - least) / (most - least)) ** 0.25
        low, high = math.sqrt(smallest), math.sqrt(largest)
        ink = 0.25 + 0.65 * (math.sqrt(amount) - low) / (high - low) if low < high else 0.55
        if self.directed:
            there, back = ways
            both = 2 * min(ways) >= max(ways)
            ends = ["head" if both or back > there else "none", "head" if both or there > back else "none"]
        else:
            ends = ["dot" if has_circle and width >= 2.5 else "none"] * 2
        return [width, ink, *ends]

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
            pairs, main, ways_of, lost = [], {}, {}, []
            for (a, b), links in joined[d].items():
                def total(measure):
                    ways = [0] * (2 if self.directed else 1)
                    for e, back in links:
                        for i, x in enumerate(self.amount(measure, e)[::-1 if back else 1]):
                            ways[i] += x
                    return self.said(measure, ways), ways
                if not self.has_row(a, b):
                    lost.append(total(self.main)[0])
                    continue
                amount, ways_of[at[a], at[b]] = total(c)
                pairs.append((at[a], at[b], amount, len(links)))
                main[at[a], at[b]] = total(self.main)[0]
            pairs.sort()
            volumes = [*size, *(volume[u] for u in nodes)]
            found = rule.lines(r, [(*p, v) for p, v in zip(places, volumes)],
                               [(a, b, w, n) for a, b, w, n in pairs])
            self.regions[d] = {"keys": keys, "own": own, "lines": found, "main": main, "ways": ways_of, "degree": degree, "lost": lost,
                               "pairs": pairs, "volumes": volumes}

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

        marks = []
        # None where no pair joins two nodes, and then there is no link.
        of_links = self.counted["between_nodes"] and [Fraction(self.counted["between_nodes"][q]) for q in ("least", "most")]
        pairs = lines = dashes = 0
        drawn = left = inside = 0
        for d, group in self.regions.items():
            # A root that is closed has members that one sees, and no line.
            if d != 0 and not (is_open(d) and is_in(("r", d))):
                continue
            keys, amount_of = group["keys"], {(a, b): Fraction(w) for a, b, w, _ in group["pairs"]}
            here = [is_in(key) for key in keys]
            for key, there in zip(keys, here):
                if there and key[0] == "r" and not is_open(key[1]):
                    inside += self.of_region(self.main, "internal", key[1])
            if sum(here) > 1 and self.is_part(d):
                # All of it that no row says, a loop of a node too.
                own = self.of_region(self.main, "internal", d)
                rest = own - sum(group["main"].values()) - sum(self.of_region(self.main, "internal", i) for kind, i in keys if kind == "r")
                if self.main["type"] != "float64" or abs(rest) > Fraction(1, 10**9) * abs(own):
                    left += rest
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
                                ways = self.amount(self.counted, e)
                                marks.append([("n", u), ("n", w), None, *self.form(
                                    self.said(self.counted, ways), ways, *of_links, False)])
                                lines, drawn = lines + 1, drawn + amount
                            else:
                                left += amount
                    continue
                if not (here[a] and here[b]):
                    continue
                pairs += 1
                if room is not None and max(first, room) <= scale:
                    marks.append([keys[a], keys[b], self.depth[d], *self.form(
                        amount_of[a, b], group["ways"][a, b], min(amount_of.values()), max(amount_of.values()),
                        any(self.span[i][1] - self.span[i][0] > 1 for i in ends))])
                    lines, drawn = lines + 1, drawn + group["main"][a, b]
                else:
                    left += group["main"][a, b]
                if room is None and first <= scale and 1 in (group["degree"][keys[a][1]], group["degree"][keys[b][1]]):
                    dashes += 1
        self.seen = is_in, drawn_from, is_open, scale
        self.marks = [[self.named(a), self.named(b), *form] for a, b, *form in marks]
        return {"isFar": not is_open(0), "pairs": pairs, "lines": lines, "dashes": dashes,
                **{name: self.plain(v) for name, v in (("drawn", drawn), ("leftOut", left), ("inside", inside))}}

    def named(self, key):
        """As the viewer names it: a node by its id in the graph."""
        kind, i = key
        return f"node {self.id[i]}" if kind == "n" else f"region {i}"

    def holds(self, i, u):
        return self.span[i][0] <= u < self.span[i][1]

    def end_of_region(self, i, w):
        """What a link from region `i` to node `w` outside it leads to; None where no list says it."""
        d = self.around[i]
        far = next((c for c in self.members[d][0] if self.holds(c, w)), None)
        if far is not None and self.has_row(("r", i), ("r", far)):
            return "r", far
        if self.home[w] == d:
            return "n", w
        # A sibling of a region around it.
        up = self.parent[i]
        while up:
            for c in self.children[self.parent[up]]:
                if c != up and self.holds(c, w):
                    return "r", c
            up = self.parent[up]
        return None

    def end_of_node(self, u, w):
        """The node, or the outermost region with it and without `u` that is closed or outside the view."""
        is_in, _, is_open, _ = self.seen
        for key in reversed(self.way_up(w)[:-1]):
            if key[0] == "n" or not self.holds(key[1], u) and not (is_open(key[1]) and is_in(key)):
                return key

    def thing(self, key):
        """All that the links of one region or node lead to, of the last view."""
        is_in, drawn_from, _, scale = self.seen
        kind, i = key
        ends, total, ways, rest, links, loose = defaultdict(int), 0, [0, 0], 0, 0, 0
        for u, w, e in self.links:
            if u != i if kind == "n" else not self.holds(i, u) or self.holds(i, w):
                continue
            both = self.amount(self.main, e)
            amount = self.said(self.main, both)
            count = sum(self.amount(self.pairs, e))
            total, links = total + amount, links + count
            ways = [a + b for a, b in zip(ways, both)] if self.directed else ways
            end = self.end_of_node(u, w) if kind == "n" else self.end_of_region(i, w)
            if end is None:
                rest, loose = rest + amount, loose + count
            else:
                ends[end] += amount

        def where(end):
            return "away" if not is_in(end) else "here" if drawn_from(end) <= scale else "hidden"

        here = is_in(key)
        return {"thing": self.named(key), "isHere": here, "total": self.plain(total), "unlisted": self.plain(rest), "links": [links, loose],
                "ways": [self.plain(w) for w in ways] if self.directed else None,
                "ends": sorted([self.named(end), where(end) if here else "hidden", self.plain(v)] for end, v in ends.items())}

    def things(self, rng):
        is_in, _, _, _ = self.seen
        regions = [key for i in sorted(self.around) if is_in(key := ("r", i))]
        nodes = [key for i in range(len(self.place)) if is_in(key := ("n", i))]
        return [self.thing(key) for group in (regions, nodes) for key in rng.sample(group, min(3, len(group)))]

    def overview(self):
        top = 0
        while len(self.members[top][0]) == 1 and not self.members[top][1]:
            only = self.members[top][0][0]
            # One that holds the whole graph is no group beside others, unless nothing but subcommunities is in it.
            if self.kind[only] in MANY or all(self.kind[i] == egmap.SUBCOMMUNITY for i in self.members[only][0]):
                break
            top = only
        group = self.regions[top]
        keys, pairs = group["keys"], group["pairs"]
        regions, nodes = self.members[top]
        spans = [self.span[i] for i in regions] + [(u, u + 1) for u in nodes]
        member = {u: n for n, (a, b) in enumerate(spans) for u in range(a, b)}
        between = sum(self.said(self.main, self.amount(self.main, e)) for u, w, e in self.links if u < w and u in member and member[u] != member[w])
        grouped = {n for n, i in enumerate(regions) if self.kind[i] not in MANY}
        pairs = [p for p in pairs if p[0] in grouped and p[1] in grouped]
        most = sorted(pairs, key=lambda p: (-Fraction(p[2]), p[0], p[1]))[:10]

        def inside(regions):
            return self.plain(sum(self.of_region(self.main, "internal", i) for i in regions))

        groups = sorted((i for i in regions if self.kind[i] not in MANY), key=lambda i: (self.span[i][0] - self.span[i][1], i))
        small = [i for i in regions if self.kind[i] in (egmap.AGGREGATE, egmap.OTHER)]
        none = [i for i in regions if self.kind[i] == egmap.UNGROUPED]
        return {"groups": [[self.named(("r", i)), self.span[i][1] - self.span[i][0]] for i in groups], "inside": inside(groups),
                # The links themselves: inside the groups, in the small ones, among the nodes in none, and between.
                "links": [*(sum(self.of_region(self.pairs, "internal", i) for i in some) for some in (groups, small, none)),
                          sum(sum(self.amount(self.pairs, e)) for u, w, e in self.links if u < w and u in member and member[u] != member[w])],
                "small": {"groups": sum(self.merged(i) for i in small), "amount": inside(small)} if small else None,
                "pairs": len(pairs), "between": self.plain(between),
                "held": self.held(groups, regions, member), "strongest": [self.strongest(i, member) for i in groups],
                "most": [[self.named(keys[p[0]]), self.named(keys[p[1]]), float(p[2])] for p in most]}

    def held(self, groups, regions, member):
        """The part of the links inside the groups, by the measure that no amount below 0 is in."""
        each = [self.of_region(self.counted, "internal", i) for i in regions]
        across = sum(self.said(self.counted, self.amount(self.counted, e)) for u, w, e in self.links if u < w and u in member and member[u] != member[w])
        return [float(sum(x for x, i in zip(each, regions) if i in groups)), float(sum(each) + across)]

    def strongest(self, i, member):
        """How much joins a group to the one that it is joined to most, and to all outside; and to how many it is joined so much."""
        ends = defaultdict(int)
        for u, w, e in self.links:
            if self.holds(i, u) and not self.holds(i, w):
                ends[member[w]] += self.said(self.counted, self.amount(self.counted, e))
        most = max(ends.values(), default=0)
        return [float(most), float(sum(ends.values())), sum(x == most for x in ends.values())]

    def merged(self, i):
        """The groups in an aggregate, one by one, and in those inside it."""
        return sum(self.merged(c) if self.kind[c] == egmap.AGGREGATE else 1 for c in self.children[i])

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
    print(json.dumps({"map": path.name, "overview": counted.overview()}, separators=(",", ":")))
    some = random.Random(path.name)
    for n, (x, y, zoom, width, height) in enumerate(views(random.Random(path.name), counted)):
        said = counted.sums(x, y, zoom, width, height)
        if n < 12:
            said = {**said, "marks": counted.marks, "things": counted.things(some)}
        print(json.dumps({"map": path.name, "view": {"x": x, "y": y, "zoom": zoom, "width": width, "height": height},
                          **said}, separators=(",", ":")))
