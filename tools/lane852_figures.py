# SPDX-License-Identifier: Apache-2.0 OR MIT
"""Temporary (#852): is macOS's figure of available memory cached, coarse or right? Goes
before the review."""
import ctypes
import json
import subprocess
import sys
import time

libc = ctypes.CDLL("/usr/lib/libSystem.B.dylib", use_errno=True)
libc.mach_host_self.restype = ctypes.c_uint32
libc.host_statistics64.argtypes = [ctypes.c_uint32, ctypes.c_int, ctypes.c_void_p, ctypes.POINTER(ctypes.c_uint32)]
HOST = libc.mach_host_self()


def sysctl(name):
    v, n = ctypes.c_uint64(0), ctypes.c_size_t(8)
    if libc.sysctlbyname(name.encode(), ctypes.byref(v), ctypes.byref(n), None, ctypes.c_size_t(0)) != 0:
        return None
    return v.value if n.value == 8 else v.value & 0xFFFFFFFF


PAGE = sysctl("hw.pagesize")


def mach():
    b, n = (ctypes.c_uint32 * 64)(), ctypes.c_uint32(38)
    assert libc.host_statistics64(HOST, 4, b, ctypes.byref(n)) == 0
    return (b[0] - b[23] + b[34] + b[22]) * PAGE


def ctl():
    return sum(sysctl("vm." + n) for n in ("page_free_count", "page_pageable_external_count", "page_purgeable_count")) * PAGE


def vm_stat():
    t = subprocess.run(["/usr/bin/vm_stat"], capture_output=True, text=True).stdout
    c = {k.strip(' "'): int(v.strip(" .")) for k, _, v in (l.partition(":") for l in t.splitlines()[1:])}
    return (c["Pages free"] + c["File-backed pages"] + c["Pages purgeable"]) * PAGE


def product():
    d = json.loads(subprocess.run([sys.argv[1], "run", "degrees", "data/p.eg", "--dry-run", "--json"],
                                  capture_output=True, text=True, check=True).stdout)
    return d["machine"]["memory_free_bytes"]


mb = lambda n: round(n / 1e6, 1)
print("python", sys.executable, "page", PAGE)
for n in ("page_free_count", "page_speculative_count", "page_pageable_external_count", "page_pageable_internal_count",
          "page_purgeable_count", "page_free_target", "page_free_min", "page_free_reserved", "compressor_mode"):
    print(n, sysctl("vm." + n))
print(subprocess.run("codesign -dv " + sys.executable + " 2>&1; sw_vers; sysctl vm.swapusage kern.memorystatus_vm_pressure_level vm.loadavg",
                     shell=True, capture_output=True, text=True).stdout)
held = []
print("1. reads while this process takes 8 MB between two: distinct figures")
seen = {"mach": [], "sysctl": [], "vm_stat": []}
for i in range(60):
    held.append(bytearray(b"x" * (8 << 20)))
    seen["mach"].append(mach()), seen["sysctl"].append(ctl())
    if i % 6 == 0:
        seen["vm_stat"].append(vm_stat())
for k, v in seen.items():
    print(" ", k, "reads", len(v), "distinct", len(set(v)), [mb(x) for x in v])
held.clear()
time.sleep(2)
print("2. after 20 reads in a row, 500 MB taken at once")
for _ in range(3):
    for _ in range(20):
        mach()
    before = mach(), ctl(), vm_stat()
    block = bytearray(b"y" * (500 << 20))
    after = mach(), ctl(), vm_stat()
    time.sleep(1.2)
    later = mach(), ctl(), vm_stat()
    print("  mach, sysctl, vm_stat: before", *map(mb, before), "after", *map(mb, after), "1.2 s later", *map(mb, later))
    del block
    time.sleep(2)
print("3. quiet: mach - vm_stat, sysctl - vm_stat (MB)")
for _ in range(15):
    time.sleep(1.1)
    a, b, c, d = vm_stat(), mach(), ctl(), vm_stat()
    print("  vm_stat moved", mb(d - a), "mach", mb(b - a), "sysctl", mb(c - a))
print("4. the product, a new process each, while this one takes 50 MB between two")
subprocess.run("mkdir -p data && printf '1 2\\n2 3\\n' > data/p.txt && " + sys.argv[1] + " ingest data/p.txt --out data/p.eg", shell=True,
               capture_output=True)
for i in range(20):
    held.append(bytearray(b"z" * (50 << 20)))
    p, c, v = product(), ctl(), vm_stat()
    print("  product", mb(p), "sysctl", mb(c), "vm_stat", mb(v))
