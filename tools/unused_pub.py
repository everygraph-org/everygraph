#!/usr/bin/env python3
# SPDX-License-Identifier: Apache-2.0 OR MIT
"""Public items of the product crates that no code outside tests names.

A name counts as used when it appears, as a word, anywhere in the non-test sources
(crates/*/src, the examples a benchmark spec builds, the nested crates and the Python
package) other than its definition. Test code does not count: `tests/` directories,
`tests.rs` files and everything from `#[cfg(test)]` to the end of a file. Names defined
more than once (`new`, `len`) are not checked: the text cannot tell their callers apart.
Test-support code is not checked: the crates that only tests use (`SUPPORT`) and the
hooks behind the `test-hooks` feature. An item kept without a caller is listed in `KEPT`
with the reason. Prints `file:line kind name` per finding; exit status 1 if any.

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
HOOKS = ("crates/everygraph-ingest/src/hooks.rs",)
KEPT = {
    # Locality renumbering (#179) permutes the dictionary with it.
    "renumber": "#179",
    # A constant of the map file's specification (docs/spec/egmap.md § 3.1).
    "TILE_PX": "specification",
    # The point-query API of docs/api-sketch.md; the query crate has no product caller
    # until #440 wires it.
    "with_columns": "#440",
}
WORD = re.compile(r"[A-Za-z_][A-Za-z0-9_]*")


def strip_tests(text: str) -> str:
    i = text.find("#[cfg(test)]")
    return text if i < 0 else text[:i]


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
        text = strip_tests(path.read_text())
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
    return 1 if found else 0


if __name__ == "__main__":
    sys.exit(main())
