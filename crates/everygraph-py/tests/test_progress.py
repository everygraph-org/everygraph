# SPDX-License-Identifier: Apache-2.0 OR MIT
"""How far a calculation is, when a line says it, and how it stops
(`docs/ux-contract.md` § 4, § 5.2)."""

from __future__ import annotations

import _thread
import io
import itertools
import json
import sys
import threading
import time

import networkx as nx
import pyarrow as pa
import pytest
from conftest import write_edges
from test_operations import listing, required

import everygraph as eg
from everygraph import _native
from everygraph._progress import Progress


@pytest.fixture(params=[False, True], ids=["undirected", "directed"])
def road(request, tmp_path):
    """A grid, like a road network: low degrees and a long diameter; directed, its streets
    are one way in turns."""
    side = 40
    edges = []
    for (r, c), (s, d) in nx.grid_2d_graph(side, side).edges():
        a, b = r * side + c, s * side + d
        edges.append((a, b) if (r if r == s else c) % 2 == 0 else (b, a))
    path = write_edges(tmp_path / "road.csv", edges, header="from,to" if request.param else "a,b")
    return eg.read(path, out=tmp_path / "road.eg", progress=False)


def calls(g):
    """Every operation of the registry on `g`, with the values it must be given, and strong
    components where it takes them."""
    for op in listing():
        yield op["name"], required(g, op)
    if g.directed:
        yield "components", {"strong": True}


def same(a, b):
    a, b = pa.table(a), pa.table(b)
    return a.column_names == b.column_names and a.equals(b)


def test_ctrl_c_stops_every_calculation_and_the_graph_answers_after(road, validate, capsys):
    for name, given in calls(road):
        call = getattr(road, name)
        events = []

        def interrupt(event, events=events):
            events.append(event)
            if event.get("state") == "running":
                _thread.interrupt_main()

        with pytest.raises(KeyboardInterrupt):
            call(**given, progress=interrupt)
        for event in events:
            validate(event, "urn:everygraph:schema:event:1")
        states = [e.get("state") for e in events]
        assert states == [None, "running", "stopped", None], (name, states)
        assert events[-1]["event"] == "stopped", name
        during = events[1]["name"]
        # The file has the result when the calculation ended before it saw the stop.
        stopped = events[-1]["stopped"]
        assert (stopped["reason"], stopped["during"]) == ("interrupt", during), name
        cached = call(**given, progress=False).meta["cached"]
        assert stopped["kept"] == ([name] if cached else []), name
        assert stopped["dropped"] == ([] if cached else [during]), name
    assert capsys.readouterr().err == ""


def test_a_calculation_with_no_end_in_sight_stops_and_says_what_it_kept(road, capsys):
    """The iterations asked for would take days: the call returns because it stops."""
    before = road.pagerank(tol=0, max_iter=20, progress=False)
    events = []

    def interrupt(event):
        events.append(event)
        if event.get("state") == "running" and event["done"] > 100:
            _thread.interrupt_main()

    with pytest.raises(KeyboardInterrupt):
        road.pagerank(tol=0, max_iter=2**32 - 1, progress=interrupt)
    stopped = events[-1]["stopped"]
    assert (stopped["during"], stopped["kept"], stopped["dropped"]) == ("pagerank", [], ["pagerank"])
    assert 0 < stopped["fraction"] < 1
    again = road.pagerank(tol=0, max_iter=20, progress=False)
    assert same(before, again)

    p = Progress("pagerank", ["pagerank"], "0" * 16, True, lines=False)
    p("begin", "pagerank", 3, 0.0, 0)
    p("read", "pagerank", (1.46, 146), 1.0, 0)
    p.stopped("interrupt", "", "nothing: road.eg is unchanged")
    assert capsys.readouterr().err.splitlines() == [
        "Stopped at your request, during pagerank.",
        "",
        "  kept      nothing",
        "  dropped   pagerank at 48% — that phase starts again from its beginning",
        "  written   nothing: road.eg is unchanged",
        "",
        "  continue:  run the same call again",
    ]


