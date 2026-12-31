# SPDX-License-Identifier: Apache-2.0 OR MIT
"""`eg.read`, `eg.open` and `Graph`."""

from __future__ import annotations

import contextlib
import numbers
import json
import os
import pathlib
import time
import warnings
from collections.abc import Callable, Iterable, Iterator, Mapping, Sequence
from typing import Any, Literal

from . import _errors, _native
from ._operations import LISTING, Op, Operations
from ._plan import Plan
from ._progress import Progress, say
from ._table import Table

Identifier = str | int | bytes
Node = Identifier | tuple[str, Identifier]
Nodes = Node | Iterable[Node] | Any
"""A node, a sequence or an array of nodes, or a table with a column `node`."""
Size = str | int
ProgressArg = bool | Callable[[dict[str, Any]], None]

_READ_PHASES = ["reading", "identifiers", "building", "checking"]

_MEASURES = {
    column: op["name"] for op in LISTING.values()
    if not op["query"] and op["first"][0] != "groups" and not any(p["required"] for p in op["params"])
    for column, _ in op["columns"] + op["directed_columns"]
}
"""The columns that rank the nodes, each with the operation that gives it: those of every
operation that needs nothing but the graph, groups aside, whose numbers are only names."""


def _machine() -> tuple[int, int, int] | None:
    """The memory the process may use in all and can take now, and its default budget;
    `None` where the system reports no memory figure."""
    return _native.machine_memory()


def _thread_count(value: int | str) -> int:
    """A number of threads: an `int` of at least 1, or the text of one from
    `EVERYGRAPH_THREADS`."""
    if isinstance(value, str):
        try:
            return _thread_count(int(value))
        except ValueError:
            raise ValueError(f"EVERYGRAPH_THREADS={value!r} is not a number of threads") from None
    if isinstance(value, bool) or not isinstance(value, int):
        raise TypeError("threads must be an int")
    if value < 1:
        raise ValueError(f"threads={value}: at least 1")
    return value


def _threads(value: int | None) -> int:
    """The threads of a call that is not planned: the argument, `EVERYGRAPH_THREADS`, or
    the physical cores the process may use."""
    if value is None:
        env = os.environ.get("EVERYGRAPH_THREADS")
        return _native.default_threads() if env is None else _thread_count(env)
    return _thread_count(value)


def _parse_size(value: str | int, name: str = "memory") -> int:
    """Bytes of a size: an `int` is bytes; text is a number and a unit of `kB MB GB TB`
    (powers of 10) or `KiB MiB GiB TiB` (powers of 2), in any case."""
    if isinstance(value, bool) or not isinstance(value, (int, str)):
        raise TypeError(f"{name} must be a size such as \"8GB\" or a number of bytes")
    if isinstance(value, int):
        if value < 1:
            raise ValueError(f"{name}={value}: a size is at least 1 byte")
        return value
    size = _native.parse_size(value)
    if size is None:
        raise ValueError(f"{name}={value!r} is not a size, such as \"8GB\"")
    if size < 1:
        raise ValueError(f"{name}={value!r}: a size is at least 1 byte")
    return size


def _on_machine(given: str, budget: int, machine: tuple[int, int, int] | None) -> int:
    """The budget of `budget` bytes, given as `given`, on `machine`: one larger than the
    machine is a `ValueError`."""
    if machine is None:
        return budget
    taken = _native.budget_on_machine(budget, machine[0])
    if taken is None:
        raise _errors.usage(json.loads(_native.budget_above_machine(given, budget, *machine)))
    return taken


def _process() -> None:
    """Sets the budget of the process the first time a graph or a call needs it:
    `EVERYGRAPH_MEMORY`, else the default. Every graph and call of the process shares it;
    a larger budget given to one raises it. A variable that is not a size, or larger than
    the machine, is a `ValueError` before the budget is set."""
    value = os.environ.get("EVERYGRAPH_MEMORY")
    budget = None
    if value:
        budget = _native.parse_size(value)
        if budget is None:
            # The command line's words, as the variable is set in a shell.
            raise ValueError(f"EVERYGRAPH_MEMORY={value} is not a size, such as 8GB.")
        budget = _on_machine(f"EVERYGRAPH_MEMORY={value}", budget, _machine())
    with _errors.translated("process", ""):
        _native.process_budget(budget)


def _memory(value: Size | None) -> tuple[int | None, str]:
    """The budget in bytes and where it came from: the argument, else
    `EVERYGRAPH_MEMORY`, else the default, which is `None` where the system reports no
    memory figure. A budget larger than the machine is a `ValueError`."""
    _process()
    machine = _machine()
    given, origin = f"memory={value!r}", "argument"
    if value is None:
        value, origin = os.environ.get("EVERYGRAPH_MEMORY"), "environment"
        given = f"EVERYGRAPH_MEMORY={value}"
    if value is None:
        return (machine[2] if machine else None), "default"
    return _on_machine(given, _parse_size(value), machine), origin


