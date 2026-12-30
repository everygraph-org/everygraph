#!/usr/bin/env python3
# SPDX-License-Identifier: Apache-2.0 OR MIT
"""Public items of the product crates that no code outside tests names.

A name counts as used when it appears, as a word, anywhere in the non-test sources
(crates/*/src, the examples a benchmark spec builds, the nested crates and the Python
package) other than its definition. No use: a comment (a doc link), a string, a
`pub use`, the head of an `impl`, and test code (`tests/` directories, `tests.rs` files
and the tests module that ends a file). Not checked: a name defined more than once
(`new`, `len`), whose callers the text cannot tell apart; a name used only in its own
file; the crates that only tests use (`SUPPORT`) and the test hooks (`HOOKS`).

An item kept without a caller is in `KEPT` with its reason: the open issue that gives it
a caller or deletes it, or what names it. A name of `KEPT` that is used, or defined no
more, is printed too. Prints `file:line kind name` per finding; exit status 1 if any.

    python3 tools/unused_pub.py
"""

import re
import subprocess
import sys
from collections import Counter
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
DEF = re.compile(
    r"^\s*pub\s+(?:const\s+fn|async\s+fn|unsafe\s+fn|fn|struct|enum|trait|type|const|static)\s+([A-Za-z_][A-Za-z0-9_]*)"
)
SUPPORT = ("everygraph-determinism", "everygraph-fixtures", "everygraph-oracle", "everygraph-memtest")
HOOKS = ("crates/everygraph-ingest/src/hooks.rs", "crates/everygraph-io/src/faults.rs")
KEPT = {
    # The specification names it: the update of a damaged file on purpose
    # (docs/spec/eg-container.md § 8).
    "update_recovered": "specification",
    # The engine's tests compare the registry's entries with it.
    "RUN_FACTS": "the test of the registry",
    # Locality renumbering permutes the dictionary with it.
    "graph_position": "#179",
    # The communities inside a community, for the levels in Python.
    "descendants": "#281",
    # What #451 deletes, makes private or gives a caller.
    "zip_pieces": "#451", "BlockWriter": "#451", "NUMERICS": "#451",
    "LIBM_VERSION": "#451",
    # The point queries, which no command and no Python call reaches yet.
    "with_columns": "#840", "has_edge": "#840", "common_neighbors": "#840",
    "edges_between": "#840",
    # The views, which none reaches yet, and the planner's rule for their form.
    "with_events": "#1037", "build_directed": "#1037", "pair_values": "#1037",
    "multiplicity": "#1037", "event_sums": "#1037", "view_form": "#1037",
    # The map file: the viewer's figures, and the refusal of another graph.
    "main_measure": "#72", "is_of": "#74",
    # The tests and the benchmark of the map read every tile with it.
    "for_each_tile": "the tests of the map",
    # A breadth-first search from many sources, which gets its entry in the registry.
    "multi_bfs": "#440",
    # Only tests call them: the reader of a source in segments, and three parts of the
    # identifier dictionary.
    "Segments": "#451", "SegmentReader": "#451", "with_order": "#451", "prefix_search": "#451",
    "MemoryScratch": "the tests of the builds, in four crates",
}
WORD = re.compile(r"[A-Za-z_][A-Za-z0-9_]*")


# What names an item and does not use it: a comment (a doc link), a string, a re-export
# and the head of its own `impl`. A quote as a character opens no string.
NO_USE = re.compile(
    r"""'(?:[^'\\]|\\.)'|//.*|r\#"(?s:.*?)"\#|"(?:[^"\\]|\\[\s\S])*"|^\s*pub\ use\ [^;]*;|^\s*impl\b[^{;]*\{""", re.M | re.X)


# The tests module that ends a file.
TESTS = re.compile(r"^#\[cfg\(test\)\]\n(?:#\[.*\]\n)*mod \w+ \{", re.M)


def product_code(path: Path) -> str:
    """The text of `path` before its tests, for Rust without what is no use of an item."""
    text = path.read_text()
    if path.suffix != ".rs":
        return text
    tests = TESTS.search(text)
    return NO_USE.sub(lambda m: "\n" * m[0].count("\n"), text[: tests.start()] if tests else text)


def examples_run() -> set[str]:
    """Examples that a benchmark spec, a tool or a workflow builds."""
    found = subprocess.run(
        ["git", "grep", "-hoE", "-e", r"--example[ =\"',]+[a-z_]+", "--", "bench/specs", "tools", ".github"],
        cwd=ROOT, capture_output=True, text=True, check=False,
    ).stdout
    return {re.split(r"[ =\"',]+", m)[-1] for m in found.splitlines()}


def main() -> int:
    run = examples_run()
    product, others = [], []
    for path in sorted((ROOT / "crates").glob("*/src/**/*.rs")):
        rel = path.relative_to(ROOT)
        if path.name != "tests.rs" and "/tests/" not in str(rel) and str(rel) not in HOOKS \
                and rel.parts[1] not in SUPPORT:
            product.append(path)
    for path in sorted((ROOT / "crates").glob("*/examples/*.rs")):
        if path.stem in run:
            others.append(path)
    for pattern in ("tools/*/src/**/*.rs", "bench/references/*/src/**/*.rs",
                    "crates/*/fuzz/src/**/*.rs", "crates/everygraph-py/**/*.py",
                    "crates/everygraph-py/**/*.pyi"):
        others.extend(p for p in ROOT.glob(pattern) if "/tests/" not in str(p))
    defs, uses = [], Counter()
    for path in product + others:
        text = product_code(path)
        uses.update(WORD.findall(text))
        if path in product:
            for n, line in enumerate(text.splitlines(), 1):
                if m := DEF.match(line):
                    kind = line.split()[1] if line.split()[1] != "const" or "fn" not in line else "fn"
                    defs.append((path.relative_to(ROOT), n, kind, m.group(1)))
    defined = Counter(name for *_, name in defs)
    found = [d for d in defs if defined[d[3]] == 1 and uses[d[3]] <= 1 and d[3] not in KEPT]
    for path, n, kind, name in found:
        print(f"{path}:{n} {kind} {name}")
    stale = [name for name in KEPT if defined[name] != 1 or uses[name] > 1]
    for name in stale:
        print(f"KEPT names {name}, which is used or is no single public item")
    return 1 if found or stale else 0


if __name__ == "__main__":
    sys.exit(main())