def test_a_stop_once_the_result_is_kept_says_so(tmp_path, monkeypatch, capsys):
    path = write_edges(tmp_path / "e.csv", nx.barbell_graph(5, 2).edges())
    g = eg.read(path, out=tmp_path / "e.eg", progress=False)
    told = Progress.__call__

    def interrupt(self, kind, *event):
        # The end of the calculation is told once the file has its result.
        if kind == "end":
            _thread.interrupt_main()
        told(self, kind, *event)

    monkeypatch.setattr(Progress, "__call__", interrupt)
    with pytest.raises(KeyboardInterrupt):
        g.pagerank()
    lines = capsys.readouterr().err.splitlines()
    assert lines[-7:-2] == [
        "Stopped at your request, during pagerank.",
        "",
        "  kept      pagerank",
        "  dropped   nothing",
        "  written   pagerank kept in e.eg",
    ]
    monkeypatch.undo()
    assert g.pagerank(progress=False).meta["cached"]


def test_a_kept_result_leaves_no_phase_dropped(capsys):
    """The signal came in the first of two phases, and the calculation ended before it was
    seen."""
    p = Progress("triangles", ["orienting", "triangles"], "0" * 16, True, lines=False)
    p("begin", "orienting", 2, 0.0, 0)
    p.left(["triangles"], None, 0, None)
    p.stopped("interrupt", "", "triangles kept in e.eg")
    lines = capsys.readouterr().err.splitlines()
    assert lines[2:5] == [
        "  kept      triangles",
        "  dropped   nothing",
        "  written   triangles kept in e.eg",
    ]


def test_a_stop_before_the_plan_sends_its_event_alone(tmp_path):
    """G-16. The call waits for the graph, which another call holds."""
    path = write_edges(tmp_path / "e.csv", nx.barbell_graph(5, 2).edges())
    g = eg.read(path, progress=False)
    main, holds, over, events = threading.get_ident(), threading.Event(), threading.Event(), []

    def hold(event):
        if event.get("state") != "running":
            return
        if over.is_set():
            raise RuntimeError
        # The other call is in the engine, or about to call it.
        if holds.is_set() and sys._current_frames()[main].f_code.co_name == "<lambda>":
            _thread.interrupt_main()
        holds.set()

    def endless():
        with pytest.raises(RuntimeError):
            g.pagerank(tol=0, max_iter=2**32 - 1, progress=hold)

    thread = threading.Thread(target=endless)
    thread.start()
    assert holds.wait(60)
    try:
        with pytest.raises(KeyboardInterrupt):
            g.components(progress=events.append)
    finally:
        over.set()
        thread.join()
    assert [e["event"] for e in events] == ["stopped"]
    assert g.pagerank(progress=False).num_rows == g.num_nodes


def test_a_phase_of_several_passes_has_no_time_left(validate):
    events = []
    p = Progress("triangles", ["orienting", "transposing", "triangles"], "0" * 16, events.append)
    for i, (phase, passes) in enumerate([("orienting", 1), ("transposing", 2), ("triangles", None)]):
        p("begin", phase, passes, 100.0 * i, 0)
        p("read", phase, (0.5, 50), 100.0 * i + 20, 0)
    left = {e["name"]: e["eta_seconds"] for e in events if e["state"] == "running" and e["done"]}
    assert left == {"orienting": 20, "transposing": None, "triangles": None}
    for event in events:
        validate(event, "urn:everygraph:schema:event:1")