def _build_memory(value: Size | None) -> tuple[int, str]:
    """The budget of a build, as `_memory` gives it. A build has no default where the
    system reports no memory figure: the smallest budget that fits it is not known
    before its input is read, so it asks for one."""
    budget, origin = _memory(value)
    if budget is None:
        raise ValueError(_errors.text(
            "This read needs a memory budget.",
            "This machine reports no memory figure, so the read has no default budget.",
            [_errors.Way("--memory SIZE", 'memory="SIZE"', "the budget of this read, for example 4GB"),
             _errors.Way("EVERYGRAPH_MEMORY=SIZE", "EVERYGRAPH_MEMORY=SIZE", "the budget of the process")],
            False,
        ))
    return budget, origin


def _progress_arg(progress: ProgressArg) -> ProgressArg:
    if not (isinstance(progress, bool) or callable(progress)):
        raise TypeError("progress must be True, False or a function of one dict")
    return progress


def _choice(name: str, value: str, options: tuple[str, ...]) -> str:
    if value not in options:
        words = " or ".join(repr(o) for o in options)
        near = _native.nearest(value, [o for o in options if o]) if isinstance(value, str) else None
        meant = f": did you mean {near!r}?" if near else ""
        raise ValueError(f"{name} takes {words}, not {value!r}{meant}")
    return value


def _node_types(value: Any) -> tuple[str, str]:
    """The names of the types of node of the source and of the target."""
    names = tuple(value) if isinstance(value, (tuple, list)) else ()
    if len(names) != 2 or not all(isinstance(name, str) for name in names):
        raise TypeError(f"node_types takes two names, of the nodes of the source and of the target, not {value!r}")
    if not _native.are_node_types(*names):
        raise ValueError(f"node_types={names!r}: two names that differ, each of 1 to 255 bytes, no , or :, and no "
                         "blank at its ends")
    return names


