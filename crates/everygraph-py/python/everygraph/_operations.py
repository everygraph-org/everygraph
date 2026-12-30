# SPDX-License-Identifier: Apache-2.0 OR MIT
"""The operations of the registry as `Graph` methods. At import, each operation that
`_native.operations()` lists (a JSON array) becomes a method of `Operations`, which `Graph`
inherits, with the operation's name, parameters, defaults and doc lines. No method is
written per operation: each calls `Graph._operation`, or `Graph._query` for a question about
nodes, which checks the values by their types and runs it through the engine.
`tools/python_stubs.py` writes the type stubs (`_operations.pyi`) from the same listing.
"""

from __future__ import annotations

import inspect
import json
from collections.abc import Callable
from typing import Any

from . import _native

Op = dict[str, Any]

# The parameters of every planned call, after the operation's own (`docs/api-sketch.md`
# § 2.4): name, annotation, default.
RUN = (
    ("memory", "Size | None", None),
    ("threads", "int | None", None),
    ("dry_run", "bool", False),
    ("progress", "ProgressArg", True),
)

# The parameters of a call whose result a graph file keeps (§ 2.8).
KEEP = (
    ("keep", "bool", True),
    ("recompute", "bool", False),
)

_TYPES = {"bool": "bool", "count": "int", "int": "int", "real": "float", "node": "Node", "nodes": "Nodes",
          "property": "str"}


def is_weight(param: dict[str, Any]) -> bool:
    """Whether `param` is the `weight` that Python takes as `True`, `False` or the name of
    a weight column."""
    return param["column"]


def _weight(param: dict[str, Any]) -> str:
    """The doc line of the weight `param`."""
    edges = "edges" in param["choices"]
    default = "or without one its number of edges" if edges else "if it has one"
    without = "every connected pair counts 1" if edges else "no column is read"
    return f"{param['doc']}. True: the weight column that the graph was read with, {default}. False: {without}"


def annotation(param: dict[str, Any]) -> str:
    """The type of `param`, as a signature writes it."""
    if is_weight(param):
        return "bool | str"
    if param["type"] == "choice":
        return f"Literal[{', '.join(json.dumps(c) for c in param['choices'])}]"
    base = _TYPES[param["type"]]
    return base if param["required"] or param["default"] is not None else f"{base} | None"


def default(param: dict[str, Any]) -> Any:
    """The value of `param` when a call does not give it."""
    return True if is_weight(param) else param["default"]


def keeps(op: Op) -> bool:
    """Whether a graph file keeps a result of `op`, of some graph."""
    return any(any(entry["kept"]) for entry in (op, *(flagged for _, flagged in op["flags"])))


def signature(op: Op) -> inspect.Signature:
    """The signature of the method of `op`: the nodes that a call must give, in order, and the
    parameter that selects the rows, then by keyword the others, those that it must give first,
    the flags and the run parameters, of which a query has none."""
    p = inspect.Parameter

    def parameter(q: dict[str, Any]) -> inspect.Parameter:
        by_place = q["name"] == op["rows"] or (q["required"] and q["type"] in ("node", "nodes"))
        return p(q["name"], p.POSITIONAL_OR_KEYWORD if by_place else p.KEYWORD_ONLY,
                 default=p.empty if q["required"] else default(q), annotation=annotation(q))

    given = sorted(map(parameter, op["params"]), key=lambda q: (q.kind, q.default is not p.empty))
    if op["query"]:
        return inspect.Signature([p("self", p.POSITIONAL_ONLY), *given],
                                 return_annotation="bool" if op["domain"] == "one" else "Table")
    flags = [p(f, p.KEYWORD_ONLY, default=False, annotation="bool") for f, _ in op["flags"]]
    run = [p(name, p.KEYWORD_ONLY, default=value, annotation=kind) for name, kind, value in (*RUN, *(KEEP if keeps(op) else ()))]
    return inspect.Signature([p("self", p.POSITIONAL_ONLY), *given, *flags, *run],
                             return_annotation="Table | Plan")


