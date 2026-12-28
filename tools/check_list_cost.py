#!/usr/bin/env python3
# SPDX-License-Identifier: Apache-2.0 OR MIT
"""What the reader of the adjacency spends on each list, in instructions, stays below a limit.

Every operation reads its lists through this reader, so a list that costs a third more makes all
of them slower, by less than the noise of a time on a shared machine shows. The instructions of
one thread are the same in each run: `crates/everygraph-format/examples/list_cost.rs` reads lists,
and this script runs it one instruction at a time (`ptrace`), so it needs no counter of the
processor, which a virtual machine often has not. The cost of a list is what a second round adds,
over its lists.

The limits are a tenth above what the pinned compiler gives. A change that passes one is measured
in time (`bench/README.md`) before the limit moves.

Usage: python3 tools/check_list_cost.py
       (Linux on x86-64; needs cargo)
Exit status 0 when every cost is within its limit, 1 otherwise.
"""

import ctypes
import os
import pathlib
import signal
import subprocess
import sys

ROOT = pathlib.Path(__file__).resolve().parent.parent
# Instructions a list: (lists, how they are read) -> the limit.
LIMITS = {
    ("short", "scan"): 75,
    ("short", "picked"): 262,
    ("short", "one"): 254,
    ("long", "scan"): 377,
    ("long", "picked"): 579,
    ("long", "one"): 559,
}
# From <sys/ptrace.h>.
TRACEME, SINGLESTEP, GETREGS, SYSCALL, SETOPTIONS = 0, 9, 12, 24, 0x4200
EXITKILL = 0x100000
# In `struct user_regs_struct`, in words of 8 bytes.
RDI, ORIG_RAX = 14, 15
WRITE = 1

libc = ctypes.CDLL(None, use_errno=True)
libc.ptrace.argtypes = [ctypes.c_long, ctypes.c_long, ctypes.c_void_p, ctypes.c_void_p]
libc.ptrace.restype = ctypes.c_long


def ptrace(request, pid, data=None):
    if libc.ptrace(request, pid, None, data) == -1:
        raise OSError(ctypes.get_errno(), f"ptrace {request}")


def instructions(command):
    """The instructions of `command` after the first line that it writes, and that line."""
    out, end = os.pipe()
    pid = os.fork()
    if pid == 0:
        os.dup2(end, 1)
        ptrace(TRACEME, 0)
        os.execv(command[0], command)
    os.close(end)
    os.waitpid(pid, 0)
    ptrace(SETOPTIONS, pid, EXITKILL)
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
    while True:
        step(SINGLESTEP, pid, None, None)
        wait(pid, at, 0)
        if status.value != (signal.SIGTRAP << 8 | 0x7F):
            break
        count += 1
    if status.value != 0:
        sys.exit(f"{' '.join(command)}: ended with {status.value}")
    line = os.read(out, 64)
    os.close(out)
    return count, line


def main():
    build = ["cargo", "build", "--release", "--locked", "-p", "everygraph-format", "--example", "list_cost"]
    subprocess.run([*build, "--message-format", "short"], cwd=ROOT, check=True)
    target = pathlib.Path(os.environ.get("CARGO_TARGET_DIR", ROOT / "target"))
    program = str(target / "release" / "examples" / "list_cost")
    over = []
    for (lists, read), limit in LIMITS.items():
        (one, count), (two, _) = (instructions([program, lists, read, n]) for n in "12")
        cost = (two - one) / int(count)
        print(f"{lists} lists, {read}: {cost:.1f} instructions a list, at most {limit}")
        if cost > limit:
            over.append(f"{lists} {read}")
    if over:
        print(f"FAILED: above the limit: {', '.join(over)}")
    return bool(over)


if __name__ == "__main__":
    sys.exit(main())