def read(
    data: str | os.PathLike[str],
    *,
    nodes: str | os.PathLike[str] | None = None,
    node_id: str | int | None = None,
    source: str | int | None = None,
    target: str | int | None = None,
    weight: str | int | None = None,
    time: str | int | None = None,
    time_unit: Literal["s", "ms", "us", "ns"] | None = None,
    time_format: str | None = None,
    decimal: Literal[".", ","] | None = None,
    directed: bool | None = None,
    self_loops: Literal["drop", "keep"] = "drop",
    duplicates: Literal["events", "collapse", "sum"] = "events",
    ids: Literal["auto", "uint64", "int64", "string"] = "auto",
    node_types: tuple[str, str] | None = None,
    source_type: str | int | None = None,
    target_type: str | int | None = None,
    types: bool = True,
    header: bool | None = None,
    skip_lines: int = 0,
    separator: str | None = None,
    missing: str | Sequence[str] | None = None,
    comments: bool = True,
    skip_invalid: bool = False,
    out: str | os.PathLike[str] | None = None,
    overwrite: bool = False,
    memory: Size | None = None,
    threads: int | None = None,
    temp_dir: str | os.PathLike[str] | None = None,
    progress: ProgressArg = True,
) -> Graph:
    """Reads a table of edges and returns its graph: a text (CSV, TSV or whitespace; plain,
    `.gz` or `.zst`) or Parquet, one file, a folder of files or a pattern of their names
    (`"transfers/day=2024-*/*.parquet"`). The ends of an edge are the columns whose names say a
    direction (`from`/`to`, `payer`/`payee`, `citing`/`cited`), else the first two that have
    a name; a column is asked for by its name in the header or by its position from 1
    (`time=3`). The graph is directed when a comment at the head of the file
    (`# Directed graph`) or those names say so, unless `directed` is given.

    The numbers of a `time` column stay as they are written, unless `time_unit` says what
    they count since 1970; `time_format` is the form of its dates when that is not ISO 8601
    (`"%d/%m/%Y"`). The lines at the head that start with `#` or `%` are comments,
    unless `comments=False`. A row that is not valid refuses the file; with
    `skip_invalid=True` it is left out and counted. With `out`, or for an input of 100 MB
    or more (a compressed one counts as 4 times its size), the graph is written to a `.eg`
    file (beside the input by default) that `eg.open` reopens; a smaller one stays in
    memory. Reading the same input again with the same options opens that file::

        >>> import everygraph as eg
        >>> g = eg.read("friends.csv")
        >>> g.num_nodes, g.num_edges
        >>> g = eg.read("calls.csv", weight="minutes", time="when", time_unit="ms")

    With edges in Parquet, `nodes` is a table of nodes in Parquet, named in the same way:
    each identifier in its column `node_id` (`id`, `node` or the first by default) is a
    node, also without an edge::

        >>> g = eg.read("transfers", time="day", nodes="accounts.parquet")

    Where the two ends are two types of node that may have the same identifiers, such as users
    and films that both count from 1, `node_types` gives each a name. A call then takes a node as
    `("film", 1)` where nodes of both types have the identifier, and each column of nodes of a
    result has the column of their types before it::

        >>> g = eg.read("ratings.csv", node_types=("user", "film"))
        >>> g.bfs(("film", 1))

    Where a column gives the type of each end, and there may be more than two, `source_type` and
    `target_type` name these columns; those of a table that `g.export` wrote are found::

        >>> g = eg.read("links.csv", source_type="from_kind", target_type="to_kind")

    `types=False` reads the nodes as one set, whatever the file says of their types: a name that
    two types have is one node.

    What the first lines do not say of a text is said here: whether the first names the
    columns (`header`), how many lines above the table to pass over (`skip_lines`), what is
    between two columns (`separator`, one mark, `"tab"` or `"space"`), the mark before the
    decimals of the weight (`decimal`), and the words for a cell with no value (`missing`): without
    them, `NA` or `null` at an end is no node, but in a column of codes of its form, such as `ZA`::

        >>> g = eg.read("bank.csv", weight="amount", decimal=",", skip_lines=3)

    `memory`, `threads` and `temp_dir` become the defaults of the graph's calls.
    """
    path = pathlib.Path(data)
    if node_id is not None and nodes is None:
        raise ValueError("node_id= is a column of a table of nodes: give the table with nodes=.")
    budget, origin = _build_memory(memory)
    pool = _threads(threads)
    progress = _progress_arg(progress)
    for name, value, options in (
        ("self_loops", self_loops, ("drop", "keep")),
        ("duplicates", duplicates, ("events", "collapse", "sum")),
        ("ids", ids, ("auto", "uint64", "int64", "string")),
        ("time_unit", time_unit, ("s", "ms", "us", "ns", None)),
        ("decimal", decimal, (".", ",", None)),
    ):
        _choice(name, value, options)
    if time_unit is not None and time is None:
        raise ValueError(f'time_unit={json.dumps(time_unit)} is the unit of a time column: name it with time=.')
    if time_format is not None and time is None:
        raise ValueError(f"time_format={json.dumps(time_format)} is the form of a time column: name it with time=.")
    if time_format is not None and time_unit is not None:
        raise ValueError("time_format= is of dates and time_unit= of numbers: give one of them.")
    if decimal is not None and weight is None:
        raise ValueError(f"decimal={json.dumps(decimal)} is the mark in the numbers of a weight: name it with weight=.")
    if time_format is not None and not _native.is_time_format(time_format):
        raise ValueError("time_format takes a day, a month and a year, as '%d/%m/%Y' or '%d/%m/%Y %H:%M', "
                         f"not {time_format!r}")
    if separator is not None and not _native.is_separator(separator):
        raise ValueError(f"separator takes one mark, as ';' or ':', or 'tab' or 'space', not {separator!r}")
    words = [missing] if isinstance(missing, str) else [] if missing is None else missing
    if not isinstance(words, Sequence) or not all(isinstance(word, str) and word for word in words):
        raise ValueError("missing takes the word of a cell that has no value, as 'NA', or a list of such words, "
                         f"not {missing!r}")
    if not _native.are_missing(list(words)):
        raise ValueError("missing= takes words of 1,024 bytes in all at the most.")
    if node_types is not None:
        node_types = _node_types(node_types)
        if nodes is not None:
            raise ValueError("node_types= names two types of node, and a table of nodes does not say the type "
                             "of each: give one of node_types= and nodes=.")
    if (source_type is None) != (target_type is None):
        raise ValueError("source_type= and target_type= are the types of the two ends: give both.")
    if source_type is not None and node_types is not None:
        raise ValueError("source_type= and target_type= are columns with the types of node, and node_types= names "
                         "them: give one of the two.")
    if source_type is not None and nodes is not None:
        raise ValueError("source_type= and target_type= are the types of the nodes of the edges, and a table of "
                         "nodes does not say the type of each: give one of them and nodes=.")
    if header is not None and not isinstance(header, bool):
        raise TypeError(f"header takes True or False, not {header!r}")
    if isinstance(skip_lines, bool) or not isinstance(skip_lines, int) or skip_lines < 0:
        raise ValueError(f"skip_lines takes a number of lines, 0 or more, not {skip_lines!r}")
    temp, temp_from = temp_dir, "argument"
    if temp is None:
        temp, temp_from = os.environ.get("EVERYGRAPH_TEMP_DIR"), "environment"
    for name, flag in (("types", types), ("comments", comments), ("skip_invalid", skip_invalid)):
        if not isinstance(flag, bool):
            raise TypeError(f"{name} takes True or False, not {flag!r}")
    if not types and (node_types is not None or source_type is not None):
        raise ValueError("types=False reads the nodes as one set, and node_types=, or source_type= and target_type=, "
                         "give their types: give one of them.")

    # A position is written as on the command line: a name of the header that is that number
    # comes first there too.
    def column(name: str, value: str | int | None) -> str | None:
        if value is None:
            return None
        if isinstance(value, (list, tuple)) and len(value) > 1:
            raise TypeError(f"{name} takes one column, not {len(value)}: join them into one text column first, "
                            "with DuckDB (chain || ':' || address) or Polars (pl.concat_str)")
        if isinstance(value, bool) or not isinstance(value, (str, int)):
            raise TypeError(f"{name} takes the name of a column or its position from 1, not {value!r}")
        return str(value)

    asked = {
        "out": None if out is None else str(out),
        "nodes": None if nodes is None else str(pathlib.Path(nodes)),
        "node_id": column("node_id", node_id),
        "source": column("source", source),
        "target": column("target", target),
        "weight": column("weight", weight),
        "time": column("time", time),
        "time_unit": time_unit,
        "time_format": time_format,
        "header": header,
        "skip_lines": skip_lines,
        "separator": separator,
        "decimal": decimal,
        "directed": directed,
        "self_loops": self_loops,
        "duplicates": duplicates,
        "ids": ids,
        "node_types": node_types,
        "source_type": column("source_type", source_type),
        "target_type": column("target_type", target_type),
        "types": types,
        "missing": list(words),
        "comments": comments,
        "skip_invalid": skip_invalid,
        "threads": None if threads is None else pool,
        "memory": None if memory is None else json.dumps(memory),
        "temp_dir": None if temp_dir is None else str(temp_dir),
        "overwrite": overwrite,
    }
    # A read that fails before its input is understood has no job, and sends no event;
    # the ways forward of a later error write the call with all that its caller gave.
    with _errors.translated("read", f"eg.read({json.dumps(str(data))})", str(path), path=str(path), written=True):
        job, call = _native.inspect(str(path), asked, memory=budget, memory_from=origin)
    events = Progress("ingest", _READ_PHASES, job, progress)
    began = _clock()
    with (_errors.translated("read", call, str(path), path=str(path), written=True, tell=events.error),
          _stopping(events, "run the same call again", "nothing: no graph was made")):
        native, info = _native.read(
            str(path),
            asked,
            memory=budget,
            memory_from=origin,
            threads=pool,
            temp_dir=None if temp is None else str(temp),
            temp_from=temp_from,
            overwrite=overwrite,
            summary=progress is True,
            on_event=events,
        )
    if "written" in info:
        info["written"] = json.loads(info["written"])
    graph = Graph(native, memory=memory, threads=threads, temp_dir=temp_dir, info=info, given_in="eg.read")
    took = _clock() - began
    output = {"path": str(graph.file) if graph.file else None, "kind": "graph",
              "bytes": graph._native.bytes if graph.file else None}
    counts = {"nodes": graph.num_nodes, "edges": graph.num_edges}
    if info["cached"]:
        # A read that its graph file serves built nothing: no rows, no scratch.
        events.result(output, counts, took, info["peak_memory_bytes"], estimate=info["estimate"])
    else:
        events.result(output, info["counts"], took, info["peak_memory_bytes"], info["dropped"],
                      info["scratch_bytes"], info["estimate"])
    if progress is True:
        say(graph._read_summary(path, took) + "\n")
    return graph


