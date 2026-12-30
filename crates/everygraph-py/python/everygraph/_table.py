# SPDX-License-Identifier: Apache-2.0 OR MIT
"""`Table`: a result that is an Arrow table."""

from __future__ import annotations

import contextlib
import importlib
import json
import math
import os
import pathlib
import types
from collections.abc import Mapping
from typing import Any

from . import _errors, _native

_SHOWN = 10
"""A table of more rows shows its first five, a row of `…`, and its last."""
_WIDTH = 80


class Table:
    """A result: one row per node (or per value, or per neighbor), in a defined order.
    It implements the Arrow PyCapsule interface, so
    Polars, pandas, pyarrow and DuckDB read it directly, the numeric columns without a
    copy::

        >>> pr = g.pagerank()
        >>> import polars as pl
        >>> pl.from_arrow(pr).sort("pagerank", descending=True).head(3)
    """

    __slots__ = ("_native", "_meta", "_order", "_of", "_last")

    def __init__(
        self, native: _native.Table, meta: Mapping[str, Any], order: str, of: int | None = None,
        last: str | None = None,
    ) -> None:
        self._native = native
        self._meta = types.MappingProxyType(dict(meta))
        self._order = order
        self._of = of
        # A line under the footer: that no file keeps the result, or how it was cut short.
        self._last = last

    @property
    def columns(self) -> list[str]:
        """The column names, in order."""
        return self._native.columns

    @property
    def num_rows(self) -> int:
        """The number of rows."""
        return self._native.num_rows

    def __len__(self) -> int:
        return self._native.num_rows

    @property
    def truncated(self) -> bool:
        """Whether the result was cut short by a `limit` or a `timeout`."""
        return self._meta.get("truncated") is not None

    @property
    def meta(self) -> Mapping[str, object]:
        """What made the table: the operation, its parameters, the graph, how long it
        took, the peak memory, and what the operation adds (`iterations`, …)."""
        return self._meta

    def _derived(self, native: _native.Table, order: str, of: int | None = None) -> Table:
        return Table(native, self._meta, order, of, self._last)

    def head(self, n: int = 5) -> Table:
        """The first `n` rows."""
        of = self._of if self._of is not None else self.num_rows
        return self._derived(self._native.head(_count(n, "n")), self._order, of)

    def top(self, n: int = 10, *, by: str | None = None, node_type: str | None = None) -> Table:
        """The first `n` rows, with a `rank` column from 1. Without `by`, they are the
        rows that the operation is about: the nodes with the highest score or the most
        triangles, the nodes nearest to the source of a search, and of components and
        communities a row for each group, the largest first, as `sizes()` gives them. Rows whose
        order says it all, as the nearest first of `khop`, stay in it and have no rank.
        `by` takes any numeric column, the largest value first. Ties keep the table's
        order; rows whose value is null are left out. In a graph with types of node,
        `node_type` takes the nodes of one, and without it those of all are together::

            >>> g.pagerank().top(5)
            >>> g.pagerank().top(5, node_type="film")
        """
        if node_type is not None and not isinstance(node_type, str):
            raise TypeError("node_type must be a str")
        if by is not None:
            end = "highest"
        elif self._native.first is None:
            raise ValueError("top(): this table has no numeric column")
        else:
            end, by = self._native.first
        if end == "groups":
            return self.sizes().top(n, node_type=node_type)
        if end == "order" and node_type is None:
            return self.head(n)
        rows, lowest = _count(n, "n"), end in ("lowest", "order")
        with self._calling("top"):
            native = self._native.top(rows, by, lowest, node_type)
        order = ", the smallest first" if lowest else ""
        of_type = f" of {node_type}" if node_type is not None else ""
        return self._derived(native, f"top {n:,}{of_type} of {self.num_rows:,} rows by {by}{order}")

    def sizes(self) -> Table:
        """For a table that assigns each node to a component or a core: one row per
        value with its number of nodes, largest first."""
        column = self.columns[-1]
        with self._calling("sizes"):
            native = self._native.sizes(column)
        return self._derived(native, "sorted by nodes, largest first")

    def write(self, path: str | os.PathLike[str], *, overwrite: bool = False) -> pathlib.Path:
        """Writes every row to `path`, and returns the path: Parquet, Arrow, CSV or JSON by
        its ending (`.parquet`, `.arrow`, `.csv`, `.json`), the file that `everygraph run
        --out` writes. It needs no other package. A file that is there stays, unless
        `overwrite` is true::

            >>> g.pagerank().write("ranks.parquet")
        """
        if not isinstance(overwrite, bool):
            raise TypeError("overwrite must be True or False")
        file, cut = pathlib.Path(path), self._meta["truncated"]
        with self._calling("write"):
            self._native.write(str(file), overwrite, f"table.write(path={str(file)!r})", self._meta["operation"],
                               None if cut is None else json.dumps(cut))
        return file

    def _calling(self, method: str) -> contextlib.AbstractContextManager[None]:
        """What a call of the extension for `method` runs in. Its memory is of the budget
        that the graph was opened with."""
        graph = self._meta["graph"]
        return _errors.translated(method, f"eg.open({graph!r})" if graph else "",
                                  pathlib.Path(graph).name if graph else "this graph", path=graph or None,
                                  written=method == "write")

    def to_arrow(self) -> Any:
        """The table as a `pyarrow.Table` (needs pyarrow)."""
        return _needs("pyarrow", "to_arrow").table(self)

    def to_pandas(self) -> Any:
        """The table as a `pandas.DataFrame` (needs pyarrow and pandas)."""
        _needs("pandas", "to_pandas")
        return self.to_arrow().to_pandas()

    def __arrow_c_schema__(self) -> object:
        return self._native.schema_capsule(self._meta_json())

    def __arrow_c_stream__(self, requested_schema: object | None = None) -> object:
        return self._native.stream_capsule(self._meta_json())

    def _rows(self, start: int, stop: int) -> list[tuple[Any, ...]]:
        """The rows `start..stop`; their identifiers are read from the graph now."""
        with self._calling("repr"):
            return self._native.rows(start, stop)

    def _meta_json(self) -> str:
        return json.dumps(dict(self._meta), default=str)

    def __repr__(self) -> str:
        return _grid(self)