def _sentence(text: str) -> str:
    return text[:1].upper() + text[1:] + "."


def _columns(op: Op) -> list[str]:
    """The lines of the doc of `op` on its columns."""
    lead = ["node"] if op["domain"] == "nodes" else []
    columns = ", ".join(f"`{c}`" for c in [*lead, *(n for n, _ in op["columns"])])
    lines = [f"Columns: {columns}."]
    if op["directed_columns"] != op["columns"]:
        directed = ", ".join(f"`{c}`" for c in [*lead, *(n for n, _ in op["directed_columns"])])
        lines.append(f"On a directed graph: {directed}.")
    for name, doc in {**dict(op["columns"]), **dict(op["directed_columns"])}.items():
        lines.append(f"    {name}: {doc}")
    if op["words"]:
        lines += ["What the words in these names count:", *(f"    {name}: {counts}" for name, counts in op["words"])]
    return lines


def _facts(op: Op) -> list[str]:
    """The lines of the doc of `op` on its facts."""
    return ["`meta` has:", *(f"    {name}: {doc}" for name, doc in op["facts"])] if op["facts"] else []


def docstring(op: Op) -> str:
    """The doc of the method of `op`: its doc line, its columns, its facts and its
    parameters, each with its doc line; then what each flag changes of the columns and
    facts."""
    lines = [_sentence(op["doc"]), "", *_columns(op)]
    if op["facts"]:
        lines += ["", *_facts(op)]
    params = [(q["name"], _weight(q) if is_weight(q) else q["doc"] + (f"; {q['range_text']}" if q["range_text"] else ""))
              for q in op["params"]]
    params += [(flag, flagged["doc"]) for flag, flagged in op["flags"]]
    if params:
        lines += ["", "Parameters:"]
        lines += [f"    {name}: {doc}" for name, doc in params]
    for flag, flagged in op["flags"]:
        changed = [] if _columns(flagged) == _columns(op) else _columns(flagged)
        if flagged["facts"] != op["facts"]:
            changed += _facts(flagged) or ["`meta` has none of the facts above."]
        if changed:
            lines += ["", f"With `{flag}=True`:", *(f"    {line}" for line in changed)]
    if op["query"]:
        return "\n".join(lines)
    if keeps(op):
        lines += ["", "The file of the graph keeps the result, and the same call reads it from there. With",
                  "`keep=False` it is neither read nor kept; with `recompute=True` it is computed again,",
                  "and takes the place of the one that is there."]
        never = [kind for kind, kept in zip(("an undirected", "a directed"), op["kept"], strict=True) if not kept]
        lines += [f"The result on {kind} graph is not kept." for kind in never]
    else:
        lines += ["", "The file of the graph does not keep the result: the next call computes it again."]
    lines += ["", "With `memory`, `threads`, `dry_run` and `progress` as every planned call."]
    return "\n".join(lines)


def method(op: Op) -> Callable[..., Any]:
    """The method of `op`."""
    sig = signature(op)

    def call(self: Any, /, *args: Any, **kwargs: Any) -> Any:
        # `_force` is for tests, in no signature.
        force = kwargs.pop("_force", None)
        bound = sig.bind(self, *args, **kwargs)
        bound.apply_defaults()
        values = dict(bound.arguments)
        del values["self"]
        if op["query"]:
            return self._query(op, values)
        run = {name: values.pop(name, value) for name, _, value in (*RUN, *KEEP)}
        return self._operation(op, values, run, force=force)

    call.__name__ = op["name"]
    call.__qualname__ = f"Graph.{op['name']}"
    call.__signature__ = sig  # type: ignore[attr-defined]
    call.__doc__ = docstring(op)
    return call


def attach(cls: type, listing: list[Op]) -> None:
    """Gives `cls` a method for each operation of `listing`."""
    for op in listing:
        setattr(cls, op["name"], method(op))


LISTING: dict[str, Op] = {op["name"]: op for op in json.loads(_native.operations())}


class Operations:
    """The operations of the registry, as methods."""

    __slots__ = ()


attach(Operations, list(LISTING.values()))
