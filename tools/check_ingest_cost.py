#!/usr/bin/env python3
# SPDX-License-Identifier: Apache-2.0 OR MIT
"""What an ingest spends on each row, in instructions, stays below a limit.

A row that costs a third more is less than the noise of a time on a shared machine shows. The
instructions of one thread are the same in each run: `crates/everygraph-ingest/examples/ingest_cost.rs`
builds a graph from an edge list, or reads a Parquet file, and `tools/instructions.py` counts
them. The cost of a row is what twice the rows add, over the rows added: the graph is small, so it
is not the cost on a graph that fills the caches or many buckets.

The limits are a tenth above what the pinned compiler gives. A change that passes one is measured
in time (`bench/README.md`) before the limit moves.

Usage: python3 tools/check_ingest_cost.py
       (Linux on x86-64; needs cargo)
Exit status 0 when every cost is within its limit, 1 otherwise.
"""

import sys
from concurrent.futures import ProcessPoolExecutor

from instructions import example, instructions

# What is taken in -> rows, and the limit of the instructions a row. A row of Parquet costs so
# little that only many of them hide what the memory allocator does.
LIMITS = {"integers": (1_000, 2_550), "text": (1_000, 6_260), "parquet": (20_000, 182)}


def main():
    program = example("everygraph-ingest", "ingest_cost")
    over = []
    # A process for each run: the counts of one take up to a minute.
    with ProcessPoolExecutor() as runs:
        counts = {
            table: [runs.submit(instructions, [program, table, str(n * rows)]) for n in (1, 2)]
            for table, (rows, _) in LIMITS.items()
        }
    for table, (rows, limit) in LIMITS.items():
        one, two = (count.result()[0] for count in counts[table])
        cost = (two - one) / rows
        print(f"{table}: {cost:.0f} instructions a row, at most {limit}")
        if cost > limit:
            over.append(table)
    if over:
        print(f"FAILED: above the limit: {', '.join(over)}")
    return bool(over)


if __name__ == "__main__":
    sys.exit(main())
