# SPDX-License-Identifier: Apache-2.0 OR MIT
"""The rows of `blocks` as a table: how much more each variant takes than no check, the median
over the rounds of the ratio of the two in one round, with the least and the most of them.

  python3 lab/blocks/table.py COLUMN FILE.tsv...      COLUMN: Minstr, Mcycles, ms or MBread
"""

import collections
import csv
import math
import statistics
import sys

column, files = sys.argv[1], sys.argv[2:]
taken = collections.defaultdict(dict)  # (mode, threads, op, pass, graph, variant): {round: value}
for path in files:
    for row in csv.DictReader(open(path), delimiter="\t"):
        key = tuple(row[k] for k in ("mode", "threads", "op", "pass", "graph", "variant"))
        taken[key][path, row["round"]] = float(row[column])
variants = list(dict.fromkeys(k[-1] for k in taken if k[-1] != "none"))
graphs = list(dict.fromkeys(k[-2] for k in taken))
for case in dict.fromkeys(k[:4] for k in taken):
    print(f"\n{' '.join(case)}: {column} without a check, then more with one, in %")
    print(f"{'':18}{'none':>10}" + "".join(f"{v:>24}" for v in variants))
    means = collections.defaultdict(list)
    for graph in graphs:
        none = taken.get((*case, graph, "none"), {})
        if not none or not statistics.median(none.values()):
            continue
        line = f"{graph:18}{statistics.median(none.values()):10.1f}"
        for v in variants:
            pairs = sorted(x / none[r] for r, x in taken.get((*case, graph, v), {}).items() if r in none)
            if not pairs:
                line += f"{'':>24}"
                continue
            mid = statistics.median(pairs)
            means[v].append(mid)
            line += f"{100 * (mid - 1):+9.1f} ({100 * (pairs[0] - 1):+.1f}..{100 * (pairs[-1] - 1):+.1f})".rjust(24)
        print(line)
    mean = {v: math.exp(statistics.fmean(map(math.log, m))) for v, m in means.items()}
    if mean:
        print(f"{'geometric mean':28}" + "".join(f"{100 * (mean[v] - 1):+9.1f}".ljust(24).rjust(24) if v in mean else " " * 24 for v in variants))