@pytest.mark.parametrize("system", ["linux", "another"])
def test_a_run_that_reads_its_file_again_says_how_much(tmp_path, monkeypatch, validate, capsys, system):
    """P-23, G-24: from its warning on, each phase event has the bytes that the process read
    from the disk since, and the line says them. The stream of a run whose file fits has
    neither, and neither has one where the system does not say the bytes."""
    path = write_edges(tmp_path / "e.csv", nx.barbell_graph(5, 2).edges())
    g = eg.read(path, out=tmp_path / "g.eg", progress=False)
    stream = []
    g.kcore(progress=stream.append)
    assert [e for e in stream if e["event"] == "warning" or "bytes_read" in e] == []

    plan = stream[0]["plan"]
    plan["regime"]["working_bytes"] = 644_000_000
    read = iter(range(10**9, 10**12, 2 * 10**9))
    monkeypatch.setattr(_native, "disk_read", lambda: next(read) if system == "linux" else None)
    monkeypatch.setattr(_native, "long", lambda _: True)
    monkeypatch.setattr("everygraph._progress._terminal", lambda: True)
    warning = {"code": "read-again", "message": "g.eg does not fit in memory beside this run: it is read many times.",
               "why": "The run holds 943 MB, the edges take 644 MB, and 130 MB are free for them.",
               "ways_forward": [], "continuing": "The run goes on. Ctrl-C stops it safely."}
    events, lines = [], []
    p = Progress("kcore", ["kcore"], "0" * 16, events.append)
    p.printing = True
    monkeypatch.setattr("everygraph._progress.say", lines.append)
    p("plan", json.dumps(plan), None, 0.0, 0)
    with pytest.warns(RuntimeWarning, match="it is read many times"):
        p("warning", json.dumps(warning), "g.eg …: it is read many times.", 0.0, 0)
    p("begin", "kcore", None, 0.0, 0)
    for t in range(1, 4):
        p("read", "kcore", (float(t), 1000 * t), 10.0 * t, 0)
    p("done", "kcore", None, 40.0, 0)
    for event in events:
        validate(event, "urn:everygraph:schema:event:1")
    phases = [e for e in events if e["event"] == "phase"]
    running = [line for line in lines if "pass 3" in line]
    if system == "linux":
        read = [e["bytes_read"] for e in phases]
        assert read[0] > 0 and read == sorted(set(read))
        assert " read, " in running[-1] and running[-1].count(" times the edges") == 1
    else:
        assert all("bytes_read" not in e for e in phases) and not any("the edges" in line for line in lines)


class Writer:
    """The least that Python takes as standard error."""

    def __init__(self):
        self.text = ""

    def write(self, text):
        self.text += text


class Redirector(Writer):
    """What a log takes standard error with: no `isatty`."""

    def flush(self):
        pass


def closed():
    stream = io.StringIO()
    stream.close()
    return stream


@pytest.mark.parametrize(
    "stream", [lambda: None, Writer, Redirector, closed], ids=["none", "writer", "redirector", "closed"]
)
def test_a_program_without_a_terminal_gets_its_results(tmp_path, monkeypatch, capsys, stream):
    """A service, `pythonw` or a log redirector; a long operation, which draws its line and
    prints its plan where it can."""
    path = write_edges(tmp_path / "e.csv", nx.barbell_graph(5, 2).edges())
    monkeypatch.setattr(_native, "long", lambda _: True)
    monkeypatch.setattr(sys, "stderr", stream())
    for i, progress in enumerate([False, True, lambda _: None]):
        g = eg.read(path, out=tmp_path / f"{i}.eg", progress=progress)
        assert g.pagerank(progress=progress).num_rows == g.num_nodes
        with pytest.raises(eg.EverygraphError):
            g.pagerank(memory=1, progress=progress)
        if isinstance(sys.stderr, Writer):
            assert ("  machine   " in sys.stderr.text) == (i > 0)
    assert capsys.readouterr().out == ""


def test_every_phase_counts_to_its_end(road, validate):
    """The events of a phase, for every operation of the registry: `running` when it
    begins, then with what it has done, in its unit, up to its last count, then `done`
    (G-17, G-21)."""
    counted = set()
    for name, given in calls(road):
        events = []
        getattr(road, name)(**given, progress=events.append)
        for event in events:
            validate(event, "urn:everygraph:schema:event:1")
        planned = [p["name"] for p in events[0]["plan"]["phases"]]
        phases = [e for e in events if e["event"] == "phase"]
        groups = [(phase, list(group)) for phase, group in itertools.groupby(phases, key=lambda e: e["name"])]
        assert [phase for phase, _ in groups] == planned
        for phase, group in groups:
            assert [e["state"] for e in group] == ["running"] * (len(group) - 1) + ["done"], (name, phase)
            assert {e["unit"] for e in group} == {"passes"}
            done = [e["done"] for e in group]
            assert done == sorted(done) and done[0] == 0, (name, phase, done)
            assert done[-2] == done[-1], (name, phase, done)
            for event in group[:-1]:
                assert event["fraction"] is None or event["fraction"] < 1, (name, phase)
                assert event["pass"]["of"] == event["total"], (name, phase)
            if done[-1] > 0:
                counted.add(name)
                assert group[-2]["rate"] > 0, (name, phase)
            if group[0]["total"] is not None:
                assert done[-1] == group[0]["total"], (name, phase, done)
    assert counted == {op["name"] for op in listing()}


