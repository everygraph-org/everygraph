# SPDX-License-Identifier: Apache-2.0 OR MIT
"""Progress (`docs/ux-contract.md` § 4): the events of § 4.6, handed to a function given
as `progress=`, or printed on standard error: the plan block of a long operation, one
line per finished phase, and the stop block (§ 5.4). An operation sends one `plan` event
first and one `result`, `stopped` or `error` event last (G-16)."""

from __future__ import annotations

import json
import os
import sys
import warnings
from collections.abc import Callable
from typing import Any

from . import _native

T_PLAN = 5.0
"""An operation that has run this long prints its phase lines, measured, when its plan
did not already show it long (a placeholder)."""

RUNNING_EVERY = 0.25
"""Running events of a phase come at most four times a second (G-17)."""

_UNITS = {"reading": "parts", "identifiers": "identifiers", "building": "parts", "checking": "sections"}
_MADE = {
    "reading": ("row", "rows"),
    "identifiers": ("identifier", "identifiers"),
    "building": ("part", "parts"),
    "checking": ("section verified", "sections verified"),
}
_ESTIMATES = ("peak_memory_bytes", "scratch_bytes", "output_bytes")


class Progress:
    """The receiver of the engine's events for one operation:
    `(kind, phase, value, t, peak)`, on the calling thread (G-15). A `plan` event
    carries the plan document in place of the phase, and a read's `input` event the
    headline and summary of its input, printed with `progress=True` and sent to no
    progress function. An `unkept` event carries the line that says, before the work, that
    the graph's file will not keep the result. Without `lines`, the caller prints the phase lines itself."""

    def __init__(
        self,
        operation: str,
        phases: list[str],
        job: str,
        progress: bool | Callable[[dict[str, Any]], None],
        unit: str = "passes",
        lines: bool = True,
    ) -> None:
        self.operation = operation
        self.phase_lines = lines
        self.phases = phases
        self.job = job
        self.sink = progress if callable(progress) else None
        self.printing = progress is True
        self.unit = unit
        # A phase's time runs from the end of the phase before it, or from its own
        # beginning for the first one run, so that the lines add up to the work.
        self.started: dict[str, float] = {}
        self.ended: float | None = None
        self.totals: dict[str, int | None] = {}
        self.done: dict[str, int] = {}
        self.sent: dict[str, float] = {}
        self.finished: list[str] = []
        self.current: str | None = None
        self.plan: dict[str, Any] | None = None
        self.t = 0.0
        self.peak = 0
        self.lines: list[str] = []
        self.shown = False
        self.continuing = False
        self.kept: list[str] = []
        self.scratch: dict[str, Any] | None = None
        self.partial: str | None = None
        # An `error` event ended the events: an exception that leaves the call after it
        # is not a stop (G-16).
        self.failed = False

    def _head(self, kind: str) -> dict[str, Any]:
        return {"event": kind, "schema": 1, "job": self.job, "operation": self.operation, "t": max(self.t, 0.0)}

    def _event(self, phase: str, state: str, done: int, detail: str | None) -> dict[str, Any]:
        total = self.totals.get(phase)
        fraction = 1.0 if state in ("done", "kept") else (min(done / total, 1.0) if total else None)
        return {
            **self._head("phase"),
            "name": phase,
            "index": self.phases.index(phase) if phase in self.phases else 0,
            "count": len(self.phases),
            "state": state,
            "unit": _UNITS.get(phase, self.unit),
            "done": done,
            "total": total,
            "fraction": fraction,
            "pass": None,
            "rate": None,
            "eta_seconds": None,
            "elapsed_seconds": max(self.t - self.started.get(phase, self.t), 0.0),
            "detail": detail,
            "peak_memory_bytes": self.peak,
        }

    def _detail(self, phase: str, made: int) -> str:
        one, many = _MADE.get(phase, ("", ""))
        return _native.counted(made, one, many) if one else ""

    def __call__(self, kind: str, phase: str, value: int | None, t: float, peak: int) -> None:
        self.t, self.peak = t, peak
        if kind == "input":
            # A read that continues one that stopped does not print its plan block again.
            self.continuing = bool(value)
            if self.printing:
                print(phase, file=sys.stderr)
        elif kind == "plan":
            self.plan = json.loads(phase)
            self.phases = [p["name"] for p in self.plan["phases"]] or self.phases
            self._send({**self._head("plan"), "plan": self.plan})
            if self.printing and _native.long(phase):
                if not self.continuing:
                    text = _native.plan_text(phase, True)
                    # A read printed its headline and summary, and the empty line after them.
                    print(text.lstrip("\n"), file=sys.stderr, flush=True)
                self.shown = True
        elif kind == "unkept":
            self.warning("read-only", phase, None, None)
            # Attributed to the user's line, past the operation's method, `_operation`, `_call`
            # and its function that starts the engine.
            warnings.warn(phase, RuntimeWarning, stacklevel=6)
        elif kind == "begin":
            if phase in self.started:
                return
            if self.current is not None:
                self._finish(self.current, self.done.get(self.current, 0))
            self.current = phase
            self.started[phase] = self.ended if self.ended is not None else t
            self.sent[phase] = t
            self.totals[phase], self.done[phase] = value, 0
            self._send(self._event(phase, "running", 0, None))
        elif kind == "advance":
            self.done[phase] = self.done.get(phase, 0) + (value or 0)
            if t - self.sent.get(phase, 0.0) >= RUNNING_EVERY:
                self.sent[phase] = t
                self._send(self._event(phase, "running", self.done[phase], None))
        elif kind == "kept":
            self.finished.append(phase)
            self._send(self._event(phase, "kept", 0, None))
            self._line(phase, "", None)
        else:
            self._finish(phase, value or 0)

    def _finish(self, phase: str, made: int) -> None:
        self.current = None
        self.ended = self.t
        self.finished.append(phase)
        self._send(self._event(phase, "done", made, self._detail(phase, made)))
        self._line(phase, self._detail(phase, made), max(self.t - self.started.get(phase, self.t), 0.0))

    def result(self, output: dict[str, Any], counts: dict[str, int], took: float, peak: int,
               dropped: dict[str, int] | None = None, scratch: int = 0,
               estimate: tuple[int, int] | None = None) -> None:
        """The `result` event (G-16): what was made, and the actual figures next to the
        plan's estimates (P-9). The estimate of the peak and its actual count the same
        memory: `estimate` is what the plan counted for the operation's own budget and
        the most that budget held; the plan's peak also counts what the ledger held
        before and the memory outside the ledger, which `peak` does not measure."""
        actual = {"peak_memory_bytes": peak, "scratch_bytes": scratch,
                  "output_bytes": output.get("bytes") or 0}
        planned = (self.plan or {}).get("estimate", {})
        values = {key: planned.get(key, {}).get("value", 0) for key in _ESTIMATES}
        if estimate is not None:
            values["peak_memory_bytes"], actual["peak_memory_bytes"] = estimate
        errors = {}
        for key in _ESTIMATES:
            value = values[key]
            got = actual[key]
            relative = (got - value) / got if got else (0.0 if value == 0 else None)
            errors[key] = {"relative": relative, "absolute": value - got}
        self._send({
            **self._head("result"),
            "output": output,
            "counts": counts,
            "dropped": dropped or {},
            "elapsed_seconds": took,
            "peak_memory_bytes": peak,
            "scratch_bytes": scratch,
            "estimate_error": errors,
            "next": [],
        })

    def error(self, document: dict[str, Any]) -> None:
        """The `error` event (G-16), with the error document of § 6.1, after the final
        state of a phase that was running (G-17)."""
        self.failed = True
        if self.current is not None:
            self._send(self._event(self.current, "stopped", self.done.get(self.current, 0), None), quiet=True)
            self.current = None
        self._send({**self._head("error"), "error": document}, quiet=True)

    def warning(self, code: str, message: str, why: str | None, continuing: str | None) -> None:
        """A `warning` event of a stable `code` (§ 6.2)."""
        self._send({**self._head("warning"), "code": code, "message": message, "why": why,
                    "ways_forward": [], "continuing": continuing})

    def left(self, kept: list[str], scratch: str | None, scratch_bytes: int, partial: str | None) -> None:
        """What a stopped job keeps for the same call (C-3): its finished phases, its
        scratch directory and its bytes, and the partial graph; told before `stopped`."""
        self.kept = kept
        self.scratch = None if scratch is None else {"path": _shown(scratch), "bytes": scratch_bytes}
        self.partial = None if partial is None else _shown(partial)

    def _during(self) -> str:
        """The phase a stop drops: the running one, else the one after the last that
        ended."""
        if self.current is not None:
            return self.current
        ended = [p for p in self.finished if p in self.phases]
        if not ended:
            return self.phases[0] if self.phases else self.operation
        return self.phases[min(self.phases.index(ended[-1]) + 1, len(self.phases) - 1)]

    def stopped(self, reason: str, call: str, written: str) -> None:
        """The stop event (G-16, G-18) before what stopped the call propagates; with
        `progress=True`, the stop block of § 5.4, whose `written` line is `written`."""
        if self.failed:
            return
        during = self._during()
        if self.current is not None:
            self._send(self._event(self.current, "stopped", self.done.get(self.current, 0), None), quiet=True)
        discard = ([self.scratch["path"]] if self.scratch else []) + ([self.partial] if self.partial else [])
        stopped = {
            "reason": reason,
            "during": during,
            "fraction": None,
            "kept": self.kept,
            "dropped": [during],
            "scratch": self.scratch,
            "partial": self.partial,
            "written": [],
            "resume": {"python": call, "command": ""},
            "discard": discard,
        }
        self._send({**self._head("stopped"), "stopped": stopped}, quiet=True)
        if self.printing:
            print(_native.stop_text(json.dumps(stopped), written), end="", file=sys.stderr, flush=True)

    def _send(self, event: dict[str, Any], quiet: bool = False) -> None:
        if self.sink is None:
            return
        if not quiet:
            self.sink(event)
            return
        try:
            self.sink(event)
        except Exception:  # noqa: BLE001 - the call is already stopping for another reason
            pass

    def _line(self, phase: str, detail: str, seconds: float | None) -> None:
        """The line of a phase that ended in `seconds`, or was kept when `None`."""
        if not (self.printing and self.phase_lines):
            return
        self.lines.append(_native.phase_line(phase, detail, seconds).rstrip("\n"))
        if self.t >= T_PLAN or self.shown:
            self.flush()

    def flush(self) -> None:
        """Prints the lines held back, once the operation has been long enough."""
        if self.lines:
            print("\n".join(self.lines), file=sys.stderr, flush=True)
            self.lines.clear()
        self.shown = True


def _shown(path: str) -> str:
    """`path` relative to the working directory when it is inside it, else absolute
    (§ 5.4, `discard:`)."""
    cwd = os.path.realpath(os.getcwd())
    try:
        inside = os.path.commonpath([cwd, path]) == cwd
    except ValueError:  # another drive
        inside = False
    return os.path.relpath(path, cwd) if inside else path
