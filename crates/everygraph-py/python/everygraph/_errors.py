# SPDX-License-Identifier: Apache-2.0 OR MIT
"""The exceptions and the warning. Their text says what; why, with the arithmetic; the
ways forward as code that can be copied; and what state things were left in."""

from __future__ import annotations

import contextlib
import dataclasses
import json
from collections.abc import Callable, Iterator, Mapping
from typing import Any

from . import _native


@dataclasses.dataclass(frozen=True)
class Way:
    """One way forward: what the command line shows, the same as a Python call, its
    consequence (possibly empty), and the bytes it needs when that is known."""

    command: str
    python: str
    note: str = ""
    needs_bytes: int | None = None

    def to_dict(self) -> dict[str, Any]:
        out: dict[str, Any] = {"command": self.command, "python": self.python, "note": self.note}
        if self.needs_bytes is not None:
            out["needs_bytes"] = self.needs_bytes
        return out


class EverygraphError(Exception):
    """Every error raised by the engine. `str()` is the whole message; the same content
    is in the attributes, and `to_dict()` is the error document that
    `everygraph … --json` prints."""

    def __init__(
        self,
        message: str,
        *,
        why: str | None = None,
        arithmetic: Mapping[str, object] | None = None,
        ways_forward: list[Way] | None = None,
        changed: bool = False,
        written: bool | str = False,
        kept: Mapping[str, object] | None = None,
        machine_memory_bytes: int | None = None,
        cause: Mapping[str, object] | None = None,
        **particular: Any,
    ) -> None:
        self.message = message
        self.why = why
        self.arithmetic = arithmetic
        self.ways_forward = list(ways_forward or [])
        self.changed = changed
        self.kept = kept
        self.machine_memory_bytes = machine_memory_bytes
        self._particular = particular
        # The document's data, which its words are written from: in `to_dict()`, not an
        # attribute (`docs/api-sketch.md` § 2.7).
        self._cause = cause
        self._written = written
        for key, value in particular.items():
            setattr(self, key, value)
        super().__init__(self._text())

    def _text(self) -> str:
        return text(self.message, self.why, self.ways_forward, self._written)

    def __str__(self) -> str:
        return self._text()

    def to_dict(self) -> dict[str, Any]:
        doc: dict[str, Any] = {
            "schema": 1,
            "error": type(self).__name__,
            "message": self.message,
            "ways_forward": [w.to_dict() for w in self.ways_forward],
            "changed": self.changed,
        }
        if self.why:
            doc["why"] = self.why
        if self.arithmetic is not None:
            doc["arithmetic"] = dict(self.arithmetic)
        if self.machine_memory_bytes is not None:
            doc["machine_memory_bytes"] = self.machine_memory_bytes
        if self.kept is not None:
            doc["kept"] = dict(self.kept)
        doc.update(self._particular)
        if self._cause is not None:
            doc["cause"] = dict(self._cause)
        return doc


class InsufficientBudget(EverygraphError):
    """The state of an operation does not fit the memory budget. Raised before any work,
    or at a checkpoint of the run, where `when` is `"checkpoint"`: the run has counted
    what it needs, or the ledger refused a reservation. The graph file is unchanged."""


class InsufficientDisk(EverygraphError):
    """The scratch or output directory lacks room for the plan."""


class InvalidInput(EverygraphError):
    """The input cannot be read as described, or its data cannot be used as asked. `path`
    is the file."""


class InvalidExpression(EverygraphError, ValueError):
    """The text of a filter does not parse, or names a column the graph lacks."""


class UnknownNode(EverygraphError, LookupError):
    """A call about one node names an identifier that is not in the graph."""


class Unsupported(EverygraphError):
    """The operation is not defined for this graph, or is above a size guard."""


class OutputExists(EverygraphError, FileExistsError):
    """The output path holds a file that Everygraph may not replace."""


class CorruptFile(EverygraphError):
    """A file is damaged: an input, or a graph file, which is also no graph file at all or
    was written in a format that this version cannot read. `path` is the file."""


_CLASSES = {cls.__name__: cls for cls in (EverygraphError, InsufficientBudget, InsufficientDisk, InvalidInput,
                                          InvalidExpression, UnknownNode, Unsupported, OutputExists, CorruptFile)}


class TruncatedWarning(UserWarning):
    """A result was cut short by its `limit` or its `timeout`."""


class ConvergenceWarning(UserWarning):
    """An iterative calculation stopped at its limit before its values settled."""


def text(message: str, why: str | None, ways: list[Way], written: bool | str) -> str:
    """The message as Python shows it: what, then why, each wrapped at 80 columns; the
    ways forward as calls; and `written`: whether nothing was written or nothing changed,
    or the line that says what was kept."""
    document = {"message": message, "why": why or "", "ways_forward": [w.to_dict() for w in ways]}
    kept = written if isinstance(written, str) else None
    return _native.error_text(json.dumps(document), bool(written), kept)


