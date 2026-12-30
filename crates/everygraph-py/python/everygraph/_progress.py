# SPDX-License-Identifier: Apache-2.0 OR MIT
"""Progress: the events, handed to a function given as `progress=`, or printed on standard
error: for a long operation the plan block, the line of the running phase, redrawn in
place when that is a terminal, and one line per finished phase; and the stop block. An
operation sends one `plan` event first and one `result`, `stopped` or `error` event last."""

from __future__ import annotations

import json
import os
import sys
import warnings
from collections.abc import Callable
from typing import Any

from . import _native

RUNNING_EVERY = 0.25
"""Running events of a phase come at most four times a second (G-17), and its line is
redrawn with them."""

_UNITS = {"reading": "bytes", "identifiers": "identifiers", "building": "parts", "checking": "bytes"}
_MADE = {
    "reading": ("row", "rows"),
    "identifiers": ("identifier", "identifiers"),
    "building": ("part", "parts"),
    "checking": ("section verified", "sections verified"),
}
_ESTIMATES = ("peak_memory_bytes", "scratch_bytes", "output_bytes")


def say(text: str) -> None:
    """Writes `text` on standard error, the one place of the package that does. A program
    may have none (`pythonw`, a service), one that has `write` alone, or one that is closed
    or cannot be written: the operation goes on, as after a warning."""
    stream = sys.stderr
    if stream is None:
        return
    try:
        stream.write(text)
        if hasattr(stream, "flush"):
            stream.flush()
    except (OSError, ValueError):
        pass


def _terminal() -> bool:
    """Whether a line of standard error can be drawn again. What stands in for the stream
    may have no `isatty`; a closed one raises."""
    try:
        return os.environ.get("TERM") != "dumb" and sys.stderr.isatty()
    except (AttributeError, ValueError):
        return False


