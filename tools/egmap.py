#!/usr/bin/env python3
# SPDX-License-Identifier: Apache-2.0 OR MIT
"""Independent reader of the `.egmap` map file, format 0.5.

This reader is written from `docs/spec/egmap.md` (and the public PMTiles v3
specification) alone, without the Rust code. It shows that a third party can implement
a reader from the text. It applies every reading rule of the specification and refuses a
file that breaks one.

Usage:
    python3 -I tools/egmap.py dump PATH          the whole file, checked (§ 2.4), as one line of JSON
    python3 -I tools/egmap.py tile PATH Z X Y    one tile through the lookup path, or null

A refused file prints {"error": "<message>"} and exits with status 0.

As a module: open_map(path) returns a MapFile with `header`, `table`, `tile(z, x, y)`,
`tiles()`, `metadata` (§ 2.2, checked) and `array(name)`; decode_tile(payload) decodes an
inflated payload; tile_id(z, x, y) gives the PMTiles tile id.
"""

import argparse
import json
import math
import os
import re
import struct
import zlib
from bisect import bisect_right
from fractions import Fraction

VERSION = 0, 5
CAP = 1 << 20
LEAST_CHUNK = 1024
MAX_RANK = 65535
FIRST = 16384
MAX_ZOOM = 16
PAST = MAX_ZOOM + 1  # the zoom of what no zoom of a file shows
CLOSER = 4  # the zooms from the deepest one of a map to the closest view (§ 3.1)
LAST = 4 * (MAX_ZOOM + CLOSER)  # the last quarter of a zoom that any map has (§ 3.4)
STEPS = 1.0, 1.189207115002721, 1.4142135623730951, 1.681792830507429  # 2^(q/4), rounded
NEVER = 255  # the zoom or the quarter of what never is (§ 4.2)
NEUTRAL = 9  # the colour after the nine hues
COLOURED = 256  # the children of the root that have a hue (§ 3.2)
WHOLE = 1024  # the most bytes of a whole identifier in the search (§ 5.7)
# The margins of two different colours, each row from colour 0 on (§ 3.2).
MARGIN = [[], [19069], [9667, 16391], [10636, 11666, 23148], [10232, 17510, 12176, 18655],
          [9453, 16273, 11155, 9987, 9571], [14006, 9220, 10184, 10146, 18356, 12822],
          [9069, 10225, 11006, 9396, 9448, 11385, 8174], [12429, 7688, 20128, 10012, 11203, 9867, 9821, 9116],
          [7740, 10061, 10034, 13782, 9649, 10454, 9685, 10732, 9140]]
ENOUGH = 10000
NO_MEMBER = 0xFFFFFFFF  # a place of regions.main without one (§ 5.3)
U8, U16, U32, U64, F32, I32, I64, F64, TABLE_OF, I128, I256 = range(1, 12)
WIDTH = {U8: 1, U16: 2, U32: 4, U64: 8, F32: 4, I32: 4, I64: 8, F64: 8, TABLE_OF: 64, I128: 16, I256: 32}
CODE = {U8: "B", U16: "H", U32: "I", U64: "Q", F32: "I", I32: "i", I64: "q", F64: "Q"}  # floats: their bits
DIGITS = {I128: 38, I256: 76}
HEADER = struct.Struct("<7sB11Q6B4iB2i")
TABLE = struct.Struct("<8sHHIQQQII")
ENTRY = struct.Struct("<32sB3sIQQQ")
NAME_CHARS = set(b"abcdefghijklmnopqrstuvwxyz0123456789._-")
REGION_COLS = "IIIIIIQBBBBBBBBBB"
NODE_COLS = "IIIIIIQBBBB"
COMMUNITY, SUBCOMMUNITY, AGGREGATE, OTHER, SUPER, ROOT, GROUP, UNGROUPED = range(8)
FAMILIES = ("attributes", "layers", "measures", "time")
AMOUNTS = {"uint64": U64, "decimal128": I128, "decimal256": I256, "float64": F64}
LAYER_TYPES = {"uint8": U8, "uint16": U16, "uint32": U32, "uint64": U64, "int32": I32, "int64": I64,
               "float32": F32, "float64": F64, "decimal128": I128, "decimal256": I256, "category": U8}
COLUMN_TYPES = re.compile(
    r"u?int(8|16|32|64)|float(32|64)|bool|dictionary|timestamp\[(s|ms|us|ns)\]|"
    r"fixed_size_binary\[(?P<width>[1-9][0-9]*)\]|"
    r"decimal(?P<bits>128|256)\((?P<digits>[1-9][0-9]*), (?P<scale>0|-?[1-9][0-9]*)\)")
LEVEL_NAME = re.compile(r"search\.(0|[1-9][0-9]*)")
VERSION_TEXT = re.compile(r"(0|[1-9][0-9]{0,4})\.(0|[1-9][0-9]{0,4})")
THRESHOLDS = ("region_px", "open_px", "node_px", "label_off_px")


class EgmapError(Exception):
    pass


def need(cond, msg):
    if not cond:
        raise EgmapError(msg)


def same_version(found, what):
    """A map of another version is refused as one, and never as a damaged file (§ 8)."""
    need(found == VERSION, "another version of Everygraph wrote this map: its {} is of format {}.{}, and this "
         "reader reads {}.{}; build the map again, or open it with the viewer that came with it"
         .format(what, *found, *VERSION))


def checksum(first, at):
    """The checksum of the first bytes of a map, whose section table is whole and starts at `at`
    (§ 5.1)."""
    end = at + 48 + 64 * struct.unpack_from("<I", first, at + 12)[0]
    return zlib.crc32(first[:at + 44] + bytes(4) + first[at + 48:end])


def sealed(data):
    """`data` with the checksum of its head, where it has a whole section table: for the tests,
    which change a head."""
    at = 127 + int.from_bytes(data[16:24], "little")
    end = at + 48 + 64 * int.from_bytes(data[at + 12:at + 16], "little")
    if data[at:at + 8] != b"EGMAPTBL" or end > min(FIRST, len(data)):
        return data
    return data[:at + 44] + struct.pack("<I", checksum(data, at)) + data[at + 48:]


def pad8(n):
    return (n + 7) & ~7


def inflate(data, what):
    need(len(data) <= CAP + 4096, f"{what}: its {len(data)} bytes are more than the cap plus 4 KiB")
    d = zlib.decompressobj(31)
    try:
        out = d.decompress(data, CAP + 1)
    except zlib.error as e:
        raise EgmapError(f"{what}: bad gzip ({e})") from None
    need(len(out) <= CAP, f"{what} decodes to more than {CAP} bytes")
    need(d.eof, f"{what}: gzip stream is truncated")
    need(not d.unused_data, f"{what}: bytes follow the gzip member")
    return out


def f32(bits, what):
    need((bits & 0x7F800000) != 0x7F800000, f"{what}: f32 not finite")
    need(bits != 0x80000000, f"{what}: f32 is −0.0")
    return struct.unpack("<f", struct.pack("<I", bits))[0]


def f64(bits, what):
    v = struct.unpack("<d", struct.pack("<Q", bits))[0]
    need(math.isfinite(v), f"{what}: f64 not finite")
    need(bits != 1 << 63, f"{what}: f64 is −0.0")
    return v


def tile_id(z, x, y):
    need(0 <= z <= 31 and 0 <= x < 1 << z and 0 <= y < 1 << z, "tile coordinates out of range")
    n = 1 << z
    d, s = 0, n >> 1
    while s:
        rx, ry = int(x & s > 0), int(y & s > 0)
        d += s * s * ((3 * rx) ^ ry)
        if ry == 0:
            if rx:
                x, y = n - 1 - x, n - 1 - y
            x, y = y, x
        s >>= 1
    return ((1 << 2 * z) - 1) // 3 + d


def varint(buf, pos, what):
    v = shift = 0
    while True:
        need(pos < len(buf), f"{what}: it ends inside a number")
        b = buf[pos]
        pos += 1
        v |= (b & 0x7F) << shift
        if b < 0x80:
            break
        shift += 7
        need(shift < 64, f"{what}: varint too long")
    need(v < 1 << 64, f"{what}: varint above 64 bits")
    return v, pos


def parse_dir(buf, what):
    """PMTiles v3 directory (§ 2.3) as (id, offset, length, run) tuples."""
    n, p = varint(buf, 0, what)
    need(n * 4 <= len(buf), f"{what}: {len(buf)} bytes cannot hold {n} entries")
    cols = []
    for _ in range(4):
        col = []
        for _ in range(n):
            v, p = varint(buf, p, what)
            col.append(v)
        cols.append(col)
    need(p == len(buf), f"{what}: bytes follow the entries")
    out, tid = [], 0
    for i in range(n):
        delta, run, ln, off = cols[0][i], cols[1][i], cols[2][i], cols[3][i]
        need(i == 0 or delta >= 1, f"{what}: ids do not increase strictly")
        tid += delta
        need(tid < 1 << 64, f"{what}: a tile id does not fit in 64 bits")
        need(ln >= 1, f"{what}: an entry of 0 bytes")
        if off == 0:
            need(i > 0, f"{what}: first entry has no offset")
            off = out[-1][1] + out[-1][2]
        else:
            off -= 1
        out.append((tid, off, ln, run))
    return out


def columns(body, rows, spec, what):
    pos, cols = 0, []
    for code in spec:
        n = rows * struct.calcsize(code)
        need(pos + pad8(n) <= len(body), f"{what}: body shorter than its columns")
        cols.append(struct.unpack_from(f"<{rows}{code}", body, pos))
        need(not any(body[pos + n:pos + pad8(n)]), f"{what}: padding not zero")
        pos += pad8(n)
    need(pos == len(body), f"{what}: the block is not the length its rows give")
    return [list(r) for r in zip(*cols)]


def disc(bits, what):
    x, y, r = (f32(b, what) for b in bits)
    need(0.0 <= x <= 1.0 and 0.0 <= y <= 1.0, f"{what}: centre outside [0, 1]")
    need(0.0 < r <= 1.0, f"{what}: radius outside (0, 1]")
    return x, y, r


def bounds(z, tx, ty):
    w = 1.0 / (1 << z)
    return tx * w, (tx + 1) * w, ty * w, (ty + 1) * w


def covers(x, y, r, z, tx, ty):
    # § 3.5, each step one binary64 operation.
    x0, x1, y0, y1 = bounds(z, tx, ty)
    ex, ey = max(x - x0, x1 - x), max(y - y0, y1 - y)
    return ex * ex + ey * ey <= r * r


def placed(x, y, r, z, tx, ty):
    # § 3.5: meets, by more than a point, and does not cover.
    x0, x1, y0, y1 = bounds(z, tx, ty)
    dx, dy = max(x0 - x, x - x1, 0.0), max(y0 - y, y - y1, 0.0)
    return dx * dx + dy * dy < r * r and not covers(x, y, r, z, tx, ty)


def inside(c, p):
    # § 3.5, containment.
    a, b, d = c[0] - p[0], c[1] - p[1], p[2] - c[2]
    return c[2] <= p[2] and a * a + b * b <= d * d


def apart(a, b):
    # § 3.5: two discs that do not overlap. They may touch.
    dx, dy, both = a[0] - b[0], a[1] - b[1], a[2] + b[2]
    return dx * dx + dy * dy >= both * both


def size(r, pixels):
    """The least zoom at which the radius `r` is `pixels` or more (§ 3.1), or `PAST`."""
    return next((z for z in range(PAST) if r * 256 * 2 ** z >= pixels), PAST)


