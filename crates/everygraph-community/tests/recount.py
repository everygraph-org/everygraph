#!/usr/bin/env python3
# SPDX-License-Identifier: Apache-2.0 OR MIT
"""Counts again what the regions of stored map trees hold (tests/all/regions.rs).

Each line of the file given is a JSON object: the rows of a graph as they came in, its
semantics, a map tree, two node columns, and the measures and the summaries that the crate
computed, as the words of their sections (docs/spec/eg-communities.md, sections 7 and 8).
Everything is counted here from the rows and the columns with Python's integers and
`math.fsum`, region by region along the path of each node to the root. Prints the number of
graphs that agree; exits 1 at the first that does not.
"""

import collections
import fractions
import json
import math
import re
import struct
import sys


def pair_values(case):
    """The amounts of each pair of the analytic graph, by measure."""
    events = collections.defaultdict(list)
    for row, (u, v) in enumerate(case["rows"]):
        if u == v and not case["keep_loops"]:
            continue
        pair = (u, v) if case["directed"] else (min(u, v), max(u, v))
        if case["duplicates"] == "collapse" and pair in events:
            continue
        events[pair].append(row)
    weight = case["weight"]
    if weight["type"].startswith("float"):
        value = [float(x) for x in weight["values"]]

        def total(rows):
            return fractions.Fraction(math.fsum(value[r] for r in rows))
    else:
        value = [int(x) for x in weight["values"]]

        def total(rows):
            return sum(value[r] for r in rows)
    return {
        "pairs": {p: 1 for p in events},
        "events": {p: len(rows) for p, rows in events.items()},
        "sum": {p: total(rows) for p, rows in events.items()},
    }


def amount_type(counted, column):
    """The code and the scale of the type of a measure of a column of this type."""
    if counted != "sum":
        return [0, 0]
    if column.startswith("float"):
        return [3, 0]
    decimal = re.fullmatch(r"decimal(128|256)\((\d+), (-?\d+)\)", column)
    if decimal is None:
        return [1, 0]
    bits, precision, scale = map(int, decimal.groups())
    return [1 if bits == 128 and precision <= 26 else 2, scale]


def decode(words, code):
    """The amounts that the words of a part hold."""
    if code == 3:
        return [struct.unpack("<d", struct.pack("<Q", w))[0] for w in words]
    each = [1, 2, 4][code]
    out = []
    for at in range(0, len(words), each):
        raw = struct.pack(f"<{each}Q", *words[at : at + each])
        out.append(int.from_bytes(raw, "little", signed=code != 0))
    return out


def shown(x, code):
    return float(x) if code == 3 else x


def expect(name, found, wanted):
    if found != wanted:
        raise AssertionError(f"{name}: {found} instead of {wanted}")


def paths(case):
    """For each leaf, its regions from the root down."""
    parent = case["parent"]
    out = {}
    for leaf in set(case["leaf"]):
        path = [leaf]
        while path[-1] != 0:
            path.append(parent[path[-1]])
        out[leaf] = path[::-1]
    return out


def check_measures(case, path):
    values = pair_values(case)
    leaf = case["leaf"]
    regions = len(case["parent"])
    ends = ["out", "in"] if case["directed"] else ["external", "external"]
    for m in case["measures"]:
        counted = m["counted"]
        code = m["amount"][0]
        expect(f"type of {counted}", m["amount"], amount_type(counted, case["weight"]["type"]))
        of = collections.defaultdict(lambda: [0] * regions)
        between = {}
        for (u, v), x in values[counted].items():
            pu, pv = path[leaf[u]], path[leaf[v]]
            common = 0
            while common < min(len(pu), len(pv)) and pu[common] == pv[common]:
                of["internal"][pu[common]] += x
                common += 1
            if common == len(pu):
                continue
            for r in pu[common:]:
                of[ends[0]][r] += x
            for r in pv[common:]:
                of[ends[1]][r] += x
            a, b = pu[common], pv[common]
            both = between.setdefault((min(a, b), max(a, b)), [0, 0])
            both[0 if a < b else 1] += x
        wanted = {name: of[name] for name in ["internal", *ends]}
        order = [between[p] for p in sorted(between)]
        if case["directed"]:
            wanted["matrix.out"] = [x[0] for x in order]
            wanted["matrix.in"] = [x[1] for x in order]
        else:
            wanted["matrix"] = [x[0] + x[1] for x in order]
        expect(f"parts of {counted}", set(m["parts"]), set(wanted))
        for name, xs in wanted.items():
            found = decode(m["parts"][name], code)
            expect(f"{counted}, {name}", found, [shown(x, code) for x in xs])


def check_summaries(case, path):
    parent, leaf, k = case["parent"], case["leaf"], case["k"]
    members = [[] for _ in parent]
    for v, x in enumerate(leaf):
        for r in path[x]:
            members[r].append(v)
    category, score = case["category"], case["score"]
    score = [None if s is None else float(s) for s in score]
    first = {}
    for v, c in enumerate(category):
        first.setdefault(c, v)
    by, top = case["summaries"]["category"], case["summaries"]["score"]
    others = []
    for r, nodes in enumerate(members):
        counts = collections.Counter(category[v] for v in nodes)
        counts.pop(None, None)
        order = sorted(counts, key=lambda c: (-counts[c], c.encode()))
        kept, rest = order[:k], order[k:]
        pad = [0] * (k - len(kept))
        at = slice(r * k, r * k + k)
        expect(f"valued of {r}", by["valued"][r], sum(counts.values()))
        expect(f"categories of {r}", by["category"][at], [first[c] for c in kept] + pad)
        expect(f"counts of {r}", by["count"][at], [counts[c] for c in kept] + pad)
        others.append(by["valued"][r] - sum(by["count"][at]))
        expect(f"other of {r}", others[r], sum(counts[c] for c in rest))
        # Python's sort is stable, and the members are in graph order.
        scored = [v for v in nodes if score[v] is not None and score[v] == score[v]]
        scored.sort(key=lambda v: -score[v])
        expect(f"ranked of {r}", top["ranked"][r], min(k, len(scored)))
        pad = [0] * (k - len(scored[:k]))
        expect(f"nodes of {r}", top["node"][at], scored[:k] + pad)
    below = [0] * len(parent)
    for r in range(1, len(parent)):
        below[parent[r]] += by["valued"][r]
    for r in set(parent) if len(parent) > 1 else []:
        expect(f"nodes with a value below {r}", below[r], by["valued"][r])
    expect("the whole column", by["valued"][0], sum(c is not None for c in category))


def main():
    done = 0
    with open(sys.argv[1], encoding="utf-8") as lines:
        for line in lines:
            case = json.loads(line)
            try:
                path = paths(case)
                check_measures(case, path)
                check_summaries(case, path)
            except AssertionError as e:
                sys.exit(f"{case['name']}: {e}")
            done += 1
    print(done)


if __name__ == "__main__":
    main()
