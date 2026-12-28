#!/usr/bin/env python3
# SPDX-License-Identifier: Apache-2.0 OR MIT
"""The adjacency check: a writer and a reader in plain Python against the product's.

Both are written from docs/spec/eg-adjacency.md alone: the writer (§ 1 and § 3) is here, the
reader is `adjacency` and `counted` of tools/eg_container.py. `everygraph-io`'s example
`adjacency_sample` encodes the same graphs, and for each of them:

- the index and the data are the same bytes, and the reader gives the lists back;
- the `.stats` section (§ 3.3) holds the counts that a count of the lists gives, where each
  neighbour is a node of the graph;
- on some small ones, the reader refuses the index with any one bit changed, but for two that
  leave every list as it was: the flag that says that there are events, and a number of nodes
  that has more or fewer empty lists at the end. The hash of the section finds these.

The graphs end on both sides of the end of a line (0, 1, 47, 48, 49 and 95 to 97 nodes), with
lists of 0, 1, 4, 5, 8, 9, 15, 16 and 17 entries; the differences of a short list lie at the ends
of 1, 2 and 3 bytes and at 2^31, and the targets at 0 and 2^32 - 1; the long lists of a line come
to 65,535 and 65,536 entries and bytes; and some graphs are random, from a fixed seed.

Usage: python3 tools/check_adjacency_python.py
       (from anywhere; needs cargo and python3, nothing else)
Exit status 0 if the check passes, 1 otherwise.
"""

import importlib.util
import pathlib
import random
import shutil
import struct
import subprocess
import sys

ROOT = pathlib.Path(__file__).resolve().parent.parent
WORK = ROOT / "target" / "adjacency-python"
SAMPLE = ["cargo", "run", "--quiet", "--locked", "-p", "everygraph-io", "--example", "adjacency_sample", "--"]

spec = importlib.util.spec_from_file_location("eg_container", ROOT / "tools" / "eg_container.py")
eg = importlib.util.module_from_spec(spec)
spec.loader.exec_module(eg)