def _needs(module: str, method: str) -> types.ModuleType:
    """`module`, which `method` needs and `everygraph` does not depend on; if it is not
    installed, a `ModuleNotFoundError` whose message says how to install it, in the form
    of the engine's errors."""
    try:
        return importlib.import_module(module)
    except ModuleNotFoundError as e:
        way = f"pip install {module}"
        message = _errors.text(f"{method}() needs {module}, which is not installed.",
                               f"{module} is not a dependency of everygraph.",
                               [_errors.Way(way, way, f"then call {method}() again")],
                               False)
        raise ModuleNotFoundError(message, name=module) from e


def _count(n: int, name: str) -> int:
    if isinstance(n, bool) or not isinstance(n, int):
        raise TypeError(f"{name} must be an int")
    if n < 0:
        raise ValueError(f"{name}={n}: a number of rows is at least 0")
    return n


_IDENTIFIERS = {"node", "neighbor", "parent", "source", "target"}


def _decimals(values: list[float]) -> int:
    """As many decimals as distinguish the values shown, and as give the smallest of them
    three significant digits; at least 4, at most 12."""
    distinct = len(set(values))
    small = min((abs(v) for v in values if v != 0 and math.isfinite(v)), default=1.0)
    least = min(max(4, 2 - math.floor(math.log10(small))), 12)
    for d in range(least, 12):
        rounded = {round(v, d) for v in values}
        if len(rounded) == distinct and all(round(v, d) != 0 for v in values if v != 0):
            return d
    return 12


