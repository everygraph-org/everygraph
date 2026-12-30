#!/usr/bin/env python3
# SPDX-License-Identifier: Apache-2.0 OR MIT
"""An independent reader of the .eg container, written from docs/spec/eg-container.md
and, for an adjacency and its statistics, docs/spec/eg-adjacency.md alone, to show
that the specification is enough. Standard library only: neither BLAKE3 nor XXH3 is in
hashlib, so a plain implementation of each follows the reader (the packages `blake3` and
`xxhash` are used instead when installed).

    eg_container.py list FILE [--json]   the sections of the newest usable commit, with
                                         the graph identity, the column digests, the
                                         statistics of each adjacency and the results
    eg_container.py verify FILE          check every hash, every padding, the length
"""
import json
import struct
import sys

MAGIC, TOC_MAGIC, NONE = b"\x89EGRAPH\n", b"EGTOC\0\0\0", 0xFFFFFFFF
FORMAT = (0, 3)  # § 10: the one number of the format that this reads


class Bad(Exception):
    """A rule of the specification is broken."""


def need(condition, what):
    if not condition:
        raise Bad(what)


def pad_end(offset, length):  # § 1: of the table of contents
    return -(-(offset + length + 16) // 4096) * 4096


def checks(offset, length):  # § 3.1: where the values of the blocks start, those of the pages, the padded end
    values = -(-(offset + length + 16) // 8) * 8
    pages = values + 8 * -(-length // 4096)
    end = pages + 8 * -(-(pages - values) // 4096)
    return values, pages, end, -(-end // 4096) * 4096


def values(data):  # § 3.1: the values of the blocks of `data`
    return b"".join(xxh3(data[i:i + 4096]).to_bytes(8, "little") for i in range(0, len(data), 4096))


def header(block, index):  # § 2: (generation, index, required, toc offset, length, hash) or None
    if len(block) < 128 or block[:8] != MAGIC:
        return None  # absent
    if blake3(block[:96]) != block[96:128]:
        return None  # torn: the version of a block counts only when its hash matches
    order, *number = struct.unpack_from("<IHH", block, 8)
    if order == 0x0D0C0B0A:
        raise SystemExit("a big-endian file")
    if order == 0x0A0B0C0D and tuple(number) != FORMAT:
        raise SystemExit("the file has format {}.{}, and this reads format {}.{} only".format(*number, *FORMAT))
    generation, required, _optional, toc_offset, toc_len = struct.unpack_from("<5Q", block, 24)
    if order != 0x0A0B0C0D or generation == 0 or struct.unpack_from("<I", block, 16)[0] != index:
        return None  # not valid
    return generation, index, required, toc_offset, toc_len, block[64:96]


def entries(toc, toc_offset):  # § 4: [[name, kind, codec, offset, length, hash, provenance, hash of the values]]
    need(toc[:8] == TOC_MAGIC, "TOC magic")
    n, size, names_len = struct.unpack_from("<IIQ", toc, 8)
    need(size == 80 and len(toc) == 32 + n * size + names_len, "TOC length")
    names, out, seen = toc[32 + n * size:], [], 0
    for i in range(n):
        kind, codec, _, offset, length = struct.unpack_from("<IHHQQ", toc, 32 + i * size)
        name_at, name_len, prov = struct.unpack_from("<III", toc, 32 + i * size + 56)
        need(kind and 1 <= name_len <= 1024 and name_at == seen, "entry name")
        need(not (kind == 1 and prov != NONE), "a provenance record with a provenance")
        need(offset % 4096 == 0 and offset >= 8192 and checks(offset, length)[3] <= toc_offset, "offset")
        name, seen = names[seen:seen + name_len].decode(), seen + name_len
        need(not out or out[-1][0].encode() < name.encode(), "names unsorted")
        out.append([name, kind, codec, offset, length, toc[32 + i * size + 24:32 + i * size + 56], prov, *struct.unpack_from("<Q", toc, 32 + i * size + 72)])
    need(seen == names_len, "name area")
    need(all(e[1] != 6 and not e[0].startswith("seg/") for e in out), "segments without the segments feature")
    spans = sorted((e[3], e[4]) for e in out)
    need(all(checks(*a)[3] <= b[0] for a, b in zip(spans, spans[1:])), "sections overlap")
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
    _, kind, codec, offset, length, h, *_ = entry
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


def descriptor(params):  # § 6: the domain and the role of each column, or (None, {}) without a domain
    domain, prefix = params.get("schema.domain"), "schema.column."
    if domain is None:
        return None, {}
    columns = {k[len(prefix):]: v for k, v in params.items() if k.startswith(prefix)}
    others = {k for k in params if k.startswith("schema.") and not k.startswith(prefix)} - {"schema.domain"}
    need(domain in DOMAINS and not others, "the domain")
    need(columns and "" not in columns and all(role in ROLES for role in columns.values()), "the columns")
    need(domain != "rows" or "node" in columns.values(), "rows without a node")
    return domain, columns


def results(f, found):  # § 6: each result, its form, descriptor and facts
    by_name, out = {e[0]: e for e in found}, []
    for e in found:
        name = e[0][:-len(".provenance")] if e[0].endswith(".provenance") else e[0]
        if not name.startswith("results/") or name.count("/") != 2:
            continue
        if e[1] == 10:  # typed values with parts (eg-communities.md)
            root = True
        elif e[1] == 1 and name != e[0] and name not in by_name:
            root = False
        else:
            continue
        try:
            need(not root or e[6] is not None, "a result with its record")
            params = record(f, by_name[e[6]] if root else e)
            domain, columns = descriptor(params)
        except (Bad, struct.error, UnicodeDecodeError, KeyError):
            out.append({"name": name, "form": "damaged", "domain": None, "columns": {}, "facts": {}})
            continue
        if not root and domain is None:
            continue
        out.append({
            "name": name,
            "form": "parts" if root else "columns",
            "domain": domain,
            "columns": columns,
            "facts": {k[len("run."):]: v for k, v in params.items() if k.startswith("run.")},
        })
    return sorted(out, key=lambda r: r["name"])


def record_of_long(v, d, record):  # eg-adjacency.md § 1.2: the entries of a list of 16 or more
    out, at, x = [], -(-d // 4), v
    for j in range(d):
        size = (record[j // 4] >> 2 * (j % 4) & 3) + 1
        w = int.from_bytes(record[at:at + size], "little")
        at += size
        x += (w >> 1 ^ -(w & 1)) if j == 0 else w + 1
        out.append(x % (1 << 32))
    need(at == len(record), f"node {v}: a record that does not end where the index says")
    return out


def width(v, list_):  # eg-adjacency.md § 1.1: the bytes of each entry of a short list
    ends = (list_[0] - v, list_[-1] - v)
    return next((w for w in (1, 2, 3) if all(-(1 << 8 * w - 1) <= x < 1 << 8 * w - 1 for x in ends)), 4)


def adjacency(index, data):  # eg-adjacency.md § 1, § 3 and § 5: the lists, and whether there are events
    need(len(index) >= 64 and index[:8] == b"EGADJIDX", "index magic")
    version, flags, n, entries, data_bytes, units = struct.unpack_from("<II4Q", index, 8)
    need(version == 2, f"index version {version}")
    need(flags & ~2 == 0 and n < 1 << 32 and index[48:64] == bytes(16), "index header")
    count = -(-n // 48)
    table = 64 * (count + 2)
    need(len(index) == table + 4 * units and len(data) == data_bytes, "the length of the index or the data")
    out, at, before, first = [], 0, 0, 0  # the lists; the bytes, entries and units of the lines before
    for line in range(count + 1):
        low, high = struct.unpack_from("<QQ", index, 64 * (line + 1))
        codes = index[64 * (line + 1) + 16:64 * (line + 2)]
        place, wide = low & (1 << 48) - 1, high >> 47 & 1
        need(high & (1 << 47) - 1 == before and low >> 48 | high >> 48 << 16 == first, f"line {line}: its start")
        if line == count:
            need((place, before, first) == (at, entries, units) == (data_bytes, entries, units), "the last line")
            need(not wide and codes == bytes(48), "the last line")
            break
        need(codes[min(48, n - 48 * line):].count(0) == max(0, 48 * (line + 1) - n), "a node byte past the last node")
        size, long, longs = 16 if wide else 4, 0, codes.count(0x80)
        need(4 * first + size * longs <= 4 * units, f"line {line}: its items")
        items = [struct.unpack_from("<QQ" if wide else "<HH", index, table + 4 * first + size * j) for j in range(longs)]
        need(wide == bool(items and max(items[-1][0], items[0][1]) >= 1 << 16), f"line {line}: the size of its items")
        need(place - (items[0][1] if items else 0) == at, f"line {line}: its place")
        long_entries, items, at = 0, items + [(0, 0)], place
        for v, code in zip(range(48 * line, n), codes):
            if code == 0x80:
                (total, back), (_, end) = items[long:long + 2]
                d, long, long_entries = total - long_entries, long + 1, total
                need(16 <= d < 1 << 32 and d + -(-d // 4) <= back - end <= 4 * d + -(-d // 4), f"node {v}: a long list")
                out.append(record_of_long(v, d, data[place - back:place - end]))
            else:
                need(code == 0 or 4 <= code < 64, f"node {v}: a node byte")
                d, w = code >> 2, (code & 3) + 1
                raw, at = data[at:at + d * w], at + d * w
                need(len(raw) == d * w, f"node {v}: past the data")
                list_ = [(v + int.from_bytes(raw[j:j + w], "little", signed=True)) % (1 << 32) for j in range(0, d * w, w)]
                need(all(a < b for a, b in zip(list_, list_[1:])), f"node {v}: a list that does not increase")
                need(d == 0 or width(v, list_) == w, f"node {v}: a width that is not the fewest bytes")
                out.append(list_)
            before += d
        first += longs * size // 4
    return out, bool(flags)


def counted(record, nodes, entries, sections):  # eg-adjacency.md § 3.3 and § 5: a record of version 3; None to ignore it
    need(len(record) >= 16 and record[:8] == b"EGADJSTA", ".stats magic")
    shift = next(s for s in range(33) if -(-nodes >> s) <= 1024)
    ranges = -(-nodes >> shift)
    if struct.unpack_from("<II", record, 8) != (3, 0) or len(record) > 656 + 8 * ranges:
        return None  # a version, flags or length this reader does not know
    need(len(record) == 656 + 8 * ranges, ".stats length")
    if record[16:48] != sections:
        return None  # counted from other sections
    names = ("nodes", "entries", "max_degree", "loops", "gap_bits", "hubs", "hub_groups", "in_max_degree", "in_data_bytes")
    c = dict(zip(names, struct.unpack_from("<9Q", record, 48)))
    lists, in_bucket, in_range = (list(struct.unpack_from(f"<{k}Q", record, at)) for k, at in ((33, 128), (33, 392), (ranges, 656)))
    need((c["nodes"], c["entries"]) == (nodes, entries), ".stats nodes and entries")
    need(struct.unpack_from("<II", record, 120) == (shift, 0), ".stats range size")
    need(sum(lists) == nodes and sum(in_bucket) == entries == sum(in_range), ".stats sums")
    need(all(n * (1 << k >> 1) <= e <= n * ((1 << k) - 1) for k, (n, e) in enumerate(zip(lists, in_bucket))), ".stats buckets")
    top, longest = max([k for k in range(33) if lists[k]], default=0), c["max_degree"]
    need(longest < 1 << 32 and longest.bit_length() == top, ".stats longest list")
    need(top == 0 or longest + (lists[top] - 1) * (1 << top - 1) <= in_bucket[top] <= lists[top] * longest, ".stats last bucket")
    need(c["loops"] <= entries <= c["gap_bits"] + c["loops"] and c["gap_bits"] <= 32 * entries, ".stats loops and gap bits")
    need(c["hubs"] <= nodes and -(-c["hubs"] // 16) <= c["hub_groups"] <= min(c["hubs"], -(-nodes // 16)), ".stats hubs")
    longest = c["in_max_degree"]
    need((longest == 0) == (entries == 0) and longest <= min(nodes, entries) and longest * nodes >= entries, ".stats longest in-list")
    least, most = (-(-longest // 4), 5 * entries // 17) if longest > 15 else (0, 0)
    need(entries + least <= c["in_data_bytes"] <= 4 * entries + most, ".stats in-lists' data bytes")
    return dict(c, range_nodes=1 << shift, lists=lists, bucket_entries=in_bucket, range_entries=in_range)


def stats(f, entry, index, data):  # eg-adjacency.md § 3.3: the counts of a `.stats` section; None to ignore it
    _, kind, codec, offset, length, *_ = entry
    need(kind == 14 and codec == 0, "a .stats section")
    f.seek(index[3])
    head = f.read(64)
    need(head[:8] == b"EGADJIDX" and struct.unpack_from("<I", head, 8)[0] == 2, "an adjacency index")
    f.seek(offset)
    return counted(f.read(min(length, 1 << 16)), *struct.unpack_from("<QQ", head, 16), blake3(index[5] + data[5]))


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


def verify(f, entry):  # § 7: the hash of the stored bytes, the values of its blocks and of their pages, zero padding
    _, _, _, offset, length, h, _, of_values = entry
    blocks, pages, end, padded = checks(offset, length)
    f.seek(offset)
    data = f.read(length)
    if blake3(data) != h or not zeros(f, offset + length, blocks) or not zeros(f, end, padded):
        return False
    f.seek(blocks)
    stored = f.read(end - blocks)
    first, second = stored[:pages - blocks], stored[pages - blocks:]
    return first == values(data) and second == values(first) and xxh3(second) == of_values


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


# XXH3, 64 bits, seed 0 (https://github.com/Cyan4973/xxHash/blob/dev/doc/xxhash_spec.md).
SECRET = bytes.fromhex(
    "b8fe6c3923a44bbe7c01812cf721ad1cded46de9839097db7240a4a4b7b3671fcb79e64eccc0e578825ad07dccff7221"
    "b8084674f743248ee03590e6813a264c3c2852bb91c300cb88d0658b1b532ea371644897a20df94e3819ef46a9deacd8"
    "a8fa763fe39c343ff9dcbbc7c70b4f1d8a51e04bcdb45931c89f7ec9d9787364eac5ac8334d3ebc3c581a0fffa1363eb"
    "170ddd51b7f0da49d316552629d4689e2b16be587d47a1fc8ff8b8d17ad031ce45cb3a8f95160428afd7fbcabb4b407e"
)
P32 = (0x9E3779B1, 0x85EBCA77, 0xC2B2AE3D)
P64 = (0x9E3779B185EBCA87, 0xC2B2AE3D27D4EB4F, 0x165667B19E3779F9, 0x85EBCA77C2B2AE63, 0x27D4EB2F165667C5)
PMX1, PMX2, M64 = 0x165667919E3779F9, 0x9FB21C651E98DF25, (1 << 64) - 1


def u32(b, at):
    return struct.unpack_from("<I", b, at)[0]


def u64(b, at):
    return struct.unpack_from("<Q", b, at)[0]


def fold(a, b):  # the two halves of the product, xored
    return (a * b & M64) ^ (a * b >> 64)


def avalanche(h):
    h = (h ^ h >> 37) * PMX1 & M64
    return h ^ h >> 32


def avalanche64(h):  # that of XXH64
    h = (h ^ h >> 33) * P64[1] & M64
    h = (h ^ h >> 29) * P64[2] & M64
    return h ^ h >> 32


def mix16(b, at, secret):
    return fold(u64(b, at) ^ u64(SECRET, secret), u64(b, at + 8) ^ u64(SECRET, secret + 8))


def accumulate(acc, b, at, secret):  # one stripe of 64 bytes
    lanes, keys = struct.unpack_from("<8Q", b, at), struct.unpack_from("<8Q", SECRET, secret)
    for i in range(8):
        k = lanes[i] ^ keys[i]
        acc[i ^ 1] += lanes[i]
        acc[i] += (k & M) * (k >> 32)


def xxh3_pure(b):
    n = len(b)
    if n == 0:
        return avalanche64(u64(SECRET, 56) ^ u64(SECRET, 64))
    if n <= 3:
        c = b[0] << 16 | b[n >> 1] << 24 | b[n - 1] | n << 8
        return avalanche64(c ^ u32(SECRET, 0) ^ u32(SECRET, 4))
    if n <= 8:
        x = (u32(b, n - 4) + (u32(b, 0) << 32)) ^ u64(SECRET, 8) ^ u64(SECRET, 16)
        x ^= (x << 49 | x >> 15) & M64 ^ (x << 24 | x >> 40) & M64
        x = x * PMX2 & M64
        x = (x ^ (x >> 35) + n) * PMX2 & M64
        return x ^ x >> 28
    if n <= 16:
        low = u64(b, 0) ^ u64(SECRET, 24) ^ u64(SECRET, 32)
        high = u64(b, n - 8) ^ u64(SECRET, 40) ^ u64(SECRET, 48)
        return avalanche(n + int.from_bytes(low.to_bytes(8, "big"), "little") + high + fold(low, high) & M64)
    if n <= 128:
        h = n * P64[0]
        for i in range((n - 1) // 32, -1, -1):
            h += mix16(b, 16 * i, 32 * i) + mix16(b, n - 16 * (i + 1), 32 * i + 16)
        return avalanche(h & M64)
    if n <= 240:
        h = avalanche(n * P64[0] + sum(mix16(b, 16 * i, 16 * i) for i in range(8)) & M64)
        h += sum(mix16(b, 16 * i, 16 * (i - 8) + 3) for i in range(8, n // 16)) + mix16(b, n - 16, 136 - 17)
        return avalanche(h & M64)
    acc = [P32[2], P64[0], P64[1], P64[2], P64[3], P32[1], P64[4], P32[0]]
    for i in range((n - 1) // 64):
        accumulate(acc, b, 64 * i, 8 * (i % 16))
        if i % 16 == 15:
            for j in range(8):
                a = acc[j] & M64
                acc[j] = (a ^ a >> 47 ^ u64(SECRET, 128 + 8 * j)) * P32[0] & M64
    accumulate(acc, b, n - 64, 192 - 64 - 7)
    acc = [a & M64 for a in acc]
    h = n * P64[0] + sum(fold(acc[2 * j] ^ u64(SECRET, 11 + 16 * j), acc[2 * j + 1] ^ u64(SECRET, 19 + 16 * j)) for j in range(4))
    return avalanche(h & M64)


try:
    from xxhash import xxh3_64_intdigest as xxh3
except ImportError:
    xxh3 = xxh3_pure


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