class Terminal(io.StringIO):
    def isatty(self):
        return True


@pytest.mark.parametrize("terminal", [None, "dumb", "xterm"])
def test_a_long_operation_shows_its_plan_and_its_progress_and_a_short_one_neither(tmp_path, monkeypatch, terminal):
    """P-3: one byte of counted work apart, just under and at `B_PLAN`. A line is drawn over
    another only on a terminal that is not `TERM=dumb` (S-10)."""
    monkeypatch.setenv("TERM", terminal or "xterm")
    path = write_edges(tmp_path / "e.csv", nx.barbell_graph(5, 2).edges())
    g = eg.read(path, out=tmp_path / "e.eg", progress=False)
    plan = g.explain("pagerank").to_dict()
    shown = {}
    for work in (999_999_999, 1_000_000_000):
        plan["phases"][0]["bytes_read"]["value"] = work
        monkeypatch.setattr(sys, "stderr", Terminal() if terminal else io.StringIO())
        p = Progress("pagerank", ["pagerank"], "0" * 16, True)
        p("plan", json.dumps(plan), None, 0.0, 0)
        p("begin", "pagerank", None, 0.0, 0)
        # Drawn at most four times a second (G-10).
        for i in range(1, 41):
            p("read", "pagerank", (i / 4, i * 1_400_000), i / 10, 0)
        p("end", "pagerank", 0, 9.0, 0)
        shown[work] = sys.stderr.getvalue()
    assert "\n  plan  " not in shown[999_999_999] and "pagerank     " not in shown[999_999_999]
    long = shown[1_000_000_000]
    assert "\n  machine   " in long and "\n  needs     " in long
    assert long.endswith(f"  {'pagerank':<13}{'█' * 16}{'9 s':>47}\n"), long
    drawn = long.split("\r")[1:]
    if terminal != "xterm":
        assert drawn == []
        return
    # The beginning, 4 s of at most four a second, the last count, and what clears it.
    assert 10 <= len(drawn) <= 4 * 4 + 3, len(drawn)
    assert all(line.startswith("\x1b[K") for line in drawn)
    assert "pagerank     ░░░░░░░░░░░░░░░░  pass 8 · 14 M/s" in long
    assert max(len(line) for line in drawn[:-1]) <= 78 + len("\x1b[K\x1b[?7l\x1b[?7h")


def test_another_thread_goes_on_while_a_call_is_admitted(tmp_path):
    """The plan and the admission of a call can wait for a disk: the interpreter is
    released. Between the start of the native call and its first event, the plan that was
    admitted, no Python code of its thread runs: a thread that sees it there runs while the
    call is planned and admitted."""
    path = write_edges(tmp_path / "e.csv", nx.barbell_graph(5, 2).edges())
    g = eg.read(path, progress=False)
    main, events, seen, end = threading.get_ident(), [], [], threading.Event()

    def native(run, *args):
        line = sys._getframe().f_lineno + 1
        run(*args)
        return line

    def look():
        while not end.is_set():
            frame = sys._current_frames()[main]
            if frame.f_code is native.__code__ and frame.f_locals.get("line") == frame.f_lineno and not events:
                seen.append(True)
            time.sleep(0)

    interval = sys.getswitchinterval()
    sys.setswitchinterval(1e-6)
    thread = threading.Thread(target=look)
    thread.start()
    try:
        settings = g._settings({"memory": None, "threads": None, "dry_run": False, "keep": True, "recompute": False}, None)
        for _ in range(20_000):
            events.clear()
            native(g._native.run, "components", {"strong": False}, settings, lambda *e: events.append(e))
            if seen:
                break
    finally:
        end.set()
        thread.join()
        sys.setswitchinterval(interval)
    assert seen


def test_the_line_of_a_running_phase():
    """What it may claim (§ 4.4), in its columns (§ 4.2)."""
    clear, on, off = "\r\x1b[K", "\x1b[?7l", "\x1b[?7h"

    def line(*reached):
        text = _native.running("triangles", *reached)[-1]
        assert text.startswith(clear + on) and text.endswith(off)
        return text.removeprefix(clear + on).removesuffix(off)

    assert line("passes", 1.46, 3, 1.0, 104) == \
        "  triangles    ███████░░░░░░░░░  48% · pass 2 of 3                  1 min 44 s"
    assert _native.redrawn() == clear
