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

from instructions import example, instructions

ROWS = 2_000
# Instructions a row: what is taken in -> the limit.
LIMITS = {"integers": 0, "text": 0, "parquet": 0}


def main():
    program = example("everygraph-ingest", "ingest_cost")
    over = []
    for table, limit in LIMITS.items():
        one, two = (instructions([program, table, str(n * ROWS)])[0] for n in (1, 2))
        cost = (two - one) / ROWS
        print(f"{table}: {cost:.0f} instructions a row, at most {limit}")
        if cost > limit:
            over.append(table)
    if over:
        print(f"FAILED: above the limit: {', '.join(over)}")
    return bool(over)


if __name__ == "__main__":
    sys.exit(main())
