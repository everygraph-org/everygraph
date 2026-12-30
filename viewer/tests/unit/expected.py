# SPDX-License-Identifier: Apache-2.0 OR MIT
"""What `tools/egmap.py` says of maps, whole and damaged, to hold the viewer's reader to it.
One line of JSON for each; a refusal is `{"error": …}` in the place of the value.

- `{"map": NAME, "dump": …}` for a map that breaks no rule: its whole dump.
- `{"map": NAME, …}` for a map of the fixtures that breaks a rule, and with `"patch":
  [OFFSET, BASE64]` for one of them with other bytes there:
  `error` when the open refuses it, else `names` of its arrays and the `tiles` and `arrays`,
  each asked for alone, and with a search of its nodes `search`, all names in its order. The
  viewer never makes the whole-file check, so what only that check sees is no refusal here. Of
  a patched map, what the patch did not change is left out.
- `{"part": KIND, "map": NAME, "bytes": BASE64, "is": …}` for one part alone: a `payload`, a
  `tile` (a payload in that map), a `directory`, or the `metadata` of that map.
- `{"ids": [[Z, X, Y, ID], …]}`: ids of tiles.

The damage is drawn from fixed seeds. It puts a value at the edge of a rule in one field, so
that a test that is off by one, or not there, reads what this reader refuses.

With `each`, only the first two, of every file of the directory whatever its name: the first
of one that breaks no rule, the second of any other.

Usage: python3 -I expected.py EGMAP_PY DIRECTORY [each]
"""

import base64
import copy
import gzip
import importlib.util
import json
import pathlib
import random
import struct
import sys
import zlib

spec = importlib.util.spec_from_file_location("egmap", sys.argv[1])
egmap = importlib.util.module_from_spec(spec)
spec.loader.exec_module(egmap)
MAPS = pathlib.Path(sys.argv[2])
# How many damaged ones of each kind for each map.
DAMAGED = 250


def say(**line):
    print(json.dumps(line, separators=(",", ":")))


def tried(read):
    try:
        return read()
    except egmap.EgmapError as e:
        return {"error": str(e)}


def b64(data):
    return base64.b64encode(data).decode()


# What is read, item by item.

