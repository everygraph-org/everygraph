#!/usr/bin/env python3
# SPDX-License-Identifier: Apache-2.0 OR MIT
"""The instructions of a program, for the checks that hold a cost below a limit.

The program runs one instruction at a time (`ptrace`), so it needs no counter of the processor,
which a virtual machine often has not. Those of one busy thread are the same in each run, but for
the few that a thread spends before it sleeps.
"""

import ctypes
import os
import pathlib
import signal
import subprocess
import sys

ROOT = pathlib.Path(__file__).resolve().parent.parent
# From <sys/ptrace.h>.
TRACEME, SINGLESTEP, GETREGS, SYSCALL, SETOPTIONS = 0, 9, 12, 24, 0x4200
TRACECLONE, EXITKILL = 0x8, 0x100000
EVENT_CLONE = 3
# From <sys/wait.h>: threads too.
WALL = 0x40000000
# In `struct user_regs_struct`, in words of 8 bytes.
RDI, ORIG_RAX = 14, 15
WRITE = 1
TRAPPED, STOPPED = signal.SIGTRAP << 8 | 0x7F, signal.SIGSTOP << 8 | 0x7F

libc = ctypes.CDLL(None, use_errno=True)
libc.ptrace.argtypes = [ctypes.c_long, ctypes.c_long, ctypes.c_void_p, ctypes.c_void_p]
libc.ptrace.restype = ctypes.c_long


def ptrace(request, pid, data=None):
    if libc.ptrace(request, pid, None, data) == -1:
        raise OSError(ctypes.get_errno(), f"ptrace {request}")


def example(crate, name):
    """The program of the example `name` of `crate`, built for release."""
    build = ["cargo", "build", "--release", "--locked", "-p", crate, "--example", name]
    subprocess.run([*build, "--message-format", "short"], cwd=ROOT, check=True)
    target = pathlib.Path(os.environ.get("CARGO_TARGET_DIR", ROOT / "target"))
    return str(target / "release" / "examples" / name)


def instructions(command):
    """The instructions of `command` after the first line that it writes, in all its threads, and
    that line."""
    # A copy or a fill that repeats one instruction counts each time, so the C library is asked
    # for the others.
    tunables = "glibc.cpu.x86_rep_movsb_threshold=0x7fffffff:glibc.cpu.x86_rep_stosb_threshold=0x7fffffff"
    # One thread works: those that look for work beside it count too, as long as it lasts.
    environment = os.environ | {"GLIBC_TUNABLES": tunables, "RAYON_NUM_THREADS": "1"}
    out, end = os.pipe()
    pid = os.fork()
    if pid == 0:
        os.dup2(end, 1)
        ptrace(TRACEME, 0)
        os.execve(command[0], command, environment)
    os.close(end)
    os.waitpid(pid, 0)
    ptrace(SETOPTIONS, pid, EXITKILL | TRACECLONE)
    regs = (ctypes.c_ulonglong * 27)()
    writes = 0
    # Each call of the system stops the program twice: before it and after it.
    while writes < 2:
        ptrace(SYSCALL, pid)
        _, status = os.waitpid(pid, 0)
        if not os.WIFSTOPPED(status):
            sys.exit(f"{' '.join(command)}: ended with {status} before it read")
        ptrace(GETREGS, pid, regs)
        writes += regs[ORIG_RAX] == WRITE and regs[RDI] == 1
    count, status = 0, ctypes.c_int()
    step, wait, at = libc.ptrace, libc.waitpid, ctypes.byref(status)
    step(SINGLESTEP, pid, None, None)
    while (thread := wait(-1, at, WALL)) > 0:
        if status.value == TRAPPED:
            count += 1
        elif not os.WIFSTOPPED(status.value):
            if thread == pid and status.value != 0:
                sys.exit(f"{' '.join(command)}: ended with {status.value}")
            continue
        elif status.value != STOPPED and status.value >> 8 != (signal.SIGTRAP | EVENT_CLONE << 8):
            sys.exit(f"{' '.join(command)}: stopped with {status.value:#x}")
        step(SINGLESTEP, thread, None, None)
    line = os.read(out, 64)
    os.close(out)
    return count, line