@contextlib.contextmanager
def _stopping(events: Progress, resume: str, written: str, stored: str | None = None) -> Iterator[None]:
    """Sends the stop event, and prints the stop block, before a `KeyboardInterrupt`, or
    an exception of the progress function, leaves the call; engine errors pass through.
    `written` is what exists of the output, or `stored` once the graph's file has the
    result."""
    try:
        yield
    except _native.NativeError:
        raise
    except (KeyboardInterrupt, Exception) as e:
        reason = "interrupt" if isinstance(e, KeyboardInterrupt) else "exception"
        events.stopped(reason, resume, stored if stored and events.kept else written)
        raise


def _clock() -> float:
    return time.monotonic()


def open(  # noqa: A001 - the approved name (docs/api-sketch.md § 3.1)
    path: str | os.PathLike[str],
    *,
    memory: Size | None = None,
    threads: int | None = None,
    temp_dir: str | os.PathLike[str] | None = None,
) -> Graph:
    """Opens a `.eg` graph file. Reads its header, its table of contents and its index,
    whatever the file's size; raises `CorruptFile` if the quick integrity check fails::

        >>> g = eg.open("friends.eg")
    """
    _threads(threads)
    call = f"eg.open({json.dumps(str(path))})"
    with _errors.translated("open", call, path=str(path)):
        native = _native.open(pathlib.Path(path), _memory(memory), call)
    return Graph(native, memory=memory, threads=threads, temp_dir=temp_dir, given_in="eg.open")


