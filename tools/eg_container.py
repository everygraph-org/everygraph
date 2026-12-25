#!/usr/bin/env python3
# SPDX-License-Identifier: Apache-2.0 OR MIT
"""An independent reader of the .eg container, written from docs/spec/eg-container.md
and, for the statistics of an adjacency, docs/spec/eg-adjacency.md § 3.3 alone, to show
that the specification is enough. Standard library only: BLAKE3 is not in
hashlib, so a plain implementation of it follows the reader (the `blake3` package is used
instead when installed).

    eg_container.py list FILE [--json]   the sections of the newest usable commit, with
                                         the graph identity, the column digests, the
                                         statistics of each adjacency and the results
    eg_container.py verify FILE          check every hash, every padding, the length
"""
import json
import struct
import sys

MAGIC, TOC_MAGIC, NONE = b"\x89EGRAPH\n", b"EGTOC\0\0\0", 0xFFFFFFFF


class Bad(Exception):
    """A rule of the specification is broken."""


def need(condition, what):
    if not condition:
        raise Bad(what)


def pad_end(offset, length):  # § 1
    return -(-(offset + length + 16) // 4096) * 4096


def header(block, index):  # § 2: (generation, index, required, toc offset, length, hash) or None
    if len(block) < 128 or block[:8] != MAGIC:
        return None  # absent
    if blake3(block[:96]) != block[96:128]:
        return None  # torn: the version of a block counts only when its hash matches
    order, major, minor = struct.unpack_from("<IHH", block, 8)
    if order == 0x0D0C0B0A or (order == 0x0A0B0C0D and major > 1):
        raise SystemExit(f"not readable here: byte order {order:#x}, version {major}.{minor}")
    generation, required, _optional, toc_offset, toc_len = struct.unpack_from("<5Q", block, 24)
    if order != 0x0A0B0C0D or major != 1 or generation == 0 or struct.unpack_from("<I", block, 16)[0] != index:
        return None  # not valid
    return generation, index, required, toc_offset, toc_len, block[64:96]


def entries(toc, toc_offset):  # § 4: [[name, kind, codec, offset, length, hash, provenance]]
    need(toc[:8] == TOC_MAGIC, "TOC magic")
    n, size, names_len = struct.unpack_from("<IIQ", toc, 8)
    need(size >= 72 and size % 8 == 0 and len(toc) == 32 + n * size + names_len, "TOC length")
    names, out, seen = toc[32 + n * size:], [], 0
    for i in range(n):
        kind, codec, _, offset, length = struct.unpack_from("<IHHQQ", toc, 32 + i * size)
        name_at, name_len, prov = struct.unpack_from("<III", toc, 32 + i * size + 56)
        need(kind and 1 <= name_len <= 1024 and name_at == seen, "entry name")
        need(not (kind == 1 and prov != NONE), "a provenance record with a provenance")
        need(offset % 4096 == 0 and offset >= 8192 and pad_end(offset, length) <= toc_offset, "offset")
        name, seen = names[seen:seen + name_len].decode(), seen + name_len
        need(not out or out[-1][0].encode() < name.encode(), "names unsorted")
        out.append([name, kind, codec, offset, length, toc[32 + i * size + 24:32 + i * size + 56], prov])
    need(seen == names_len, "name area")
    need(all(e[1] != 6 and not e[0].startswith("seg/") for e in out), "segments without the segments feature")
    spans = sorted((e[3], e[4]) for e in out)
    need(all(pad_end(*a) <= b[0] for a, b in zip(spans, spans[1:])), "sections overlap")
    for i, e in enumerate(out):
        if e[6] != NONE:
            need(e[6] < n and e[6] != i and out[e[6]][1] == 1, "provenance")
    for e in out:
        e[6] = out[e[6]][0] if e[6] != NONE else None
    return out


def open_container(f):  # § 7: two reads
    f.seek(0)
    head = f.read(4096 + 128)
    blocks = [h for h in (header(head[:128], 0), header(head[4096:], 1)) if h]
    if not blocks:
        raise SystemExit("no valid header block")
    blocks.sort(key=lambda h: (-h[0], h[1]))  # newest first; block 0 on a tie
    for position, (generation, _, required, toc_offset, toc_len, toc_hash) in enumerate(blocks):
        if required:  # § 10; bit 0 is `segments`, reserved
            raise SystemExit(f"needs unknown features {required:#x}" + (" (segments)" if required & 1 else ""))
        try:
            need(toc_offset % 4096 == 0 and toc_offset >= 8192 and 32 <= toc_len <= 16 << 20, "TOC")
            f.seek(toc_offset)
            toc = f.read(toc_len)
            need(len(toc) == toc_len and blake3(toc) == toc_hash, "TOC hash")
            # recovered: the block used is not the first in order (a tie included)
            return generation, position > 0, (toc_offset, toc_len), entries(toc, toc_offset)
        except (Bad, UnicodeDecodeError, struct.error) as e:
            print(f"warning: commit {generation} is unusable ({e})", file=sys.stderr)
    raise SystemExit("no usable table of contents")


def record(f, entry):  # § 6: the parameters of a provenance record, checked against its hash
    _, kind, codec, offset, length, h, _ = entry
    need(kind == 1 and codec == 0 and length <= 16 << 20, "a provenance record")
    f.seek(offset)
    data = f.read(length)
    need(len(data) == length and blake3(data) == h and data[:8] == b"EGPROV\0\0", "provenance record")
    need(len(data) >= 32 and struct.unpack_from("<I", data, 8)[0] == 1, "provenance record version")
    at = 32

    def take(n):
        nonlocal at
        need(at + n <= len(data), "provenance record length")
        at += n
        return data[at - n:at]

    def text():
        return take(struct.unpack("<I", take(4))[0]).decode()

    text(), text()  # engine, operation
    for _ in range(struct.unpack("<I", take(4))[0]):  # inputs
        text(), take(16), text(), take(struct.unpack("<I", take(4))[0])
    parameters = {}
    for _ in range(struct.unpack("<I", take(4))[0]):
        key = text()
        need(not parameters or max(parameters) < key, "parameter names in increasing order")
        parameters[key] = text()
    need(at == len(data), "provenance record length")
    return parameters


def parameter(f, by_name, record_name, key):  # a parameter of a record; None if it cannot be read
    try:
        return record(f, by_name[record_name]).get(key)
    except (Bad, struct.error, UnicodeDecodeError):
        return None


def digest(text):  # 64 lowercase hexadecimal digits, or None
    ok = isinstance(text, str) and len(text) == 64 and all(c in "0123456789abcdef" for c in text)
    return text if ok else None


def identity(f, found):  # § 6: the `graph` parameter of the out-adjacency's record, if made for its sections
    by_name = {e[0]: e for e in found}
    index = by_name.get("adjacency.out.index")
    if index is None:  # no graph: the identity of the graph of no node, undirected
        return blake3(b"EGGRAPH\0" + struct.pack("<QBQQ", 0, 0, 0, 0)).hex()
    data = by_name.get("adjacency.out.data")
    if index[6] is None or data is None:
        return None
    # The rows of each pair: a column of a graph that sums them, else its events, if any.
    summed = parameter(f, by_name, index[6], "duplicates") == "sum"
    counts = by_name.get("adjacency.out." + ("pair/arrow/edges" if summed else "events"))
    if summed and counts is None:
        return None
    # The record holds the identity only for the sections it was computed from.
    made_for = blake3(b"".join(e[5] for e in (index, data, counts) if e is not None)).hex()
    if parameter(f, by_name, index[6], "graph.sections") != made_for:
        return None
    return digest(parameter(f, by_name, index[6], "graph"))


def column_digests(f, found):  # § 6: `digest.<column section>` in each column's record
    by_name, out = {e[0]: e for e in found}, {}
    for e in found:
        if e[1] == 7 and e[6] is not None:
            value = parameter(f, by_name, e[6], "digest." + e[0]) or ""
            d, _, made_for = value.partition(" ")
            if digest(d) and made_for == e[5].hex():  # of the bytes the section holds
                out[e[0]] = d
    return out


DOMAINS, ROLES = ("nodes", "pairs", "levels", "rows", "one"), ("node", "group", "value")


def known(params):  # § 6: a descriptor in this version's vocabulary
    for k, v in params.items():
        if k.startswith("schema.column."):
            if k == "schema.column." or v not in ROLES:
                return False
        elif k.startswith("schema.") and not (k == "schema.domain" and v in DOMAINS):
            return False
    return True


def results(f, found):  # § 6: each result, its form, descriptor and facts
    by_name, out = {e[0]: e for e in found}, []
    for e in found:
        name = e[0][:-len(".provenance")] if e[0].endswith(".provenance") else e[0]
        if not name.startswith("results/") or name.count("/") != 2:
            continue
        if e[1] == 10:  # typed values: with parts (eg-communities.md), or the form before
            root = True
        elif e[1] == 1 and name != e[0] and name not in by_name:
            root = False
        else:
            continue
        try:
            need(not root or e[6] is not None, "a result with its record")
            params = record(f, by_name[e[6]] if root else e)
        except (Bad, struct.error, UnicodeDecodeError, KeyError):
            out.append({"name": name, "form": "damaged", "domain": None, "columns": {}, "facts": {}})
            continue
        if root:
            form = "parts" if any(n.startswith(name + "/") for n in by_name) else "values"
        elif "schema.domain" not in params:
            continue
        else:
            form = "columns" if known(params) else "unknown"
        column = "schema.column."
        out.append({
            "name": name,
            "form": form,
            "domain": params.get("schema.domain"),
            "columns": {k[len(column):]: v for k, v in params.items() if k.startswith(column)},
            "facts": {k[len("run."):]: v for k, v in params.items() if k.startswith("run.")},
        })
    return sorted(out, key=lambda r: r["name"])


STATS_FIELDS = ("nodes", "entries", "max_degree", "loops", "gap_bits", "hubs", "hub_lines")


def stats(f, entry, index, data):  # eg-adjacency.md § 3.3 and § 5: the counts of a `.stats` section; None to ignore it
    _, kind, codec, offset, length, _, _ = entry
    need(kind == 14 and codec == 0, "a .stats section")
    f.seek(index[3])
    head = f.read(48)
    need(head[:8] == b"EGADJIDX" and struct.unpack_from("<I", head, 8)[0] == 1, "an adjacency index")
    need(struct.unpack_from("<I", head, 12)[0] & ~2 == 0, "index flags")
    nodes, entries = struct.unpack_from("<QQ", head, 16)
    f.seek(offset)
    data_ = f.read(min(length, 1 << 16))
    need(len(data_) >= 16 and data_[:8] == b"EGADJSTA", ".stats magic")
    s = 0
    while -(-nodes // (1 << s)) > 1024:
        s += 1
    ranges = -(-nodes // (1 << s))
    version, flags = struct.unpack_from("<II", data_, 8)
    expected = 640 + 8 * ranges + (16 if version == 2 else 0)  # version 2 appends the in-lists
    if version not in (1, 2) or flags != 0 or length > expected:
        return None  # a version, flags or length this reader does not know
    need(length == expected, ".stats length")
    if data_[16:48] != blake3(index[5] + data[5]):
        return None  # counted from other sections
    counts = dict(zip(STATS_FIELDS, struct.unpack_from("<7Q", data_, 48)))
    shift, reserved = struct.unpack_from("<II", data_, 104)
    need((counts["nodes"], counts["entries"]) == (nodes, entries), ".stats nodes and entries")
    need(shift == s and reserved == 0, ".stats range size")
    lists = list(struct.unpack_from("<33Q", data_, 112))
    in_bucket = list(struct.unpack_from("<33Q", data_, 376))
    range_entries = list(struct.unpack_from(f"<{ranges}Q", data_, 640))
    need(sum(lists) == nodes and sum(in_bucket) == entries == sum(range_entries), ".stats sums")
    for k in range(33):
        low, high = (0, 0) if k == 0 else (1 << (k - 1), (1 << k) - 1)
        need(lists[k] * low <= in_bucket[k] <= lists[k] * high, ".stats bucket entries")
    top = max([k for k in range(33) if lists[k]], default=0)
    longest = counts["max_degree"]
    need(longest < 1 << 32 and longest.bit_length() == top, ".stats longest list")
    if top > 0:
        n_top = lists[top]
        need(longest + (n_top - 1) * (1 << (top - 1)) <= in_bucket[top] <= n_top * longest, ".stats last bucket")
    loops, gap_bits = counts["loops"], counts["gap_bits"]
    need(loops <= entries and entries <= gap_bits + loops and gap_bits <= 32 * entries, ".stats loops and gap bits")
    hubs, hub_lines = counts["hubs"], counts["hub_lines"]
    need(hubs <= nodes and -(-hubs // 16) <= hub_lines <= min(hubs, -(-nodes // 16)), ".stats hubs")
    in_max = in_data = None
    if version == 2:
        in_max, in_data = struct.unpack_from("<QQ", data_, 640 + 8 * ranges)
        need((in_max == 0) == (entries == 0) and in_max <= min(nodes, entries) and in_max * nodes >= entries,
             ".stats longest in-list")
        control = (-(-entries // 4), (entries + 3 * min(nodes, entries)) // 4)
        need(entries + control[0] <= in_data <= 4 * entries + control[1], ".stats in-lists' data bytes")
    return dict(counts, range_nodes=1 << s, lists=lists, bucket_entries=in_bucket, range_entries=range_entries,
                in_max_degree=in_max, in_data_bytes=in_data)


def adjacency_stats(f, found):  # the counts of each `<adjacency>.stats`; None unless its sections are whole and it is one to use
    by_name, out = {e[0]: e for e in found}, {}
    for e in found:
        if e[1] == 14 and e[0].endswith(".stats"):
            base = e[0][:-len(".stats")]
            index, data = by_name.get(base + ".index"), by_name.get(base + ".data")
            whole = index is not None and data is not None and index[1] == 2 and verify(f, index) and verify(f, e)
            try:
                out[base] = stats(f, e, index, data) if whole else None
            except (Bad, struct.error):
                out[base] = None
    return out


def zeros(f, start, end):  # the bytes start..end exist and are zero
    f.seek(start)
    return f.read(end - start) == bytes(end - start)


def verify(f, entry):  # § 7: the hash of the stored bytes, and zero padding
    _, _, _, offset, length, h, _ = entry
    f.seek(offset)
    return blake3(f.read(length)) == h and zeros(f, offset + length, pad_end(offset, length))


# BLAKE3, hash mode, 32-byte output (https://github.com/BLAKE3-team/BLAKE3-specs).
IV = (0x6A09E667, 0xBB67AE85, 0x3C6EF372, 0xA54FF53A, 0x510E527F, 0x9B05688C, 0x1F83D9AB, 0x5BE0CD19)
PERM = (2, 6, 3, 10, 7, 0, 4, 13, 1, 11, 12, 5, 9, 14, 15, 8)
START, END, PARENT, ROOT, M = 1, 2, 4, 8, 0xFFFFFFFF


def compress(cv, m, counter, length, flags):
    v = list(cv) + list(IV[:4]) + [counter & M, counter >> 32, length, flags]

    def g(a, b, c, d, x, y):
        v[a] = (v[a] + v[b] + x) & M; v[d] = ((v[d] ^ v[a]) >> 16 | (v[d] ^ v[a]) << 16) & M
        v[c] = (v[c] + v[d]) & M; v[b] = ((v[b] ^ v[c]) >> 12 | (v[b] ^ v[c]) << 20) & M
        v[a] = (v[a] + v[b] + y) & M; v[d] = ((v[d] ^ v[a]) >> 8 | (v[d] ^ v[a]) << 24) & M
        v[c] = (v[c] + v[d]) & M; v[b] = ((v[b] ^ v[c]) >> 7 | (v[b] ^ v[c]) << 25) & M

    for r in range(7):
        g(0, 4, 8, 12, m[0], m[1]); g(1, 5, 9, 13, m[2], m[3]); g(2, 6, 10, 14, m[4], m[5])
        g(3, 7, 11, 15, m[6], m[7]); g(0, 5, 10, 15, m[8], m[9]); g(1, 6, 11, 12, m[10], m[11])
        g(2, 7, 8, 13, m[12], m[13]); g(3, 4, 9, 14, m[14], m[15])
        m = [m[i] for i in PERM]
    return [v[i] ^ v[i + 8] for i in range(8)]


def blake3_pure(data):
    chunks = [data[i:i + 1024] for i in range(0, len(data), 1024)] or [b""]
    stack = []
    for ci, chunk in enumerate(chunks):
        cv, blocks = IV, [chunk[i:i + 64] for i in range(0, len(chunk), 64)] or [b""]
        for bi, block in enumerate(blocks):
            flags = (START if bi == 0 else 0) | (END if bi == len(blocks) - 1 else 0)
            node = (cv, struct.unpack("<16I", block.ljust(64, b"\0")), ci, len(block), flags)
            cv = compress(*node)
        if ci < len(chunks) - 1:  # a finished chunk that is not the last: merge
            t = ci + 1
            while t % 2 == 0:
                cv = compress(IV, stack.pop() + cv, 0, 64, PARENT)
                t //= 2
            stack.append(cv)
    while stack:
        node = (IV, stack.pop() + compress(*node), 0, 64, PARENT)
    cv, m, counter, length, flags = node
    return struct.pack("<8I", *compress(cv, m, counter, length, flags | ROOT))


try:
    from blake3 import blake3 as _fast

    def blake3(data):
        return _fast(data).digest()
except ImportError:
    blake3 = blake3_pure


def main(argv):
    if len(argv) < 3 or argv[1] not in ("list", "verify"):
        raise SystemExit(__doc__)
    with open(argv[2], "rb") as f:
        generation, recovered, (toc_offset, toc_len), found = open_container(f)
        if argv[1] == "verify":
            bad = [e[0] for e in found if not verify(f, e)]
            if not zeros(f, toc_offset + toc_len, pad_end(toc_offset, toc_len)):
                bad.append("(table of contents padding, or the file ends inside it)")
            print(f"{len(found)} sections, {len(bad)} damaged" + "".join(f"\nDAMAGED {n}" for n in bad))
            return 1 if bad else 0
        graph, columns, counts = identity(f, found), column_digests(f, found), adjacency_stats(f, found)
        stored = results(f, found)
    keys = ("name", "kind", "codec", "offset", "length", "hash", "provenance")
    rows = [dict(zip(keys, e[:5] + [e[5].hex(), e[6]])) for e in found]
    if "--json" in argv:
        print(json.dumps({"generation": generation, "recovered": recovered, "identity": graph, "columns": columns, "stats": counts, "results": stored, "sections": rows}))
    else:
        print(f"commit {generation}, {len(rows)} sections")
        for r in rows:
            print(f"{r['offset']:>12} {r['length']:>12}  kind {r['kind']:#x} codec {r['codec']}  {r['hash'][:16]}  {r['name']}")
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv))