def pixels(d, q):
    """The pixels of a length `d` of the map at quarter `q` of a zoom (§ 3.4)."""
    return d * STEPS[q % 4] * 256 * 2 ** (q // 4)


def quarter(r, least):
    """The least quarter at which the radius `r` is `least` pixels or more, or past the last."""
    return next((q for q in range(LAST + 1) if pixels(r, q) >= least), LAST + 1)


def ending(region, nodes, zoom):
    """The quarter from which the label of `region`, a record, is off, in a map of `nodes` nodes
    (§ 3.4): when it is large, or when its outline ends."""
    r, count, kind, z_nodes = f32(region[3], "region"), region[6], region[7], region[11]
    ends = [quarter(r, zoom["label_off_px"])]
    if z_nodes != NEVER and (kind == SUBCOMMUNITY or count in (1, nodes)):
        ends.append(4 * z_nodes)
    return min(ends)


def label_rules(what, region, name):
    """The rules of § 4.3 on the label of `region`, a record, whose name is `name`."""
    merged, kind, zmin = region[5], region[7], region[10]
    z_on, z_full, z_top, z_edge, z_off = quarters = region[12:]
    need((merged >= 1) == (kind in (AGGREGATE, OTHER)) and not (merged and name),
         f"{what}: a count of small regions that its kind does not have, or none, or a name beside it")
    need(len(name) <= 24, f"{what}: its name has more than 24 characters")
    need(all(q <= LAST or q == NEVER for q in quarters), f"{what}: its label changes past the last quarter")
    if z_on == NEVER:
        need(not name and z_full == z_top == z_edge == NEVER, f"{what}: a label that never comes says something")
        return
    need(z_full == NEVER or name or merged, f"{what}: a long form of a number of nodes")
    need(4 * zmin <= z_on < z_off, f"{what}: its label is on before it is drawn, or after its end")
    need(all(q == NEVER or z_on <= q < z_off for q in (z_full, z_top, z_edge))
         and all(q == NEVER or q < z_edge for q in (z_full, z_top)),
         f"{what}: its label changes before it is on, after its end, or once it is on the outline")


def decode_tile(payload):
    """Decode an inflated tile payload and apply the rules of § 4.3."""
    p = payload
    need(p[:4] == b"EGMT" and len(p) >= 8, "tile: bad magic")
    same_version(struct.unpack_from("<HH", p, 4), "tile")
    need(len(p) >= 24, "tile: payload shorter than its header")
    z = p[8]
    need(not any(p[9:12]), "tile: reserved bytes not zero")
    need(z <= MAX_ZOOM, f"tile: z above {MAX_ZOOM}")
    x, y, cover = struct.unpack_from("<III", p, 12)
    need(x < 1 << z and y < 1 << z, "tile: x or y not below 2^z")
    blocks, pos, last = {}, 24, 0
    while pos < len(p):
        need(pos + 16 <= len(p), "tile: truncated block header")
        tag, rows, ln = struct.unpack_from("<IIQ", p, pos)
        num = tag & 0x7FFFFFFF
        need(num >= 1, "tile: block number 0")
        need(num > last, "tile: block numbers do not increase strictly")
        need(rows >= 1, "tile: a block of 0 rows")
        need(ln % 8 == 0, "tile: block length not a multiple of 8")
        need(pos + 16 + ln <= len(p), "tile: block body past the payload")
        last, body, pos = num, p[pos + 16:pos + 16 + ln], pos + 16 + ln
        if num <= 3:
            need(tag & 0x80000000, f"tile: block {num} without its required bit")
            blocks[num] = (rows, body)
        else:
            need(not tag & 0x80000000, f"tile: unknown required block {num}")
    get = lambda n, spec, what: columns(blocks[n][1], blocks[n][0], spec, what) if n in blocks else []
    regions = get(1, REGION_COLS, "regions")
    nodes = get(2, NODE_COLS, "nodes")
    strings, raw = [], []
    if 3 in blocks:
        rows, body = blocks[3]
        head = pad8(4 * rows)
        need(head <= len(body), "strings: body shorter than its ends")
        ends = struct.unpack_from(f"<{rows}I", body, 0)
        need(not any(body[4 * rows:head]), "strings: padding not zero")
        need(all(a <= b for a, b in zip(ends, ends[1:])), "strings: ends decrease")
        need(head + pad8(ends[-1]) == len(body), "strings: the block is not the length its strings give")
        data = body[head:]
        need(not any(data[ends[-1]:]), "strings: padding not zero")
        raw = [data[a:b] for a, b in zip((0,) + ends, ends)]
        need(all(a < b for a, b in zip(raw, raw[1:])), "strings: not increasing strictly in byte order")
        try:
            strings = [s.decode("utf-8") for s in raw]
        except UnicodeDecodeError:
            raise EgmapError("strings: not UTF-8") from None
    prev = 0
    for region in regions:
        rid, *geo, name, _, nn, kind, colour, depth, zmin, z_nodes = region[:12]
        what = f"region {rid}"
        need(rid > prev, "regions: ids do not increase strictly from 1")
        prev = rid
        need(kind != ROOT and colour <= NEUTRAL, f"{what}: kind or colour out of range")
        need(depth >= 1, f"{what}: depth is 0")
        need(zmin <= z, f"{what}: zmin above the tile's zoom")
        need(z_nodes <= MAX_ZOOM or z_nodes == NEVER, f"{what}: z_nodes is no zoom")
        need(nn >= 1, f"{what}: nodes is 0")
        need(name < len(strings), f"{what}: name is not a string of the tile")
        label_rules(what, region, strings[name])
        at = disc(geo, what)
        if rid == cover:
            need(covers(*at, z, x, y), f"{what} is the covering region of a tile that it does not cover")
        else:
            need(placed(*at, z, x, y), f"{what} is not a disc placed in the tile")
    need(not cover or cover in {r[0] for r in regions}, "tile: cover is no region of the tile")
    prev = -1
    for nid, region, *geo, name, _degree, colour, zmin, z_on, z_below in nodes:
        what = f"node {nid}"
        need(nid > prev, "nodes: ids do not increase strictly")
        prev = nid
        need(region >= 1, f"{what}: region is 0")
        need(colour <= NEUTRAL, f"{what}: colour out of range")
        need(zmin <= z, f"{what}: zmin above the tile's zoom")
        need(4 * zmin <= z_on <= LAST or z_on == NEVER, f"{what}: its name is on before it is drawn, "
             "or past the last quarter")
        need(z_on <= z_below <= LAST or z_below == NEVER, f"{what}: its name is below it before it is on, "
             "or past the last quarter")
        need(name < len(strings), f"{what}: name is not a string of the tile")
        need(len(raw[name]) <= 120, f"{what}: a name of more than 120 bytes")
        need(placed(*disc(geo, what), z, x, y), f"{what} is not a disc placed in the tile")
    return {"z": z, "x": x, "y": y, "cover": cover, "regions": regions, "nodes": nodes, "strings": strings}


def strict_json(raw):
    """The JSON of § 2.2: no key twice, no number past binary64, no half of a surrogate
    pair, no reserved key, at most 64 objects and arrays in one another."""
    no_json = "metadata: it is not the JSON of § 2.2"

    def pairs(items):
        need(len({k for k, _ in items}) == len(items), "metadata: a key twice in one object")
        need(not any(k.startswith("$serde_json::") for k, _ in items), "metadata: a key that is reserved")
        return dict(items)

    def real(text):
        v = float(text)
        need(math.isfinite(v), f"{no_json}: {text[:40]} is above the largest binary64 value")
        return v

    def integer(text):
        # -0 is no integer (§ 2.2), and one past 64 bits is read as any other number.
        if text != "-0" and len(text) <= 20 and -(1 << 63) <= int(text) < 1 << 64:
            return int(text)
        return real(text)

    def constant(text):
        raise EgmapError(f"{no_json}: {text}")
    try:
        value = json.loads(raw.decode("utf-8"), object_pairs_hook=pairs, parse_float=real,
                           parse_int=integer, parse_constant=constant)
    except (UnicodeDecodeError, ValueError, RecursionError):
        raise EgmapError(f"{no_json}, in UTF-8") from None
    todo = [(value, 1)]
    while todo:
        v, depth = todo.pop()
        texts = [v] if isinstance(v, str) else list(v) if isinstance(v, dict) else []
        need(not any("\ud800" <= c <= "\udfff" for t in texts for c in t),
             f"{no_json}: half of a surrogate pair")
        if isinstance(v, (dict, list)):
            need(depth <= 64, "metadata: objects and arrays more than 64 deep")
            todo += [(x, depth + 1) for x in (v.values() if isinstance(v, dict) else v)]
    return value


def get(o, key, what, kind):
    """`o[key]`, a value of `kind`: a type, or a test of the value."""
    need(isinstance(o, dict), f"metadata: {what} is not an object")
    need(key in o, f"metadata: {what} has no {key}")
    v = o[key]
    good = isinstance(v, kind) if isinstance(kind, type) else kind(v)
    need(good, f"metadata: {what}: {key} is not what § 2.2 says")
    return v


def is_count(v):
    return isinstance(v, int) and not isinstance(v, bool) and v >= 0


def is_number(v):
    return isinstance(v, (int, float)) and not isinstance(v, bool)


def is_scale(v):
    return isinstance(v, int) and not isinstance(v, bool) and -76 <= v <= 76


def is_digits(n):
    return lambda v: isinstance(v, str) and re.fullmatch(f"[0-9a-f]{{{n}}}", v) is not None


def is_decimal(v):
    return (isinstance(v, str) and re.fullmatch(r"0|-?[1-9][0-9]{0,19}", v) is not None
            and -(1 << 63) <= int(v) < 1 << 64)


def is_amount(v):
    """A decimal string of an amount (§ 2.2)."""
    return (isinstance(v, str) and re.fullmatch(r"0|-?[1-9][0-9]{0,77}", v) is not None
            and -(1 << 255) <= int(v) < 1 << 255)


def is_name(v):
    return isinstance(v, str) and re.fullmatch(r"[a-z0-9_-]{1,12}", v) is not None


def is_type(v):
    """The name of a type of node (§ 2.2)."""
    return (1 <= len(v.encode()) <= 255
            and not any(ord(c) < 32 or 127 <= ord(c) < 160 or c in ":," for c in v))


def is_column_type(text):
    m = COLUMN_TYPES.fullmatch(text)
    if not m:
        return False
    if m["width"]:
        return len(m["width"]) <= 7 and int(m["width"]) <= 1 << 20
    if m["bits"]:
        return (len(m["digits"]) <= 2 and int(m["digits"]) <= (38 if m["bits"] == "128" else 76)
                and len(m["scale"]) <= 3 and abs(int(m["scale"])) <= 76)
    return True


class Metadata:
    """The metadata, checked (§ 2.2, § 5.3, § 5.6). `said` is what this reader
    understands, with the keys that it ignores left out. Of what it does not know, it holds
    what a reader shows: a step, a unit, an origin or a layout whole, a measure or a layer
    by its name; `unknown` lists those names."""

    def type_of(self, node):
        """The name of the type of a node, or None in a map without types (§ 2.2)."""
        for t in self.said.get("node_types", []):
            if node < t["nodes"]:
                return t["name"]
            node -= t["nodes"]
        return None

    def __init__(self, meta, table):
        self.unknown = []
        self.summary = table["summary"] > 0
        need(isinstance(meta, dict), "metadata: it is not an object")
        get(meta, "format", "it", lambda v: v == "everygraph-egmap")
        version = get(meta, "version", "it", lambda v: isinstance(v, str) and VERSION_TEXT.fullmatch(v) is not None)
        same_version(tuple(int(v) for v in version.split(".")), "metadata")
        said = self.said = {"format": "everygraph-egmap", "version": version}
        for key in ("name", "description", "attribution"):
            said[key] = get(meta, key, "it", str)
        zoom = get(meta, "zoom", "it", dict)
        said["zoom"] = {k: float(get(zoom, k, "zoom", is_number)) for k in THRESHOLDS}
        least = table["nodes"] if self.summary else 0
        said["undrawn_nodes"] = get(meta, "undrawn_nodes", "it",
                                    lambda v: is_count(v) and least <= v <= table["nodes"])
        source, measures = get(meta, "source", "it", dict), get(meta, "measures", "it", list)
        layers = get(meta, "layers", "it", dict) if "layers" in meta else {}
        if self.summary:
            need("graph" not in source and not self._fingerprint([source, measures, *layers.values()]),
                 "metadata: a summary map with an identity, a key or a digest")
        said["source"] = self._source(source, table)
        self.measures = {}
        said["measures"] = [self._measure(m) for m in measures]
        names = [m["name"] for m in said["measures"]]
        need(len(set(names)) == len(names), "metadata: the name of a measure is there twice")
        need([m["kind"] for m in measures].count("pairs") == 1, "metadata: not one measure of kind pairs")
        counted = [(m["kind"], m.get("column")) for m in said["measures"] if m["name"] in self.measures]
        need(len(set(counted)) == len(counted), "metadata: a measure of one kind and column is there twice")
        self.main = next((n for n in names if n in self.measures), None)
        or_null = lambda v: v is None or is_number(v)
        said["levels"] = [{"modularity": get(v, "modularity", "a level", or_null),
                           "baseline": get(v, "baseline", "a level", or_null),
                           "weak": get(v, "weak", "a level", lambda v: v is None or isinstance(v, bool))}
                          for v in get(meta, "levels", "it", list)]
        self.layers = {}
        if layers:
            for n in layers:
                need(is_name(n), f"metadata: {n!r} does not name a layer")
            said["layers"] = {n: self._layer(n, layers[n]) for n in sorted(layers)}
        if "time" in meta:
            get(meta, "time", "it", dict)
        if "node_types" in meta:
            need(not self.summary, "metadata: a summary map has no node_types")
            types = [{"name": get(t, "name", "a type of node", str), "nodes": get(t, "nodes", "a type of node", is_count)}
                     for t in get(meta, "node_types", "it", list)]
            for right, what in ((types, "one type or more"), (all(is_type(t["name"]) for t in types), "names of types of nodes"),
                                (len({t["name"] for t in types}) == len(types), "types with a name each"),
                                (sum(t["nodes"] for t in types) == table["nodes"], "types that have the nodes of the map")):
                need(right, f"metadata: node_types are not {what}")
            said["node_types"] = types

    @staticmethod
    def _fingerprint(todo):
        while todo:
            v = todo.pop()
            if isinstance(v, dict):
                if "key" in v or "digest" in v:
                    return True
                todo += v.values()
            elif isinstance(v, list):
                todo += v
        return False

    def _digest(self, o, what):
        return {} if self.summary else {"digest": get(o, "digest", what, is_digits(64))}

    def _source(self, o, table):
        said = {k: get(o, k, "source", is_count) for k in ("nodes", "edges")}
        said["directed"] = get(o, "directed", "source", bool)
        if not self.summary:
            said["graph"] = get(o, "graph", "source", is_digits(64))
        view = get(o, "view", "source", lambda v: v is None or (isinstance(v, list) and v))
        need(said["nodes"] >= table["nodes"] and said["edges"] >= table["edges"]
             and (view is not None or said["nodes"] == table["nodes"]),
             "metadata: source counts fewer nodes or edges than the map, or others without a view")
        # The steps after a set of nodes only take nodes away.
        self.chosen = range(table["nodes"], said["nodes"] + 1)
        said["view"] = view and [self._step(s) for s in view]
        said["hierarchy"] = self._origin(get(o, "hierarchy", "source", dict), "hierarchy")
        said["weight"] = self._weight(get(o, "weight", "source", lambda v: v is None or isinstance(v, dict)))
        need(said["weight"] is None or said["hierarchy"]["from"] not in ("column", "outside"),
             "metadata: a weight of a grouping that nobody computed")
        layout = get(o, "layout", "source", dict)
        self.layout = get(layout, "kind", "layout", str)
        said["layout"] = {"kind": self.layout}
        if self.layout not in ("nested-discs", "coordinates"):
            said["layout"] = layout
            self.unknown.append(f"layout: kind {self.layout}")
        said["engine"] = get(o, "engine", "source", str)
        said["seed"] = get(o, "seed", "source", is_decimal)
        return said

    def _weight(self, o):
        if o is None:
            return None
        kind = get(o, "kind", "weight", str)
        if kind == "sum":
            return {"kind": kind, "column": get(o, "column", "weight", str)}
        need("column" not in o, "metadata: weight: column does not go with its kind")
        if kind not in ("pairs", "events"):
            self.unknown.append(f"weight: kind {kind}")
            return o
        return {"kind": kind}

    def _step(self, step):
        need(isinstance(step, dict) and len(step) == 1, "metadata: a step of the view is not one key")
        (key, o), = step.items()
        if key in ("edges", "nodes"):
            return {key: get(step, key, "a step", str)}
        if key == "node_set":
            nodes = get(o, "nodes", key, is_count)
            need(nodes in self.chosen,
                 "metadata: a node_set is not from the nodes of the map to those of the graph")
            return {key: {"nodes": nodes, **self._digest(o, key)}}
        if key != "window":
            self.unknown.append(f"view: step {key}")
            return step
        unit = get(o, "unit", key, lambda v: v is None or isinstance(v, str))
        if unit not in (None, "s", "ms", "us", "ns"):
            self.unknown.append(f"view: unit {unit}")
            return step
        ends = [get(o, k, key, lambda v: v is None or is_decimal(v)) for k in ("from", "to")]
        need(ends != [None, None], "metadata: a window: from is not an end, nor is to")
        need(None in ends or int(ends[0]) <= int(ends[1]), "metadata: a window: from is not at or before to")
        return {key: {"column": get(o, "column", key, str), "unit": unit, "from": ends[0], "to": ends[1]}}

    def _origin(self, o, what):
        kind = get(o, "from", what, str)
        said = {"from": kind}
        if kind == "result":
            said["operation"] = get(o, "operation", what, str)
            if "column" in o:
                said["column"] = get(o, "column", what, str)
            if "key" in o:
                said["key"] = get(o, "key", what, is_digits(32))
            return said
        if kind == "outside" and not is_column_type(get(o, "type", what, str)):
            self.unknown.append(f"{what}: outside values of type {o['type']}")
            return o
        if kind not in ("column", "outside"):
            self.unknown.append(f"{what}: origin {kind}")
            return o
        if kind == "outside":
            said["type"] = o["type"]
        return {**said, "name": get(o, "name", what, str), **self._digest(o, what)}

    def _measure(self, o):
        name = get(o, "name", "a measure", str)
        need(is_name(name), f"metadata: {name!r} does not name a measure")
        what = f"measure {name}"
        kind, amount = get(o, "kind", what, str), get(o, "type", what, str)
        if kind not in ("pairs", "events", "sum") or amount not in AMOUNTS:
            self.unknown.append(f"{what}: kind {kind}, type {amount}")
            return {"name": name, "kind": kind, "type": amount}
        need((kind == "sum") == (amount != "uint64"), f"metadata: {what}: type is not one of its kind")
        said = {"name": name, "kind": kind, "type": amount}
        allowed = set()
        if kind == "sum":
            allowed = {"column", "digest"}
            said.update({"column": get(o, "column", what, str), **self._digest(o, what)})
            if amount.startswith("decimal"):
                allowed.add("scale")
                said["scale"] = get(o, "scale", what, is_scale)
        for key in ("scale", "column", "digest"):
            need(key in allowed or key not in o, f"metadata: {what}: {key} does not go with its type")
        for key in ("between_regions", "between_nodes"):
            said[key] = self._extent(o, key, what, amount == "float64")
        need(not self.summary or said["between_nodes"] is None,
             f"metadata: {what}: between_nodes is not null in a summary map")
        self.measures[name] = said
        return said

    @staticmethod
    def _extent(o, key, what, rounded):
        """The least and the largest amount (§ 5.3), or None."""
        extent = get(o, key, what, lambda v: v is None or isinstance(v, dict))
        if extent is None:
            return None
        ends = {k: get(extent, k, f"{what}: {key}", is_number if rounded else is_amount) for k in ("least", "most")}
        number = float if rounded else int
        need(number(ends["least"]) <= number(ends["most"]), f"metadata: {what}: {key}: least is not at most the largest")
        return {k: float(v) for k, v in ends.items()} if rounded else ends

    def _layer(self, name, o):
        what = f"layer {name}"
        kind = get(o, "type", what, str)
        if kind not in LAYER_TYPES:
            self.unknown.append(f"{what}: type {kind}")
            return {"type": kind}
        said = {"title": get(o, "title", what, str), "type": kind,
                "origin": self._origin(get(o, "origin", what, dict), what)}
        if "unit" in o:
            said["unit"] = get(o, "unit", what, str)
        if "approximate" in o and get(o, "approximate", what, bool):
            said["approximate"] = True
        for key, there in (("scale", kind.startswith("decimal")), ("legend", kind == "category")):
            need(there or key not in o, f"metadata: {what}: {key} does not go with its type")
        if kind.startswith("decimal"):
            said["scale"] = get(o, "scale", what, is_scale)
        if kind == "category":
            said["legend"] = get(o, "legend", what, lambda v: isinstance(v, list) and len(v) <= 256
                                 and all(isinstance(t, str) and len(t.encode()) <= 1024 for t in v)
                                 and len(set(v)) == len(v))
        self.layers[name] = said
        return said


def expected(table, meta, counts):
    """The arrays that this version knows in this map (§ 5.3, § 5.5, § 5.6): name ->
    (whether it is required, None when it may not be there; element; count, None for any).
    `counts` are the lengths of those that are there."""
    n, r, full = table["nodes"], table["regions"], not table["summary"]
    source = meta.said["source"]
    directed = source["directed"]
    when = lambda there: True if there else None
    # The arrays of the nodes, and all the amounts between regions: a full map with nodes
    # has them, and a summary map those of the amounts that it shows.
    mapped = when(full and n > 0)
    between = mapped if full else False
    pairs, outer = counts.get("matrix.pairs"), counts.get("outer.regions")
    split = when("regions.split.weak" in counts)
    links, loops = counts.get("adjacency.targets"), counts.get("adjacency.loops")
    out = {"regions.parent": (True, U32, r), "regions.kind": (True, U8, r), "regions.nodes": (True, U64, r),
           "regions.merged": (True, U32, r), "regions.disc": (True, F32, 3 * r),
           "regions.main": (mapped, U32, 3 * r), "regions.first": (mapped, U64, r),
           "regions.name.bytes": (False, U8, None),
           "regions.name.offsets": (when("regions.name.bytes" in counts), U64, r + 1),
           "regions.split.weak": (False, U8, r),
           "regions.split.with": (split, F64, r), "regions.split.without": (split, F64, r),
           "order.map": (mapped, U32, n), "order.inverse": (mapped, U32, n),
           "nodes.graph": (when(full and source["view"] is not None), U32, n),
           "positions": (mapped, F32, 2 * n),
           "adjacency.offsets": (mapped, U64, n + 1), "adjacency.targets": (mapped, U32, None),
           "adjacency.dir": (mapped and when(directed), U8, links),
           # A map without a loop has no such array, not an empty one.
           "adjacency.loops": (mapped and False, U32, max(loops or 0, 1)),
           "matrix.pairs": (between, U32, None), "matrix.offsets": (when(pairs is not None), U64, r + 1),
           "outer.regions": (between, U32, None), "outer.offsets": (when(outer is not None), U64, r + 1)}
    for rank, m in enumerate(meta.said["measures"]):
        name, element = m["name"], AMOUNTS.get(m["type"])
        if name not in meta.measures:
            continue
        # `adjacency.dir` says of `pairs` what its links would.
        linked = mapped and when(rank == 0 and m["kind"] != "pairs")
        out[f"measures.{name}.internal"] = (True, element, r)
        for ways, here in ((("",), when(not directed)), ((".out", ".in"), when(directed))):
            for way in ways:
                out[f"measures.{name}{way or '.external'}"] = (here, element, r)
                out[f"measures.{name}.matrix{way}"] = (here and when(pairs is not None), element, pairs)
                out[f"measures.{name}.outer{way}"] = (here and when(outer is not None), element, outer)
                out[f"measures.{name}.links{way}"] = (here and linked, element, links)
    for name, layer in meta.layers.items():
        element, numbers = LAYER_TYPES[layer["type"]], layer["type"] != "category"
        total = F64 if element in (F32, F64) else I256 if element in (I128, I256) else I128
        bins = counts.get(f"layers.{name}.bins") if numbers else len(layer["legend"])
        for array, rule in {
            "node": (when(full), element, n), "valid": (False if full else None, U8, pad8(n) // 8),
            "region.count": (True, U64, r), "region.sum": (when(numbers), total, r),
            "region.min": (when(numbers), element, r), "region.max": (when(numbers), element, r),
            "region.m2": (when(numbers), F64, r), "bins": (False if numbers else None, element, None),
            "hist": (when(bins is not None), U64, r * (bins or 0)),
        }.items():
            out[f"layers.{name}.{array}"] = rule
    return out


class Array:
    def __init__(self, name, element, chunk, count, offset, length):
        self.name, self.element, self.chunk = name, element, chunk
        self.count, self.offset, self.length = count, offset, length
        self.index = None


class MapFile:
    def __init__(self, path):
        self.f = open(path, "rb")
        try:
            self._open()
        except BaseException:
            self.f.close()
            raise

    def close(self):
        self.f.close()

    def _read(self, off, n, what):
        need(off + n <= self.size, f"{what} lies outside the file")
        self.f.seek(off)
        data = self.f.read(n)
        need(len(data) == n, f"{what}: short read")
        return data

    def _open(self):
        size = self.size = os.fstat(self.f.fileno()).st_size
        first = self._read(0, min(FIRST, size), "first bytes")
        need(len(first) >= 127, "no PMTiles header: the file is shorter")
        v = HEADER.unpack_from(first)
        need(v[0] == b"PMTiles", "no PMTiles header")
        need(v[1] == 3, "a PMTiles version other than 3")
        # The version and then the checksum, before any other rule (§ 5.1, § 8): the table follows
        # the root directory.
        at = 127 + v[3]
        if first[at:at + 8] == b"EGMAPTBL" and len(first) >= at + 12:
            same_version(struct.unpack_from("<HH", first, at + 8), "section table")
            *_, said = self._table_head(first, at)
            need(said == checksum(first, at),
                 "the checksum of the header, the root directory and the section table is wrong")
        root_off, root_len, meta_off, meta_len, leaf_off, leaf_len, data_off, data_len = v[2:10]
        addressed, entries, contents, clustered, icomp, tcomp, ttype, minz, maxz = v[10:19]
        need(root_off == 127, "header: the root directory must start at 127")
        need(1 <= root_len and 127 + root_len <= FIRST, "header: the root directory must end at or before byte 16384")
        need(127 + root_len <= size, "the root directory lies outside the file")
        need(meta_len >= 1, "header: no metadata")
        need(addressed == entries == contents, "header: the counts of addressed tiles, entries and contents differ")
        need(addressed >= 1, "header: no tile")
        need(clustered == 1, "header: the tiles are not in order (clustered)")
        need(icomp == 2 and tcomp == 2, "header: compression is not gzip")
        need(ttype == 0, "header: tile type is not 0")
        need(minz == 0 and maxz <= MAX_ZOOM, f"header: zooms {minz} to {maxz}: a map has 0 to at most {MAX_ZOOM}")
        for what, off, ln in (("metadata", meta_off, meta_len), ("leaf directories", leaf_off, leaf_len),
                              ("tile data", data_off, data_len)):
            need(off + ln <= size, f"{what} lies outside the file")
        self.header = {"root": (127, root_len), "metadata": (meta_off, meta_len),
                       "leaves": (leaf_off, leaf_len), "data": (data_off, data_len),
                       "tiles": addressed, "max_zoom": maxz}
        self.root = parse_dir(inflate(first[127:127 + root_len], "root directory"), "root directory")
        need(self.root and self.root[0][0] == 0, "a map without the tile of zoom 0")
        at = None
        for tid, off, ln, run in self.root:
            need(run in (0, 1), "root directory: an entry repeats a tile")
            if run:
                need(off + ln <= data_len, "root directory: tile entry outside the tile data")
            else:
                need(off >= at if at is not None else off == 0, "root directory: leaf directories share or skip bytes")
                at = off + ln
                need(at <= leaf_len, "root directory: its leaves do not fill the leaf directories")
        need(at is not None or leaf_len == 0, "root directory: no leaves, which do not fill the leaf directories")
        arrays, skipped = self._open_table(first, 127 + root_len)
        self.metadata = Metadata(strict_json(inflate(self._read(meta_off, meta_len, "metadata"), "metadata")),
                                 self.table)
        tables = [a for a in arrays if a.element == TABLE_OF]
        arrays = [a for a in arrays if a.element != TABLE_OF]
        for t in tables:
            need(0 < t.count <= t.chunk, f"table {t.name}: not one chunk")
            more, also = self._entries(self._chunks(t)[0], t.name)
            arrays += more
            skipped += also
        spans = [(0, self.table_end, "header, root directory and section table"),
                 (meta_off, meta_len, "metadata"), (leaf_off, leaf_len, "leaf directories"),
                 (data_off, data_len, "tile data")]
        spans += [(a.offset, a.length, f"array {a.name}") for a in tables + arrays] + skipped
        spans = sorted(s for s in spans if s[1] > 0)
        for a, b in zip(spans, spans[1:]):
            need(a[0] + a[1] <= b[0], f"{a[2]} and {b[2]} overlap")
        self.arrays = {a.name: a for a in sorted(arrays, key=lambda a: a.name)}
        skipped = {s[2].removeprefix("array ") for s in skipped}
        self._check_table(skipped)
        self.unknown = self.metadata.unknown + self._undescribed([*self.arrays, *skipped])

    def _undescribed(self, names):
        """The measures and layers that have arrays and that the metadata does not name
        (§ 2.2)."""
        said = self.metadata.said
        there = {"measures": {m["name"] for m in said["measures"]}, "layers": said.get("layers", {})}
        found = {(p[0][:-1], p[1]) for p in (n.split(".") for n in names)
                 if p[0] in there and p[1] not in there[p[0]]}
        return [f"{family} {name}: arrays without a description" for family, name in sorted(found)]

    def _table_head(self, first, at):
        """The fields of the section table at `at`, all of which is there."""
        need(at + 48 <= len(first), "the section table does not end within the first 16 KiB")
        fields = TABLE.unpack_from(first, at)
        need(at + 48 + 64 * fields[3] <= len(first), "the section table does not end within the first 16 KiB")
        return fields

    def _open_table(self, first, t0):
        need(first[t0:t0 + 8] == b"EGMAPTBL"[:len(first) - t0], "not a map: bad section table magic")
        _, _major, _minor, n, nodes, regions, edges, k, _ = self._table_head(first, t0)
        need(regions >= 1, "the section table counts no region")
        need(nodes < 1 << 32 and regions < 1 << 32, "section table: more nodes or regions than 32 bits number")
        self.table_end = t0 + 48 + 64 * n
        self.table = {"nodes": nodes, "regions": regions, "edges": edges, "summary": k}
        return self._entries(first[t0 + 48:self.table_end], None)

    def _entries(self, raw, table):
        """The arrays that the section table lists, or the second-level table named `table`
        (§ 5.1, § 5.4), and the spans of those of an element code that this version does not know."""
        arrays, last, skipped = [], b"", []
        for name, el, res3, chunk, count, off, ln in ENTRY.iter_unpack(raw):
            cut = name.find(b"\0") if b"\0" in name else 32
            need(cut >= 1 and not any(name[cut:]) and set(name[:cut]) <= NAME_CHARS, "section table: a name is not valid")
            need(last < name[:cut], "section table: names are not in increasing order")
            last = name[:cut]
            name = last.decode()
            need(not any(res3), f"section table: reserved bytes not zero for {name}")
            need(off + ln <= self.size, f"array {name} lies outside the file")
            family = name.split(".")[0] if "." in name else None
            need((family if family in FAMILIES else None) == table,
                 f"array {name}: the arrays of a family are in its second-level table")
            need(name not in FAMILIES or el == TABLE_OF,
                 f"array {name}: the arrays of a family are in its second-level table, which it is not")
            need(table is None or el != TABLE_OF,
                 f"array {name}: the arrays of a family are in its second-level table, and no table")
            if el not in WIDTH or (el == TABLE_OF and name not in FAMILIES):
                skipped.append((off, ln, f"array {name}"))
                continue
            need(LEAST_CHUNK <= chunk * WIDTH[el] <= CAP, f"array {name}: a chunk does not decode to 1 KiB to 1 MiB")
            need(8 * (-(-count // chunk) + 1) <= ln, f"array {name}: shorter than its chunk index")
            arrays.append(Array(name, el, chunk, count, off, ln))
        return arrays, skipped

    def _check_table(self, skipped):
        """The names, types and lengths of the arrays (§ 5.3 to § 5.6)."""
        here = self.arrays
        rules = expected(self.table, self.metadata, {n: a.count for n, a in here.items()})
        if self.table["summary"]:
            for name in [*here, *skipped]:
                need(not re.fullmatch(r"(adjacency|search|order)(\..*)?|positions|nodes\.graph|regions\.first|"
                                      r"regions\.main|measures\.[^.]*\.links(\..*)?|layers\.[^.]*\.(node|valid)", name),
                     f"a summary map holds the array {name}")
        for name, (required, element, count) in rules.items():
            need(name not in skipped, f"array {name}: an unknown element type")
            if name not in here:
                need(not required, f"array {name} is missing")
                continue
            need(required is not None, f"array {name} is not of this map")
            need(here[name].element == element and count in (None, here[name].count),
                 f"array {name} has the wrong type or length")
        numbers = [int(name[7:]) for name in [*here, *skipped] if LEVEL_NAME.fullmatch(name)]
        need(not numbers or self.table["nodes"], "a map without nodes has search.*")
        need(max(numbers, default=0) < 16, "search.* has more than 16 levels")
        need(all(f"search.{k}" in here for k in range(max(numbers, default=-1) + 1)), "a level of search.* is missing")
        levels = [here[f"search.{k}"] for k in range(len(numbers))]
        for a in levels:
            need(a.element == U8 and a.chunk >= 4096, f"array {a.name} has no pages")
        pages = [self.table["nodes"] + 1, *(-(-a.count // a.chunk) for a in levels)]
        need(all(a > b for a, b in zip(pages, pages[1:])) and (not levels or pages[-1] == 1),
             "search.* is no level of an index")
        for name in self.metadata.layers:
            a = here.get(f"layers.{name}.bins")
            need(a is None or 1 <= a.count <= 256, f"layer {name}: not 1 to 256 bins")

    def chunk_index(self, a):
        """Where each chunk of an array starts, and where the last ends (§ 5.2)."""
        k = -(-a.count // a.chunk)
        start = a.length - 8 * (k + 1)
        idx = struct.unpack(f"<{k + 1}Q", self._read(a.offset + start, 8 * (k + 1), f"array {a.name}"))
        need(k or (idx[0] == start == 0), f"array {a.name}: bytes in an array of no value")
        need(all(p < q for p, q in zip(idx, idx[1:])), f"array {a.name}: the chunk index does not increase")
        need(idx[0] == 0 and idx[-1] == start, f"array {a.name}: the chunks do not fill it")
        return idx

    def _chunks(self, a):
        """The decoded chunks of an array."""
        idx, out = self.chunk_index(a), []
        for i in range(len(idx) - 1):
            n = min(a.chunk, a.count - i * a.chunk)
            raw = inflate(self._read(a.offset + idx[i], idx[i + 1] - idx[i], f"array {a.name}"),
                          f"array {a.name} chunk {i}")
            need(len(raw) == n * WIDTH[a.element], f"array {a.name} chunk {i}: wrong decoded size")
            out.append(raw)
        return out

    def array(self, name):
        """All values of an array, every chunk checked: a float as its bits."""
        a = self.arrays[name]
        raw = b"".join(self._chunks(a))
        if a.element in DIGITS:
            w, most = WIDTH[a.element], 10 ** DIGITS[a.element]
            out = [int.from_bytes(raw[i:i + w], "little", signed=True) for i in range(0, len(raw), w)]
            need(all(abs(v) < most for v in out), f"array {name}: more digits than its type holds")
            return out
        out = list(struct.unpack(f"<{a.count}{CODE[a.element]}", raw))
        for b in out if a.element in (F32, F64) else ():
            (f32 if a.element == F32 else f64)(b, f"array {name}")
        return out

    def values(self):
        """All values of all arrays, by name."""
        return {name: self.array(name) for name in self.arrays}

    def name(self, region):
        """The name of a region (§ 5.3), or None when it has none: its offsets are checked
        before its bytes are read."""
        if "regions.name.offsets" not in self.arrays:
            return None
        a, b = self.array("regions.name.offsets")[region:region + 2]
        need(a <= b <= self.arrays["regions.name.bytes"].count and b - a <= 1024,
             f"region {region}: its name is not 0 to 1024 bytes of regions.name.bytes")
        name = text(bytes(self.array("regions.name.bytes")[a:b]), f"the name of region {region}")
        return name if name or self.array("regions.kind")[region] == GROUP else None

    def _leaf(self, above, i, level, ids_end, leaves_end):
        """The leaf of the given level that entry `i` of `above` points to, with where its
        ids and the leaves below it end (§ 2.3)."""
        tid, off, ln, _ = above[i]
        what = f"leaf directory {tid}"
        leaf = parse_dir(inflate(self._read(self.header["leaves"][0] + off, ln, what), what), what)
        need(leaf and leaf[0][0] == tid, f"{what} does not start at its entry's id")
        if i + 1 < len(above):
            ids_end = above[i + 1][0]
        leaves_end = next((e[1] for e in above[i + 1:] if e[3] == 0), leaves_end)
        at = off + ln
        for i, e in enumerate(leaf):
            need(e[0] < ids_end, f"{what} holds a foreign id, past the next entry above it")
            need(e[3] == 1 or (e[3] == 0 and level == 1), f"{what}: a run, or a third level of leaves")
            if e[3]:
                need(e[1] + e[2] <= self.header["data"][1], f"{what}: entry outside the tile data")
                # A leaf entry between two tiles stands for others.
                need(not (i and leaf[i - 1][3]) or e[1] == leaf[i - 1][1] + leaf[i - 1][2],
                     f"{what}: tiles share or skip bytes")
            else:
                need(e[1] == at, f"{what}: leaf directories share or skip bytes")
                at += e[2]
        need(at == leaves_end, f"{what}: the leaves do not fill the leaf directories")
        return leaf, level + 1, ids_end, leaves_end

    def _top(self):
        return self.root, 1, 1 << 64, self.header["leaves"][1]

    def _load(self, entry):
        """A tile with the lookup checks of § 2.4."""
        tid, off, ln, _ = entry
        what = f"tile {tid}"
        payload = inflate(self._read(self.header["data"][0] + off, ln, what), what)
        try:
            t = decode_tile(payload)
        except EgmapError as e:
            raise EgmapError(f"{what}: {str(e).removeprefix('tile: ')}") from None
        z, maxz, tb = t["z"], self.header["max_zoom"], self.table
        need(tile_id(z, t["x"], t["y"]) == tid, f"{what} is not stored under its own id")
        need(z <= maxz, f"{what}: zoom past the header's zooms")
        need(not (tb["summary"] and t["nodes"]), f"{what}: a summary map holds no nodes")
        need(t["cover"] < tb["regions"], f"{what}: a covering region that the map does not have")
        for r in t["regions"]:
            need(r[0] < tb["regions"], f"{what}: a region that the map does not have")
            need(r[7] != OTHER or tb["summary"], f"{what}: region of kind other in a full map")
        for n in t["nodes"]:
            need(n[0] < tb["nodes"], f"{what}: a node that the map does not have")
            need(n[1] < tb["regions"], f"{what}: node {n[0]}: a region that the map does not have")
        return t

    def tile(self, z, x, y):
        """§ 2.4 lookup: the last entry at or below the id, through at most two leaves. None
        when the file does not have the tile: `drawn_from` says what it shows."""
        if not (0 <= z <= MAX_ZOOM and 0 <= x < 1 << z and 0 <= y < 1 << z):
            return None
        tid = tile_id(z, x, y)
        directory, *rest = self._top()
        while True:
            i = bisect_right([e[0] for e in directory], tid) - 1
            if i < 0:
                return None
            if directory[i][3]:
                return self._load(directory[i]) if directory[i][0] == tid else None
            directory, *rest = self._leaf(directory, i, *rest)

    def _tile_entries(self, directory, *rest):
        for i, e in enumerate(directory):
            if e[3]:
                yield e
            else:
                yield from self._tile_entries(*self._leaf(directory, i, *rest))

    def tiles(self):
        """Every tile in tile-id order, checking how they fill the tile data (§ 2.3)."""
        end = count = deepest = 0
        for e in self._tile_entries(*self._top()):
            need(e[1] == end, f"tile data: tiles share or skip bytes at tile {e[0]}")
            end, count = e[1] + e[2], count + 1
            t = self._load(e)
            deepest = t["z"]
            yield t
        need(end == self.header["data"][1], "tile data: tiles do not end at the end of the tile data")
        need(count == self.header["tiles"], "the directory does not account for every tile of the header")
        need(deepest == self.header["max_zoom"], "the header's zooms are not those of the tiles")


def open_map(path):
    return MapFile(path)


def text(raw, what):
    try:
        return raw.decode("utf-8")
    except UnicodeDecodeError:
        raise EgmapError(f"{what} is not UTF-8") from None


def lists(vals, group, values):
    """The rows of `<group>.offsets` over `<group>.<values>`."""
    off, v = vals[f"{group}.offsets"], vals[f"{group}.{values}"]
    need(off[0] == 0, f"{group}.offsets does not start at 0")
    need(all(a <= b <= len(v) for a, b in zip(off, off[1:])), f"{group}.offsets decreases or overruns")
    need(off[-1] == len(v), f"{group}.offsets does not end at the last value")
    rows = [v[a:b] for a, b in zip(off, off[1:])]
    for i, row in enumerate(rows):
        need(all(a < b for a, b in zip(row, row[1:])), f"{group}: row {i} of {values} does not increase strictly")
    return rows


def discs_of(vals):
    """The disc of each region, from `regions.disc`."""
    flat = [f32(b, "regions.disc") for b in vals["regions.disc"]]
    return list(zip(flat[::3], flat[1::3], flat[2::3]))


def drawing(m, vals):
    """For each region, the zoom from which § 3.1 draws it, `PAST` when none does, and the
    one from which what it holds shows."""
    par, kind, zoom = vals["regions.parent"], vals["regions.kind"], m.metadata.said["zoom"]
    first, opened, around = [PAST], [0], [math.inf]
    for i, (_, _, r) in enumerate(discs_of(vals)[1:], 1):
        p = par[i]
        # It fills the drawn region around it, or is an aggregate in one: what it holds is
        # drawn as if that one held it.
        if 10 * r > 9 * around[p] or kind[i] == kind[p] == AGGREGATE:
            first.append(PAST)
            opened.append(opened[p])
            around.append(around[p])
        else:
            first.append(max(size(r, zoom["region_px"]), opened[p]))
            opened.append(max(size(r, zoom["open_px"]), first[i]))
            around.append(r)
    return first, opened


def check_regions(m, vals):
    """The rules of the region table and of the names (§ 5.3, § 3.2). Gives the children of
    each region, the depths and the names."""
    nodes, regions, summary = m.table["nodes"], m.table["regions"], m.table["summary"]
    discs, nested = discs_of(vals), m.metadata.layout == "nested-discs"
    par, kind, nn, merged = (vals["regions." + n] for n in ("parent", "kind", "nodes", "merged"))
    need(par[0] == 0 and kind[0] == ROOT and nn[0] == nodes and discs[0] == (0.5, 0.5, 0.5),
         "region 0 is not the root of all nodes")
    depth, children = [0] * regions, [[] for _ in range(regions)]
    for i in range(regions):
        what = f"region {i}"
        if i:
            p = par[i]
            order = f"{what} is not numbered breadth first"
            need(p < i and p >= par[i - 1], f"{order}: its parent is not below it, or below the one before")
            need(kind[i] != ROOT, f"{order}: it is a root")
            depth[i] = depth[p] + 1
            need(depth[i] <= 255, f"{what}: deeper than 255")
            need(kind[i] != SUPER or kind[p] in (SUPER, ROOT, AGGREGATE), f"{what} is a super region in one of a level below")
            need(not children[p] or nn[i - 1] >= nn[i], f"{order}: a sibling before it is smaller")
            children[p].append(i)
            x, y, r = discs[i]
            need(0 <= x <= 1 and 0 <= y <= 1 and 0 < r <= 1 and (not nested or inside(discs[i], discs[p])),
                 f"{what} has no disc in that of its parent")
        need(kind[i] != OTHER or summary, f"{what} is of kind other in a full map")
        # The root's count is the table's `nodes`, which may be 0 (§ 5.3).
        need(nn[i] >= 1 or not i, f"{what} has no node")
        need((merged[i] >= 1) == (kind[i] in (AGGREGATE, OTHER)), f"{what} has merged regions that its kind does not have, or none")
    for i in range(regions):
        need(sum(nn[c] for c in children[i]) <= nn[i], f"region {i}: its children have more nodes than it")
    need(sum(nn[c] for c in children[0]) == nn[0], "the children of the root do not hold every node")
    if "regions.split.weak" in vals:
        strength = zip(*(vals["regions.split." + n] for n in ("weak", "with", "without")))
        for i, (weak, *bits) in enumerate(strength):
            bits = [struct.unpack("<d", struct.pack("<Q", b))[0] for b in bits]
            need(weak <= 1 and min(bits) >= 0 if children[i] else weak == 0 and bits == [0, 0],
                 f"regions.split says what cannot be of region {i}")
    grouped = GROUP in kind or UNGROUPED in kind
    origin = m.metadata.said["source"]["hierarchy"]["from"]
    need(not (COMMUNITY in kind and (grouped or origin in ("column", "outside"))),
         "regions: communities beside groups, or not from a result")
    if "regions.name.offsets" not in vals:
        need(GROUP not in kind, "regions: a map with groups has no names")
        return children, depth, [None] * regions
    off, raw = vals["regions.name.offsets"], bytes(vals["regions.name.bytes"])
    need(all(0 <= b - a <= 1024 for a, b in zip(off, off[1:])), "the name of a region is not 0 to 1024 bytes")
    need(off[0] == 0 and off[-1] == len(raw), "regions.name.offsets does not cover the names")
    names = [text(raw[a:b], "a name of a region") for a, b in zip(off, off[1:])]
    # The empty text is the name of a group, and no name of another region (§ 5.3).
    return children, depth, [name if name or k == GROUP else None for name, k in zip(names, kind)]


def check_order(m, vals, children):
    """The map order (§ 5.5). Gives the map positions of the nodes that each region holds
    outside its children."""
    nn = vals["regions.nodes"]
    if "order.map" not in vals:
        return None
    order, inverse, first = vals["order.map"], vals["order.inverse"], vals["regions.first"]
    need(sorted(order) == list(range(len(order))) and all(inverse[v] == p for p, v in enumerate(order)),
         "order.map and order.inverse are not inverse permutations")
    need(first[0] == 0, "regions.first: the root does not start at 0")
    own = []
    for i, kids in enumerate(children):
        at = first[i]
        for c in kids:
            need(first[c] == at, f"regions.first: region {c} does not start where the nodes before it end")
            at += nn[c]
        held = order[at:first[i] + nn[i]]
        need(all(a < b for a, b in zip(held, held[1:])), f"order.map: the nodes of region {i} do not increase")
        own.append(range(at, first[i] + nn[i]))
    return own


def check_links(m, vals):
    """The arrays of nodes and links (§ 5.3). Gives the degree of the node at each map
    position."""
    nodes, source = m.table["nodes"], m.metadata.said["source"]
    ids = vals.get("nodes.graph", [])
    need(all(a < b for a, b in zip(ids, ids[1:])) and all(v < source["nodes"] for v in ids[-1:]),
         "nodes.graph: not increasing strictly below the graph's nodes")
    if "adjacency.offsets" not in vals:
        return []
    for b in vals["positions"]:
        need(0.0 <= f32(b, "positions") <= 1.0, "a position outside the unit square")
    rows = lists(vals, "adjacency", "targets")
    place = {}
    for u, row in enumerate(rows):
        need(all(v < nodes and v != u for v in row), f"adjacency: row {u} has a neighbour that is no node, or itself")
        for v in row:
            place[u, v] = len(place)
    need(all((v, u) in place for u, v in place), "adjacency.targets is not symmetric")
    loops = vals.get("adjacency.loops", [])
    need(all(a < b for a, b in zip(loops, loops[1:])) and all(v < nodes for v in loops),
         "adjacency.loops does not increase below the nodes")
    # Both ends of a link say the same of it.
    dirs = vals.get("adjacency.dir", [])
    need(all(1 <= d <= 3 for d in dirs), "adjacency.dir: a link of no direction")
    turned = {1: 2, 2: 1, 3: 3}
    need(all(dirs[i] == turned[dirs[place[v, u]]] for (u, v), i in place.items() if dirs),
         "adjacency.dir: a link has another direction from its two ends")
    # A link from `u` to a higher `v` counts once: its pairs, 1 or 2.
    pairs = sum(dirs[i] == 3 if dirs else 0 for (u, v), i in place.items() if u < v) + len(place) // 2
    need(pairs + len(loops) == m.table["edges"], "the links and the loops are not the pairs of the map")
    for name, measure in m.metadata.measures.items():
        ways = (".out", ".in") if source["directed"] else ("", "")
        one, other = (vals.get(f"measures.{name}.links{w}") for w in ways)
        if one is None:
            continue
        need(all(one[i] == other[place[v, u]] for (u, v), i in place.items()),
             f"measure {name}: a link has other amounts from its two ends")
        # An amount belongs to a pair of the graph, and a pair has an event or more.
        for way, amounts in ((1, one), (2, other)):
            for i, a in enumerate(amounts):
                there = dirs[i] & way if dirs else True
                need(a or measure["kind"] != "events" if there else a == 0,
                     f"measure {name}: links{ways[way - 1]} has an amount of no pair, or a pair of no event")
    degrees = [len(row) for row in rows]
    for p in loops:
        degrees[p] += 2
    return degrees


def stands_out(d, n, s):
    """Whether a node of degree `d` stands out among `n` whose degrees add up to `s`: the
    steps of § 5.3, in their order."""
    if d * n < s:
        return False
    mean = float(s) / float(n)
    u, t, i = 1.0, 1.0, d + 1
    while True:
        t = (t * mean) / i
        if u + t == u:
            break
        u, i = u + t, i + 1
    w, low, t = (n - 1) * u, 0.0, 1.0
    for i in range(d, 0, -1):
        t = (t * i) / mean
        if low + t > w:
            return True
        if low + t == low:
            return False
        low += t
    return False


def check_members(vals, degrees):
    """`regions.main` (§ 5.3): the main members that the degrees give."""
    for r, first in enumerate(vals.get("regions.first", [])):
        held = range(first, first + vals["regions.nodes"][r])
        want = []
        if held and vals["regions.kind"][r] not in (AGGREGATE, OTHER, UNGROUPED):
            total = sum(degrees[p] for p in held)
            best = sorted(held, key=lambda p: (-degrees[p], vals["order.map"][p]))[:3]
            for p in best:
                if not (stands_out(degrees[p], len(held), total) and 10 * degrees[p] >= degrees[best[0]]):
                    break
                want.append(p)
        need(vals["regions.main"][3 * r:3 * r + 3] == (want + [NO_MEMBER] * 3)[:3],
             f"regions.main of region {r} is not what the degrees of its nodes give")


def check_rows(vals, children, depth):
    """The rows that name the regions that pairs join to a region (§ 5.3)."""
    par = vals["regions.parent"]
    if "matrix.pairs" in vals:
        for p, row in enumerate(lists(vals, "matrix", "pairs")):
            need(not row or len(children[p]) <= MAX_RANK, f"matrix: row {p} of a parent of too many children")
            need(all(1 <= e >> 16 < (e & 0xFFFF) <= len(children[p]) for e in row),
                 f"matrix: row {p} has a bad pair")
    if "outer.regions" in vals:
        for r, row in enumerate(lists(vals, "outer", "regions")):
            for g in row:
                need(g < len(par), f"outer: row {r} names no region")
                a = r
                while depth[a] > depth[g]:
                    a = par[a]
                need(a not in (r, g) and par[a] == par[g],
                     f"outer: row {r} names a region that is no sibling of one around it")


def check_measures(m, vals, children):
    """The amounts add up exactly, and the rows name where they go (§ 5.3). Gives of how
    many regions the rows hold all that crosses their edge, and of how many a part."""
    nn, par, full = vals["regions.nodes"], vals["regions.parent"], not m.table["summary"]
    directed = m.metadata.said["source"]["directed"]
    crossing = ("out", "in") if directed else ("external",)
    ways = (".out", ".in") if directed else ("",)
    between, outer = (tuple(rows + w for w in ways if array in vals)
                      for rows, array in (("matrix", "matrix.pairs"), ("outer", "outer.regions")))
    # Whether the children of a region hold all its nodes, and whether the rows of a region
    # can name all that crosses its edge.
    split = [sum(nn[c] for c in kids) == nn[p] for p, kids in enumerate(children)]
    held, ranked = [True], [len(children[p]) <= MAX_RANK for p in par]
    for p in par[1:]:
        held.append(held[p] and split[p])
    named = [a and b for a, b in zip(held, ranked)]
    amounts = {name: {a: [*map(number(AMOUNTS[measure["type"]]), vals[f"measures.{name}.{a}"])]
                      for a in ("internal", *crossing, *between, *outer)}
               for name, measure in m.metadata.measures.items()}
    kinds = {measure["kind"]: amounts[name] for name, measure in m.metadata.measures.items()}
    if "pairs" in kinds:
        pairs = kinds["pairs"]
        need(pairs["internal"][0] == m.table["edges"], "the root does not hold every pair of the map")
        for array, rows in (("matrix.pairs", between), ("outer.regions", outer)):
            need(all(map(any, zip(*(pairs[a] for a in rows)))), f"an entry of {array} has no pair")
        for a, events in kinds.get("events", {}).items():
            need(all(e >= p for e, p in zip(events, pairs[a])), f"{a}: fewer events than pairs")
    for name, measure in m.metadata.measures.items():
        of, what = amounts[name], f"measure {name}"
        need(all(of[a][0] == 0 for a in crossing), f"{what}: something leaves or enters the root")
        if measure["type"] != "float64":
            counts = measure["kind"] != "sum"
            check_sums(vals, children, split, of, crossing, between if full else (), counts, what)
            if full and between:
                rows = rows_of(vals, children, of, between, outer)
                check_siblings(vals, children, split, named, rows, [of[a] for a in crossing], counts, what)
        check_extents(vals, name, measure, [of[a] for a in between], [of[a] for a in outer], ways, what)
    return [sum(named[1:]), len(named) - 1 - sum(named[1:])] if full and between else [0, 0]


def check_sums(vals, children, split, of, crossing, between, counts, what):
    """The amounts of a region are those of its children together, and what joins these."""
    inside, twice = of["internal"], 1 if len(crossing) == 2 else 2
    for p, kids in enumerate(children):
        if not kids or not (split[p] or counts):
            continue
        sums = [(twice * inside[p] + of[a][p], sum(twice * inside[c] + of[a][c] for c in kids)) for a in crossing]
        if between and len(kids) <= MAX_RANK:
            entries = range(*vals["matrix.offsets"][p:p + 2])
            sums.append((inside[p], sum(inside[c] for c in kids) + sum(of[a][e] for a in between for e in entries)))
        need(all(a == b if split[p] else a >= b for a, b in sums),
             f"{what}: the children of region {p} do not add up to it")


def rows_of(vals, children, of, between, outer):
    """For each direction from a region, and each region: what joins it to its siblings, and
    what joins it to the regions of its outer row, by their ids."""
    empty = lambda: [{} for _ in children]
    sides = [(empty(), empty()) for _ in between]
    for p, kids in enumerate(children):
        for e in range(*vals["matrix.offsets"][p:p + 2]):
            pair = vals["matrix.pairs"][e]
            i, j = kids[(pair >> 16) - 1], kids[(pair & 0xFFFF) - 1]
            for k, a in enumerate(between):
                # What leaves the one enters the other.
                sides[k][0][i][j] = of[a][e]
                sides[-1 - k][0][j][i] = of[a][e]
        for e in range(*vals["outer.offsets"][p:p + 2]):
            for k, a in enumerate(outer):
                sides[k][1][p][vals["outer.regions"][e]] = of[a][e]
    return sides


def check_siblings(vals, children, split, named, sides, edges, counts, what):
    """The rows of a region against what crosses its edge, and against the outer rows of
    its children, region by region."""
    par = vals["regions.parent"]
    for (mates, others), edge in zip(sides, edges):
        for r in range(1, len(par)):
            total = sum(mates[r].values()) + sum(others[r].values())
            need(total == edge[r] if named[r] else total <= edge[r] or not counts,
                 f"{what}: the rows of region {r} are not what crosses its edge")
    for mates, others in sides:
        for r, kids in enumerate(children):
            if not kids or not split[r] or len(children[par[r]]) > MAX_RANK:
                continue
            sums = {}
            for c in kids:
                for g, a in others[c].items():
                    sums[g] = sums.get(g, 0) + a
            own = {**mates[r], **others[r]}
            need(all(own.get(g, 0) == sums.get(g, 0) for g in {*own, *sums}),
                 f"{what}: the outer rows of the children of region {r} do not add up to its amounts")


def check_extents(vals, name, measure, between, outer, ways, what):
    """`between_regions` and `between_nodes`: the least and the largest amount."""
    ends = lambda amounts: {"least": min(amounts), "most": max(amounts)} if amounts else None
    added = lambda arrays: [sum(entry) for entry in zip(*arrays)]
    said = {key: measure[key] and {k: v if isinstance(v, float) else int(v) for k, v in measure[key].items()}
            for key in ("between_regions", "between_nodes")}
    good = said["between_regions"] == ends(added(between) + added(outer))
    links = [vals.get(f"measures.{name}.links{w}") for w in ways]
    targets = vals.get("adjacency.targets", [])
    if measure["kind"] == "pairs":
        good &= said["between_nodes"] == ends([1 + (d == 3) for d in vals.get("adjacency.dir", [0] * len(targets))])
    elif links[0] is not None:
        read = number(AMOUNTS[measure["type"]])
        good &= said["between_nodes"] == ends(added([map(read, a) for a in links]))
    else:
        good &= (said["between_nodes"] is not None) == bool(targets)
    need(good, f"{what}: between_regions or between_nodes is not what the arrays give")


def number(element):
    """How a stored value of an element is read: a float from its bits (§ 1)."""
    return {F32: lambda b: f32(b, "a value"), F64: lambda b: f64(b, "a value")}.get(element, lambda v: v)


def rounded(exact):
    """The binary64 value nearest to a fraction, infinite when it is past the largest."""
    try:
        return float(exact)
    except OverflowError:
        return math.inf if exact > 0 else -math.inf


def values_of(vals, name, layer, held):
    """The values of the nodes at the map positions `held`, of those that have one."""
    of = lambda a: vals.get(f"layers.{name}.{a}")
    valid, read = of("valid"), number(LAYER_TYPES[layer["type"]])
    return [read(of("node")[p]) for p in held if valid is None or valid[p >> 3] >> (p & 7) & 1]


def statistics(vals, name, layer, held):
    """What § 5.6 defines over the nodes at the map positions `held`, from their values:
    the count, and the bins or None; for numbers also the sum, the least and the largest
    value, and the spread."""
    of = lambda a: vals.get(f"layers.{name}.{a}")
    element, values = LAYER_TYPES[layer["type"]], values_of(vals, name, layer, held)
    out = {"count": len(values), "hist": None}
    if layer["type"] == "category":
        lows, out["hist"] = None, [0] * len(layer["legend"])
    else:
        lows = of("bins") and [number(element)(v) for v in of("bins")]
        out["hist"] = lows and [0] * len(lows)
        total = sum(map(Fraction, values), Fraction(0))
        out["sum"] = rounded(total) if element in (F32, F64) else int(total)
        out["min"], out["max"] = min(values, default=0), max(values, default=0)
        squares = sum((Fraction(v) ** 2 for v in values), Fraction(0))
        out["m2"] = rounded(squares - total ** 2 / max(len(values), 1))
    for v in values if out["hist"] is not None else ():
        out["hist"][v if lows is None else bisect_right(lows, v) - 1] += 1
    return out


def stored(vals, name, layer, r):
    """What the arrays of a layer say of region `r`, as `statistics` gives it."""
    of = lambda a: vals.get(f"layers.{name}.{a}")
    element, regions = LAYER_TYPES[layer["type"]], len(vals["regions.nodes"])
    b = None if of("hist") is None else len(of("hist")) // regions
    out = {"count": of("region.count")[r], "hist": b if b is None else of("hist")[r * b:r * b + b]}
    if layer["type"] != "category":
        total = F64 if element in (F32, F64) else I128
        out.update({"sum": number(total)(of("region.sum")[r]), "min": number(element)(of("region.min")[r]),
                    "max": number(element)(of("region.max")[r]), "m2": number(F64)(of("region.m2")[r])})
    return out


def check_layers(m, vals, children):
    """The rules of the layers (§ 5.6)."""
    n, nn, full = m.table["nodes"], vals["regions.nodes"], not m.table["summary"]
    for name, layer in m.metadata.layers.items():
        what, of = f"layer {name}", lambda a: vals.get(f"layers.{name}.{a}")
        number_of = number(LAYER_TYPES[layer["type"]])
        rows = [stored(vals, name, layer, r) for r in range(len(nn))]
        bins = of("bins")
        if bins is not None:
            lows = [number_of(v) for v in bins]
            need(all(a < b for a, b in zip(lows, lows[1:])), f"{what}: its bins do not increase strictly")
            need(not rows[0]["count"] or lows[0] <= rows[0]["min"], f"{what}: a value is below its first bin")
        if full:
            known = [True] * n
            if of("valid") is not None:
                bits = [b >> i & 1 for b in of("valid") for i in range(8)]
                known = [b == 1 for b in bits[:n]]
                need(not any(bits[n:]), f"{what}: valid marks a node past the last")
                need(not all(known), f"{what}: valid marks every node")
            values = of("node")
            need(all(k or v == 0 for k, v in zip(known, values)), f"{what}: a value where it has none")
            if layer["type"] == "category":
                need(all(v < len(layer["legend"]) for k, v in zip(known, values) if k),
                     f"{what}: a kind that is not in the legend")
            want = statistics(vals, name, layer, range(n))
            for key in ("min", "max", "sum", "m2", "hist"):
                need(rows[0].get(key) == want.get(key), f"{what}: the root's {key} is not that of the nodes")
            for r, first in enumerate(vals.get("regions.first", [])):
                need(rows[r]["count"] == sum(known[first:first + nn[r]]), f"{what}: the count of region {r} disagrees")
        for r, row in enumerate(rows):
            count, hist, numbers = row["count"], row["hist"], [row[k] for k in ("sum", "min", "max", "m2") if k in row]
            need(count <= nn[r], f"{what}: region {r} disagrees: more values than nodes")
            need(count or not any(numbers), f"{what}: region {r} disagrees: a statistic of no value")
            need(not numbers or row["min"] <= row["max"], f"{what}: region {r} disagrees: its min is above its max")
            need(hist is None or sum(hist) == count, f"{what}: region {r} disagrees: its bins and its count")
        for r, kids in enumerate(children):
            own, parts = rows[r], [rows[c] for c in kids]
            whole = sum(nn[c] for c in kids) == nn[r]
            sums = [(own["count"], sum(p["count"] for p in parts))]
            if own["hist"] is not None:
                sums += zip(own["hist"], map(sum, zip(*(p["hist"] for p in parts))))
            good = all(a == b if whole else a >= b for a, b in sums)
            some = [p for p in parts if p["count"]]
            if "sum" in own and some:
                least, most = min(p["min"] for p in some), max(p["max"] for p in some)
                ends = own["min"], own["max"]
                good &= ends == (least, most) if whole else ends[0] <= least and most <= ends[1]
            if "sum" in own and whole and kids and isinstance(own["sum"], int):
                good &= own["sum"] == sum(p["sum"] for p in parts)
            need(good or not kids, f"{what}: the children of region {r} have other values than it")


def check_statistics(m, vals):
    """Every statistic of every region of a full map, from the values of its nodes: what
    the whole-file check leaves out below the root (§ 2.4)."""
    for name, layer in m.metadata.layers.items():
        for r, first in enumerate(vals.get("regions.first", [])):
            held = range(first, first + vals["regions.nodes"][r])
            want, has = statistics(vals, name, layer, held), stored(vals, name, layer, r)
            for key, v in want.items():
                need(has[key] == v, f"layer {name}: {key} of region {r} is {has[key]}, and its nodes give {v}")


def drawn_from(above, z, x, y, m):
    """What tile `(z, x, y)` holds of what `above` does, the nearest tile above it (§ 3.5): its
    covering region; the ids of its regions, with that, and of its nodes."""
    nested = m.metadata.layout == "nested-discs"
    shape = lambda record, at: disc(record[at:at + 3], "")
    cover = max(((g[9], g[0]) for g in above["regions"] if nested and covers(*shape(g, 1), z, x, y)),
                default=(0, 0))[1]
    return (cover, [g[0] for g in above["regions"] if g[0] == cover or placed(*shape(g, 1), z, x, y)],
            [v[0] for v in above["nodes"] if placed(*shape(v, 2), z, x, y)])


def absent(m, tiles):
    """The tiles that the file does not have, right below one that it has, each as that one
    gives it."""
    has = {(t["z"], t["x"], t["y"]) for t in tiles}
    out = []
    for t in tiles:
        z, x, y = t["z"] + 1, 2 * t["x"], 2 * t["y"]
        for at in ((z, x, y), (z, x, y + 1), (z, x + 1, y), (z, x + 1, y + 1)):
            if z <= m.header["max_zoom"] and at not in has:
                cover, regions, nodes = drawn_from(t, *at, m)
                out.append({"z": z, "x": at[1], "y": at[2], "cover": cover, "regions": regions, "nodes": nodes})
    return out


def check_apart(t, tile, par, depth):
    """Two entities of a tile do not overlap, unless one is in the other, and each is in the covering
    region (§ 3.6)."""
    def within(g, outer):
        while depth[g] > depth[outer]:
            g = par[g]
        return g == outer

    # Each disc with its region, and whether it is that of a node.
    discs = [(disc(g[1:4], ""), g[0], False) for g in t["regions"]]
    discs += [(disc(v[2:5], ""), v[1], True) for v in t["nodes"]]
    need(all(within(g, t["cover"]) for _, g, _ in discs), f"{tile} holds what is not in its covering region")
    discs.sort(key=lambda d: d[0][0] - d[0][2])
    for i, (a, g, node) in enumerate(discs):
        for b, h, other in discs[i + 1:]:
            if b[0] - b[2] > a[0] + a[2]:
                break
            held = not node and within(h, g) or not other and within(g, h)
            need(held or apart(a, b), f"{tile} has two discs that overlap")


def margin(a, b):
    return 0 if a == b else MARGIN[max(a, b)][min(a, b)]


LEVELS = {m: i for i, m in enumerate(sorted({0} | {m for row in MARGIN for m in row}))}
LEVEL = [[LEVELS[margin(a, b)] for b in range(10)] for a in range(10)]


def score(at, used):
    """How good a colouring is (§ 3.2). `at` has how many touching pairs have each margin, the least
    first, and `used` how many tops each colour. Of two lists of as many margins in order, the
    greater is the one with fewer of the first margin of which they have not as many."""
    hues = [hue for hue in range(9) if used[hue]]
    return (min([m for m, n in zip(LEVELS, at) if n][:1] + [ENOUGH]), len(hues),
            min((margin(a, b) for a in hues for b in hues if a < b), default=math.inf), [-n for n in at])


def hues_of(tops):
    """The colours of `tops`, each a disc, a number of nodes and whether it is neutral, by the
    steps of § 3.2."""
    def touch(a, b):
        dx, dy, near = a[0] - b[0], a[1] - b[1], (a[2] + b[2]) + min(a[2], b[2])
        return dx * dx + dy * dy < near * near

    near = [[j for j, other in enumerate(tops) if j != i and touch(top[0], other[0])] for i, top in enumerate(tops)]
    live = [i for i, top in enumerate(tops) if not top[2]]
    pairs = [(i, j) for i, row in enumerate(near) for j in row if i < j and not (tops[i][2] and tops[j][2])]
    best = None
    for k in range(16):
        s, keys = (k + 1) * 2654435769 % 2 ** 32, []
        for top in tops:
            s = (s * 1664525 + 1013904223) % 2 ** 32
            keys.append(s if k else top[1])
        got = [NEUTRAL if top[2] else None for top in tops]
        around = lambda i: {got[j] for j in near[i]} - {None}
        used = lambda hue: sum(c == hue for c in got)
        for _ in live:
            i = max((i for i in live if got[i] is None), key=lambda i: (len(around(i)), keys[i], -i))
            taken = around(i)
            free = [hue for hue in range(9) if hue not in taken]
            apart = lambda hue: min([margin(hue, c) for c in taken] + [ENOUGH])
            got[i] = min(free or range(9), key=lambda hue: (-apart(hue) if free else 0, used(hue), hue))
        at, many = [0] * len(LEVELS), [used(hue) for hue in range(9)]
        for i, j in pairs:
            at[LEVEL[got[i]][got[j]]] += 1

        def move(i, hue):
            for j in near[i]:
                at[LEVEL[got[i]][got[j]]] -= 1
                at[LEVEL[hue][got[j]]] += 1
            many[got[i]] -= 1
            many[hue] += 1
            got[i] = hue

        now = score(at, many)
        for _ in range(20):
            before = now
            for i in live:
                for hue in range(9):
                    old = got[i]
                    move(i, hue)
                    new = score(at, many)
                    if new > now:
                        now = new
                    else:
                        move(i, old)
            if now == before:
                break
        if best is None or now > best[0]:
            best = now, got
    return best[1]


def colours_of(vals):
    """The colour of each region (§ 3.2)."""
    par, kind, nn, discs = vals["regions.parent"], vals["regions.kind"], vals["regions.nodes"], discs_of(vals)
    left_over = [k in (AGGREGATE, OTHER, UNGROUPED) for k in kind]
    tops = [i for i in range(1, len(par)) if par[i] == 0][:COLOURED]
    hues = dict(zip(tops, hues_of([(discs[i], nn[i], left_over[i]) for i in tops])))
    out = [NEUTRAL]
    for i, p in enumerate(par[1:], 1):
        out.append(NEUTRAL if left_over[i] else hues.get(i, NEUTRAL) if p == 0 else out[p])
    return out


def short(name):
    """The short form of a name (§ 3.4)."""
    if len(name) <= 24:
        return name
    return name[:23].rstrip(" ") + "…" if " " in name else name[:6] + "…" + name[-4:]


def check_tiles(m, tiles, vals, own, depth, names):
    """What ties the tiles to the arrays and to each other (§ 3.6), but for the places and the
    degrees of the nodes."""
    par, kind, nn, discs = vals["regions.parent"], vals["regions.kind"], vals["regions.nodes"], discs_of(vals)
    nested, zoom = m.metadata.layout == "nested-discs", m.metadata.said["zoom"]
    need(not nested or min(zoom["region_px"], zoom["node_px"]) >= 1, "the map draws discs of less than a pixel")
    first, opened = drawing(m, vals)
    closest = 4 * (m.header["max_zoom"] + CLOSER)
    colours, regions, nodes, said = colours_of(vals), {}, {}, {}

    def one(seen, key, record, what):
        need(seen.setdefault(key, record) == record, f"{what}: two different records in two tiles")

    def says(rid, name, merged, on):
        """Whether the label of region `rid` may say this. The names of nodes are in no array: that of
        a main member is the one of the first tile."""
        main = vals.get("regions.main", [NO_MEMBER] * 3 * len(par))[3 * rid]
        given = short(names[rid]) if names[rid] else said.setdefault(rid, name) if on and main != NO_MEMBER else ""
        return merged == vals["regions.merged"][rid] and (not on or merged or given == name)

    by_place = {}
    for t in tiles:
        z, x, y, c = t["z"], t["x"], t["y"], t["cover"]
        tile = f"tile {z}/{x}/{y}"
        for g in t["regions"]:
            rid, *shape, name, merged, count, k, colour, deep, zmin, _ = g[:12]
            need(disc(shape, f"region {rid}") == discs[rid] and (count, k, deep) == (nn[rid], kind[rid], depth[rid])
                 and colour == colours[rid], f"region {rid} has another disc, count, kind, depth or colour in a tile")
            need(says(rid, t["strings"][name], merged, g[12] != NEVER),
                 f"region {rid} says another name or count of small regions than the arrays, or than another tile")
            need(not nested or zmin == first[rid], f"region {rid} is not drawn from the zoom of § 3.1")
            need(all(q <= closest or q == NEVER for q in g[12:16]), f"region {rid}: its label changes past the closest view")
            ends = ending(g, nn[0], zoom)
            need(g[16] == (ends if ends <= LAST else NEVER), f"the label of region {rid} does not end at its z_off")
            one(regions, rid, g[:4] + [t["strings"][name]] + g[5:], f"region {rid}")
        for v in t["nodes"]:
            nid, region, *shape, name, _, colour, zmin, z_on, z_below = v
            at = disc(shape, f"node {nid}")
            need(vals["order.inverse"][nid] in own[region] and colour == colours[region]
                 and (not nested or inside(at, discs[region])),
                 f"node {nid} disagrees with its region (map position, colour or disc)")
            need(not nested or zmin == max(size(at[2], zoom["node_px"]), opened[region]),
                 f"node {nid} is not drawn from the zoom of § 3.1")
            main = vals["order.inverse"][nid] == vals["regions.main"][3 * region]
            need(z_below == z_on or main and nn[region] > 1,
                 f"the name of node {nid} is on a box, and it is not the main node of its region")
            need(all(q <= closest or q == NEVER for q in (z_on, z_below)),
                 f"node {nid}: its label changes past the closest view")
            one(nodes, nid, v[:5] + [t["strings"][name]] + v[6:], f"node {nid}")
        need(nested or not c, f"{tile} has a covering region, and the layout is not of nested discs")
        by_place[z, x, y] = t

        # What the nearest tile above has of it; and of the rest, only what begins here.
        up = next((by_place[z - d, x >> d, y >> d] for d in range(1, z + 1) if (z - d, x >> d, y >> d) in by_place), None)
        deepest, old, dots = drawn_from(up, z, x, y, m) if up else (0, [], [])
        known = {g[0] for g in up["regions"]} if up else ()
        here = {g[0]: g for g in t["regions"]}
        need(depth[c] >= depth[deepest], f"{tile} is not in region {deepest}, a deeper one that covers it")
        for g in old:
            need(g in here or g == deepest, f"{tile} lacks region {g}, which the one above it has there")
        drawn = {v[0]: v[8] for v in t["nodes"]}
        for v in dots:
            need(v in drawn, f"{tile} lacks node {v}, which the one above it has there")
        for v, zmin in drawn.items():
            need(v in dots or zmin == z, f"{tile} has node {v}, and the one above it has not")
        for rid, g in here.items():
            need(rid in known or g[10] == z, f"{tile} has region {rid}, and the one above it has not")
        need(z == 0 or any(g[10] == z for g in t["regions"]) or z in drawn.values(),
             f"nothing begins in {tile}: it is not in a map")
        if nested:
            check_apart(t, tile, par, depth)

    for i, z in enumerate(first if nested else ()):
        need(z == PAST or i in regions, f"region {i} is drawn, and is in no tile")
    # The first zoom at which a node of each region, at any depth, is drawn.
    zooms = [NEVER] * len(par)
    for _, region, *_, zmin, _, _ in nodes.values():
        zooms[region] = min(zooms[region], zmin)
    for i in range(len(par) - 1, 0, -1):
        zooms[par[i]] = min(zooms[par[i]], zooms[i])
        if i in regions:
            need(regions[i][11] == zooms[i], f"the first zoom of the nodes of region {i} is not its z_nodes")

    children = [[] for _ in par]
    for i, p in enumerate(par[1:], 1):
        children[p].append(i)
    drawn_at = lambda i: regions[i][10] if i in regions else PAST

    def covered(g, z, x, y):
        """Whether a region in region `g`, drawn at zoom `z`, covers the tile."""
        return any(drawn_at(i) <= z and covers(*discs[i], z, x, y) or covered(i, z, x, y)
                   for i in children[g] if 2 * discs[i][2] >= 1 / (1 << z))

    def held(what, at, z, region=None):
        """The tiles of zoom `z`, at which an entity begins, that hold it."""
        need(z == 0 or pixels(at[2], 4 * z) < 1024, f"{what} has 1024 pixels or more where it begins")
        n = 1 << z
        # A tile more on each side than the disc reaches.
        near = [range(max(math.floor((c - at[2]) * n) - 1, 0), min(math.floor((c + at[2]) * n) + 2, n)) for c in at[:2]]
        for x in near[0]:
            for y in near[1]:
                if placed(*at, z, x, y) or (region is not None and nested and covers(*at, z, x, y)
                                            and not covered(region, z, x, y)):
                    yield by_place.get((z, x, y))

    late = "a tile in which something begins does not have it, or is not in the file: {}".format
    ids = {(at, rows): {r[0] for r in t[rows]} for at, t in by_place.items() for rows in ("regions", "nodes")}
    in_tile = lambda t, rows, i: t is not None and i in ids[(t["z"], t["x"], t["y"]), rows]
    for nid, v in nodes.items():
        for t in held(f"node {nid}", disc(v[2:5], ""), v[8]):
            need(in_tile(t, "nodes", nid), late(f"node {nid}"))
    for rid, g in regions.items():
        for t in held(f"region {rid}", discs[rid], g[10], rid):
            need(in_tile(t, "regions", rid), late(f"region {rid}"))
    need(m.table["nodes"] - len(nodes) == m.metadata.said["undrawn_nodes"],
         "undrawn_nodes is not the nodes that no tile has")


def check_places(tiles, vals, degrees):
    """A tile draws a node as the arrays have it (§ 3.6)."""
    for t in tiles:
        for nid, _, x, y, _, _, degree, *_ in t["nodes"]:
            p = vals["order.inverse"][nid]
            need((x, y) == tuple(vals["positions"][2 * p:2 * p + 2]) and degree == degrees[p],
                 f"node {nid}: a tile draws a node with another place or degree than the arrays have")


def page_of(raw, names):
    """The content of a page of names, or of the index (§ 5.7): the integers before its texts, the
    texts, and the integers beside each."""
    what, pos = "a page of search.*", 0

    def ints(k):
        nonlocal pos
        out = []
        for _ in range(k):
            v, pos = varint(raw, pos, what)
            out.append(v)
        return out

    head = ints(3 if names else 4)
    [size] = ints(1)
    count = head[1]
    need(1 <= count <= len(raw) // 3, f"{what}: no text, or more than it has room for")
    need(not names or head[2] <= 1, f"{what}: a text goes on or not")
    parts, texts, last = [ints(2) for _ in range(count)], [], b""
    need(all(length <= WHOLE + 4 and shared <= min(length, before)
             for (length, shared), (before, _) in zip(parts, [[0, 0], *parts])),
         f"{what}: a text is too long, or shares more than there is")
    need(sum(length - shared for length, shared in parts) == size,
         f"{what}: the texts do not have the bytes that it says")
    for length, shared in parts:
        need(pos + length - shared <= len(raw), f"{what}: the texts do not have the bytes that it says")
        last = last[:shared] + raw[pos:pos + length - shared]
        pos += length - shared
        texts.append(last)
    beside = [ints(1 if names else 2) for _ in texts]
    need(not any(raw[pos:]), f"{what}: bytes after its content")
    return head, texts, beside


def in_tile(name):
    """The name of a node as a tile has it (§ 3.3), from the bytes of its identifier."""
    if len(name) <= 120:
        return name.decode()
    end = 117
    while name[end] & 0xC0 == 0x80:
        end -= 1
    return name[:end].decode() + "…"


def names_of(pages, nodes):
    """The names of the pages of `search.0` with their nodes, and how many are at the end of each
    page."""
    names, ends, more = [], [], []
    for raw in pages:
        (before, _, goes_on), texts, steps = page_of(raw, True)
        need(before == len(names), "a page of search.*: other names than there are before it")
        node = 0
        for text, [step] in zip(texts, steps):
            node += step >> 1 if step % 2 == 0 else -(step >> 1) - 1
            need(0 <= node < nodes, "a page of search.*: a node that the map does not have")
            try:
                own = text.decode("utf-8")
            except UnicodeDecodeError:
                raise EgmapError("a page of search.*: a text that is not UTF-8") from None
            need(len(own[:-1].encode()) <= WHOLE, "a page of search.*: a beginning that is longer than the least")
            need(not names or names[-1] < (text, node), "a page of search.*: the names are not in order")
            names.append((text, node))
        ends.append(len(names))
        more.append(goes_on == 1)
    need(sorted(node for _, node in names) == list(range(nodes)), "a node is twice in search.0, or not in it")
    need(more == [e < len(names) and names[e - 1][0] == names[e][0] for e in ends],
         "a page of search.*: whether its last text goes on is wrong")
    return names, ends


def index_of(pages, below):
    """The content of the pages of a level, which say of all the `below` pages below them, one after
    the other."""
    pages, child = [page_of(raw, False) for raw in pages], 0
    for (_, count, first, _), _, _ in pages:
        need(first == child, "a page of search.*: it is not about the pages below it that follow")
        child += count
    need(child == below, "a page of search.*: other pages than there are below it")
    return pages


def check_index(pages, places, names, below):
    """The pages of a level over those that start and end at `places`, of which `below` has how many
    names are up to the end of each, and the bound that they have for the level under them; gives the
    same of its own."""
    child, above = 0, []
    for (before, _, _, start), bounds, beside in pages:
        need((before, start) == (below[child - 1][0] if child else 0, places[child]),
             "a page of search.*: it is not about the pages below it that follow")
        for bound, [size, held] in zip(bounds, beside):
            end, own = below[child]
            need(size == places[child + 1] - places[child] and held == end - (below[child - 1][0] if child else 0),
                 "a page of search.*: a page below it has another length, or other names")
            last, after = names[end - 1][0], names[end][0] if end < len(names) else None
            need(bound == last if after in (None, last) else last <= bound < after,
                 "a page of search.*: a bound is not between two pages")
            need(own in (None, bound), "a page of search.*: its bound is not that of the last page below it")
            child += 1
        above.append((end, bound))
    return above


def check_search(m, tiles):
    """The names of the nodes with their types in the order of the search, and what its pages say of one another
    (§ 5.7)."""
    levels = [m.arrays[f"search.{k}"] for k in range(16) if f"search.{k}" in m.arrays]
    if not levels:
        return None
    pages = [m._chunks(a) for a in levels]
    index = [index_of(raws, len(below)) for below, raws in zip(pages, pages[1:])]
    names, ends = names_of(pages[0], m.table["nodes"])
    below = [(end, None) for end in ends]
    for level, own in zip(levels, index):
        below = check_index(own, m.chunk_index(level), names, below)
    of = dict(map(reversed, names))
    need(all(t["strings"][v[5]] == in_tile(of[v[0]]) for t in tiles for v in t["nodes"]),
         "a tile gives a node another name than search.*")
    return [[text.decode(), node, m.metadata.type_of(node)] for text, node in names]


def dump(path):
    m = open_map(path)
    try:
        tiles = list(m.tiles())
        vals = m.values()
        children, depth, names = check_regions(m, vals)
        own = check_order(m, vals, children)
        check_tiles(m, tiles, vals, own, depth, names)
        degrees = check_links(m, vals)
        check_places(tiles, vals, degrees)
        check_members(vals, degrees)
        check_rows(vals, children, depth)
        rows = check_measures(m, vals, children)
        check_layers(m, vals, children)
        found = check_search(m, tiles)
        meta, kinds = m.metadata, sorted({k for k in vals["regions.kind"] if k > UNGROUPED})
        shown = {I128: str, I256: lambda v: f"{v % (1 << 256):064x}"}
        return {"info": m.table, "zooms": [0, m.header["max_zoom"]],
                "tile_count": m.header["tiles"], "metadata": meta.said,
                "unknown": m.unknown + [f"region kind {k}" for k in kinds],
                "main": meta.main, "names": names,
                "sections": [{"name": a.name, "element": a.element, "chunk": a.chunk, "count": a.count}
                             for a in m.arrays.values()],
                "arrays": {n: [*map(shown[a.element], vals[n])] if a.element in shown else vals[n]
                           for n, a in m.arrays.items()},
                "search": found, "tiles": tiles, "absent": absent(m, tiles), "rows": rows}
    finally:
        m.close()


def main():
    ap = argparse.ArgumentParser(description="Independent reader of .egmap map files.")
    sub = ap.add_subparsers(dest="cmd", required=True)
    sub.add_parser("dump").add_argument("path")
    t = sub.add_parser("tile")
    t.add_argument("path")
    for c in "zxy":
        t.add_argument(c, type=int)
    args = ap.parse_args()
    try:
        if args.cmd == "dump":
            out = dump(args.path)
        else:
            m = open_map(args.path)
            try:
                out = m.tile(args.z, args.x, args.y)
            finally:
                m.close()
    except EgmapError as e:
        out = {"error": str(e)}
    except (OSError, MemoryError, RecursionError) as e:
        out = {"error": f"{type(e).__name__}: {e}"}
    print(json.dumps(out, separators=(",", ":")))


if __name__ == "__main__":
    main()
