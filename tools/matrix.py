#!/usr/bin/env python3
# SPDX-License-Identifier: Apache-2.0 OR MIT
"""Runs a subset of the validation matrix (bench/matrix.toml; ADR 0030) on this machine.

    python3 -I tools/matrix.py run SUBSET [--jobs N] [--ingest] [--only GRAPH ...] [--ops OP ...] [--out FILE]
    python3 -I tools/matrix.py run SUBSET --cell "CELL"   # one cell, named as the report names it
    python3 -I tools/matrix.py laptop          # build, fetch, ingest, run `runner`, report
    python3 -I tools/matrix.py rebuild [--only GRAPH ...]   # the graph files that this version does not open

For each graph and operation of the subset it asks `everygraph-bench matrix sweep`
where the planner's thresholds are, then runs each cell in a process of its own with
`everygraph-bench matrix cell`, and writes one JSON row per process: once per cell at
the thresholds for a `thresholds` subset (the guarantees), on a grid of budgets in
rounds for a grid (the timing). The process's
peak is the operating system's: on Linux, where `systemd-run --user` works, the cgroup's
`memory.peak` and its anonymous part under `MemoryMax` = the budget (through
`everygraph-bench measure`, as the harness runs it); elsewhere the peak resident memory
of the child (`wait4`) on macOS and Linux, on macOS with its footprint
(`proc_pid_rusage`), and its peak commit charge on Windows
(`GetProcessMemoryInfo`), where the child runs in a job object whose limit on the commit
of all its processes is the budget. Each cell also writes the peak it read of itself beside its ledger's
peak (`cell.process`). At the end it prints `everygraph-bench matrix report`.

On Linux a cell that checks a memory bound on the edges it reads starts cold (`matrix cell
--cold`) on a private copy of its graph file, made under --work before the graph's cells
and deleted after them: the kernel charges the page cache's index of a file to the
control group that reads it first (ADR 0030). Those are the planner's choice at a
threshold, the mapped and the streamed regime forced, every cell at a grid's smallest
budget and every cell on the slow drive. The other cells read the graph's own file as the
page cache holds it: a refusal reads no edges, the premise of the in-memory regime forced
is data in memory, and the other thread counts and the default budget run above the
thresholds.

A cold cell of the planner's choice that ran under more than its peak plus its plan's
reserve runs a second time at the same budget under a hard limit of that sum (role
`tight`; ADR 0035, decision 6): what the system holds for the process beyond the reserve
has no room there.

The operation `build` is the build of the graph as a cell (ADR 0035): `everygraph ingest`
of the registry's file under MemoryMax = its budget, its input dropped from the page cache
and its scratch and output new, at the smallest budget that a bisection of runs finds it
accepts.

A subset of kind `default` shows what the default budget leaves to the rest of a machine
(ADR 0031): a stand-in takes all of a budget beside a process that holds memory. With
--whole-machine it takes the free memory of the machine: only on one with no other work.

A thresholds subset runs PageRank for 2 iterations, a grid subset for 20. With --jobs N
the cells of up to N graphs run at once, each graph's in order, while the memory limits
of the running cells together fit in --limit; a grid subset, timed, runs one at a time.

Standard library only, Python 3.11 or later: it runs on the free GitHub-hosted runners
and on a laptop as it is. Everything it writes goes under --work.
"""

from __future__ import annotations

import argparse
import collections
import concurrent.futures
import contextlib
import dataclasses
import hashlib
import itertools
import json
import mmap
import os
import platform
import random
import shutil
import signal
import subprocess
import sys
import threading
import time
import tomllib
import zlib
from pathlib import Path

REPO = Path(__file__).resolve().parent.parent
EXE = ".exe" if os.name == "nt" else ""
COMMANDS = {"build", "communities-fast"}  # run through the command line
REGIMES = ["in_memory", "mapped", "streamed"]
TIMEOUT_PER_GIB = 900  # the slowest cold cells measured: about 850 s a GiB
HELPER_RESERVE = 64 << 20  # the harness's: `measure` runs beside the command (bench/README.md)
UNITS = {"K": 1 << 10, "M": 1 << 20, "G": 1 << 30, "T": 1 << 40}


def size(text: str | int) -> int:
    if isinstance(text, int):
        return text
    t = text.strip().removesuffix("iB").removesuffix("B")
    return int(float(t[:-1]) * UNITS[t[-1].upper()]) if t[-1].upper() in UNITS else int(t)


def say(*parts: object) -> None:
    print(*parts, file=sys.stderr, flush=True)


# --------------------------------------------------------------------- the machine

def memory_bytes() -> int | None:
    if sys.platform.startswith("linux"):
        for line in open("/proc/meminfo"):
            if line.startswith("MemTotal:"):
                return int(line.split()[1]) * 1024
    if sys.platform == "darwin":
        return int(subprocess.run(["sysctl", "-n", "hw.memsize"], capture_output=True, text=True).stdout)
    if os.name == "nt":
        return windows_status().total
    return None


def windows_status():
    """MEMORYSTATUSEX: the physical memory in all and available, the commit charge left."""
    import ctypes

    class Status(ctypes.Structure):
        _fields_ = [("length", ctypes.c_ulong), ("load", ctypes.c_ulong)] + [
            (n, ctypes.c_ulonglong) for n in ("total", "avail", "pagefile", "availpage", "virt", "availvirt", "ext")]
    s = Status()
    s.length = ctypes.sizeof(Status)
    ctypes.windll.kernel32.GlobalMemoryStatusEx(ctypes.byref(s))
    return s


def cpu_name() -> str:
    if sys.platform.startswith("linux"):
        for line in open("/proc/cpuinfo"):
            if line.startswith(("model name", "Model")):
                return line.split(":", 1)[1].strip()
    if sys.platform == "darwin":
        return subprocess.run(["sysctl", "-n", "machdep.cpu.brand_string"], capture_output=True, text=True).stdout.strip()
    return platform.processor() or "unknown"


def machine(shape: str) -> dict:
    facts = {
        "os": platform.system().lower(),
        "release": platform.release(),
        "arch": platform.machine().lower(),
        "cpu": cpu_name(),
        "threads": os.cpu_count(),
        "memory_bytes": memory_bytes(),
        "page_bytes": os.sysconf("SC_PAGE_SIZE") if hasattr(os, "sysconf") else None,
        "runner": os.environ.get("RUNNER_NAME"),
    }
    seed = json.dumps([platform.node(), facts["cpu"], facts["memory_bytes"]]).encode()
    facts["id"] = f"{facts['os']}-{facts['arch']}-{hashlib.sha256(seed).hexdigest()[:8]}"
    facts["shape"] = shape
    return facts


def scopes_work() -> bool:
    """Whether `systemd-run --user --scope` can put a command under a memory limit."""
    if not sys.platform.startswith("linux") or shutil.which("systemd-run") is None:
        return False
    probe = subprocess.run(["systemd-run", "--user", "--scope", "--quiet", "-p", "MemoryMax=1G", "--", "true"],
                           capture_output=True)
    return probe.returncode == 0


# --------------------------------------------------------------------- one process

# The children running now, so that a stop kills them.
RUNNING: set[subprocess.Popen] = set()
RUNNING_LOCK = threading.Lock()


@contextlib.contextmanager
def started(argv: list[str], **options):
    """A child process, known to `Runner.stop` while it runs. On POSIX it leads a process
    group of its own, so that a stop kills what it started too: a cell that `measure`
    started, or the cell of a default cell's holder."""
    child = subprocess.Popen(argv, start_new_session=os.name != "nt", **options)
    with RUNNING_LOCK:
        RUNNING.add(child)
    try:
        yield child
    finally:
        with RUNNING_LOCK:
            RUNNING.discard(child)