def _cells(column: str, values: list[object]) -> list[tuple[str, bool]]:
    """The text of each value of a column, and whether it is a number (right-aligned).
    Counts get thousands separators; identifiers do not."""
    floats = [v for v in values if isinstance(v, float)]
    d = _decimals(floats) if floats else 0
    out = []
    for v in values:
        if v is None:
            out.append(("", False))
        elif isinstance(v, bool):
            out.append((str(v), False))
        elif isinstance(v, int):
            out.append((str(v) if column in _IDENTIFIERS else f"{v:,}", True))
        elif isinstance(v, float):
            out.append((f"{v:,.{d}f}", True))
        elif isinstance(v, bytes):
            out.append(("0x" + v.hex(), False))
        else:
            out.append((str(v), False))
    return out


def _shorten(text: str, width: int) -> str:
    if len(text) <= width:
        return text
    keep = max(width - 1, 2)
    return text[: (keep + 1) // 2] + "…" + text[len(text) - keep // 2 :]


def _grid(t: Table) -> str:
    """The grid: a header, the rows (first five, `…`, last, for more than ten), and one
    footer line."""
    n = t.num_rows
    if n > _SHOWN:
        rows = [*t._rows(0, 5), None, *t._rows(n - 1, n)]
    else:
        rows = t._rows(0, n)
    names = t.columns
    shown = [row for row in rows if row is not None]
    by_column = [_cells(name, [row[i] for row in shown]) for i, name in enumerate(names)]
    texts = iter(zip(*by_column, strict=True)) if shown else iter(())
    cells = [list(next(texts)) if row is not None else None for row in rows]
    widths = [len(name) for name in names]
    numeric = [False] * len(names)
    for row in cells:
        for i, (text, number) in enumerate(row or []):
            widths[i] = max(widths[i], len(text))
            numeric[i] = numeric[i] or number
    over = sum(widths) + 3 * len(widths) + 1 - _WIDTH
    for i in range(len(names)):
        if over > 0 and not numeric[i] and widths[i] > 12:
            cut = min(over, widths[i] - 12)
            widths[i] -= cut
            over -= cut

    def line(left: str, mid: str, right: str) -> str:
        return left + mid.join("─" * (w + 2) for w in widths) + right

    def text_row(values: list[tuple[str, bool]]) -> str:
        parts = []
        for (text, number), w in zip(values, widths, strict=True):
            text = _shorten(text, w)
            parts.append(text.rjust(w) if number else text.ljust(w))
        return "│ " + " │ ".join(parts) + " │"

    out = [line("┌", "┬", "┐"), text_row([(name, False) for name in names]), line("├", "┼", "┤")]
    for row in cells:
        if row is None:
            out.append(text_row([("…", numeric[i]) for i in range(len(names))]))
        else:
            out.append(text_row(row))
    out.append(line("└", "┴", "┘"))
    shown = len(shown)
    total = t._of if t._of is not None else n
    if t._order.startswith("top ") and n <= _SHOWN:
        foot = t._order
    elif shown < total:
        foot = f"{shown:,} of {total:,} rows shown · {t._order}"
    else:
        foot = f"{n:,} {'row' if n == 1 else 'rows'} · {t._order}"
    # A tolerance of 0 asks for a number of iterations: that they ran is no fault.
    if t.meta.get("converged") is False and t.meta["parameters"].get("tol") != 0:
        foot += " · not converged"
    if t.meta.get("unknown"):
        foot += f" · {t.meta['unknown']:,} given not in the graph"
    out.append(foot + _weighted_by(t))
    if t._last:
        out.append(t._last)
    return "\n".join(out)


def _weighted_by(t: Table) -> str:
    """The column that the result is weighted by, for its footer, if it is by one."""
    plan = t.meta["plan"]
    weight = plan["parameters"].get("weight") if plan else None
    kind, _, column = str(weight).partition(" ")
    return f" · {_native.weighted_by(column)}" if kind == "column" else ""
