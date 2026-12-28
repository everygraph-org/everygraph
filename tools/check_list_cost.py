#!/usr/bin/env python3
# SPDX-License-Identifier: Apache-2.0 OR MIT
"""What the reader of the adjacency spends on each list, in instructions, stays below a limit.

Every operation reads its lists through this reader, so a list that costs a third more makes all
of them slower, by less than the noise of a time on a shared machine shows. The instructions of
one thread are the same in each run: `crates/everygraph-format/examples/list_cost.rs` reads lists,
and `tools/instructions.py` counts them. The cost of a list is what a second round adds, over its
lists.

The limits are a tenth above what the pinned compiler gives. A change that passes one is measured
in time (`bench/README.md`) before the limit moves.

Usage: python3 tools/check_list_cost.py
       (Linux on x86-64; needs cargo)
Exit status 0 when every cost is within its limit, 1 otherwise.
"""

import sys

from instructions import example, instructions

# Instructions a list: (lists, how they are read) -> the limit.
LIMITS = {
    ("short", "scan"): 75,
    ("short", "picked"): 262,
    ("short", "one"): 254,
    ("long", "scan"): 377,
    ("long", "picked"): 579,
    ("long", "one"): 559,
}


def main():
    program = example("everygraph-format", "list_cost")
    over = []
    for (lists, read), limit in LIMITS.items():
        (one, count), (two, _) = (instructions([program, lists, read, n]) for n in "12")
        cost = (two - one) / int(count)
        print(f"{lists} lists, {read}: {cost:.1f} instructions a list, at most {limit}")
        if cost > limit:
            over.append(f"{lists} {read}")
    if over:
        print(f"FAILED: above the limit: {', '.join(over)}")
    return bool(over)


if __name__ == "__main__":
    sys.exit(main())