def _ways(document: Mapping[str, Any]) -> list[Way]:
    return [Way(w["command"], w["python"], w["note"], w.get("needs_bytes")) for w in document["ways_forward"]]


# The errors that are about the file of the call, where they name no other.
_OF_A_FILE = ("InvalidInput", "UnknownNode", "Unsupported", "CorruptFile")


def from_plan(fields: Mapping[str, Any], operation: str, where: str, *, path: str | None = None,
              written: bool = False) -> Exception:
    """The exception of a plan's refusal, from the engine's `fields`: its error document
    and, for a budget, the engine's verdicts on the disk and the machine, worded by the
    catalogue the command line shares (`InsufficientBudget` or `Unsupported`); `where`
    names the graph, `path` is its file, and `written` says that the call would have
    written a file. A budget above the machine (`UsageError`) is a `ValueError`."""
    document = json.loads(fields["document"])
    if document.get("error") == "UsageError":
        return usage(document)
    return native("Refusal", fields, operation, "", where, path=path, written=written,
                  machine_memory=document.get("machine_memory_bytes"))


def native(cls: str, fields: Mapping[str, Any], operation: str, call: str, where: str = "this graph", *,
           path: str | None = None, written: bool = False, machine_memory: int | None = None) -> Exception:
    """The exception of an engine error `cls` with its `fields`, from the catalogue the
    command line shares, for the call `call` of `operation` on the graph `where`, of the file
    at `path` if it is in one."""
    document = json.loads(_native.message(cls, json.dumps(dict(fields)), operation, call, where, machine_memory))
    if path is not None and document["error"] in _OF_A_FILE:
        document.setdefault("path", path)
    return from_document(document, written=str(fields.get("kept_line") or "") or written,
                         machine_memory=machine_memory)


def usage(document: Mapping[str, Any]) -> ValueError:
    """The `ValueError` of a budget above the machine, with its ways forward; its
    `document` is the error document that the `error` event carries."""
    error = ValueError(text(document["message"], document.get("why"), _ways(document), False))
    error.document = dict(document)  # type: ignore[attr-defined]
    return error


def to_dict(error: BaseException) -> dict[str, Any]:
    """The error document of an exception that `from_plan` or `from_document` made."""
    if isinstance(error, EverygraphError):
        return error.to_dict()
    return dict(getattr(error, "document", {"schema": 1, "error": type(error).__name__, "message": str(error)}))


_KNOWN = {"schema", "error", "message", "why", "arithmetic", "ways_forward", "changed", "kept", "machine_memory_bytes",
          "cause"}


def from_document(document: Mapping[str, Any], *, written: bool | str, machine_memory: int | None) -> Exception:
    """The exception of an error document. `UsageError` is a `ValueError`, `IoError` is
    Python's own `OSError`, and a class this package does not know is an
    `EverygraphError`."""
    name = document.get("error")
    if name == "UsageError":
        return usage(document)
    if name == "IoError":
        error = OSError(document["message"])
        error.path = document.get("path")  # type: ignore[attr-defined]
        error.document = dict(document)  # type: ignore[attr-defined]
        return error
    cls = _CLASSES.get(name, EverygraphError)
    particular = {k: v for k, v in document.items() if k not in _KNOWN}
    return cls(document["message"], why=document.get("why"), arithmetic=document.get("arithmetic"),
               ways_forward=_ways(document), written=written, machine_memory_bytes=machine_memory,
               cause=document.get("cause"), **particular)


def opening(graph: str | None) -> str:
    """The call that opens the file `graph`, or that made a graph in memory: its `memory=` is the
    budget of what takes none itself, a question or a table that is written."""
    return f"eg.open({json.dumps(graph)})" if graph else "eg.read(path)"


@contextlib.contextmanager
def translated(operation: str, call: str, where: str = "this graph", *, path: str | None = None, written: bool = False,
               tell: Callable[[dict[str, Any]], None] | None = None) -> Iterator[None]:
    """What every call of the extension that can fail runs in: its `NativeError(class,
    fields)` leaves as the exception of `operation` on the graph `where`, of the file at
    `path` if it is in one, whose ways forward are `call` with an argument changed
    (`g.pagerank()`). `written` says that the call would have written a file. `tell` first
    takes the error document: the one `error` event that ends the events of a call,
    whether or not a plan came first (G-16)."""
    try:
        yield
    except _native.NativeError as e:
        cls, fields = e.args
        if cls == "Refusal":
            error = from_plan(fields, operation, where, path=path, written=written)
        else:
            machine = _native.machine_memory()
            # A file in the way of a read is left as it was: nothing was changed.
            error = native(cls, fields, operation, call, where, path=path, written=written and cls != "OutputExists",
                           machine_memory=machine[0] if machine else None)
        if tell is not None:
            tell(to_dict(error))
        # What an exception holds goes when the caller lets it go, with no collection: the traceback of
        # each of the two would hold a frame that holds it, of this function and of the `with` around it.
        e.__traceback__ = None
        try:
            raise error from None
        finally:
            del error