class Progress:
    """The receiver of the engine's events for one operation: `(kind, phase, value, t,
    peak)`, on the calling thread. A `plan` event carries the plan document in place of
    the phase, and a read's `input` event the headline and summary of its input, printed
    with `progress=True` and sent to no progress function. A `warning` event carries the
    keys of its event in place of the phase, and its text in place of the value. Without
    `lines`, the caller prints the phase lines itself."""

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
        self.done: dict[str, float] = {}
        # What a phase's rate counts: the entries read, where its unit is passes.
        self.items: dict[str, int] = {}
        self.sent: dict[str, tuple[float, float]] = {}
        # For a run that reads its file again: the bytes that the process had read from the
        # disk when it said so, where the system says.
        self.disk: int | None = None
        self.finished: list[str] = []
        self.current: str | None = None
        self.plan: dict[str, Any] | None = None
        self.t = 0.0
        self.peak = 0
        # Whether the operation is long: its plan block and its phase lines are printed.
        self.long = False
        # Whether the last line of the terminal is that of the running phase.
        self.drawn = False
        self.continuing = False
        self.kept: list[str] = []
        self.scratch: dict[str, Any] | None = None
        self.partial: str | None = None
        # An `error` event ended the events: an exception that leaves the call after it
        # is not a stop (G-16).
        self.failed = False

    def _head(self, kind: str) -> dict[str, Any]:
        return {"event": kind, "schema": 1, "job": self.job, "operation": self.operation, "t": max(self.t, 0.0)}

    def _reached(self, phase: str) -> tuple[Any, ...]:
        """How far a phase is: its `fraction`, its pass, its `rate`, its `eta_seconds` and
        its line."""
        done = self.done.get(phase, 0)
        read = self._from_disk()
        return _native.running(phase, _UNITS.get(phase, self.unit), done, self.totals.get(phase),
                               self.items.get(phase, done), self._elapsed(phase),
                               None if read is None else (read, self.plan["regime"]["working_bytes"]))

    def _from_disk(self) -> int | None:
        """The bytes that the process has read from the disk since its run said that it reads
        its file again; `None` for another run."""
        return None if self.disk is None else (_native.disk_read() or self.disk) - self.disk

    def _elapsed(self, phase: str) -> float:
        return max(self.t - self.started.get(phase, self.t), 0.0)

    def _event(self, phase: str, state: str, done: float, detail: str | None) -> dict[str, Any]:
        total = self.totals.get(phase)
        fraction, within, rate, left = (1.0, None, None, None) if state in ("done", "kept") \
            else self._reached(phase)[:4]
        read = self._from_disk()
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
            "pass": None if within is None else {"index": int(within[0]), "of": total},
            "rate": rate,
            "eta_seconds": left,
            "elapsed_seconds": self._elapsed(phase),
            "detail": detail,
            "peak_memory_bytes": self.peak,
            **({} if read is None else {"bytes_read": read}),
        }

    def _detail(self, phase: str, made: int) -> str:
        one, many = _MADE.get(phase, ("", ""))
        return _native.counted(made, one, many) if one else ""

    def __call__(self, kind: str, phase: str, value: Any, t: float, peak: int) -> None:
        self.t, self.peak = t, peak
        if kind == "input":
            # A read that continues one that stopped does not print its plan block again.
            self.continuing = bool(value)
            if self.printing:
                say(f"{phase}\n")
        elif kind == "plan":
            self.plan = json.loads(phase)
            self.phases = [p["name"] for p in self.plan["phases"]] or self.phases
            self._send({**self._head("plan"), "plan": self.plan})
            self.long = _native.long(phase)
            if self.printing and self.long:
                if not self.continuing:
                    text = _native.plan_text(phase, True)
                    # A read printed its headline and summary, and the empty line after them.
                    say(text.lstrip("\n") + "\n")
        elif kind == "needs":
            # Of a compressed input whose plain copy is there: in the place of the guess.
            if self.printing and self.long and not self.continuing:
                self.clear()
                say(_native.needs_text(phase))
        elif kind == "warning":
            # Attributed to the user's line, past the operation's method, `_operation`, `_call`
            # and its function that starts the engine; or past `read`, which starts it itself.
            self.warning(phase, value, stacklevel=4 if self.operation == "ingest" else 7)
        elif kind == "begin":
            if phase in self.started:
                # Its total is known now; what is done of it stays.
                self.totals[phase] = value
                return
            if self.current is not None:
                self._finish(self.current, self.done.get(self.current, 0))
            self.current = phase
            self.started[phase] = self.ended if self.ended is not None else t
            self.totals[phase], self.done[phase] = value, 0
            self._running(phase)
        elif kind in ("advance", "read"):
            if kind == "read":
                self.done[phase], self.items[phase] = value
            else:
                self.done[phase] = self.done.get(phase, 0) + (value or 0)
            if t - self.sent.get(phase, (0.0, 0.0))[0] >= RUNNING_EVERY:
                self._running(phase)
        elif kind == "kept":
            self.finished.append(phase)
            self._send(self._event(phase, "kept", 0, None))
            self._line(phase, "", None)
        else:
            # A calculation makes the passes it made; a phase of a read says what it made.
            self._finish(phase, self.done[phase] if phase in self.items else value or 0)

    def _running(self, phase: str) -> None:
        self.sent[phase] = self.t, self.done[phase]
        self._send(self._event(phase, "running", self.done[phase], None))
        # On a terminal, its line is drawn over the one before it (G-10).
        if self.printing and self.long and _terminal():
            say(self._reached(phase)[4])
            self.drawn = True

    def _finish(self, phase: str, made: float) -> None:
        # The last count of a calculation is a `running` event (G-17).
        if phase in self.items and self.done[phase] != self.sent[phase][1]:
            self._running(phase)
        self.current = None
        self.ended = self.t
        self.finished.append(phase)
        # A phase that counts bytes read all of them, whatever it made.
        done = made if _UNITS.get(phase) != "bytes" else self.totals[phase] or self.done[phase]
        self._send(self._event(phase, "done", done, self._detail(phase, made)))
        self._line(phase, self._detail(phase, made), self._elapsed(phase))

    def result(self, output: dict[str, Any], counts: dict[str, int], took: float, peak: int,
               dropped: dict[str, int] | None = None, scratch: int = 0,
               estimate: tuple[int, int] | None = None) -> None:
        """The `result` event: what was made, and the actual figures next to the plan's
        estimates. The estimate of the peak and its actual count the same memory:
        `estimate` is what the plan counted for the operation's own budget and the most
        that budget held; the plan's peak also counts what the ledger held before and the
        memory outside the ledger, which `peak` does not measure."""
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
        """The `error` event, with its error document, after the final state of a phase
        that was running."""
        self.failed = True
        self.clear()
        if self.current is not None:
            self._send(self._event(self.current, "stopped", self.done.get(self.current, 0), None), quiet=True)
            self.current = None
        self._send({**self._head("error"), "error": document}, quiet=True)

    def warning(self, document: str, text: str, stacklevel: int) -> None:
        """A `warning` event with the keys of `document`, and the warning of Python that says
        `text`."""
        keys = json.loads(document)
        if keys["code"] == "read-again":
            self.disk = _native.disk_read()
        self._send({**self._head("warning"), **keys})
        # What it writes takes the place of the running line.
        self.clear()
        warnings.warn(text, RuntimeWarning, stacklevel=stacklevel)

    def left(self, kept: list[str], scratch: str | None, scratch_bytes: int, partial: str | None) -> None:
        """What a stopped job keeps for the same call: its finished phases, its scratch
        directory and its bytes, and the partial graph; told before `stopped`."""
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
        """The stop event before what stopped the call propagates; with `progress=True`,
        the stop block, whose `written` line is `written`."""
        if self.failed:
            return
        during = self._during()
        last = self._event(during, "stopped", self.done.get(during, 0), None)
        if self.current is not None:
            self._send(last, quiet=True)
        discard = ([self.scratch["path"]] if self.scratch else []) + ([self.partial] if self.partial else [])
        stopped = {
            "reason": reason,
            "during": during,
            "fraction": last["fraction"],
            "kept": self.kept,
            # Once the result is kept no phase is dropped, whichever the stop found running.
            "dropped": [] if self.operation in self.kept else [during],
            "scratch": self.scratch,
            "partial": self.partial,
            "written": [],
            "resume": {"python": call, "command": ""},
            "discard": discard,
        }
        self._send({**self._head("stopped"), "stopped": stopped}, quiet=True)
        if self.printing:
            # The line of the running phase stays, as it was (§ 4.3).
            if self.drawn:
                say("\n")
                self.drawn = False
            say(_native.stop_text(json.dumps(stopped), written))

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

    def clear(self) -> None:
        """Clears the line of the running phase, for what is printed in its place."""
        if self.drawn:
            say(_native.redrawn())
            self.drawn = False

    def _line(self, phase: str, detail: str, seconds: float | None) -> None:
        """The line of a phase that ended in `seconds`, or was kept when `None`."""
        self.clear()
        if self.printing and self.long and self.phase_lines:
            say(_native.phase_line(phase, detail, seconds))


def _shown(path: str) -> str:
    """`path` relative to the working directory when it is inside it, else absolute."""
    cwd = os.path.realpath(os.getcwd())
    try:
        inside = os.path.commonpath([cwd, path]) == cwd
    except ValueError:  # another drive
        inside = False
    return os.path.relpath(path, cwd) if inside else path