def _kind(value: Any) -> str:
    """What `value` is, as a sentence says it: `None`, `a list`, `an ndarray`."""
    if value is None:
        return "None"
    kind = type(value).__name__
    return f"{'an' if kind[0].lower() in 'aeiou' else 'a'} {kind}"


def _is_node(kind: type) -> bool:
    """Whether a value of the type `kind` is an identifier; NumPy's integers are integers too."""
    return issubclass(kind, (str, bytes, numbers.Integral))


def _kind_of(node: Any, types: list[str] | None) -> type:
    """The type of the identifier of `node`: a graph with types of node takes a pair of a type and one too."""
    is_pair = types and isinstance(node, tuple) and len(node) == 2 and isinstance(node[0], str)
    return type(node[1] if is_pair else node)


def _is_one(nodes: Any, types: list[str] | None) -> bool:
    """Whether `nodes` is one node, in a graph with these types of node: an identifier, or the pair of a
    type and one."""
    return _is_node(type(nodes)) or bool(types and isinstance(nodes, tuple) and len(nodes) == 2 and nodes[0] in types)


def _column(values: Any) -> list[Any]:
    """The values of an array or of a column, as Python's: pyarrow, Polars and pandas, NumPy and DuckDB have a
    method each for it."""
    for method in ("to_pylist", "to_list", "tolist"):
        if hasattr(values, method):
            return getattr(values, method)()
    return [value for value, in values.fetchall()] if hasattr(values, "fetchall") else list(values)


def _of_table(nodes: Any, operation: str, types: list[str] | None) -> list[Any]:
    """The identifiers in the column `node` of the table `nodes`, in a graph with types of node each with its
    type of the column `node_type`, where it has one."""
    names = list(getattr(nodes, "column_names", nodes.columns))
    if "node" not in names:
        raise ValueError(f"{operation}: a table of nodes has a column node, and this one has {', '.join(map(str, names))}")
    wanted = ["node", *(["node_type"] if types and "node_type" in names else [])]
    if isinstance(nodes, Table):
        rows = nodes._rows(0, nodes.num_rows)
        columns = [[row[names.index(name)] for row in rows] for name in wanted]
    else:
        columns = [_column(nodes[name]) for name in wanted]
    if len(columns) == 1:
        return columns[0]
    return [node if of_type is None else (of_type, node) for node, of_type in zip(*columns, strict=True)]


def _keys(nodes: Node | Iterable[Node], operation: str, types: list[str] | None, rows: bool) -> list[Any]:
    """The identifiers of a node set, in a graph with these types of node: a sequence, an array, or a table
    with a column `node`. A pair that starts with one of the types is a node. Where each node is asked for its
    own `rows`, `None` is one that is not in the graph."""
    if _is_one(nodes, types):
        return [nodes]
    if isinstance(nodes, Mapping):
        raise TypeError(f"{operation}: a set of nodes takes no weights, every node in it counts "
                        "the same: give the identifiers alone, as in list(nodes)")
    if hasattr(nodes, "collect") and hasattr(nodes, "collect_schema"):
        raise TypeError(f"{operation}: a LazyFrame has no rows yet: give the table that its .collect() makes")
    if getattr(nodes, "ndim", 1) == 0:
        raise TypeError(f"{operation}: an array with no dimension is no set of nodes: give the node that its .item() is")
    keys = _of_table(nodes, operation, types) if hasattr(nodes, "columns") else _column(nodes)
    kinds = set(map(type, keys))
    if rows:
        kinds.discard(type(None))
    if types and tuple in kinds:
        kinds = {_kind_of(key, types) for key in keys}
    for kind in kinds:
        if not _is_node(kind):
            pair = " or a pair of its type and one of them," if types else ""
            raise TypeError(f"a node is an integer, a text or bytes,{pair} not of the type {kind.__name__}")
    return keys


