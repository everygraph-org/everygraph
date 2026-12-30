# SPDX-License-Identifier: Apache-2.0 OR MIT
"""Writes a table whose rows give the types of their nodes: `typed_rows.py ROWS NODES TYPES [NAME] > FILE`.
The rows are those of `Names::TypesOfRows` in the tests of the planner; NAME is put before each
number, so that the identifiers are text."""

import sys

rows, nodes, types = map(int, sys.argv[1:4])
name = sys.argv[4] if len(sys.argv) > 4 else ""
state = rows ^ nodes


def end():
    global state
    state = (state * 6_364_136_223_846_793_005 + 1) % 2**64
    return (state >> 33) % nodes


write = sys.stdout.write
write("source_type source target_type target\n")
for row in range(rows):
    s, t = end(), end()
    write(f"type{s * 7 % types} {name}{s} type{(t + row) * 7 % types} {name}{t}\n")