def record(v, x):  # § 1.2
    difference = (x[0] - v + (1 << 31)) % (1 << 32) - (1 << 31)
    words = [(difference << 1 ^ difference >> 31) % (1 << 32)] + [b - a - 1 for a, b in zip(x, x[1:])]
    sizes = [max(1, (w.bit_length() + 7) // 8) for w in words] + [1] * (-len(x) % 4)
    control = bytes(sum((s - 1) << 2 * k for k, s in enumerate(sizes[i:i + 4])) for i in range(0, len(sizes), 4))
    return control + b"".join(w.to_bytes(s, "little") for w, s in zip(words, sizes))


def encode(lists):  # § 1 and § 3: the index and the data
    data, lines, table, entries = bytearray(), bytearray(), bytearray(), 0

    def line(wide, codes):
        first = len(table) // 4
        assert len(data) < 1 << 48 and entries < 1 << 47 and first < 1 << 32
        words = len(data) | (first & 0xFFFF) << 48, entries | wide << 47 | (first >> 16) << 48
        lines.extend(struct.pack("<QQ", *words) + codes.ljust(48, b"\0"))

    for start in range(0, len(lists), 48):
        nodes = list(enumerate(lists[start:start + 48], start))
        long, items, total = [], [], 0
        for v, x in nodes:
            if len(x) > 15:
                total += len(x)
                items.append((total, len(data)))
                data.extend(record(v, x))
        items = [(total, len(data) - at) for total, at in items]
        wide = bool(items and (items[-1][0] > 0xFFFF or items[0][1] > 0xFFFF))
        widths = [eg.width(v, x) if 0 < len(x) <= 15 else 0 for v, x in nodes]
        line(wide, bytes(0x80 if len(x) > 15 else len(x) << 2 | max(w - 1, 0) for (_, x), w in zip(nodes, widths)))
        for item in items:
            table.extend(struct.pack("<QQ" if wide else "<HH", *item))
        for (v, x), w in zip(nodes, widths):
            if w:
                data.extend(b"".join(((t - v) % (1 << 32)).to_bytes(4, "little")[:w] for t in x))
        entries += sum(len(x) for _, x in nodes)
    line(0, b"")
    header = struct.pack("<8sII4Q16x", b"EGADJIDX", 2, 0, len(lists), entries, len(data), len(table) // 4)
    return bytes(header + lines + table), bytes(data)


def count(lists):  # § 3.3: every count of a record, from the lists
    n, entries = len(lists), sum(map(len, lists))
    inward = [[] for _ in lists]
    for v, x in enumerate(lists):
        for t in x:
            inward[t].append(v)
    gaps = [abs(b - a) for v, x in enumerate(lists) for a, b in zip([v] + x, x)]
    hubs = [v for v, x in enumerate(lists) if len(x) * n > entries]
    per = next(1 << s for s in range(33) if -(-n >> s) <= 1024)
    buckets = [[len(x) for x in lists if len(x).bit_length() == k] for k in range(33)]
    return {
        "nodes": n, "entries": entries, "max_degree": max(map(len, lists), default=0),
        "loops": sum(v in x for v, x in enumerate(lists)), "gap_bits": sum(g.bit_length() for g in gaps),
        "hubs": len(hubs), "hub_groups": len({v // 16 for v in hubs}),
        "in_max_degree": max(map(len, inward), default=0), "in_data_bytes": len(encode(inward)[1]),
        "range_nodes": per, "lists": [len(b) for b in buckets], "bucket_entries": [sum(b) for b in buckets],
        "range_entries": [sum(map(len, lists[i:i + per])) for i in range(0, n, per)],
    }


def graphs():
    degrees = (0, 1, 4, 5, 8, 9, 15, 16, 17)
    for n in (0, 1, 47, 48, 49, 95, 96, 97):
        for shift in range(len(degrees)):
            yield [[(v + 3 * j) % 200 for j in range(degrees[(v + shift) % 9])] for v in range(n)]
            # The same degrees, and every neighbour a node.
            yield [sorted((v + 5 * j) % n for j in range(min(n // 5, degrees[(v + shift) % 9]))) for v in range(n)]
    # Differences at the ends of each width, below the node and above it, first and last.
    for far in (1 << 7, 1 << 15, 1 << 23, 1 << 31):
        lists = [[] for _ in range(min(far, 1 << 15) + 40)]
        for off in range(-3, 4):
            for x in (len(lists) - far + off, len(lists) + far + off):
                if 0 <= x < 1 << 32:
                    lists.append([x])
            v = len(lists)
            lists.append(sorted({v, v + far + off}))
            lists.append(sorted({max(v + 1 - far + off, 0), v + 1}))
            lists.append(list(range(v + 2 + far + off, v + 18 + far + off)))
        yield lists
    yield [[0, (1 << 32) - 1], [(1 << 32) - 1], [0], [j << 28 for j in range(15)], [j << 27 for j in range(32)]]
    # One byte an entry and one for each four: 52,428 entries take 65,535 bytes.
    for d in (52_427, 52_428, 52_429, 65_535, 65_536):
        yield [[1], list(range(d)), [], [2, 9]]
        yield [[1], list(range(d)), list(range(3, 20)), [2, 9]]
    rng = random.Random(1049)
    for k in range(300):
        n = rng.randrange(200)
        ids = max(n, 1) if k % 2 else 1 << rng.randrange(1, 33)
        yield [sorted({rng.randrange(ids) for _ in range(rng.choice((0, 1, 3, 9, 15, 17, 40)))}) for _ in range(n)]


def main():
    shutil.rmtree(WORK, ignore_errors=True)
    WORK.mkdir(parents=True)
    all_graphs = [[sorted(x) for x in lists] for lists in graphs()]
    words = [w for lists in all_graphs for x in [[len(lists)]] + [[len(x), *x] for x in lists] for w in x]
    (WORK / "graphs").write_bytes(struct.pack(f"<{len(words)}I", *words))
    subprocess.run([*SAMPLE, WORK / "graphs", WORK / "out"], cwd=ROOT, check=True)
    out, at = (WORK / "out").read_bytes(), 0
    counts = damaged = 0
    for number, lists in enumerate(all_graphs):
        sections = []
        for _ in range(3):
            length = struct.unpack_from("<Q", out, at)[0]
            sections.append(out[at + 8:at + 8 + length])
            at += 8 + length
        index, data, stats = sections
        what = f"graph {number}, {len(lists)} nodes"
        if encode(lists) != (index, data):
            raise SystemExit(f"FAILED: {what}: the two writers differ")
        if eg.adjacency(index, data) != (lists, False):
            raise SystemExit(f"FAILED: {what}: the reader gives other lists")
        if all(t < len(lists) for x in lists for t in x):
            read = eg.counted(stats, len(lists), sum(map(len, lists)), bytes([7]) * 32)
            if read != count(lists):
                raise SystemExit(f"FAILED: {what}: the statistics differ: {read} and {count(lists)}")
            counts += 1
        if number % 40 == 3 and len(lists) < 200:
            for bit in range(8 * len(index)):
                other = bytearray(index)
                other[bit // 8] ^= 1 << bit % 8
                try:
                    read, _ = eg.adjacency(bytes(other), data)
                except eg.Bad:
                    damaged += 1
                    continue
                n = min(len(read), len(lists))
                if read[:n] != lists[:n] or any(read[n:] + lists[n:]) or bit // 8 not in (12, 16):
                    raise SystemExit(f"FAILED: {what}: bit {bit} of the index changed unseen")
    if at != len(out):
        raise SystemExit("FAILED: the example wrote more than the graphs")
    print(f"ok: {len(all_graphs)} graphs have the same bytes from both writers and read back")
    print(f"ok: {counts} of them have the same statistics; {damaged} changed bits of an index were refused")
    shutil.rmtree(WORK)
    return 0


if __name__ == "__main__":
    sys.exit(main())