def _value(op: Op, param: dict[str, Any], value: Any, graph: _native.Graph) -> tuple[Any, Any]:
    """The value of `param`, one of the operation `op` on `graph`, as the result records it, and as the engine
    takes it: a set of nodes as the list of its identifiers. Checks it against the parameter's type and range."""
    name, kind = param["name"], param["type"]
    if param["column"]:
        return value, value
    if kind == "nodes":
        if param["required"] and value is None:
            raise TypeError(f"{op['name']}() takes a node or several, not None.")
        if op["query"] and _is_one(value, graph.node_types):
            return value, value
        rows = op["query"] or name == op["rows"]
        keys = None if value is None else _keys(value, op["name"], graph.node_types, rows)
        if keys == [] and not rows:
            raise ValueError(f"{name}: an empty node set")
        return keys is not None, keys
    if value is None and not param["required"] and param["default"] is None:
        return None, None
    if kind == "choice":
        return _choice(name, value, tuple(param["choices"])), value
    if kind == "bool":
        if not isinstance(value, bool):
            raise TypeError(f"{name} must be True or False")
        return value, value
    if kind in ("count", "int", "real"):
        whole = kind != "real"
        low, high = param["range"] or (None, None)
        if kind == "count":
            low, high = max(low or 0, 0), min(2**32 - 1 if high is None else high, 2**32 - 1)
        # NumPy's scalars are numbers too; a `bool` is not one here.
        typed = isinstance(value, numbers.Integral if whole else numbers.Real) \
            and not isinstance(value, bool) and type(value).__name__ != "bool_"
        number = (int(value) if whole else float(value)) if typed else None
        if number is None or not ((low is None or low <= number) and (high is None or number <= high)):
            within = param["range_text"] or ("at least 0" if kind == "count" else None)
            what = "a whole number" if whole else "a number"
            raise ValueError(f"{name}={value!r}: {what}" + (f", {within}" if within else ""))
        return number, number
    if kind == "node":
        if not _is_node(_kind_of(value, graph.node_types)):
            raise TypeError(f"{op['name']}() takes one node, not {_kind(value)}.")
    elif not isinstance(value, str):
        raise TypeError(f"{name} must be the name of an edge column")
    return value, value