def place(tid):
    """The tile of an id: a square of 4^k tiles holds one interval of ids."""
    z = next(z for z in range(17) if tid < (4 ** (z + 1) - 1) // 3)
    first, x, y = (4 ** z - 1) // 3, 0, 0
    for k in range(z - 1, -1, -1):
        x, y = next((a, b) for a in (x, x + (1 << k)) for b in (y, y + (1 << k))
                    if (egmap.tile_id(z, a, b) - first) // 4 ** k == (tid - first) // 4 ** k)
    return [z, x, y]


def items(m):
    """Every tile that a directory names, by its id, and every array."""
    tiles, todo = {}, [m._top()]
    while todo:
        directory, *rest = todo.pop()
        for i, entry in enumerate(directory):
            leaf = None if entry[3] else tried(lambda: m._leaf(directory, i, *rest))
            if isinstance(leaf, tuple):
                todo.append(leaf)
            else:
                tiles[entry[0]] = leaf or tried(lambda: m._load(entry))
    return tiles, {name: tried(lambda: wide(m.array(name), a.element)) for name, a in m.arrays.items()}


def wide(values, element):
    """An `i128` as text and an `i256` as 64 digits, as `dump` gives them."""
    if element == egmap.I128:
        return [str(v) for v in values]
    return [f"{v % (1 << 256):064x}" for v in values] if element == egmap.I256 else values


def told(path, undamaged=({}, {})):
    """What is said of the map at `path`, without what is as in `undamaged`."""
    m = tried(lambda: egmap.open_map(path))
    if isinstance(m, dict):
        return m
    tiles, arrays = items(m)
    # What only the check of a whole file sees, no viewer sees: here the names that the tiles have.
    search = tried(lambda: egmap.check_search(m, []))
    m.close()
    # An id past the deepest zoom of any map is one that no tile is asked for by.
    tiles = {k: v for k, v in tiles.items() if k < (4 ** 17 - 1) // 3 and undamaged[0].get(k) != v}
    return {"names": sorted(arrays), "tiles": [[place(k), v] for k, v in tiles.items()],
            "arrays": {k: v for k, v in arrays.items() if undamaged[1].get(k) != v},
            **({"search": search} if search else {})}


# Damage.

def edge(rng, old, bits, near=()):
    """Another value for a field of `bits` bits: one of `near`, or next to the old one, or an
    end of what the field holds."""
    pool = [*near] * 2 + [old + 1, old - 1, old ^ 1 << rng.randrange(bits), 0, 1, 2, 5, (1 << bits) - 1, 1 << bits - 1]
    return rng.choice(pool) % (1 << bits)


def bytes_changed(rng, data):
    data = bytearray(data)
    width = rng.choice([1, 1, 2, 4, 8])
    at = rng.randrange(max(len(data) // width, 1)) * width
    old = int.from_bytes(data[at:at + width], "little")
    data[at:at + width] = edge(rng, old, 8 * width).to_bytes(width, "little")
    return bytes(data)


def f32_bits(v):
    return struct.unpack("<I", struct.pack("<f", v))[0]


def encoded(t):
    """The payload of a decoded tile (§ 4)."""
    out = struct.pack("<4sHHB3xIII", b"EGMT", *egmap.VERSION, t["z"], t["x"], t["y"], t["cover"])
    pad = lambda b: b + bytes(-len(b) % 8)
    raw = [s.encode() for s in t["strings"]]
    ends = [sum(map(len, raw[:i + 1])) for i in range(len(raw))]
    blocks = [(len(t[name]), b"".join(pad(struct.pack(f"<{len(t[name])}{code}", *column))
                                      for code, column in zip(cols, zip(*t[name]))))
              for name, cols in (("regions", egmap.REGION_COLS), ("nodes", egmap.NODE_COLS))]
    blocks.append((len(raw), pad(struct.pack(f"<{len(raw)}I", *ends)) + pad(b"".join(raw))))
    for number, (rows, body) in enumerate(blocks, 1):
        if rows:
            out += struct.pack("<IIQ", 1 << 31 | number, rows, len(body)) + body
    return out


def tile_changed(rng, m, payload):
    """A payload with one field at an edge, a row twice or away, or some other bytes."""
    if rng.random() < 0.25:
        return bytes_changed(rng, payload)
    t = copy.deepcopy(egmap.decode_tile(payload))
    near = [len(t["regions"]), len(t["strings"]), t["z"], t["z"] + 1, *range(4 * t["z"] - 2, 4 * t["z"] + 3),
            m.table["regions"], m.table["regions"] - 1, m.table["nodes"], m.table["nodes"] - 1, 3, 5, 9, 10, 16, 17, 80, 81]
    of = rng.choice(["cover", "regions", "nodes", "strings"])
    if of == "cover" or not t[of]:
        t["cover"] = edge(rng, t["cover"], 32, near + [r[0] for r in t["regions"]])
        return encoded(t)
    rows, i = t[of], rng.randrange(len(t[of]))
    if of == "strings" or rng.random() < 0.1:
        rows[i:i + 1] = rng.choice([[], [rows[i], rows[i]], rows[i + 1:i + 2] + [rows[i]]])
        return encoded(t)
    codes = {"regions": egmap.REGION_COLS, "nodes": egmap.NODE_COLS}[of]
    column = rng.randrange(len(codes))
    if column in {"regions": (1, 2, 3), "nodes": (2, 3, 4)}[of]:
        near = [f32_bits(v) for v in (0.0, -0.0, 1.0, -1e-9, float("nan"), float("inf"), t["x"] / (1 << t["z"]))]
        near += [f32_bits(1.0) + 1, 1]
    else:
        near += [row[column] for row in rows[max(i - 1, 0):i + 2]]
    rows[i][column] = edge(rng, rows[i][column], 8 * struct.calcsize(codes[column]), near)
    return encoded(t)


def reframed(payload):
    """A payload with each field of each block header at its edges, cut, and with a block after
    the last (§ 4.2)."""
    heads, at = [], 24
    while at < len(payload):
        heads.append(at)
        at += 16 + struct.unpack_from("<Q", payload, at + 8)[0]
    for at in heads:
        tag, rows, length = struct.unpack_from("<IIQ", payload, at)
        for new in [(t, rows, length) for t in (1 << 31, tag - 1, tag + 1, tag ^ 1 << 31, 5, 1 << 31 | 5)] + \
                   [(tag, n, length) for n in (0, rows - 1, rows + 1)] + \
                   [(tag, rows, n) for n in (0, length - 8, length - 4, length + 4, length + 8, 1 << 63)]:
            yield payload[:at] + struct.pack("<IIQ", *new) + payload[at + 16:]
    for size in [*range(0, 25, 4), *range(heads[-1], heads[-1] + 25, 4), len(payload) - 8]:
        yield payload[:size]
    for tag, length, there in ((5, 8, 8), (5, 0, 0), (5, 4, 4), (5, 4, 8), (5, 8, 0), (1 << 31 | 5, 8, 8), (9, 8, 8)):
        yield payload + struct.pack("<IIQ", tag, 1, length) + bytes(there)


def past_the_map(m, payload):
    """A payload whose ids are at the end of those of the map (§ 2.4), and past it."""
    for of, column, end in (("regions", 0, "regions"), ("nodes", 0, "nodes"), ("nodes", 1, "regions")):
        for past in (-1, 0):
            t = copy.deepcopy(egmap.decode_tile(payload))
            if t[of]:
                t[of][-1][column] = m.table[end] + past
                yield encoded(t)


def edge_tiles():
    """Payloads at the edges of § 3.5 and § 4.3 that no fixture has: discs that touch the
    tile, or cover it, with no room, as its covering region and not; and the longest texts."""
    tile = {"cover": 0, "regions": [], "nodes": [], "strings": [""]}
    for z in (1, 3):
        w = 1 / (1 << z)
        for disc in ((0.5, 1.5, 0.5), (0.5, 1.5, 0.51), (0.25, 0.0, 1.25), (0.25, 0.0, 1.26), (0.5, 1.5, 0.49),
                     (1.5, 0.75, 0.25), (1.75, 1.0, 1.25), (1.75, 1.0, 1.24), (0.5, 0.5, 0.7), (0.0, 0.0, 1 / w)):
            bits = [f32_bits(v * w) for v in disc]
            for cover in (0, 1):
                yield encoded(tile | {"z": z, "x": 1, "y": 1, "cover": cover,
                                      "regions": [[1, *bits, 0, 0, 1, 0, 0, 1, z, z, 4 * z, 255, 4 * z, 255, 255]]})
    half = [f32_bits(0.5)] * 3
    for text in ("x" * 24, "x" * 25, "\U0001f600" * 24, "\U0001f600" * 25, "e\u0301" * 12, "e\u0301" * 13):
        yield encoded(tile | {"z": 0, "x": 0, "y": 0, "regions": [[1, *half, 0, 0, 1, 0, 0, 1, 0, 0, 0, 255, 255, 0, 255]],
                              "strings": [text]})
    for text in ("x" * 120, "x" * 121, "é" * 60, "é" * 60 + "x", "\U0001f600" * 30, "\U0001f600" * 30 + "x"):
        yield encoded(tile | {"z": 0, "x": 0, "y": 0, "nodes": [[0, 1, *half, 0, 0, 0, 0, 0, 0]], "strings": [text]})


def tiles_of_other_versions():
    """What follows the version may have another form in another format."""
    return [b"EGMT" + struct.pack("<HH", *version) + rest
            for version in ((0, 4), (0, 6), (1, 0), (1, 5), (1280, 0)) for rest in (b"", b"\xff" * 40)]


def swept_tiles():
    """A small tile in the first corner of the map, and one in the last, with each field of
    each row, alone, at each edge of its rules (§ 4.3); and with a header of a zoom or a place
    that is not there. In a corner, what is just out of the map breaks no other rule."""
    f = f32_bits
    floats = [f(v) for v in (0.0, -0.0, 0.25, 1.0, -1e-9, float("nan"), float("inf"))] + [f(1.0) + 1, f(-1.0), 1]
    for corner in (0, 3):
        low = corner / 4
        tile = {"z": 2, "x": corner, "y": corner, "cover": 1,
                "regions": [[1, f(low + 0.125), f(low + 0.125), f(0.25), 2, 0, 20, 4, 0, 1, 0, 1, 1, 3, 4, 9, 10],
                            [3, f(low + 0.125), f(low + 0.125), f(0.125), 0, 2, 9, 2, 1, 2, 1, 255, 4, 255, 8, 255, 9],
                            [4, f(low + 0.125), f(low + 0.125), f(0.0625), 1, 0, 9, 0, 9, 2, 1, 2, 5, 9, 255, 10, 255],
                            [6, f(low + 0.0625), f(low + 0.1875), f(0.0625), 0, 0, 5, 1, 5, 3, 2, 2, 255, 255, 255, 255, 8],
                            [7, f(low + 0.0625), f(low + 0.1875), f(0.03125), 0, 0, 3, 7, 9, 3, 2, 2, 8, 255, 255, 10, 255]],
                "nodes": [[4, 3, f(low + 0.125), f(low), f(0.03125), 1, 2, 0, 1, 8, 10],
                          [7, 6, f(low + 0.25), f(low + 0.25), f(0.015625), 2, 0, 5, 2, 255, 255]],
                "strings": ["", "a", "b"]}
        egmap.decode_tile(encoded(tile))
        yield tile
        for key, values in (("cover", (0, 2, 3, 6, 7)), ("x", (3, 4)), ("y", (3, 4))):
            yield from (tile | {key: v} for v in values)
        for of, places in (("regions", (1, 2, 3)), ("nodes", (2, 3, 4))):
            for i, row in enumerate(tile[of]):
                for column in range(len(row)):
                    for v in floats if column in places else [*range(12), 16, 17, 79, 80, 81, 255]:
                        t = copy.deepcopy(tile)
                        t[of][i][column] = v
                        yield t
    empty = tile | {"x": 0, "y": 0, "cover": 0, "regions": [], "nodes": [], "strings": [""]}
    for z in (0, 16, 17, 18, 255):
        yield empty | {"z": z}
    for key in ("x", "y"):
        yield from (empty | {key: v} for v in (3, 4))
    for r in (f(1.0), f(1.0) + 1):
        yield empty | {"z": 0, "regions": [[1, 0, 0, r, 0, 0, 1, 0, 0, 1, 0, 0, 255, 255, 255, 255, 0]]}


def directory_changed(rng, data):
    """A directory with one number at an edge, or not in the fewest bytes that hold it."""
    numbers, at = [], 0
    while at < len(data):
        v, at = egmap.varint(data, at, "")
        numbers.append(v)
    i = rng.randrange(len(numbers))
    # In too many bytes, or more than 64 bits hold.
    odd = rng.choice([None] * 9 + [lambda v: bytes([v & 0x7F | 0x80]) + b"\x80" * rng.choice([0, 7, 8, 9]) + b"\0",
                                   lambda v: b"\xff" * 9 + b"\x02"])
    if odd is None:
        numbers[i] = edge(rng, numbers[i], 64, numbers[max(i - 1, 0):i + 2])
    return b"".join(odd(v) if odd and k == i else varint(v) for k, v in enumerate(numbers))


def varint(v):
    return b"".join(bytes([v >> 7 * k & 0x7F | (0x80 if v >> 7 * k + 7 else 0)]) for k in range(max(-(-v.bit_length() // 7), 1)))


def entries_swept(data, size):
    """The entries of a table with one entry over the next; and for the first of each element
    type and those of no value, with each field, alone, at each of its edges."""
    seen = set()
    for at in range(0, len(data), 64):
        if at + 128 <= len(data):
            yield data[:at + 64] + data[at:at + 64] + data[at + 128:]
        element, chunk, count, offset, length = struct.unpack_from("<B3xIQQQ", data, at + 32)
        if element in seen and count:
            continue
        seen.add(element)
        used = (data[at:at + 32] + b"\0").index(0)
        for k in {0, used - 1, used, 31, 33, 35}:
            for byte in (0, 46, 65, 97, 255):
                yield data[:at + k] + bytes([byte]) + data[at + k + 1:]
        width, chunks = egmap.WIDTH.get(element, 1), -(-count // max(chunk, 1))
        for code, field, old, near in (
            ("B", 32, element, range(13)), ("I", 36, chunk, [1024 // width, 1024 // width - 1, egmap.CAP // width, egmap.CAP // width + 1]),
            ("Q", 40, count, [chunk, chunk + 1]), ("Q", 48, offset, [size - length, size - length + 1, size]),
            ("Q", 56, length, [8 * chunks, 8 * chunks + 7, 8 * chunks + 8, size - offset, size - offset + 1])):
            width = struct.calcsize(code)
            for new in {*near, old - 1, old + 1, 0, 1, (1 << 8 * width) - 1} - {old}:
                yield data[:at + field] + (new % (1 << 8 * width)).to_bytes(width, "little") + data[at + field + width:]


def entries_renamed(data):
    """The entries of a table with one name changed, for each: an array is missing, and one is
    there that no reader knows."""
    for at in range(0, len(data), 64):
        end = at + (data[at:at + 32] + b"\0").index(0) - 1
        yield data[:end] + bytes([data[end] + 1]) + data[end + 1:]


def header_changed(rng, data, size):
    data = bytearray(data)
    at, width = rng.choice([(k, 8) for k in range(8, 96, 8)] + [(k, 1) for k in (0, 7, 96, 97, 98, 99, 100, 101)])
    near = [struct.unpack_from("<Q", data, k)[0] for k in range(8, 72, 8)] + [size]
    near = near if width == 8 else [3, 4, 5, 6, 16, 17]
    data[at:at + width] = edge(rng, int.from_bytes(data[at:at + width], "little"), 8 * width, near).to_bytes(width, "little")
    return bytes(data)


# What a value of the metadata is changed into, at any key and at some.
INTEGERS = ["0", "-0", "00", "-5", "+5", "-9223372036854775808", "-9223372036854775809", "18446744073709551615",
            "18446744073709551616"]
VALUES = [None, True, 0, -1, 7, 1.5, -0.0, 1e300, 1 << 64, 1 << 70, "", "x", "1.2", "é\U0001f600", "\ud800", [], [1], {},
          {"key": 1}, {"window": {}}, {"nodes": "a"}, {"$serde_json::x": 1}]
VALUES_OF = {
    "scale": [76, 77, -76, -77, 2.0], "seed": INTEGERS, "from": [*INTEGERS, "result", "column", "outside"], "to": INTEGERS,
    "between_regions": [None], "between_nodes": [None],
    "edges": [(1 << 64) - 1, 1 << 64], "unit": ["s", "ns", "weeks", None], "kind": ["pairs", "events", "sum", "nested-discs"],
    "weak": [True, False, None], "weight": [None, {"kind": "pairs"}, {"kind": "events", "column": "c"}, {"kind": "sum"}, {"kind": "sum", "column": "c"}],
    # Amounts of integers and decimals, and of floats.
    **dict.fromkeys(("least", "most"), [*INTEGERS, "-" + "9" * 77, "9" * 77, "9" * 78, "0" + "9" * 76, f"{(1 << 255) - 1}",
                                        f"{1 << 255}", f"{-(1 << 255)}", f"{-(1 << 255) - 1}", 1.5, -1e300, 7]),
    "node_types": [[], [{"name": "a", "nodes": 8}], [{"name": "a", "nodes": 8}, {"name": "a", "nodes": 0}],
                   [{"name": "a", "nodes": 8}, {"name": "b", "nodes": 1 << 64}], [{"name": "a"}], [8], None],
    "name": ["", "a" * 255, "a" * 256, "é" * 127, "é" * 128, "a:b", "a,b", "a\x1f", "a\x7f", "a\x9f", "a\xa0b", " ", "film", "user"],
    "nodes": [0, 3, 4, 5, 1 << 63, (1 << 64) - 1, 4.0, "4"],
    "undrawn_nodes": [0, 1, -1, 1.0, "1", None, 1 << 70],
    "version": ["0.5", "0.4", "0.6", "1.0", "1.5", "00.5", "0.05", "0.5.0", "0.99999", "0.100000", " 0.5", 0.5],
    "legend": [["x" * 1024], ["x" * 1025], ["é" * 512], ["é" * 513], [f"{i}" for i in range(256)], [f"{i}" for i in range(257)]],
    "type": ["uint64", "float64", "decimal128", "category", "int32", "uint128", "dictionary", "timestamp[us]", "timestamp[m]",
             "decimal128(38, 76)", "decimal128(39, 2)", "decimal128(38, -77)", "decimal256(76, -76)", "decimal256(77, 0)",
             "decimal256(5, -0)", "fixed_size_binary[1048576]", "fixed_size_binary[1048577]", "fixed_size_binary[0]"],
}


def metadata_changed(rng, raw):
    """Metadata with one value changed, added or away, or with other characters."""
    if rng.random() < 0.3:
        text = raw.decode()
        at = rng.randrange(len(text))
        # Mostly at the characters that make the JSON.
        marks = [i for i, c in enumerate(text) if c in '{}[]:,"\\']
        at = rng.choice(marks) if rng.random() < 0.7 else at
        new = rng.choice(["", *'{}[]:,"\\-.eE0123456789 \n\t\0\ufeff', "true", '\\u0041', '\\ud83d\\ude00', "\\x", "1e999"])
        return (text[:at] + new + text[at + rng.randrange(2):]).encode()
    value = json.loads(raw)
    of, key = rng.choice(json_places(value))
    how = rng.randrange(4)
    if how == 0:
        del of[key]
    elif how == 1 and isinstance(of, dict):
        key = rng.choice(["column", "digest", "legend", "key", "approximate", "weight", "__proto__", "time", "scale", "unit"])
        of[key] = rng.choice(VALUES + VALUES_OF.get(key, []))
    else:
        of[key] = rng.choice(VALUES)
    return json.dumps(value, ensure_ascii=rng.random() < 0.8).encode("utf-8", "surrogatepass")


def json_places(value):
    """Every place of a value inside others, as the container and the key there."""
    places, todo = [], [value]
    while todo:
        v = todo.pop()
        if isinstance(v, (dict, list)):
            places += [(v, k) for k in (v if isinstance(v, dict) else range(len(v)))]
            todo += v.values() if isinstance(v, dict) else v
    return places


def metadata_at_edges(raw):
    """Metadata with each value of VALUES_OF at each key of its name."""
    for i, (_, key) in enumerate(json_places(json.loads(raw))):
        for new in VALUES_OF.get(key, []):
            value = json.loads(raw)
            of = json_places(value)[i][0]
            of[key] = new
            yield json.dumps(value).encode()
            if key == "to":
                of["from"] = new
                yield json.dumps(value).encode()


def fitted(data, length):
    """`data` as one gzip member of exactly `length` bytes, filled up with the name of a file
    in its header, or None when it needs more."""
    for strategy in (zlib.Z_DEFAULT_STRATEGY, zlib.Z_FILTERED, zlib.Z_FIXED):
        packer = zlib.compressobj(9, zlib.DEFLATED, -15, 9, strategy)
        body = packer.compress(data) + packer.flush()
        gap = length - 18 - len(body)
        if gap >= 0:
            name = b"x" * (gap - 1) + b"\0" if gap else b""
            return (struct.pack("<4sI2x", b"\x1f\x8b\x08" + (b"\x08" if gap else b"\0"), 0) + name + body
                    + struct.pack("<II", zlib.crc32(data), len(data)))
    return None


def patches(rng, m, first):
    """One damage of the bytes of a map: (offset, new bytes), or None when it does not fit."""
    size, table_at = m.size, 127 + m.header["root"][1]
    kind = rng.choice(["header", "table", "directory", "directory", "index", "index", "chunk"])
    if kind == "header":
        return 0, header_changed(rng, first[:127], size)
    if kind == "table":
        return table_at, bytes_changed(rng, first[table_at:table_at + 48])
    if kind == "directory":
        spans, todo = [m.header["root"]], [m._top()]
        while todo:
            directory, *rest = todo.pop()
            for i, (_, off, ln, run) in enumerate(directory):
                if not run:
                    spans.append((m.header["leaves"][0] + off, ln))
                    todo.append(m._leaf(directory, i, *rest))
        offset, length = rng.choice(spans)
        new = fitted(directory_changed(rng, egmap.inflate(m._read(offset, length, ""), "")), length)
    else:
        a = rng.choice(sorted((a for a in m.arrays.values() if a.count), key=lambda a: -a.count / a.chunk)[:20])
        start = 8 * (-(-a.count // a.chunk) + 1)
        offset, length = a.offset + a.length - start, start
        index = m._read(offset, length, "")
        if kind == "index":
            at = 8 * rng.randrange(length // 8)
            near = struct.unpack(f"<{length // 8}Q", index)
            old = near[at // 8]
            return offset + at, edge(rng, old, 64, near).to_bytes(8, "little")
        offset, length = a.offset, struct.unpack_from("<Q", index, 8)[0]
        new = fitted(bytes_changed(rng, egmap.inflate(m._read(offset, length, ""), "")), length)
    return new and (offset, new)


def damage(name):
    path, draft = MAPS / name, MAPS / "damaged.draft"
    data, m = path.read_bytes(), egmap.open_map(path)
    undamaged, first = items(m), data[:egmap.FIRST]
    def say_patched(offset, new, seal=True):
        patched = data[:offset] + new + data[offset + len(new):]
        draft.write_bytes(egmap.sealed(patched) if seal else patched)
        say(map=name, patch=[offset, b64(new)], sealed=seal, **told(draft, undamaged))

    table_at = 127 + m.header["root"][1]
    # Of another format, and with a header that breaks a rule of this one.
    for version in ((0, 4), (0, 6), (1, 0), (1, 5), egmap.VERSION):
        new = bytearray(first[:table_at + 12])
        new[96] = 0
        struct.pack_into("<HH", new, table_at + 8, *version)
        say_patched(0, bytes(new))
    for seed in range(DAMAGED):
        patch = patches(random.Random(seed), m, first)
        if patch:
            # With another checksum, for the rules behind it, and some as they are.
            say_patched(*patch, seal=seed % 8 > 0)
    entries = first[table_at + 48:m.table_end]
    for new in (*entries_renamed(entries), *entries_swept(entries, m.size)):
        say_patched(table_at + 48, new)
    for t in m._open_table(first, table_at)[0]:
        if t.element == egmap.TABLE_OF:
            entries = egmap.inflate(m._read(t.offset, t.length - 16, ""), "")
            for new in (*entries_renamed(entries), *entries_swept(entries, m.size)):
                if packed := fitted(new, t.length - 16):
                    say_patched(t.offset, packed)

    root = egmap.inflate(m._read(*m.header["root"], ""), "")
    meta = egmap.inflate(m._read(*m.header["metadata"], ""), "")
    for i, measure in enumerate(json.loads(meta)["measures"]):
        # A kind to come, also of the main measure, with the one of `pairs` last.
        value = json.loads(meta)
        value["measures"][i]["kind"] = measure["kind"][::-1]
        value["measures"][1:] = sorted(value["measures"][1:], key=lambda m: m["kind"] == "pairs")
        offset, length = m.header["metadata"]
        if packed := fitted(json.dumps(value, ensure_ascii=False, separators=(",", ":")).encode(), length):
            say_patched(offset, packed)
    draft.unlink()
    entries = list(m._tile_entries(*m._top()))[:300]
    payloads = [egmap.inflate(m._read(m.header["data"][0] + e[1], e[2], ""), "") for e in entries]

    def read_metadata(raw):
        d = egmap.Metadata(egmap.strict_json(raw), m.table)
        return {"said": d.said, "unknown": d.unknown}

    def read_tile(payload):
        t = egmap.decode_tile(payload)
        m._read = lambda *_: gzip.compress(payload)
        try:
            return m._load((egmap.tile_id(t["z"], t["x"], t["y"]), 0, 0, 1))
        finally:
            del m._read

    for raw in metadata_at_edges(meta):
        say(part="metadata", map=name, bytes=b64(raw), **{"is": tried(lambda: read_metadata(raw))})
    fullest = max(payloads, key=lambda p: len(egmap.decode_tile(p)["nodes"]))
    for payload in [*reframed(fullest), *past_the_map(m, fullest)]:
        say(part="tile", map=name, bytes=b64(payload), **{"is": tried(lambda: read_tile(payload))})
    for seed in range(DAMAGED):
        rng = random.Random(seed)
        for part, raw, read in (("tile", tile_changed(rng, m, rng.choice(payloads)), read_tile),
                                ("directory", directory_changed(rng, root), lambda b: egmap.parse_dir(b, "directory")),
                                ("metadata", metadata_changed(rng, meta), read_metadata)):
            say(part=part, map=name, bytes=b64(raw), **{"is": tried(lambda: read(raw))})
    m.close()


if sys.argv[3:] == ["each"]:
    for path in sorted(MAPS.iterdir()):
        dump = tried(lambda: egmap.dump(path))
        say(map=path.name, **(told(path) if "error" in dump else {"dump": dump}))
    sys.exit()
for path in sorted(MAPS.glob("*.egmap")):
    if path.name.startswith("refused-"):
        say(map=path.name, **told(path))
    else:
        say(map=path.name, dump=egmap.dump(path))
for name in ("full.egmap", "later.egmap", "summary.egmap", "two-levels.egmap", "typed.egmap"):
    damage(name)
for payload in [*(p for tile in edge_tiles() for p in (tile, *reframed(tile))), *map(encoded, swept_tiles()),
                *tiles_of_other_versions()]:
    say(part="payload", map="full.egmap", bytes=b64(payload), **{"is": tried(lambda: egmap.decode_tile(payload))})
rng = random.Random(0)
places = [(z, rng.randrange(1 << z), rng.randrange(1 << z)) for z in range(17) for _ in range(20)]
say(ids=[[*p, egmap.tile_id(*p)] for p in places])
