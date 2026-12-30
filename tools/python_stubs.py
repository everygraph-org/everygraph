#!/usr/bin/env python3
# SPDX-License-Identifier: Apache-2.0 OR MIT
"""Writes the type stubs of the `Graph` methods that the Python package makes from the
registry (`crates/everygraph-py/python/everygraph/_operations.pyi`), from the same
listing and with the same signatures and docstrings. Fails when Python does not parse them,
and with `--check` when the checked-in file differs. Runs in the environment where the package is installed
(`tools/check_python_package.sh`).

    python tools/python_stubs.py [--check]
"""

from __future__ import annotations

import argparse
import ast
import inspect
import json
import pathlib
import sys

from everygraph import _operations

STUB = pathlib.Path(__file__).resolve().parents[1] / "crates/everygraph-py/python/everygraph/_operations.pyi"

HEAD = '''# SPDX-License-Identifier: Apache-2.0 OR MIT
# Written by tools/python_stubs.py from the registry: do not edit.
"""The operations of the registry as `Graph` methods (`_operations.py`)."""

from typing import Any, Literal

from ._graph import Node, Nodes, ProgressArg, Size
from ._plan import Plan
from ._table import Table

Op = dict[str, Any]
LISTING: dict[str, Op]

def is_weight(param: dict[str, Any]) -> bool: ...

class Operations:
'''


def parameter(p: inspect.Parameter) -> str:
    text = f"{p.name}: {p.annotation}"
    if p.default is inspect.Parameter.empty:
        return text
    return f"{text} = {json.dumps(p.default) if isinstance(p.default, str) else repr(p.default)}"


def method(op: _operations.Op) -> str:
    sig = _operations.signature(op)
    params = list(sig.parameters.values())[1:]
    given = [parameter(p) for p in params if p.kind is inspect.Parameter.POSITIONAL_OR_KEYWORD]
    named = [parameter(p) for p in params if p.kind is inspect.Parameter.KEYWORD_ONLY]
    args = ", ".join(["self", *given, *(["*"] if named else []), *named])
    doc = _operations.docstring(op).replace("\n", "\n        ").replace("\n        \n", "\n\n")
    return f'    def {op["name"]}({args}) -> {sig.return_annotation}:\n        """{doc}\n        """\n'


def stub() -> str:
    return HEAD + "\n".join(method(op) for op in _operations.LISTING.values())


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--check", action="store_true", help="fail when the checked-in stubs differ")
    text = stub()
    ast.parse(text, str(STUB))
    if parser.parse_args().check:
        if STUB.read_text() != text:
            print(f"FAILED: {STUB} differs from the registry: run tools/python_stubs.py", file=sys.stderr)
            return 1
        return 0
    STUB.write_text(text)
    return 0


if __name__ == "__main__":
    sys.exit(main())