class Graph(Operations):
    """An immutable graph, in a `.eg` file or in memory. Whole-graph algorithms are
    methods that return a `Table` with one row per node in graph order; each is planned
    before it starts, and takes `memory=`, `threads=`, `dry_run=` and `progress=`. On
    the whole graph of a file the result is kept in the file and returned from there the
    next time::

        >>> g = eg.read("friends.csv")
        >>> g.pagerank().top(5)
        >>> g.components().sizes()
        >>> g.explain("kcore", memory="1GB")
    """

    __slots__ = ("_native", "_memory", "_threads", "_temp_dir", "_info", "_given_in")

    def __init__(
        self,
        native: _native.Graph,
        *,
        memory: Size | None,
        threads: int | None,
        temp_dir: str | os.PathLike[str] | None,
        info: dict[str, Any] | None = None,
        given_in: str = "eg.open",
    ) -> None:
        self._native = native
        self._memory = memory
        self._threads = threads
        self._temp_dir = temp_dir
        self._info = info or {}
        # The call that took the graph's own budget and threads: a plan names it.
        self._given_in = given_in

    @property
    def num_nodes(self) -> int:
        """The number of nodes."""
        return self._native.num_nodes

    @property
    def num_edges(self) -> int:
        """The number of stored edges: every event counts."""
        return self._native.num_edges

    @property
    def directed(self) -> bool:
        """Whether the graph is directed."""
        return self._native.directed

    @property
    def file(self) -> pathlib.Path | None:
        """The `.eg` file, or `None` for a graph in memory."""
        f = self._native.file
        return None if f is None else pathlib.Path(f)

    def nodes(self) -> Table:
        """One row per node, in graph order: `node`, with `node_type` before it in a graph with
        types of node."""
        return Table(self._native.nodes(), self._meta("nodes", {}, 0.0, 0), "in graph order")

    # --- questions about the whole graph ---------------------------------------

    def top(self, by: str, n: int = 10, *, node_type: str | None = None, **run: Any) -> Table:
        """The `n` nodes with the highest value of a per-node measure (`"degree"`,
        `"edges"`, `"weight"`, on a directed graph also each with `in_` and `out_`,
        `"pagerank"`, `"core"`, `"triangles"`, `"clustering"`), largest first, ties in graph
        order, with `rank`; of the nodes of the type `node_type` where that is given. The same
        as `g.pagerank().top(n)` and so on::

            >>> g.top("degree", 100)
        """
        _choice("by", by, tuple(_MEASURES))
        return getattr(self, _MEASURES[by])(**run).top(n, by=by, node_type=node_type)

    def explain(self, operation: str, /, **parameters: Any) -> Plan:
        """How `operation` would run, with these parameters: the same as calling it with
        `dry_run=True`. It never raises a refusal: a plan that does not fit says so::

            >>> g.explain("pagerank", memory="4GB")
        """
        _choice("operation", operation, tuple(name for name, op in LISTING.items() if not op["query"]))
        return getattr(self, operation)(**parameters, dry_run=True)

    # --- plumbing -----------------------------------------------------------

    def _where(self) -> str:
        """The graph as messages name it: its file's name, or `this graph`."""
        return self.file.name if self.file else "this graph"

    def _path(self) -> str | None:
        return str(self.file) if self.file else None

    def _settings(self, run: dict[str, Any], force: dict[str, Any] | None) -> tuple[Any, ...]:
        """How a call runs, as the planner takes it: the budget and the most threads,
        each from the argument, the value given when the graph was obtained, the
        environment, or the planner's default, with where it came from; whether it only
        plans, uses the results that the file keeps, or computes one again; and the choices
        a test forces, each a field of the engine's `Force` by its name in the plan
        (`_force={"regime": "streamed"}`)."""
        for name in ("dry_run", "keep", "recompute"):
            if not isinstance(run[name], bool):
                raise TypeError(f"{name} must be True or False")
        if run["recompute"] and not run["keep"]:
            raise ValueError("keep=False computes the result anyway: give it or recompute=True, not both")
        if force is not None and not isinstance(force, dict):
            raise TypeError("_force must be a dict of the choices to force")

        _process()
        budget = self._pick(run["memory"], self._memory, "EVERYGRAPH_MEMORY", _parse_size)
        pool = self._pick(run["threads"], self._threads, "EVERYGRAPH_THREADS", _thread_count)
        forced = None if force is None else {str(k): str(v) for k, v in force.items()}
        return (*budget, *pool, run["dry_run"], run["keep"], run["recompute"], forced)

    def _pick(self, argument: Any, given: Any, variable: str, parse: Callable[[Any], int]) -> tuple[int | None, str]:
        """A setting of a call and where it came from: the `argument`, what the graph was `given` when
        it was obtained, the environment, or `None` for the planner's default."""
        for value, origin in ((argument, "argument"), (given, self._given_in),
                              (os.environ.get(variable), "environment")):
            if value is not None:
                return parse(value), origin
        return None, "default"

    def _meta(self, operation: str, parameters: dict[str, Any], took: float, peak: int, projection: bool = False,
              weight: str | None = None, **more: Any) -> dict[str, Any]:
        ignored = "ignored" if projection and self.directed else None
        return {
            "operation": operation,
            "parameters": parameters,
            "graph": str(self.file) if self.file else None,
            "view": None,
            "engine": f"everygraph {_native.__version__}",
            "deterministic": parameters.get("deterministic", True),
            "seed": parameters.get("seed"),
            "precision": parameters.get("precision"),
            "weight": weight,
            "direction": parameters.get("direction", ignored),
            "took_seconds": took,
            "peak_memory_bytes": peak,
            "cached": False,
            "plan": None,
            "truncated": None,
            **more,
        }

    def _operation(
        self,
        op: Op,
        values: dict[str, Any],
        run: dict[str, Any],
        public: dict[str, Any] | None = None,
        force: dict[str, Any] | None = None,
        **more: Any,
    ) -> Table | Plan:
        """Runs the operation `op` of the registry with `values`, its parameters and flags by
        name (`_operations`), as `run` says, with the choices `force` forces. A node that the
        parameter selecting the rows does not find gives a row of nulls, counted in
        `meta["unknown"]`. `public` adds to the parameters the result records."""
        name = op["name"]
        native: dict[str, Any] = {}
        parameters = dict(public or {})
        for param in op["params"]:
            parameters[param["name"]], native[param["name"]] = _value(op, param, values[param["name"]], self._native)
        for flag, _ in op["flags"]:
            if not isinstance(values[flag], bool):
                raise TypeError(f"{flag} must be True or False")
            parameters[flag] = native[flag] = values[flag]
        if native.get(op["rows"]) is not None:
            order = "in the order of the nodes given"
        else:
            order = "in graph order" if op["domain"] == "nodes" else "in the order of the result"
        # The plan shows each node as it was given, and a set as whether it was given, not by
        # their numbers in the graph.
        typed = {p["name"]: parameters[p["name"]] for p in op["params"] if p["type"] in ("node", "nodes")}
        typed = json.dumps({name: ":".join(map(str, node)) if isinstance(node, tuple) else node for name, node in typed.items()},
                           default=lambda v: v.decode("utf-8", "backslashreplace") if isinstance(v, bytes) else int(v))
        return self._call(name, parameters, run, force,
                          lambda settings, events: self._native.run(name, native, settings, events, typed),
                          order, **more)

    def _query(self, op: Op, values: dict[str, Any]) -> Table | bool:
        """Asks the query `op` of the registry with `values`, its parameters by name: at once, with no
        plan and no progress, in the budget of the graph. A node that a set of nodes does not find is
        counted in `meta["unknown"]`; an answer that is one value is that value."""
        name = op["name"]
        given = {param["name"]: _value(op, param, values[param["name"]], self._native) for param in op["params"]}
        _process()
        memory = self._pick(None, self._memory, "EVERYGRAPH_MEMORY", _parse_size)
        began = _clock()
        path = self._path()
        with _errors.translated(name, _errors.opening(path), self._where(), path=path):
            table, info = self._native.query(name, {p: native for p, (_, native) in given.items()}, memory)
        took = _clock() - began
        if op["domain"] == "one":
            return table.rows(0, 1)[0][0]
        cut, info["run"] = info.pop("cut"), json.loads(info["run"])
        last = None
        if cut is not None:
            info["truncated"], last = json.loads(cut[0]), cut[1]
            # The caller of the method, which `_operations.method` made.
            warnings.warn(cut[2], _errors.TruncatedWarning, stacklevel=3)
        meta = self._meta(name, {p: public for p, (public, _) in given.items()}, took, info.pop("peak_memory_bytes"),
                          **info)
        return Table(table, meta, "in the order of the result", last=last)

    def _call(
        self,
        operation: str,
        parameters: dict[str, Any],
        run: dict[str, Any],
        force: dict[str, Any] | None,
        native: Callable[[tuple[Any, ...], Progress], tuple[_native.Table | None, dict[str, Any]]],
        order: str,
        **more: Any,
    ) -> Table | Plan:
        settings = self._settings(run, force)
        progress = _progress_arg(run["progress"])
        graph = str(self.file) if self.file else f"memory:{self.num_nodes}:{self.num_edges}"
        job = _native.job_id([graph, operation, *(f"{k}={v!r}" for k, v in sorted(parameters.items()))])
        # A plan asked for on its own is the result: it is returned, not printed.
        dry_run = run["dry_run"]
        events = Progress(operation, [operation], job, False if dry_run and progress is True else progress,
                          lines=False)
        where = self._where()
        unchanged = f"nothing: {where} is unchanged" if self.file else "nothing: the graph is unchanged"
        began = _clock()
        with (_errors.translated(operation, f"g.{operation}()", where, path=self._path(), tell=events.error),
              _stopping(events, f"g.{operation}(…), the same call again", unchanged, f"{operation} kept in {where}")):
            table, info = native(settings, events)
        took = _clock() - began
        plan = Plan(info.pop("plan"), info.pop("plan_text"))
        if table is None:
            events.result({"path": None, "kind": "none", "bytes": None}, {}, took, 0)
            return plan
        peak = info.pop("peak_memory_bytes", 0)
        unkept = info.pop("unkept", None)
        cached = info.pop("cached", False)
        detail = info.pop("detail")
        unconverged = info.pop("unconverged")
        estimate = info.pop("estimate")
        info["run"] = json.loads(info["run"])
        if unkept is not None:
            events.warning(*_native.unkept(where, unkept), stacklevel=5)
        meta = self._meta(operation, parameters, took, peak, cached=cached, plan=plan.to_dict(), **info, **more)
        kept = self.file is not None and unkept is None and plan.to_dict()["output"]["kind"] == "result"
        output = {"path": str(self.file), "kind": "result", "bytes": plan.estimate["output_bytes"]["value"]} if kept \
            else {"path": None, "kind": "none", "bytes": None}
        events.result(output, {"nodes": self.num_nodes, "rows": table.num_rows}, took, peak,
                      estimate=estimate)
        if progress is True and (events.long or cached):
            say(_native.phase_line(operation, detail, None if cached else took))
        if unconverged is not None:
            warnings.warn(unconverged, _errors.ConvergenceWarning, stacklevel=4)
        why = ": the next call computes it again" if run["keep"] else ", as asked"
        last = None if kept or cached or not self.file else f"not kept in {self.file.name}{why}"
        return Table(table, meta, order, last=last)

    def _read_summary(self, path: pathlib.Path, took: float) -> str:
        file = str(self.file) if self.file else None
        if self._info.get("cached"):
            return f"{self.file.name} is up to date with {path.name}: opened, not rebuilt.\n  reopen later: eg.open({json.dumps(file)})"
        where = _native.size(self._native.bytes) if self.file else "in memory"
        facts = [where, _native.counted(self.num_nodes, "node", "nodes"), _native.counted(self.num_edges, "edge", "edges")]
        name = self.file.name if self.file else path.name
        return _native.made_text(name, facts, took, self._info["changes"], self._info["merged"], file).rstrip("\n")

    def __repr__(self) -> str:
        said = self._native.reading()
        if self.file is None:
            return f"Graph in memory · {self.num_nodes:,} nodes · {self.num_edges:,} edges\n{said}"
        size = _native.size(self._native.bytes)
        return (f"{self.file.name} · {size} · {self.num_nodes:,} nodes · {self.num_edges:,} edges\n{said}\n"
                f"  format    {_native.format_of_file()}")