def run_direct(argv: list[str], timeout: float, work: Path, limit: int | None = None) -> dict:
    """Runs `argv` as a child and measures its peak as the operating system counts it.
    On Windows, with `limit`, the child runs in a job object that limits the commit
    charge of all its processes to `limit`, as `MemoryMax` limits a scope on Linux."""
    began = time.monotonic()
    with open(work / "out", "w+b") as out, open(work / "err", "w+b") as err:
        windows_limited = os.name == "nt" and limit is not None
        # CREATE_SUSPENDED: the child runs no instruction before it is in its job.
        with started(argv, stdout=out, stderr=err, creationflags=0x4 if windows_limited else 0) as child:
            if os.name == "nt":
                job = None
                if windows_limited:
                    # Windows rounds a job's limit down to a page; rounding up keeps it at
                    # the budget, which the planner refuses to exceed (P-16), as on Linux.
                    limit = -(-limit // mmap.PAGESIZE) * mmap.PAGESIZE
                    try:
                        job = windows_job(child, limit)
                    except BaseException:
                        child.kill()
                        child.wait()
                        raise
                child.wait(timeout=timeout)
                record = {"peak_kind": "peak commit", "peak_bytes": windows_counters(int(child._handle)).peak_pagefile,
                          "exit_code": child.returncode}
                if job is not None:
                    record.update(limit_bytes=limit, limit_kind="job object")
                    job.close()
            else:
                footprint = mac_footprint(child.pid) if sys.platform == "darwin" else None
                # wait4 reaps the child and returns its own resource usage, not its siblings'.
                _, status, usage = os.wait4(child.pid, 0)
                child.returncode = os.waitstatus_to_exitcode(status)
                scale = 1 if sys.platform == "darwin" else 1024  # ru_maxrss: bytes on macOS, KiB on Linux
                record = {"peak_kind": "peak resident", "peak_bytes": usage.ru_maxrss * scale}
                if footprint is not None:
                    record.update(footprint)
                if child.returncode < 0:
                    record["signal"] = -child.returncode
                    record["oom"] = child.returncode == -9
                else:
                    record["exit_code"] = child.returncode
        record["wall_seconds"] = time.monotonic() - began
        out.seek(0)
        err.seek(0)
        return finish(record, out.read(), err.read())


def mac_footprint(pid: int) -> dict:
    """The lifetime peak of a macOS child's footprint (`phys_footprint`,
    `ri_lifetime_max_phys_footprint` of `RUSAGE_INFO_V4` in `sys/resource.h`), read with
    `proc_pid_rusage` from outside it. The footprint is what Apple counts as the process's
    memory: anonymous pages, compressed or not, and no file-backed pages. This waits for
    the child to end without reaping it: until wait4 the ended child is a zombie whose
    counts can be read. Null where the wait or the read fails."""
    import ctypes
    import errno
    import select

    queue = select.kqueue()
    try:
        queue.control([select.kevent(pid, select.KQ_FILTER_PROC, select.KQ_EV_ADD, select.KQ_NOTE_EXIT)], 1, None)
    except OSError as e:
        if e.errno != errno.ESRCH:  # ESRCH: it ended before the watch began
            return {"footprint_peak_bytes": None}
    finally:
        queue.close()
    libc = ctypes.CDLL("/usr/lib/libSystem.B.dylib")
    words = (ctypes.c_uint64 * 64)()  # `rusage_info_v4` is 16 + 35 x 8 bytes
    if libc.proc_pid_rusage(pid, 4, ctypes.byref(words)) != 0:
        return {"footprint_peak_bytes": None}
    return {"footprint_peak_bytes": words[2 + 28] or None}  # u64 28 after the 16-byte uuid


class WindowsJob:
    """A job object, closed once its process has ended."""

    def __init__(self, handle: int):
        self.handle = handle

    def close(self) -> None:
        import ctypes
        ctypes.windll.kernel32.CloseHandle(self.handle)


def windows_job(child: subprocess.Popen, limit: int) -> WindowsJob:
    """Puts `child` in a new job object whose limit on the commit charge of all its
    processes together is `limit` (`JOB_OBJECT_LIMIT_JOB_MEMORY`): an allocation beyond
    it fails, as the kernel refuses a page beyond `MemoryMax` of a scope. The processes
    the child starts join the job, so in a default cell the holder's memory counts
    against the cell's, as both count in one scope on Linux. The child was created
    suspended (`CREATE_SUSPENDED`); its one thread resumes once it is in the job, so it
    runs no instruction outside it."""
    import ctypes
    from ctypes import wintypes

    class Basic(ctypes.Structure):  # JOBOBJECT_BASIC_LIMIT_INFORMATION
        _fields_ = [("per_process_user_time", ctypes.c_int64), ("per_job_user_time", ctypes.c_int64),
                    ("flags", wintypes.DWORD), ("min_working_set", ctypes.c_size_t),
                    ("max_working_set", ctypes.c_size_t), ("active_processes", wintypes.DWORD),
                    ("affinity", ctypes.c_size_t), ("priority_class", wintypes.DWORD),
                    ("scheduling_class", wintypes.DWORD)]

    class Extended(ctypes.Structure):  # JOBOBJECT_EXTENDED_LIMIT_INFORMATION
        _fields_ = [("basic", Basic), ("io", ctypes.c_uint64 * 6), ("process_memory_limit", ctypes.c_size_t),
                    ("job_memory_limit", ctypes.c_size_t), ("peak_process_memory", ctypes.c_size_t),
                    ("peak_job_memory", ctypes.c_size_t)]

    job_object_limit_job_memory, job_object_extended_limit_information = 0x200, 9
    kernel32 = ctypes.WinDLL("kernel32", use_last_error=True)
    kernel32.CreateJobObjectW.restype = wintypes.HANDLE
    kernel32.CreateJobObjectW.argtypes = [ctypes.c_void_p, wintypes.LPCWSTR]
    kernel32.SetInformationJobObject.argtypes = [wintypes.HANDLE, ctypes.c_int, ctypes.c_void_p, wintypes.DWORD]
    kernel32.AssignProcessToJobObject.argtypes = [wintypes.HANDLE, wintypes.HANDLE]
    kernel32.CloseHandle.argtypes = [wintypes.HANDLE]
    job = kernel32.CreateJobObjectW(None, None)
    if not job:
        raise ctypes.WinError(ctypes.get_last_error())
    info = Extended()
    info.basic.flags = job_object_limit_job_memory
    info.job_memory_limit = limit
    if not kernel32.SetInformationJobObject(job, job_object_extended_limit_information, ctypes.byref(info),
                                            ctypes.sizeof(info)):
        raise ctypes.WinError(ctypes.get_last_error())
    if not kernel32.AssignProcessToJobObject(job, int(child._handle)):
        error = ctypes.WinError(ctypes.get_last_error())
        kernel32.CloseHandle(job)
        raise error
    try:
        windows_resume(kernel32, child.pid)
    except BaseException:
        kernel32.CloseHandle(job)
        raise
    return WindowsJob(job)


def windows_resume(kernel32, pid: int) -> None:
    """Resumes the threads of the suspended process `pid`. Popen keeps no handle to its
    main thread, so this finds the threads in a snapshot of the system's
    (`CreateToolhelp32Snapshot`); a process just created suspended has one."""
    import ctypes
    from ctypes import wintypes

    class Entry(ctypes.Structure):  # THREADENTRY32
        _fields_ = [("size", wintypes.DWORD), ("usage", wintypes.DWORD), ("thread_id", wintypes.DWORD),
                    ("owner_process_id", wintypes.DWORD), ("base_priority", wintypes.LONG),
                    ("delta_priority", wintypes.LONG), ("flags", wintypes.DWORD)]

    th32cs_snapthread, thread_suspend_resume = 0x4, 0x2
    invalid = wintypes.HANDLE(-1).value
    kernel32.CreateToolhelp32Snapshot.restype = wintypes.HANDLE
    kernel32.CreateToolhelp32Snapshot.argtypes = [wintypes.DWORD, wintypes.DWORD]
    kernel32.Thread32First.argtypes = [wintypes.HANDLE, ctypes.POINTER(Entry)]
    kernel32.Thread32Next.argtypes = [wintypes.HANDLE, ctypes.POINTER(Entry)]
    kernel32.OpenThread.restype = wintypes.HANDLE
    kernel32.OpenThread.argtypes = [wintypes.DWORD, wintypes.BOOL, wintypes.DWORD]
    kernel32.ResumeThread.restype = wintypes.DWORD
    kernel32.ResumeThread.argtypes = [wintypes.HANDLE]
    snapshot = kernel32.CreateToolhelp32Snapshot(th32cs_snapthread, 0)
    if snapshot == invalid:
        raise ctypes.WinError(ctypes.get_last_error())
    resumed = 0
    try:
        entry = Entry()
        entry.size = ctypes.sizeof(Entry)
        more = kernel32.Thread32First(snapshot, ctypes.byref(entry))
        while more:
            if entry.owner_process_id == pid:
                thread = kernel32.OpenThread(thread_suspend_resume, False, entry.thread_id)
                if not thread:
                    raise ctypes.WinError(ctypes.get_last_error())
                try:
                    if kernel32.ResumeThread(thread) == 0xFFFFFFFF:
                        raise ctypes.WinError(ctypes.get_last_error())
                finally:
                    kernel32.CloseHandle(thread)
                resumed += 1
            more = kernel32.Thread32Next(snapshot, ctypes.byref(entry))
    finally:
        kernel32.CloseHandle(snapshot)
    if resumed == 0:
        raise RuntimeError(f"no thread of process {pid} to resume")


def windows_counters(handle: int):
    """PROCESS_MEMORY_COUNTERS of a process, which keeps them while a handle to it is open."""
    import ctypes
    from ctypes import wintypes

    class Counters(ctypes.Structure):
        _fields_ = [("cb", wintypes.DWORD), ("faults", wintypes.DWORD)] + [
            (n, ctypes.c_size_t) for n in ("peak_ws", "ws", "peak_paged", "paged", "peak_nonpaged", "nonpaged",
                                           "pagefile", "peak_pagefile")]
    c = Counters()
    c.cb = ctypes.sizeof(Counters)
    if not ctypes.windll.psapi.GetProcessMemoryInfo(wintypes.HANDLE(handle), ctypes.byref(c), c.cb):
        raise ctypes.WinError()
    return c


def run_scoped(argv: list[str], limit: int, timeout: float, work: Path, cpu_quota: str | None, swap: bool) -> dict:
    """Runs `argv` under `MemoryMax` = `limit` through `everygraph-bench measure`.
    The measured command's cgroup has the limit; `measure` itself runs beside it. The
    command has no swap; with `swap` the scope lets it take some (`hold --swap`)."""
    report = work / "measure.json"
    report.unlink(missing_ok=True)
    # The kernel rounds memory.max down to a page; rounding up keeps the limit at the
    # budget, which the planner refuses to exceed (P-16).
    page = os.sysconf("SC_PAGE_SIZE")
    limit = -(-limit // page) * page
    # In the slice that holds every run of the host under one cap (tools/bound.sh).
    wrapper = ["systemd-run", "--user", "--scope", "--quiet", "--collect", "--slice=everygraph.slice",
               "-p", f"MemoryMax={limit + HELPER_RESERVE}", "-p", f"MemorySwapMax={'infinity' if swap else 0}",
               "-p", "OOMPolicy=continue", "-p", "Delegate=yes"]
    if weight := os.environ.get("EVERYGRAPH_CPU_WEIGHT"):  # of the job that runs this (tools/bound.sh)
        wrapper += ["-p", f"CPUWeight={weight}"]
    if cpu_quota:
        wrapper += ["-p", f"CPUQuota={cpu_quota}"]
    wrapper += ["--", str(BENCH), "measure", "--memory-max-bytes", str(limit), "--report", str(report),
                "--timeout-ms", str(int(timeout * 1000)), "--"]
    with started(wrapper + argv, stdout=subprocess.PIPE, stderr=subprocess.PIPE) as child:
        stdout, stderr = child.communicate()
    try:
        m = json.loads(report.read_text())
    except (OSError, ValueError):
        # The OOM killer can end `measure` too when the limit is below what a process
        # needs to start.
        killed = child.returncode in (-9, 128 + 9)
        return finish({"exit_code": child.returncode, "oom": killed, "error": "no measurement"}, stdout, stderr)
    events = m.get("memory_events", {})
    record = {
        "peak_kind": "cgroup memory.peak",
        "peak_bytes": m["memory_peak_bytes"],
        "anon_peak_bytes": m["anon_peak_bytes"],
        "file_peak_bytes": m["file_peak_bytes"],
        "kernel_peak_bytes": m["kernel_peak_bytes"],
        "pagetables_peak_bytes": m["pagetables_peak_bytes"],
        "slab_reclaimable_peak_bytes": m["slab_reclaimable_peak_bytes"],
        "limit_bytes": m["memory_max_bytes"],
        "oom_kills": events.get("oom_kill", 0),
        "max_events": events.get("max", 0),
        "exit_code": m["exit_code"],
        "signal": m["signal"],
        "timed_out": m["timed_out"],
        "wall_seconds": m["wall_seconds"],
    }
    return finish(record, stdout, stderr)


def finish(record: dict, out: bytes, err: bytes) -> dict:
    lines = [line for line in out.decode(errors="replace").splitlines() if line.startswith("{")]
    record["output"] = json.loads(lines[-1]) if lines else None
    if record.get("exit_code") not in (0, None) or record["output"] is None:
        record["error"] = err.decode(errors="replace").strip()[-2000:]
    return record


# --------------------------------------------------------------------- what is free, and who takes it

def figures() -> dict:
    """What the system says of its memory now, in bytes: what is `available`, to the machine
    and in the limit of this process's control group, as the product's probe reads it
    (`everygraph_io::SystemMemoryProbe`), and since the machine
    started what went out to the swap (`swapped_out`) and came back (`swapped_in`). On
    macOS also what the compressor took and gave back, and the kernel's level of pressure
    (1 is normal); on Windows the commit charge left."""
    if sys.platform == "darwin":
        # Not `host_statistics64`: the kernel serves it from a copy of up to a second ago
        # to a program that is not the system's own. `vm_stat` is.
        # `close_fds=False`: Python then spawns it, and forks no copy of a large process.
        text = subprocess.run(["/usr/bin/vm_stat"], capture_output=True, text=True, check=True, close_fds=False).stdout
        page = int("".join(c for c in text.splitlines()[0] if c.isdigit()))
        counts = {k.strip(' "'): int(v.strip(" .")) * page for k, _, v in
                  (line.partition(":") for line in text.splitlines()[1:])}
        return {"available": counts["Pages free"] + counts["File-backed pages"] + counts["Pages purgeable"],
                "swapped_out": counts["Swapouts"], "swapped_in": counts["Swapins"],
                "compressed": counts["Compressions"], "decompressed": counts["Decompressions"],
                "pressure": mac_sysctl("kern.memorystatus_vm_pressure_level")}
    if os.name == "nt":
        import ctypes

        status = windows_status()
        # SYSTEM_PERFORMANCE_INFORMATION: four 64-bit counts, then 32-bit ones.
        words = (ctypes.c_uint32 * 256)()
        code = ctypes.windll.ntdll.NtQuerySystemInformation(2, ctypes.byref(words), ctypes.sizeof(words), None)
        page = mmap.PAGESIZE
        # PageReadCount and DirtyPagesWriteCount: what was read of any file, what was
        # written to the paging file.
        moved = {"read_in": words[8 + 12] * page, "swapped_out": words[8 + 16] * page} if code == 0 else {}
        return {"available": min(status.avail, status.availpage), "commit_left": status.availpage, **moved}
    with open("/proc/meminfo") as f:
        kib = {line.split(":")[0]: int(line.split()[1]) for line in f}
    with open("/proc/vmstat") as f:
        counts = {k: int(v) for k, v in (line.split() for line in f)}
    page, available = os.sysconf("SC_PAGE_SIZE"), kib["MemAvailable"] * 1024
    group = own_group()
    if (group / "memory.max").exists() and (limit := (group / "memory.max").read_text().strip()) != "max":
        stat = dict(line.split() for line in (group / "memory.stat").read_text().splitlines())
        used = int((group / "memory.current").read_text()) - int(stat["active_file"]) - int(stat["inactive_file"])
        available = min(available, max(int(limit) - used, 0))
    return {"available": available, "swapped_out": counts["pswpout"] * page,
            "swapped_in": counts["pswpin"] * page}


def own_group() -> Path:
    """The control group (version 2) of this process."""
    line = next(x for x in Path("/proc/self/cgroup").read_text().splitlines() if x.startswith("0::"))
    return Path("/sys/fs/cgroup") / line[3:].lstrip("/")


def mac_sysctl(name: str) -> int:
    """A `sysctl` of macOS that is a 32-bit integer."""
    import ctypes

    value, size_ = ctypes.c_uint32(), ctypes.c_size_t(4)
    libc = ctypes.CDLL("/usr/lib/libSystem.B.dylib", use_errno=True)
    if libc.sysctlbyname(name.encode(), ctypes.byref(value), ctypes.byref(size_), None, ctypes.c_size_t(0)) != 0:
        raise OSError(ctypes.get_errno(), name)
    return value.value


def own_memory() -> dict:
    """The memory of this process, in bytes: what counts against a budget (`held`: the
    anonymous pages and the page tables on Linux, the footprint on macOS, the commit
    charge on Windows), and of it what is in physical pages (`resident`)."""
    if sys.platform == "darwin":
        import ctypes

        words = (ctypes.c_uint64 * 64)()
        if ctypes.CDLL("/usr/lib/libSystem.B.dylib").proc_pid_rusage(os.getpid(), 4, ctypes.byref(words)) != 0:
            raise OSError("proc_pid_rusage")
        return {"held": words[2 + 7], "resident": words[2 + 6]}  # after the uuid: the footprint, the resident size
    if os.name == "nt":
        c = windows_counters(-1)
        return {"held": c.pagefile, "resident": c.ws}
    with open("/proc/self/status") as f:
        kib = {k: int(v.split()[0]) for k, v in (line.split(":", 1) for line in f)
               if k in ("RssAnon", "VmSwap", "VmPTE")}
    return {"held": sum(kib.values()) * 1024, "resident": kib["RssAnon"] * 1024}


class Ballast:
    """Memory that a process holds and that no system can make smaller: every page is
    touched, and none compresses."""

    STEP = 32 << 20

    def __init__(self) -> None:
        self.noise = os.urandom(self.STEP)
        self.blocks: list[bytearray] = []

    def add(self, nbytes: int) -> None:
        while nbytes >= mmap.PAGESIZE:
            self.blocks.append(bytearray(memoryview(self.noise)[:nbytes]))
            nbytes -= len(self.blocks[-1])

    def read(self) -> None:
        """Reads every page: what the system took away comes back."""
        for block in self.blocks:
            zlib.crc32(block)


def hold(argv: list[str], work: Path, nbytes: int, leave: int | None, grow: int, after: float, swap: bool) -> None:
    """Holds `nbytes` of memory, or all but `leave` of what is available, while `argv`
    runs, and takes `grow` more after `after` seconds of it: the other process of a
    cell at the default budget. With `swap` its control group may use the swap. Prints the
    child's measurement and, as `beside`, what the run did to this process and to the
    system."""
    if swap:
        (own_group() / "memory.swap.max").write_text("max")
    ballast = Ballast()
    if leave is not None:
        nbytes = max(figures()["available"] - leave, 0)
    ballast.add(nbytes)
    if leave is not None:  # what is available does not fall by exactly what is taken
        for _ in range(4):
            ballast.add(figures()["available"] - leave)
    time.sleep(2)  # the system settles
    work.mkdir(exist_ok=True)
    start, own = figures(), own_memory()
    least, most, ended = dict(start), dict(start), threading.Event()

    def sample() -> None:
        while not ended.wait(0.05):
            for k, v in figures().items():
                least[k], most[k] = min(least[k], v), max(most[k], v)

    grown = 0

    def more() -> None:
        nonlocal grown
        if ended.wait(after):
            return
        while grown < grow and not ended.is_set():
            ballast.add(1 << 20)
            grown += 1 << 20

    threads = [threading.Thread(target=sample), threading.Thread(target=more)]
    for t in threads:
        t.start()
    try:
        record = run_direct(argv, 3600, work)
    finally:
        ended.set()
        for t in threads:
            t.join()
    end, after = figures(), own_memory()
    ballast.read()
    again = figures()
    record["beside"] = {
        "held_bytes": own["held"], "grown_bytes": grown, "start": start,
        "resident_bytes": {"start": own["resident"], "end": after["resident"]},
        "available_bytes": {"start": start["available"], "least": least["available"], "end": end["available"]},
        # While the run went, and while this process then read all that it holds.
        "moved_bytes": {k: end[k] - start[k] for k in start if k not in ("available", "commit_left", "pressure")},
        "read_back_bytes": {k: again[k] - end[k] for k in start if k not in ("available", "commit_left", "pressure")},
        "commit_left_least_bytes": least.get("commit_left"), "pressure_most": most.get("pressure"),
    }
    print(json.dumps(record), flush=True)
    shutil.rmtree(work, ignore_errors=True)


def fill(plan: list[str], left: list[int], less: int | None) -> None:
    """A run that takes all of a budget, whatever a run of today takes of it. Asks the
    product for its default budget and for what is available (`plan`, a command that
    prints a plan), then takes memory until this process holds each of these budgets, the
    smallest first: the default, all that is available, and that less each of `left`. With
    `less` it takes one budget instead: all that is available but that, to the last MiB. It
    reads what it holds for some seconds at each, as a kernel reads its arrays pass after
    pass, and prints what the system then said."""
    doc = json.loads(subprocess.run(plan, capture_output=True, text=True, check=True).stdout)
    machine_, default = doc["machine"], doc["budget"]["memory_bytes"]
    free = machine_["memory_free_bytes"]
    ballast, levels, blocks = Ballast(), [], 0
    seconds = 4
    if less is not None:
        for _ in range(4):
            # The two processes take about 2 MiB more while they run.
            ballast.add(figures()["available"] - less - (3 << 20))
            time.sleep(0.25)  # the kernel counts in batches
        budgets, seconds = [free - less], 8
    else:
        budgets = sorted({default, free, *(free - n for n in left if n < free)})
    for budget in budgets:
        while less is None and (missing := budget - own_memory()["held"]) >= 1 << 20:
            ballast.add(min(missing, Ballast.STEP))
        until, least = time.monotonic() + seconds, figures()
        while ballast.blocks and time.monotonic() < until:
            zlib.crc32(ballast.blocks[blocks % len(ballast.blocks)])
            blocks += 1
            if blocks % 32 == 0:
                now = figures()
                least = {**now, "available": min(now["available"], least["available"])}
        now = figures()
        levels.append({"budget_bytes": budget, "default": budget == default, "left_bytes": free - budget,
                       "held_bytes": own_memory()["held"], **now,
                       "available_least": min(now["available"], least["available"])})
        # The kernel may end this process at a later level: what it saw so far is in the log.
        print(json.dumps(levels[-1]), file=sys.stderr, flush=True)
    print(json.dumps({"op": "fill", "status": "ok", "budget_bytes": default, "threads": doc["budget"]["threads"],
                      "machine": {"available_bytes": free,
                                  "total_bytes": machine_["memory_limit_bytes"] or machine_["memory_bytes"]},
                      "levels": levels}), flush=True)


# --------------------------------------------------------------------- the subset

class Stopped(Exception):
    """The run stops: a signal, or an error in another lane."""


class Pool:
    """The memory of --limit, shared by the processes that run at once. A process starts
    only when its memory limit and those of the running processes fit in it, so that two
    never compete for memory; in the order the processes asked, so that a large one is
    not passed forever by small ones. One whose limit is above the whole pool waits for
    it to be empty and runs alone."""

    def __init__(self, limit: int):
        self.limit = self.free = limit
        self.cond = threading.Condition()
        self.queue: collections.deque[object] = collections.deque()
        self.stopped = False

    @contextlib.contextmanager
    def hold(self, nbytes: int):
        nbytes = min(nbytes, self.limit)
        ticket = object()
        with self.cond:
            self.queue.append(ticket)
            self.cond.wait_for(lambda: self.stopped or (self.queue[0] is ticket and nbytes <= self.free))
            self.queue.remove(ticket)
            if self.stopped:
                self.cond.notify_all()
                raise Stopped
            self.free -= nbytes
            self.cond.notify_all()
        try:
            yield
        finally:
            with self.cond:
                self.free += nbytes
                self.cond.notify_all()

    def stop(self) -> None:
        with self.cond:
            self.stopped = True
            self.cond.notify_all()


@dataclasses.dataclass
class Lane:
    """One graph on one machine shape: its sweeps and cells, one process at a time and in
    order, the cold ones on its own private copy of the graph file where the system can
    drop a file from its page cache. Two cold cells of one file never run at once: one's
    eviction would drop the other's pages, and a page that one read would be charged to
    its group, not to the other's (ADR 0030)."""

    shape: dict
    name: str
    source: Path
    dir: Path
    machine: dict
    path: Path | None = None  # the file the sweeps and the cold cells read: the copy, or the source
    whole: bool = False  # the lane holds the whole pool


# How the refusal of a graph file whose format has another number ends (docs/ux-contract.md).
ANOTHER_VERSION = "version of Everygraph wrote it."


class Graphs:
    """The graph files under `data`, and how each is built: the registry's files and the
    recipes of bench/matrix.toml. What a build converts goes under `work`."""

    def __init__(self, data: str, work: str, ingest: bool = False):
        self.config = tomllib.loads((REPO / "bench" / "matrix.toml").read_text())
        registry = tomllib.loads((REPO / "datasets" / "datasets.toml").read_text())
        self.registry = {d["name"]: d for d in registry["dataset"]}
        self.data, self.work, self.ingest = Path(data), Path(work), ingest
        self.work.mkdir(parents=True, exist_ok=True)

    def graph(self, name: str) -> Path | None:
        """The graph file of `name`; with `ingest`, one that is absent is built."""
        path = self.file(name)
        if path.exists() or not self.ingest:
            return path if path.exists() else None
        if self.unbuilt(name):
            return None
        return path if self.build(name, path, fetch=True) else None

    def file(self, name: str) -> Path:
        return self.data / name / f"{name}.eg"

    def build(self, name: str, path: Path, fetch: bool = False) -> bool:
        """Builds the graph `name` at `path` by its recipe; False when its input is absent."""
        source = self.source(name, self.work, fetch)
        if source is None:
            return False
        opts = self.recipe(name).get("ingest", [])
        say(f"ingest {name} {' '.join(opts)}")
        try:
            subprocess.run([str(CLI), "ingest", str(source), "--out", str(path), "--progress", "plain", *opts],
                           check=True)
        finally:
            if source.is_relative_to(self.work):
                source.unlink()  # a converted file
        return True

    def recipe(self, name: str) -> dict:
        """How the graph `name` is built: [graphs.NAME] of bench/matrix.toml."""
        return self.config.get("graphs", {}).get(name, {})

    def unbuilt(self, name: str) -> str | None:
        """Why the graph `name` cannot be built from its registry file here, or None."""
        if name not in self.registry:
            return "not in the registry"
        return self.recipe(name).get("unbuilt")

    def source(self, name: str, into: Path, fetch: bool = False) -> Path | None:
        """The edge list that the graph `name` is built from, fetched first with `fetch`:
        the registry's file, or what `datasets/to_edge_list.py` writes of it under `into`
        where [graphs.NAME] says `convert`. None when the file is absent."""
        bench = [str(BENCH), "--data", str(self.data)]
        if fetch:
            subprocess.run(bench + ["fetch", name], check=True)
        files = subprocess.run(bench + ["path", name], check=True, capture_output=True, text=True).stdout.split()
        if not files or not Path(files[0]).exists():
            return None
        convert = self.recipe(name).get("convert")
        if convert is None:
            return Path(files[0])
        # The converter reads a directory of parts, or one file.
        source = Path(files[0]).parent if len(files) > 1 else Path(files[0])
        out = into / f"{name}.tsv"
        say(f"converting {source} ({convert}) to {out}")
        try:
            with open(out, "w") as edges:
                subprocess.run([sys.executable, "-I", str(REPO / "datasets" / "to_edge_list.py"), convert, str(source)],
                               stdout=edges, check=True)
        except BaseException:
            out.unlink(missing_ok=True)  # a part of it
            raise
        return out

    def rebuild(self, only: list[str] | None) -> int:
        """Builds the graph files of every subset again where this version does not open the
        one in place, whose format has another number. Each is built beside it, checked with
        `everygraph verify --deep` and against the counts of [graphs.NAME] in
        bench/matrix.toml, and put in its place by a rename: a stop at any moment leaves each
        file whole, the old one or the new one, and the next run goes on. Says at the end what
        was built and why each other file was not; returns how many failed: a build, or a file
        that does not open for another reason than its number, which stays as it is."""
        names = sorted({name for subset in self.config["subset"] for name in subset["graphs"]})
        if unknown := sorted(set(only or []) - set(names)):
            raise SystemExit(f"no subset of bench/matrix.toml has {', '.join(unknown)}")
        import fcntl

        lock = os.open(self.data, os.O_RDONLY)  # held until the process ends
        try:
            fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
        except BlockingIOError:
            raise SystemExit(f"another rebuild works in {self.data}")
        said: list[tuple[str, str]] = []
        for name in only or names:
            path = self.file(name)
            if not path.exists():
                why = "not built: there is no graph file of it"
            elif isinstance(found := self.counts(path), dict):
                why = "has the format of this version"
            else:
                why = self.renew(name, path) if found.endswith(ANOTHER_VERSION) else f"FAILED: {found}"
            said.append((name, why))
        for path in sorted(self.data.glob("*/*.eg")):
            name = path.stem
            if path == self.file(name) and name not in names and not only and isinstance(self.counts(path), str):
                said.append((name, "not built: no subset of the matrix has it"))
        for name, why in said:
            print(f"{name:28} {why}")
        return sum(why.startswith("FAILED") for _, why in said)

    def renew(self, name: str, path: Path) -> str:
        """Builds the graph file of `name` again in place of the one at `path`; what
        happened, in words."""
        recipe = self.recipe(name)
        if why := self.unbuilt(name):
            return f"not built: {why}"
        if "counts" not in recipe:
            return "FAILED: bench/matrix.toml has no counts of it"
        new = path.with_name(f"{name}.new.eg")
        new.unlink(missing_ok=True)  # of a run that was stopped
        try:
            if not self.build(name, new):
                return "not built: its input is absent (everygraph-bench fetch)"
            subprocess.run([str(CLI), "verify", "--deep", str(new)], check=True, stdout=subprocess.DEVNULL)
            if (found := self.counts(new)) != recipe["counts"]:
                return f"FAILED: the new file has {found}, and bench/matrix.toml says {recipe['counts']}"
            new.chmod(path.stat().st_mode)
            os.replace(new, path)
        except subprocess.CalledProcessError as e:
            return f"FAILED: {Path(e.cmd[0]).name} {e.cmd[1]} ended with status {e.returncode}"
        finally:
            new.unlink(missing_ok=True)
        return "built again"

    @staticmethod
    def counts(path: Path) -> dict | str:
        """The nodes, edges and pairs of a graph file, or why this version does not open it."""
        info = subprocess.run([str(CLI), "info", "--json", str(path)], capture_output=True, text=True)
        if info.returncode != 0:
            return json.loads(info.stdout)["message"]
        info = json.loads(info.stdout)
        return {"nodes": info["graph"]["nodes"], "edges": info["graph"]["edges"], "pairs": info["build"]["counts"]["pairs"]}


class Runner(Graphs):
    def __init__(self, args: argparse.Namespace):
        super().__init__(args.data, args.work, args.ingest)
        self.args = args
        self.shapes = {s["name"]: s for s in self.config["shape"]}
        self.scoped = scopes_work() and not args.no_scope
        self.out = open(args.out, "a", encoding="utf-8")
        self.writing = threading.Lock()
        # A sweep plans and runs no kernel: it holds the open graph's indexes (at most
        # 0.5 GiB on the largest graphs of `validation`) for about a second. Sweeps run
        # one at a time, in the reserve beside the pool.
        self.sweeping = threading.Lock()
        self.rng = random.Random(args.seed)
        self.named = named(args.cell) if getattr(args, "cell", None) else None
        self.limit = size(args.limit) if args.limit else default_limit()
        self.pool = Pool(self.limit)
        # Where the system can drop a file from its page cache.
        self.cold = sys.platform.startswith("linux") and hasattr(os, "posix_fadvise")
        if self.cold:
            import fcntl

            # One run at a time in --work: the private copies under it are this run's,
            # and a stopped run's are removed.
            self.lock = open(self.work / "lock", "w")
            try:
                fcntl.flock(self.lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
            except BlockingIOError:
                raise SystemExit(f"another run of tools/matrix.py uses {self.work}")
        shutil.rmtree(self.work / "lanes", ignore_errors=True)

    def write(self, row: dict) -> None:
        with self.writing:
            self.out.write(json.dumps(row) + "\n")
            self.out.flush()

    def private(self, lane: Lane) -> Path:
        """A copy of the lane's graph file under --work that only its cells read, out of
        the page cache: `posix_fadvise(DONTNEED)` drops no page that another process maps."""
        copy = lane.dir / lane.source.name
        say(f"copying {lane.source} to {copy}")
        shutil.copyfile(lane.source, copy)
        evict(copy)
        return copy

    def run(self, subset: dict, jobs: int) -> None:
        """Runs the lanes of `subset`, up to `jobs` at once, the largest graph files
        first: they take longest."""
        if "unavailable" in subset:
            say(f"subset {subset['name']} cannot run: {subset['unavailable']}")
            return
        self.jobs = jobs
        lanes = []
        if self.named:
            self.args.shapes, self.args.only = [self.named["shape"]], [self.named["graph"]]
        for shape_name in self.args.shapes or subset["shapes"]:
            facts = machine(shape_name)
            only = subset.get("shape_graphs", {}).get(shape_name)
            for name in subset["graphs"]:
                if (self.args.only and name not in self.args.only) or (only is not None and name not in only):
                    continue
                path = self.graph(name)
                if path is None:
                    say(f"{name}: no {name}.eg under {self.args.data}; skipped (--ingest makes it)")
                    self.write({"kind": "absent", "matrix": {"subset": subset["name"], "graph": name},
                                "machine": facts})
                    continue
                lanes.append(Lane(self.shapes[shape_name], name, path, self.work / "lanes" / f"{shape_name}-{name}",
                                  facts))
        lanes.sort(key=lambda lane: -lane.source.stat().st_size)
        pool = concurrent.futures.ThreadPoolExecutor(jobs)
        try:
            for done in [pool.submit(self.lane, subset, lane) for lane in lanes]:
                done.result()
        except BaseException:
            self.stop()
            raise
        finally:
            pool.shutdown(cancel_futures=True)

    def stop(self) -> None:
        """Stops every lane: no process starts, and the running ones are killed."""
        self.pool.stop()
        with RUNNING_LOCK:
            for child in RUNNING:
                try:
                    if os.name == "nt":
                        child.kill()
                    else:
                        os.killpg(child.pid, signal.SIGKILL)
                except ProcessLookupError:
                    pass

    def lane(self, subset: dict, lane: Lane) -> None:
        """The sweeps and cells of one graph on one shape, in order. The default cells,
        each under the whole limit, run last and together, so that the lane waits once
        for the pool to empty."""
        ops = [self.named["op"]] if self.named else [
            op for op in subset["ops"] if not self.args.ops or op in self.args.ops]
        if not ops or self.pool.stopped:
            return
        lane.dir.mkdir(parents=True, exist_ok=True)
        lane.path = lane.source
        try:
            if self.cold and set(ops) - COMMANDS and subset.get("kind") != "default":  # they read the source
                lane.path = self.private(lane)
            if self.named:
                self.named_cell(subset, lane)
                return
            if subset.get("kind") == "default":
                self.default_budget(subset, lane, ops)
                return
            defaults = []
            for op in ops:
                if op in COMMANDS:
                    self.smallest(subset, lane, op)
                elif subset.get("kind") == "thresholds":
                    defaults += self.thresholds(subset, lane, op)
                else:
                    for threads in subset["threads"]:
                        defaults += self.grid(subset, lane, op, threads)
            if defaults:
                with self.pool.hold(self.pool.limit):
                    lane.whole = True
                    for d in defaults:
                        self.default_cell(lane, *d)
        except OSError as e:
            say(f"{lane.name}: {e}; skipped")
            self.write({"kind": "skipped", "matrix": {"subset": subset["name"], "graph": lane.name},
                        "machine": lane.machine, "why": f"no private copy: {e}"})
        except Stopped:
            pass
        finally:
            shutil.rmtree(lane.dir, ignore_errors=True)

    def base(self, subset: dict, lane: Lane, op: str, threads: str) -> dict:
        return {"subset": subset["name"], "kind": subset.get("kind", "grid"), "shape": lane.shape["name"],
                "graph": lane.name, "family": self.registry.get(lane.name, {}).get("family"), "op": op,
                "threads": threads, "read": "slow" if lane.shape.get("read_rate") else "plan",
                "iterations": iterations(subset) if op.startswith("pagerank") else None, "jobs": self.jobs}

    def sweep(self, lane: Lane, base: dict, op: str, cap: int | None) -> dict | None:
        """The sweep of one series, written as a row; None when it names no smallest budget.
        Under scopes it plans each budget as the cell's process sees it, limited to it."""
        argv = [str(BENCH), "matrix", "sweep", str(lane.path), "--op", op] + work_args(base)
        argv += ["--threads", str(cap)] if cap else []
        if self.scoped:
            argv += ["--limited", str(self.args.slack)]
        with self.sweeping:
            if self.cold:
                evict(lane.path)  # it plans as a cold cell's process does: the planner reads what is cached
            sweep = self.execute(lane, argv, self.limit, pooled=False)
        self.write({"kind": "sweep", "matrix": base, "machine": lane.machine, "sweep": sweep.get("output"),
                    "process": strip(sweep)})
        s = sweep.get("output") or {}
        if "smallest_bytes" not in s:
            say(f"{base['graph']} {op}: no sweep ({sweep.get('error') or s.get('refusal')})")
            return None
        return s

    def ceiling(self, shape: dict) -> int:
        return min(self.limit, size(shape.get("memory", self.limit)))

    def thresholds(self, subset: dict, lane: Lane, op: str) -> list[tuple]:
        """One run at each threshold of the sweep of the subset's first thread count, one
        byte below each smallest budget (a refusal), and each other thread count once, at
        the largest threshold of the first (bench/README.md, "The validation matrix").
        Returns the default cell to run, if the subset has one."""
        shape = lane.shape
        first, *others = subset["threads"]
        cap = thread_cap(shape, first)
        base = self.base(subset, lane, op, first)
        s = self.sweep(lane, base, op, cap)
        if s is None:
            return []
        ceiling = self.ceiling(shape)
        cells = [(t["bytes"] - 1, t, "refused") for t in s["thresholds"] if t["below"]]
        cells += [(t["bytes"], t, "runs") for t in s["thresholds"] if t["at"]]
        say(f"{shape['name']} {lane.name} {op} t={first}: {len(cells)} threshold cells")
        for budget, t, expect in cells:
            check = {"threshold": t["name"], "threshold_bytes": t["bytes"], "expect": expect}
            if expect == "runs":
                check.update(threshold_regime=t["regime"], threshold_threads=t["threads"])
            if budget > ceiling:
                # A run whose limit is below a threshold does not check it: the report
                # counts it, so that such a run does not look complete.
                self.write({"kind": "skipped", "role": t["role"], "machine": lane.machine,
                            "matrix": {**base, "budget": str(budget), **check},
                            "why": f"above the run's limit of {ceiling} bytes"})
                continue
            self.cell(lane, base, op, cap, budget, t["role"], 1, 1, check,
                      cold=cold_cell(shape, t["role"], expect == "runs"))
        top = max((b for b, t, e in cells if e == "runs" and t["role"] == "chosen" and b <= ceiling), default=None)
        for threads in others if top else []:
            check = {"threshold": f"the largest of threads {first}", "threshold_bytes": top, "expect": "runs"}
            self.cell(lane, self.base(subset, lane, op, threads), op, thread_cap(shape, threads),
                      top, "chosen", 1, 1, check, cold=cold_cell(shape, "chosen", False))
        return [(subset, base, op, cap, 1)] if subset.get("default") else []

    def grid(self, subset: dict, lane: Lane, op: str, threads: str) -> list[tuple]:
        """Every measured budget of the sweep, each plan in `rounds` rounds of alternating
        order: the regret and the steps. Returns the default cell to run, if the subset
        has one."""
        shape = lane.shape
        cap = thread_cap(shape, threads)
        base = self.base(subset, lane, op, threads)
        s = self.sweep(lane, base, op, cap)
        if s is None:
            return []
        ceiling = self.ceiling(shape)
        measured = budgets(s, subset["budgets"], ceiling)
        fixed = [b for b in map(size, subset.get("fixed", [])) if b <= ceiling and b not in measured]
        say(f"{shape['name']} {lane.name} {op} t={threads}: {len(measured)} measured budgets, {len(fixed)} fixed")
        for b in measured:
            roles = ["chosen"] + ([f"forced:{r}" for r in REGIMES] if subset.get("forced") and b >= s["smallest_bytes"]
                                  else [])
            # At the smallest budget every plan is tightest: those cells check the bound.
            self.rounds(subset, lane, base, op, cap, b, roles, b == s["smallest_bytes"])
        for b in fixed:
            self.rounds(subset, lane, base, op, cap, b, ["chosen"], False)
        return [(subset, base, op, cap, subset["repetitions"])] if subset.get("default") else []

    def cell_argv(self, lane: Lane, base: dict, op: str, cap: int | None, budget: int | None, regime: str | None,
                  reps: int, cold: bool, read: str | None = None) -> list[str]:
        argv = [str(BENCH), "matrix", "cell", str(lane.path if cold else lane.source), "--op", op,
                "--repetitions", str(reps)]
        argv += work_args(base)
        if base["kind"] == "thresholds":  # a grid subset is timed: nothing samples beside its runs
            argv.append("--held-peaks")
        if budget is not None:
            argv += ["--memory", str(budget)]
        if cap:
            argv += ["--threads", str(cap)]
        if regime:
            argv += ["--regime", regime]
        if read:
            argv += ["--read", read]
        if lane.shape.get("read_rate"):
            argv += ["--read-rate", str(lane.shape["read_rate"])]
        if cold:
            argv.append("--cold")
        return argv

    def cell(self, lane, base, op, cap, budget, role, round_, reps, check=None, cold=False) -> dict | None:
        """Runs one cell in a process of its own under its budget, writes its row and
        returns its record. A cold cell reads the lane's private copy and starts each run
        with it out of the page cache, where the system can drop it; a warm one reads the
        graph's own file. A cold cell of the planner's choice whose limit left room above
        its tight limit (`tight_limit`) runs once more under that, with the plan of its
        first run: planned as under that run's limit, its regime, threads and read mode
        forced, since at a change of regime a second process can choose the other plan."""
        regime = role.split(":", 1)[1] if ":" in role else None
        cold = cold and self.cold
        argv = self.cell_argv(lane, base, op, cap, budget, regime, reps, cold)
        matrix = {**base, "budget": str(budget), "budget_bound": True, "cold": cold,
                  "slack_bytes": self.args.slack if self.scoped else None, **(check or {})}
        p = self.execute(lane, argv, budget + self.args.slack, timed=True)
        cell = p.pop("output")
        tight = tight_limit(cell, p) if cold and role == "chosen" and round_ == 1 else None
        self.write({"kind": "cell", "role": role, "round": round_, "machine": lane.machine, "matrix": matrix,
                    "cell": cell, "process": p})
        if tight is not None and tight < p["limit_bytes"]:
            read = cell.get("read_mode") if cell["regime"] == "streamed" else None
            argv = self.cell_argv(lane, base, op, cell["threads"], budget, cell["regime"], reps, cold, read)
            t = self.execute(lane, argv + ["--plan-limit", str(p["limit_bytes"])], tight, timed=True)
            first = ("expect", "threshold_regime", "threshold_threads")
            self.write({"kind": "cell", "role": "tight", "round": 1, "machine": lane.machine,
                        "matrix": {k: v for k, v in matrix.items() if k not in first},
                        "cell": t.pop("output"), "process": t})
        return cell

    def rounds(self, subset, lane, base, op, cap, budget, roles, tightest) -> None:
        order = list(roles)
        for r in range(1, subset["rounds"] + 1):
            if r % 2:
                self.rng.shuffle(order)
            else:
                order.reverse()
            for role in order:
                cell = self.cell(lane, base, op, cap, budget, role, r, subset["repetitions"],
                                 cold=cold_cell(lane.shape, role, tightest))
                if role == "chosen" and (cell or {}).get("status") == "refused":
                    return  # a refusal is the same in every round

    def default_cell(self, lane, subset, base, op, cap, reps) -> None:
        held = int(subset["default"] * self.limit)
        cold = cold_cell(lane.shape, "default", False) and self.cold
        argv = self.cell_argv(lane, base, op, cap, None, None, reps, cold)
        p = self.execute(lane, tool("hold", "--work", lane.dir / "hold", "--bytes", held, "--", *argv), self.limit, timed=True)
        cell, process, beside = self.held_cell(p)
        self.write({"kind": "cell", "role": "default", "round": 1, "machine": lane.machine,
                    "matrix": {**base, "budget": "default", "budget_bound": False, "held_bytes": held, "cold": cold},
                    "cell": cell, "process": process, "beside": beside})

    @staticmethod
    def held_cell(p: dict) -> tuple[dict | None, dict, dict | None]:
        """What the cell printed that ran beside a holder, its process and what the run did
        to the holder and to the system, from the record `p` of the holder's process."""
        inner = p.get("output") or {}
        cell, beside = inner.get("output"), inner.pop("beside", None)
        process = {**strip(inner),
                   **{k: v for k, v in strip(p).items() if k.startswith(("oom", "limit", "max_", "file_peak", "kernel_peak", "pagetables_peak", "slab_reclaimable_peak",
                                    "timed_out"))}}
        if p.get("peak_kind", "").startswith("cgroup"):
            process.update(peak_kind="cgroup memory.peak, both processes", peak_bytes=p.get("peak_bytes"))
        if not inner:  # the holder ended without a word
            process.update({k: p[k] for k in ("exit_code", "signal", "error") if k in p})
        return cell, process, beside

    def default_budget(self, subset: dict, lane: Lane, ops: list[str]) -> None:
        """The cells of a subset of kind `default` (bench/README.md, "A run"). On the memory
        of the machine with --whole-machine, and under each hard limit of `limits` where the
        system can set one: a stand-in that takes all of its default budget beside a process
        that holds a share of the memory (`held`). On the memory of the machine also the runs
        of `leave`, beside a process that leaves them about what they need. A control group
        has the cells of `crowded` instead. Then the runs of
        `ops` at budgets from their smallest, for what a process holds beyond its ledger."""
        plan = [str(CLI), "run", "pagerank", str(lane.source), "--dry-run", "--json"]
        limits = [size(b) for b in subset["limits"]] if self.scoped or os.name == "nt" else []
        with self.pool.hold(self.pool.limit):
            lane.whole = True
            for limit in [None] * self.args.whole_machine + limits:
                for round_ in range(1, subset["rounds"] + 1):
                    if limit and self.scoped:
                        self.crowded(subset, lane, round_, limit, plan)
                        continue
                    for share in subset["held"]:
                        held = int(share * (limit or figures()["available"]))
                        self.beside(subset, lane, "fill", round_, limit, {"bytes": held},
                                    tool("fill", "--left", *map(size, subset["left"]), "--", *plan))
                    for op, leave in subset["leave"].items() if limit is None else ():
                        source = self.source(lane.name, lane.dir) if op == "build" else lane.source
                        self.beside(subset, lane, op, round_, limit, {"leave": size(leave)},
                                    self.command(lane, op, source))
        lane.whole = False
        for op in ops:
            self.smallest(subset, lane, op)

    def crowded(self, subset: dict, lane: Lane, round_: int, limit: int, plan: list[str]) -> None:
        """A limit that is full while the other process grows (`grow`), with swap and
        without: beside a stand-in that takes all that the limit leaves, and that less a
        reserve (`less`); and beside a build at those two budgets."""
        for swap, grow, less in itertools.product((False, True), map(size, subset["grow"]), map(size, subset["less"])):
            more = {"grow": grow, "less": less, "swap": swap}
            # The stand-in has filled a limit of 2 GB after 4 seconds.
            self.beside(subset, lane, "fill", round_, limit, {"bytes": limit // 2, "after": 4, **more},
                        tool("fill", "--less", less, "--", *plan))
            leave = size(subset["crowd"])
            build = self.command(lane, "build", self.source(lane.name, lane.dir))
            self.beside(subset, lane, "build", round_, limit, {"leave": leave, "after": 1, **more},
                        build + (["--memory", str(leave - less)] if less else []))

    def beside(self, subset: dict, lane: Lane, op: str, round_: int, limit: int | None,
               holder: dict, argv: list[str]) -> None:
        """One run at the default budget beside a holder, on the memory of the machine or
        under a hard limit on the two together; a row of kind `default`."""
        swap = holder.get("swap", False)
        argv = tool("hold", "--work", lane.dir / "hold", *(w for k, v in holder.items() if k != "less" and k != "swap" for w in (f"--{k}", v)),
                    *["--swap"] * swap, "--", *argv)
        p = self.execute(lane, argv, limit, timed=True, swap=swap) if limit else run_direct(argv, self.args.timeout, lane.dir)
        cell, process, beside = self.held_cell(p)
        if op != "fill":
            cell = command_record(op, cell or {}, None, None)
        row = {"kind": "default", "round": round_, "machine": lane.machine,
               "matrix": {**self.base(subset, lane, op, "default"), "limit_bytes": limit, **holder},
               "cell": cell, "process": process, "beside": beside}
        self.write(row)
        say(room(row))

    def smallest(self, subset: dict, lane: Lane, op: str) -> None:
        """A command of the command line (`COMMANDS`) on the lane's graph as a cell, on the
        subset's first thread count at the smallest budget that a bisection of runs finds
        it accepts, then on each other thread count once at that budget, and at the
        subset's multiples of it (`times`). The refusal of a build names the least it
        needs, not the smallest budget that runs (P-16): a run refused at its plan or at a
        checkpoint moves the budget up, to the least it names or twice the budget, a run
        that completes moves it down, until the two are 1% apart; a run that fails
        otherwise ends the search. Each run is a row."""
        why = op == "build" and (self.unbuilt(lane.name) or (
            lane.shape.get("read_rate") and "the slow drive slows a cell's reads only"))
        source = None if why else self.source(lane.name, lane.dir) if op == "build" else lane.source
        if source is None:
            self.write({"kind": "skipped", "machine": lane.machine,
                        "matrix": {"subset": subset["name"], "graph": lane.name, "op": op},
                        "why": why or "no registry file"})
            return
        first, *others = subset["threads"]
        base, cap = self.base(subset, lane, op, first), thread_cap(lane.shape, first)
        refused, accepted = 0, None
        budget = self.least(lane, op, source, cap)
        ceiling = self.ceiling(lane.shape)
        while accepted is None or accepted - refused > accepted // 100:
            if budget > ceiling:
                self.write({"kind": "skipped", "role": "chosen", "machine": lane.machine,
                            "matrix": {**base, "budget": str(budget)}, "why": f"above the run's limit of {ceiling} bytes"})
                return
            status, needs = self.command_cell(lane, base, op, source, budget, cap)
            if status == "ok":
                accepted = budget
            elif status == "refused":
                refused = max(budget, (needs or 0) - 1)
            else:
                return  # an error or a kill, which its row records: no budget to find
            budget = max(needs or 0, budget * 2) if accepted is None else (refused + accepted) // 2
        say(f"{lane.shape['name']} {lane.name} {op} t={first}: smallest accepted {accepted} bytes")
        for threads in others:
            self.command_cell(lane, self.base(subset, lane, op, threads), op, source, accepted,
                              thread_cap(lane.shape, threads))
        for budget in (int(accepted * n) for n in subset.get("times", [])):
            if budget <= ceiling:
                self.command_cell(lane, base, op, source, budget, cap)

    def command(self, lane: Lane, op: str, source: Path) -> list[str]:
        """The command line of `op`, one of `COMMANDS`; a build has its scratch and its
        output in a new directory, `scratch` of the lane's."""
        if op == "communities-fast":
            return [str(CLI), "run", "communities", str(source), "--fast", "--json", "--progress", "plain"]
        scratch = lane.dir / "scratch"
        shutil.rmtree(scratch, ignore_errors=True)
        scratch.mkdir(parents=True)
        return [str(CLI), "ingest", str(source), "--out", str(scratch / f"{lane.name}.eg"), "--temp-dir", str(scratch),
                "--json", "--progress", "plain", *self.recipe(lane.name).get("ingest", [])]

    def least(self, lane: Lane, op: str, source: Path, cap: int | None) -> int:
        """The least that `op` needs, as the refusal of its plan at a budget of one byte
        names it (`--dry-run`, which writes nothing and exits 4 for the refusal)."""
        argv = self.command(lane, op, source) + ["--memory", "1", "--dry-run"]
        argv += ["--threads", str(cap)] if cap else []
        dry = subprocess.run(argv, capture_output=True, text=True)
        if dry.returncode not in (0, 4):
            raise SystemExit(f"{lane.name}: the plan of {op}: {dry.stderr.strip()[-2000:]}")
        plan = json.loads(dry.stdout)
        return (plan.get("refusal") or plan).get("needs_bytes") or plan["budget"]["memory_bytes"]

    def command_cell(self, lane: Lane, base: dict, op: str, source: Path, budget: int,
                     cap: int | None) -> tuple[str | None, int | None]:
        """One run of `op` under `budget`, its input dropped from the page cache; writes its
        row and returns its status (`ok`, `refused`, `error`, or None when it printed no
        document) and the least a refusal names."""
        argv = self.command(lane, op, source) + ["--memory", str(budget)]
        argv += ["--threads", str(cap)] if cap else []
        cache = evict(source) if self.cold else None
        p = self.execute(lane, argv, budget + self.args.slack, timed=True)
        out = p.pop("output") or {}
        # The refusal of an operation that counts what it needs names no smallest budget
        # to check: such a cell is no `chosen` one for the report.
        role = "chosen" if op == "build" else "command"
        self.write({"kind": "cell", "role": role, "round": 1, "machine": lane.machine,
                    "matrix": {**base, "budget": str(budget), "budget_bound": True, "cold": self.cold,
                               "slack_bytes": self.args.slack if self.scoped else None},
                    "cell": command_record(op, out, budget, cache), "process": p})
        return command_status(out), out.get("needs_bytes")

    def named_cell(self, subset: dict, lane: Lane) -> None:
        """The one cell that --cell names, cold where the system can drop a file and the
        cell reads edges; a tight-limit run by the name of its first run."""
        n = self.named
        base = self.base(subset, lane, n["op"], n["threads"])
        cap = thread_cap(lane.shape, n["threads"])
        if n["op"] == "build":
            source = None if self.unbuilt(lane.name) else self.source(lane.name, lane.dir)
            if source is None:
                raise SystemExit(f"{lane.name}: {self.unbuilt(lane.name) or 'no registry file'}")
            self.command_cell(lane, base, "build", source, n["budget"], cap)
        else:
            self.cell(lane, base, n["op"], cap, n["budget"], n["role"], 1, 1,
                      cold=cold_cell(lane.shape, n["role"], True))

    def execute(self, lane: Lane, argv: list[str], limit: int, timed: bool = False, pooled: bool = True,
                swap: bool = False) -> dict:
        """Runs `argv` under `limit`, once the pool has room for it (`pooled`). A cell
        (`timed`) may run --timeout seconds, or --timeout-per-gib for each GiB of the
        graph's file when that is longer: a cell at its smallest budget reads its file
        again and again. A process stopped at its timeout is an outcome of its own in the
        report, not a broken guarantee."""
        timeout = self.args.timeout
        if timed:
            timeout = max(timeout, self.args.timeout_per_gib * lane.source.stat().st_size / (1 << 30))
        # What the process's scope may hold: its limit, and `measure` beside it.
        pooled = pooled and not lane.whole
        with self.pool.hold(limit + HELPER_RESERVE) if pooled else contextlib.nullcontext():
            if self.pool.stopped:
                raise Stopped
            if self.scoped:
                p = run_scoped(argv, limit, timeout, lane.dir, lane.shape.get("cpu_quota"), swap)
            else:
                p = run_direct(argv, timeout, lane.dir, limit)
        if self.pool.stopped:
            raise Stopped  # killed by the stop: no row
        return p


def tool(*words: object) -> list[str]:
    """A command of this file, in a process of its own."""
    return [sys.executable, "-I", str(Path(__file__).resolve()), *map(str, words)]


def command_status(out: dict) -> str | None:
    if "made" in out or "result" in out:
        return "ok"
    return "refused" if out.get("error") == "InsufficientBudget" else "error" if out else None


def command_record(op: str, out: dict, budget: int | None, cache: dict | None) -> dict:
    """The cell of a run of the command line that printed the document `out`."""
    run = out.get("run") or (out.get("meta") or {}).get("run") or {}
    cell = {"op": op, "status": command_status(out), "budget_bytes": budget,
            "threads": (run or out.get("cause") or {}).get("threads"),
            "ledger_peak_bytes": run.get("peak_memory_bytes"), "cache": cache,
            "process": {"peak_kind": run.get("process_peak_kind"), "peak_bytes": run.get("process_peak_bytes")},
            # What it ran on, and the kernel's figures at its start: its run facts.
            "system": run.get("system"), "kernel": {"start": run.get("kernel_start"), "end": None}}
    if cell["status"] == "refused":
        cell["refusal"] = {"error": out["error"], "needs_bytes": out.get("needs_bytes"),
                           "smallest_budget_bytes": out.get("smallest_budget_bytes")}
    elif cell["status"] == "error":
        cell["error"] = out.get("message")
    return cell


def room(row: dict) -> str:
    """One line on a cell at the default budget: who held what, and what it did to the other
    process and to the system."""
    m, p, b, cell = row["matrix"], row["process"], row["beside"] or {}, row["cell"] or {}
    mb = lambda n: "-" if n is None else f"{n / 1e6:.0f}"
    moved, back = b.get("moved_bytes") or {}, b.get("read_back_bytes") or {}
    # The child of a large process starts with the resident peak of its parent on Linux.
    peak = p.get("footprint_peak_bytes") or (cell.get("process") or {}).get("peak_bytes") or p.get("peak_bytes")
    free = b.get("available_bytes") or {}
    pairs = lambda d: " ".join(f"{k} {mb(v)}" for k, v in d.items() if v)
    start = b.get("start") or {}
    levels = "".join(f"\n    left {mb(v['left_bytes'])}{' (the default)' if v['default'] else ''}: available {mb(v['available_least'])}, "
                     f"swapped out {mb(v.get('swapped_out', 0) - start.get('swapped_out', 0))}, "
                     f"compressed {mb(v.get('compressed', 0) - start.get('compressed', 0))}, pressure {v.get('pressure')}"
                     for v in cell.get("levels", []))
    crowd = "".join(f" {k} {mb(m[k])}" for k in ("grow", "less") if k in m) + (" with swap" if m.get("swap") else "")
    return (f"{m['op']} limit {mb(m['limit_bytes'])}{crowd} round {row['round']}: beside {mb(b.get('held_bytes'))}, "
            f"{cell.get('status')} budget {mb(cell.get('budget_bytes'))} peak {mb(peak)} ledger {mb(cell.get('ledger_peak_bytes'))} "
            f"exit {p.get('exit_code')} kills {p.get('oom_kills', 0)} at the limit {p.get('max_events', 0)}; available {mb(free.get('start'))} least {mb(free.get('least'))}; "
            f"moved: {pairs(moved) or 'nothing'}; read back: {pairs(back) or 'nothing'}; pressure {b.get('pressure_most')} (MB){levels}")


def cold_cell(shape: dict, role: str, tightest: bool) -> bool:
    """Whether a cell starts cold, on a private copy of its file: on the slow drive, every
    cell; elsewhere a cell that runs where its plan is tightest (`tightest`: at a
    threshold, at a grid's smallest budget) and reads its edges from the file, which the
    in-memory regime forced does not: its premise is data in memory."""
    return bool(shape.get("read_rate")) or (tightest and role != "forced:in_memory")


def tight_limit(cell: dict | None, p: dict) -> int | None:
    """The tight limit of a cell that ran: its peak plus the reserve of its plan, rounded
    up to a page as the kernel's limit is (ADR 0035, decision 6). The peak is the larger
    of the anonymous peak that its parent sampled and its ledger's own, since a short run
    ends between two samples. None where the run did not complete or was not measured
    under a hard limit. `matrix report` computes the same from the cell's row."""
    cell = cell or {}
    reserve = (cell.get("reserve") or {}).get("bytes")
    if cell.get("status") != "ok" or p.get("oom_kills") or reserve is None or p.get("anon_peak_bytes") is None:
        return None
    page = os.sysconf("SC_PAGE_SIZE")
    return -(-(max(p["anon_peak_bytes"], cell.get("ledger_peak_bytes") or 0) + reserve) // page) * page


def named(name: str) -> dict:
    """A cell as the report names it, `[MACHINE] SHAPE GRAPH OP t=THREADS READ BUDGET [ROLE]`
    (`matrix report`, its cells table and its broken guarantees): the machine's id, which
    the report puts first, may be left out. The role `tight` names the cell of the
    planner's choice, whose second run it is."""
    words = name.split()
    at = next((i for i, w in enumerate(words) if w.startswith("t=")), None)
    if at is None or at < 3 or len(words) < at + 3:
        raise SystemExit(f"--cell {name!r}: not [MACHINE] SHAPE GRAPH OP t=THREADS READ BUDGET [ROLE]")
    shape, graph, op = words[at - 3:at]
    budget, role = words[at + 2], (words[at + 3:] or ["chosen"])[0]
    if not budget.isdigit():
        raise SystemExit(f"--cell {name!r}: a budget in bytes, not {budget!r}")
    role = role.rstrip(":")
    return {"shape": shape, "graph": graph, "op": op, "threads": words[at][2:], "budget": int(budget),
            "role": "chosen" if role == "tight" else role}


def iterations(subset: dict) -> int:
    """PageRank's iterations in the cells of `subset`. A thresholds subset checks
    guarantees, which do not depend on the count: every stage runs and the result is
    kept and compared from two iterations on; a grid subset times the work of the runner
    probe (ADR 0030)."""
    return 2 if subset.get("kind") == "thresholds" else 20


def work_args(base: dict) -> list[str]:
    return ["--iterations", str(base["iterations"])] if base["iterations"] else []


def default_limit() -> int:
    """The memory the machine has free at the start (all of it where the system does not
    say), less a reserve for this tool, the sweeps and the system: a sixteenth of the
    machine, at least 1 GiB."""
    total = memory_bytes() or 0
    free = total
    if sys.platform.startswith("linux"):
        for line in open("/proc/meminfo"):
            if line.startswith("MemAvailable:"):
                free = int(line.split()[1]) * 1024
    return max(free - max(total // 16, 1 << 30), 0)


def evict(path: Path) -> dict:
    """Drops `path` from the page cache, but for the pages another process maps; returns
    how much of it the system still caches, as a cold cell records it (`cache`)."""
    out = subprocess.run([str(BENCH), "matrix", "evict", str(path)], capture_output=True, text=True, check=True)
    return json.loads(out.stdout)


def stop(signum: int, _frame: object) -> None:
    """A stop by signal unwinds like an error, so that a run removes its private copy."""
    raise SystemExit(128 + signum)


def strip(p: dict) -> dict:
    return {k: v for k, v in p.items() if k != "output"}


def thread_cap(shape: dict, threads: str) -> int | None:
    """The most threads of a cell: the shape's cap, and a thread count below it."""
    cap = shape.get("threads")
    return cap if threads == "default" else min(int(threads), cap or int(threads))


def budgets(sweep: dict, count: int, ceiling: int) -> list[int]:
    """The measured budgets of a grid: one byte below the smallest (a refusal), the
    chosen plan's thresholds (its smallest budget, its changes of regime on the fewest and
    the most threads), the in-memory need and twice it, then points evenly spaced in
    ratio between the smallest and the top until `count` of them run."""
    smallest = sweep["smallest_bytes"]
    need = sweep.get("in_memory_bytes")
    top = min(2 * need if need else ceiling, ceiling)
    picked = {smallest - 1, smallest, top}
    picked |= {t["bytes"] for t in sweep.get("thresholds", []) if t["role"] == "chosen"}
    if need:
        picked.add(need)
    picked = {b for b in picked if 0 < b <= ceiling}
    missing = count - sum(b >= smallest for b in picked)
    if missing > 0 and top > smallest:
        picked |= {round(smallest * (top / smallest) ** (i / (missing + 1))) for i in range(1, missing + 1)}
    return sorted(picked)


# --------------------------------------------------------------------- commands

def binaries(bin_dir: str | None) -> None:
    global BENCH, CLI
    target = Path(os.environ.get("CARGO_TARGET_DIR", REPO / "target"))
    d = Path(bin_dir) if bin_dir else target / "release"
    BENCH, CLI = d / f"everygraph-bench{EXE}", d / f"everygraph{EXE}"


def main() -> int:
    p = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    sub = p.add_subparsers(dest="command", required=True)
    for name in ("run", "laptop"):
        c = sub.add_parser(name)
        if name == "run":
            c.add_argument("subset")
        c.add_argument("--data", default=os.environ.get("EVERYGRAPH_DATA", str(REPO / "data")))
        c.add_argument("--bin", help="where everygraph-bench and everygraph are (default: target/release)")
        c.add_argument("--work", default=str(REPO / "bench" / "work" / "matrix"))
        c.add_argument("--out", help="the row file (default: bench/exploratory/matrix/<time>-<machine>.jsonl)")
        c.add_argument("--only", nargs="*", help="these graphs of the subset only")
        c.add_argument("--ops", nargs="*", help="these operations of the subset only")
        if name == "run":
            c.add_argument("--cell", help="this one cell only, as the report names it: "
                                          "[MACHINE] SHAPE GRAPH OP t=THREADS READ BUDGET [ROLE]")
        c.add_argument("--shapes", nargs="*", help="these shapes instead of the subset's")
        c.add_argument("--ingest", action="store_true", help="fetch and ingest a graph whose .eg is missing")
        c.add_argument("--limit", help="the most memory the cells running at once may have together, and so any "
                                        "one cell (default: the machine's free memory at the start less a sixteenth)")
        c.add_argument("--jobs", type=int, default=1,
                       help="cells of different graphs at once, within --limit (a grid subset, timed, runs one)")
        c.add_argument("--timeout", type=float, default=1800, help="seconds per process, at least")
        c.add_argument("--timeout-per-gib", type=float, default=TIMEOUT_PER_GIB,
                       help="seconds per process for each GiB of the graph file, when that is longer")
        c.add_argument("--seed", type=int, default=1, help="the order of the rounds")
        c.add_argument("--no-scope", action="store_true", help="run without systemd-run even where it works")
        c.add_argument("--check", action="store_true", help="exit 1 when the report finds a broken guarantee")
        c.add_argument("--whole-machine", action="store_true",
                       help="a subset of kind `default` also takes all the free memory of this machine: "
                            "for a machine with no other work")
        c.add_argument("--slack", type=size, default=0,
                       help="MemoryMax is the budget plus this (default 0: the guarantee as promised); "
                            "a run with slack still records every peak above the budget")
    r = sub.add_parser("rebuild")
    r.add_argument("--data", default=os.environ.get("EVERYGRAPH_DATA", str(REPO / "data")))
    r.add_argument("--bin", help="where everygraph-bench and everygraph are (default: target/release)")
    r.add_argument("--work", default=str(REPO / "bench" / "work" / "rebuild"), help="where a converted input goes")
    r.add_argument("--only", nargs="*", help="these graphs only")
    h = sub.add_parser("hold")
    h.add_argument("--work", type=Path, required=True)
    h.add_argument("--bytes", type=int, default=0)
    h.add_argument("--leave", type=int)
    h.add_argument("--grow", type=int, default=0)
    h.add_argument("--after", type=float, default=0)
    h.add_argument("--swap", action="store_true")
    f = sub.add_parser("fill")
    f.add_argument("--left", type=int, nargs="*", default=[])
    f.add_argument("--less", type=int)
    for c in (h, f):
        c.add_argument("argv", nargs="+")
    a = p.parse_args()
    if a.command == "hold":
        hold(a.argv, a.work, a.bytes, a.leave, a.grow, a.after, a.swap)
        return 0
    if a.command == "fill":
        fill(a.argv, a.left, a.less)
        return 0
    binaries(a.bin)
    if a.command == "rebuild":
        for name in ("SIGTERM", "SIGHUP"):
            if hasattr(signal, name):
                signal.signal(getattr(signal, name), stop)
        return 1 if Graphs(a.data, a.work).rebuild(a.only) else 0
    if a.command == "laptop":
        a.subset, a.ingest = "runner", True
        say("building everygraph and everygraph-bench (release)")
        subprocess.run(["cargo", "build", "--release", "--locked", "-p", "everygraph-cli", "-p", "everygraph-bench"],
                       cwd=REPO, check=True)
    subsets = {s["name"]: s for s in tomllib.loads((REPO / "bench" / "matrix.toml").read_text())["subset"]}
    if a.subset not in subsets:
        say(f"no subset {a.subset!r}; bench/matrix.toml has {', '.join(subsets)}")
        return 2
    if not a.out:
        stamp = time.strftime("%Y%m%dT%H%M%SZ", time.gmtime())
        a.out = str(REPO / "bench" / "exploratory" / "matrix" / f"{stamp}-{machine('host')['id']}.jsonl")
    Path(a.out).parent.mkdir(parents=True, exist_ok=True)
    for name in ("SIGTERM", "SIGHUP"):
        if hasattr(signal, name):
            signal.signal(getattr(signal, name), stop)
    started = time.monotonic()
    runner = Runner(a)
    say(f"subset {a.subset} -> {a.out} ({'under systemd-run scopes' if runner.scoped else 'direct children'}, "
        f"limit {runner.limit} bytes)")
    subset = subsets[a.subset]
    jobs = max(a.jobs, 1)
    if subset.get("kind") != "thresholds" and jobs > 1:
        say(f"subset {a.subset} is timed: --jobs 1")
        jobs = 1
    runner.run(subset, jobs)
    runner.out.close()
    say(f"done in {(time.monotonic() - started) / 60:.1f} min; rows in {a.out}")
    report = subprocess.run([str(BENCH), "matrix", "report", a.out,
                             "--matrix", str(REPO / "bench" / "matrix.toml")]).returncode
    # The report exits 1 for a broken guarantee outside the known list: a finding, which
    # --check makes the exit status; without it the run succeeded once its rows are written.
    return report if a.check or report not in (0, 1) else 0


if __name__ == "__main__":
    sys.exit(main())
