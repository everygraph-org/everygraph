#!/usr/bin/env python3
# SPDX-License-Identifier: Apache-2.0 OR MIT
"""Independent reader of the `.egmap` map file, version 1.0.

This reader is written from `docs/spec/egmap.md` (and the public PMTiles v3
specification) alone, without the Rust code. It shows that a third party can implement
a reader from the text. It applies every reading rule of the specification and refuses a
file that breaks one.

Usage:
    python3 -I tools/egmap.py dump PATH          the whole file as one line of JSON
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

CAP = 1 << 20
LEAST_CHUNK = 1024
MAX_RANK = 65535
FIRST = 16384
MAX_ZOOM = 16
U8, U16, U32, U64, F32, I32, I64, F64, TABLE_OF, I128, I256 = range(1, 12)
WIDTH = {U8: 1, U16: 2, U32: 4, U64: 8, F32: 4, I32: 4, I64: 8, F64: 8, TABLE_OF: 64, I128: 16, I256: 32}
CODE = {U8: "B", U16: "H", U32: "I", U64: "Q", F32: "I", I32: "i", I64: "q", F64: "Q"}  # floats: their bits
DIGITS = {I128: 38, I256: 76}
HEADER = struct.Struct("<7sB11Q6B4iB2i")
TABLE = struct.Struct("<8sHHIQQQII")
ENTRY = struct.Struct("<32sB3sIQQQ")
NAME_CHARS = set(b"abcdefghijklmnopqrstuvwxyz0123456789._-")
REGION_COLS = "IIIIQBBB"
NODE_COLS = "IIIIIIQBB"
LABEL_COLS = "IIBBB"
COMMUNITY, SUBCOMMUNITY, AGGREGATE, OTHER, SUPER, ROOT, GROUP, UNGROUPED = range(8)
FAMILIES = ("attributes", "layers", "measures", "time")
AMOUNTS = {"uint64": U64, "decimal128": I128, "decimal256": I256, "float64": F64}
LAYER_TYPES = {"uint8": U8, "uint16": U16, "uint32": U32, "uint64": U64, "int32": I32, "int64": I64,
               "float32": F32, "float64": F64, "decimal128": I128, "decimal256": I256, "category": U8}
COLUMN_TYPES = re.compile(
    r"u?int(8|16|32|64)|float(32|64)|bool|dictionary|timestamp\[(s|ms|us|ns)\]|"
    r"fixed_size_binary\[(?P<width>[1-9][0-9]*)\]|"
    r"decimal(?P<bits>128|256)\((?P<digits>[1-9][0-9]*), (?P<scale>0|-?[1-9][0-9]*)\)")
THRESHOLDS = ("region_px", "open_px", "node_px", "label_off_px")


class EgmapError(Exception):
    pass


def need(cond, msg):
    if not cond:
        raise EgmapError(msg)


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
    # § 3.5: meets and does not cover.
    x0, x1, y0, y1 = bounds(z, tx, ty)
    dx, dy = max(x0 - x, x - x1, 0.0), max(y0 - y, y - y1, 0.0)
    return dx * dx + dy * dy <= r * r and not covers(x, y, r, z, tx, ty)


def inside(c, p):
    # § 3.5, containment.
    a, b, d = c[0] - p[0], c[1] - p[1], p[2] - c[2]
    return c[2] <= p[2] and a * a + b * b <= d * d


def decode_tile(payload):
    """Decode an inflated tile payload and apply the rules of § 4.3."""
    p = payload
    need(len(p) >= 48, "tile: payload shorter than its header")
    magic, major, _minor, z = struct.unpack_from("<4sHHB", p, 0)
    need(magic == b"EGMT", "tile: bad magic")
    need(major == 1, f"tile: later format (version {major})")
    need(not any(p[9:12]), "tile: reserved bytes not zero")
    need(z <= MAX_ZOOM, f"tile: z above {MAX_ZOOM}")
    x, y, cover = struct.unpack_from("<III", p, 12)
    need(x < 1 << z and y < 1 << z, "tile: x or y not below 2^z")
    omitted = list(struct.unpack_from("<3Q", p, 24))
    blocks, pos, last = {}, 48, 0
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
        if num <= 4:
            need(tag & 0x80000000, f"tile: block {num} without its required bit")
            blocks[num] = (rows, body)
        else:
            need(not tag & 0x80000000, f"tile: unknown required block {num}")
    get = lambda n, spec, what: columns(blocks[n][1], blocks[n][0], spec, what) if n in blocks else []
    regions = get(1, REGION_COLS, "regions")
    nodes = get(2, NODE_COLS, "nodes")
    labels = get(3, LABEL_COLS, "labels")
    strings = []
    if 4 in blocks:
        rows, body = blocks[4]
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
    for rid, *geo, nn, kind, colour, zmin in regions:
        what = f"region {rid}"
        need(rid > prev, "regions: ids do not increase strictly from 1")
        prev = rid
        need(kind != ROOT and colour <= 4, f"{what}: kind or colour out of range")
        need(zmin <= z, f"{what}: zmin above the tile's zoom")
        need(nn >= 1, f"{what}: nodes is 0")
        need(placed(*disc(geo, what), z, x, y), f"{what}: disc does not meet the tile or covers it")
    need(cover not in {r[0] for r in regions}, "tile: cover is a region of the tile")
    prev = -1
    for nid, region, *geo, name, _degree, colour, zmin in nodes:
        what = f"node {nid}"
        need(nid > prev, "nodes: ids do not increase strictly")
        prev = nid
        need(region >= 1, f"{what}: region is 0")
        need(colour <= 4, f"{what}: colour out of range")
        need(zmin <= z, f"{what}: zmin above the tile's zoom")
        need(name < len(strings), f"{what}: name is not a string of the tile")
        need(placed(*disc(geo, what), z, x, y), f"{what}: disc does not meet the tile or covers it")
    prev = -1
    for ent, text, z_on, z_off, anchor in labels:
        need(ent > prev, "labels: entities do not increase strictly")
        prev = ent
        nr, ne = len(regions), len(regions) + len(nodes)
        need(ent < ne or (ent == ne and cover), "label: entity not in the tile, nor a covering region")
        need(text < len(strings), "label: text is not a string of the tile")
        # § 4.3 rule 5: no zmin check for the covering region's label.
        ez = regions[ent][7] if ent < nr else nodes[ent - nr][8] if ent < ne else 0
        need(ez <= z_on <= z < z_off <= MAX_ZOOM + 1,
             f"label: zoom interval breaks zmin <= z_on <= z < z_off <= {MAX_ZOOM + 1}")
        need(anchor <= 1, "label: anchor above 1")
    return {"z": z, "x": x, "y": y, "cover": cover, "omitted": omitted, "regions": regions, "nodes": nodes,
            "labels": labels, "strings": strings}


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


def is_name(v):
    return isinstance(v, str) and re.fullmatch(r"[a-z0-9_-]{1,12}", v) is not None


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
    """The metadata, checked (§ 2.2, § 5.3, § 5.6). `said` is what a reader of 1.0
    understands, with the keys that it ignores left out. Of what it does not know, it holds
    what a reader shows: a step, a unit, an origin or a layout whole, a measure or a layer
    by its name; `unknown` lists those names."""

    def __init__(self, meta, table):
        self.unknown = []
        self.summary = table["summary"] > 0
        need(isinstance(meta, dict), "metadata: it is not an object")
        get(meta, "format", "it", lambda v: v == "everygraph-egmap")
        get(meta, "version", "it",
            lambda v: isinstance(v, str) and re.fullmatch(r"1\.[0-9]+", v) is not None)
        said = self.said = {"format": "everygraph-egmap", "version": "1.0"}
        for key in ("name", "description", "attribution"):
            said[key] = get(meta, key, "it", str)
        zoom = get(meta, "zoom", "it", dict)
        said["zoom"] = {k: float(get(zoom, k, "zoom", is_number)) for k in THRESHOLDS}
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
        self.first_is_known = bool(names) and names[0] in self.measures
        or_null = lambda v: v is None or is_number(v)
        said["levels"] = [{"modularity": get(v, "modularity", "a level", or_null),
                           "baseline": get(v, "baseline", "a level", or_null),
                           "weak": get(v, "weak", "a level", bool)}
                          for v in get(meta, "levels", "it", list)]
        self.layers = {}
        if layers:
            for n in layers:
                need(is_name(n), f"metadata: {n!r} does not name a layer")
            said["layers"] = {n: self._layer(n, layers[n]) for n in sorted(layers)}
        if "time" in meta:
            get(meta, "time", "it", dict)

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
        layout = get(o, "layout", "source", dict)
        self.layout = get(layout, "kind", "layout", str)
        said["layout"] = {"kind": self.layout}
        if self.layout not in ("nested-discs", "coordinates"):
            said["layout"] = layout
            self.unknown.append(f"layout: kind {self.layout}")
        said["engine"] = get(o, "engine", "source", str)
        said["seed"] = get(o, "seed", "source", is_decimal)
        return said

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
        self.measures[name] = said
        return said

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
    """The arrays that 1.0 knows in this map (§ 5.3, § 5.5, § 5.6): name -> (whether it is
    required, None when it may not be there; element; count, None for any). `counts` are the
    lengths of those that are there."""
    n, r, full = table["nodes"], table["regions"], not table["summary"]
    source = meta.said["source"]
    out = {"regions.parent": (True, U32, r), "regions.kind": (True, U8, r), "regions.nodes": (True, U64, r),
           "regions.merged": (True, U32, r), "regions.partner": (True, U32, r),
           "regions.name.bytes": (False, U8, None), "matrix.pairs": (False, U32, None),
           "positions": (False, F32, 2 * n), "adjacency.targets": (False, U32, None)}

    def when(there, required):
        return required if there else None
    # The arrays that come together: the first is there exactly when the second is.
    for a, b, rows in (("regions.name.offsets", "regions.name.bytes", r), ("matrix.offsets", "matrix.pairs", r),
                       ("adjacency.offsets", "adjacency.targets", n)):
        out[a] = (when(b in counts, True), U64, rows + 1)
    mapped = when(full and n > 0, True)
    out.update({"order.map": (mapped, U32, n), "order.inverse": (mapped, U32, n), "regions.first": (mapped, U64, r),
                "nodes.graph": (when(full and source["view"] is not None, True), U32, n)})
    links, pairs = counts.get("adjacency.targets"), counts.get("matrix.pairs")
    out["adjacency.dir"] = (when(links is not None and source["directed"], False), U8, links)
    for name, m in meta.measures.items():
        element = AMOUNTS[m["type"]]
        ways = {True: (".out", ".in"), False: ("",)}
        out[f"measures.{name}.internal"] = (True, element, r)
        for directed in (True, False):
            here = directed == source["directed"]
            for way in ways[directed]:
                out[f"measures.{name}{way or '.external'}"] = (when(here, True), element, r)
                out[f"measures.{name}.matrix{way}"] = (when(here and pairs is not None, True), element, pairs)
                linked = here and links is not None and m["kind"] != "pairs"
                both = linked and any(f"measures.{name}.links{w}" in counts for w in ways[directed])
                out[f"measures.{name}.links{way}"] = (when(linked, both), element, links)
    for name, layer in meta.layers.items():
        element, numbers = LAYER_TYPES[layer["type"]], layer["type"] != "category"
        total = F64 if element in (F32, F64) else I256 if element in (I128, I256) else I128
        bins = counts.get(f"layers.{name}.bins") if numbers else len(layer["legend"])
        for array, rule in {
            "node": (when(full, True), element, n), "valid": (when(full, False), U8, pad8(n) // 8),
            "region.count": (True, U64, r), "region.sum": (when(numbers, True), total, r),
            "region.min": (when(numbers, True), element, r), "region.max": (when(numbers, True), element, r),
            "region.m2": (when(numbers, True), F64, r), "bins": (when(numbers, False), element, None),
            "hist": (when(bins is not None, True), U64, r * (bins or 0)),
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
        root_off, root_len, meta_off, meta_len, leaf_off, leaf_len, data_off, data_len = v[2:10]
        addressed, entries, contents, clustered, icomp, tcomp, ttype, minz, maxz = v[10:19]
        need(root_off == 127, "header: the root directory must start at 127")
        need(1 <= root_len and 127 + root_len <= FIRST, "header: the root directory must end at or before byte 16384")
        need(127 + root_len <= size, "the root directory lies outside the file")
        need(meta_len >= 1, "header: no metadata")
        need(addressed == entries == contents, "header: the counts of addressed tiles, entries and contents differ")
        need(clustered == 1, "header: the tiles are not in order (clustered)")
        need(icomp == 2 and tcomp == 2, "header: compression is not gzip")
        need(ttype == 0, "header: tile type is not 0")
        need(minz <= maxz <= MAX_ZOOM, f"header: zooms {minz} to {maxz}: at most 0 to {MAX_ZOOM}")
        for what, off, ln in (("metadata", meta_off, meta_len), ("leaf directories", leaf_off, leaf_len),
                              ("tile data", data_off, data_len)):
            need(off + ln <= size, f"{what} lies outside the file")
        self.header = {"root": (127, root_len), "metadata": (meta_off, meta_len),
                       "leaves": (leaf_off, leaf_len), "data": (data_off, data_len),
                       "tiles": addressed, "min_zoom": minz, "max_zoom": maxz}
        self.root = parse_dir(inflate(first[127:127 + root_len], "root directory"), "root directory")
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

    def _open_table(self, first, t0):
        need(t0 + 48 <= len(first), "the section table does not end within the first 16 KiB")
        magic, major, _minor, n, nodes, regions, edges, k, res = TABLE.unpack_from(first, t0)
        need(magic == b"EGMAPTBL", "not a map: bad section table magic")
        need(major == 1, f"section table: later format (version {major})")
        need(res == 0, "section table: reserved bytes not zero")
        need(regions >= 1, "the section table counts no region")
        need(nodes < 1 << 32 and regions < 1 << 32, "section table: more nodes or regions than 32 bits number")
        self.table_end = t0 + 48 + 64 * n
        need(self.table_end <= len(first), "the section table does not end within the first 16 KiB")
        self.table = {"nodes": nodes, "regions": regions, "edges": edges, "summary": k}
        return self._entries(first[t0 + 48:self.table_end], None)

    def _entries(self, raw, table):
        """The arrays that the section table lists, or the second-level table named `table`
        (§ 5.1, § 5.4), and the spans of those of an element code that 1.0 does not know."""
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
                                      r"measures\.[^.]*\.links(\..*)?|layers\.[^.]*\.(node|valid)", name),
                     f"a summary map holds the array {name}")
        for name, (required, element, count) in rules.items():
            need(name not in skipped, f"array {name}: an unknown element type")
            if name not in here:
                need(not required, f"array {name} is missing")
                continue
            need(required is not None, f"array {name} is not of this map")
            need(here[name].element == element and count in (None, here[name].count),
                 f"array {name} has the wrong type or length")
        for name in self.metadata.layers:
            a = here.get(f"layers.{name}.bins")
            need(a is None or 1 <= a.count <= 256, f"layer {name}: not 1 to 256 bins")

    def _chunks(self, a):
        """The decoded chunks of an array (§ 5.2)."""
        k = -(-a.count // a.chunk)
        start = a.length - 8 * (k + 1)
        idx = struct.unpack(f"<{k + 1}Q", self._read(a.offset + start, 8 * (k + 1), f"array {a.name}"))
        need(k or (idx[0] == start == 0), f"array {a.name}: bytes in an array of no value")
        need(all(p < q for p, q in zip(idx, idx[1:])), f"array {a.name}: the chunk index does not increase")
        need(idx[0] == 0 and idx[-1] == start, f"array {a.name}: the chunks do not fill it")
        out = []
        for i in range(k):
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
        for e in leaf:
            need(e[0] < ids_end, f"{what} holds a foreign id, past the next entry above it")
            need(e[3] == 1 or (e[3] == 0 and level == 1), f"{what}: a run, or a third level of leaves")
            if e[3]:
                need(e[1] + e[2] <= self.header["data"][1], f"{what}: entry outside the tile data")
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
        need(self.header["min_zoom"] <= z <= maxz, f"{what}: zoom outside the header's zooms")
        need(all(lab[3] <= maxz + 1 for lab in t["labels"]), f"{what}: a label is drawn past the deepest zoom")
        need(not (tb["summary"] and t["nodes"]), f"{what}: a summary map holds no nodes")
        need(t["cover"] < tb["regions"], f"{what}: a covering region that the map does not have")
        for r in t["regions"]:
            need(r[0] < tb["regions"], f"{what}: a region that the map does not have")
            need(r[5] != OTHER or tb["summary"], f"{what}: region of kind other in a full map")
        for n in t["nodes"]:
            need(n[0] < tb["nodes"], f"{what}: a node that the map does not have")
            need(n[1] < tb["regions"], f"{what}: node {n[0]}: a region that the map does not have")
        return t

    def tile(self, z, x, y):
        """§ 2.4 lookup: the last entry at or below the id, through at most two leaves."""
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
        end, count, zooms = 0, 0, set()
        for e in self._tile_entries(*self._top()):
            need(e[1] == end, f"tile data: tiles share or skip bytes at tile {e[0]}")
            end, count = e[1] + e[2], count + 1
            t = self._load(e)
            zooms.add(t["z"])
            yield t
        need(end == self.header["data"][1], "tile data: tiles do not end at the end of the tile data")
        need(count == self.header["tiles"], "the directory does not account for every tile of the header")
        need((min(zooms, default=0), max(zooms, default=0)) == (self.header["min_zoom"], self.header["max_zoom"]),
             "header: min and max zoom are not the shallowest and deepest zoom of a tile")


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


def check_regions(m, vals):
    """The rules of the region table and of the names (§ 5.3, § 3.2). Gives the children of
    each region and the names."""
    nodes, regions, summary = m.table["nodes"], m.table["regions"], m.table["summary"]
    par, kind, nn, merged, partner = (vals["regions." + n] for n in ("parent", "kind", "nodes", "merged", "partner"))
    need(par[0] == 0 and kind[0] == ROOT and nn[0] == nodes, "region 0 is not the root of all nodes")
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
            need(kind[i] != SUPER or kind[p] in (SUPER, ROOT), f"{what} is a super region under one that is not")
            need(not children[p] or nn[i - 1] >= nn[i], f"{order}: a sibling before it is smaller")
            children[p].append(i)
        need(kind[i] != OTHER or summary, f"{what} is of kind other in a full map")
        # The root's count is the table's `nodes`, which may be 0 (§ 5.3).
        need(nn[i] >= 1 or not i, f"{what} has no node")
        need((merged[i] >= 1) == (kind[i] in (AGGREGATE, OTHER)), f"{what} has merged regions that its kind does not have, or none")
        q = partner[i]
        need(q == 0 or (q < regions and q != i and i and par[q] == par[i]),
             f"{what} has a partner that is not its sibling")
    for i in range(regions):
        need(sum(nn[c] for c in children[i]) <= nn[i], f"region {i}: its children have more nodes than it")
    grouped = GROUP in kind or UNGROUPED in kind
    origin = m.metadata.said["source"]["hierarchy"]["from"]
    need(not (COMMUNITY in kind and (grouped or origin in ("column", "outside"))),
         "regions: communities beside groups, or not from a result")
    if "regions.name.offsets" not in vals:
        need(GROUP not in kind, "regions: a map with groups has no names")
        return children, [None] * regions
    off, raw = vals["regions.name.offsets"], bytes(vals["regions.name.bytes"])
    need(all(0 <= b - a <= 1024 for a, b in zip(off, off[1:])), "the name of a region is not 0 to 1024 bytes")
    need(off[0] == 0 and off[-1] == len(raw), "regions.name.offsets does not cover the names")
    names = [text(raw[a:b], "a name of a region") for a, b in zip(off, off[1:])]
    # The empty text is the name of a group, and no name of another region (§ 5.3).
    return children, [name if name or k == GROUP else None for name, k in zip(names, kind)]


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


def check_nodes(m, vals):
    """The arrays of nodes and links (§ 5.3)."""
    nodes, source = m.table["nodes"], m.metadata.said["source"]
    for b in vals.get("positions", ()):
        need(0.0 <= f32(b, "positions") <= 1.0, "a position outside the unit square")
    ids = vals.get("nodes.graph", [])
    need(all(a < b for a, b in zip(ids, ids[1:])) and all(v < source["nodes"] for v in ids[-1:]),
         "nodes.graph: not increasing strictly below the graph's nodes")
    if "adjacency.offsets" not in vals:
        return
    place = {}
    for u, row in enumerate(lists(vals, "adjacency", "targets")):
        need(all(v < nodes and v != u for v in row), f"adjacency: row {u} has a neighbour that is no node, or itself")
        for v in row:
            place[u, v] = len(place)
    need(all((v, u) in place for u, v in place), "adjacency.targets: not symmetric")
    # Both ends of a link say the same of it.
    dirs = vals.get("adjacency.dir")
    if dirs:
        need(all(1 <= d <= 3 for d in dirs), "adjacency.dir: a link of no direction")
        turned = {1: 2, 2: 1, 3: 3}
        need(all(dirs[i] == turned[dirs[place[v, u]]] for (u, v), i in place.items()),
             "adjacency.dir: a link has another direction from its two ends")
    for name in m.metadata.measures:
        ways = (".out", ".in") if source["directed"] else ("", "")
        one, other = (vals.get(f"measures.{name}.links{w}") for w in ways)
        need(one is None or all(one[i] == other[place[v, u]] for (u, v), i in place.items()),
             f"measure {name}: a link has other amounts from its two ends")
        # An amount belongs to a pair of the graph, and a pair has an event or more.
        events = m.metadata.measures[name]["kind"] == "events"
        for way, amounts in zip((1, 2), (one, other)):
            if amounts is None or (source["directed"] and dirs is None):
                continue
            there = [d & way for d in dirs] if source["directed"] else [1] * len(amounts)
            need(all(a == 0 for a, t in zip(amounts, there) if not t),
                 f"measure {name}: a link has an amount of no pair")
            need(not events or all(a for a, t in zip(amounts, there) if t),
                 f"measure {name}: a link has a pair of no event")


def check_measures(m, vals, children):
    """The amounts add up exactly (§ 5.3)."""
    nn, full = vals["regions.nodes"], not m.table["summary"]
    directed = m.metadata.said["source"]["directed"]
    crossing = ("out", "in") if directed else ("external",)
    matrix = [None] * len(children)
    between = ()
    if "matrix.offsets" in vals:
        between = ("matrix.out", "matrix.in") if directed else ("matrix",)
        rows = lists(vals, "matrix", "pairs")
        for p, row in enumerate(rows):
            need(not row or len(children[p]) <= MAX_RANK, f"matrix: row {p} of a parent of too many children")
            need(all(1 <= e >> 16 < (e & 0xFFFF) <= len(children[p]) for e in row),
                 f"matrix: row {p} has a bad pair")
        at = vals["matrix.offsets"]
        matrix = [range(a, b) for a, b in zip(at, at[1:])]
    by_kind = {}
    for name, measure in m.metadata.measures.items():
        amounts = {a: vals[f"measures.{name}.{a}"] for a in ("internal", *crossing, *between)}
        by_kind[measure["kind"]] = amounts
        for a in crossing:
            need(amounts[a][0] == 0, f"measure {name}: something leaves or enters the root ({a})")
        if measure["type"] == "float64":
            continue
        inside, twice = amounts["internal"], 1 if directed else 2
        for p, kids in enumerate(children):
            if not kids:
                continue
            whole = sum(nn[c] for c in kids) == nn[p]
            if not whole and measure["kind"] == "sum":
                continue
            sums = [(twice * inside[p] + amounts[a][p], sum(twice * inside[c] + amounts[a][c] for c in kids))
                    for a in crossing]
            if full and matrix[p] is not None and len(kids) <= MAX_RANK:
                sums.append((inside[p], sum(inside[c] for c in kids)
                             + sum(amounts[a][e] for a in between for e in matrix[p])))
            need(all(a == b if whole else a >= b for a, b in sums),
                 f"measure {name}: the children of region {p} do not add up to it")
            if full and matrix[p] is not None and len(kids) <= MAX_RANK:
                # What joins a child to its siblings, by the direction from the child.
                joined = [{c: 0 for c in kids} for _ in crossing]
                for e in matrix[p]:
                    pair = vals["matrix.pairs"][e]
                    i, j = kids[(pair >> 16) - 1], kids[(pair & 0xFFFF) - 1]
                    for k, a in enumerate(between):
                        joined[k][i] += amounts[a][e]
                        joined[-1 - k][j] += amounts[a][e]
                for a, sums in zip(crossing, joined):
                    for c in kids:
                        edge = amounts[a][c]
                        need(edge == sums[c] if whole and not p else edge >= sums[c] or measure["kind"] == "sum",
                             f"measure {name}: what crosses the edge of region {c} is not what the matrix has")
    main = next(iter(m.metadata.measures.values()), {})
    if between and full and m.metadata.first_is_known and main["type"] != "float64":
        amounts = [vals[f"measures.{main['name']}.{a}"] for a in between]
        for p, kids in enumerate(children):
            mates = {c: [] for c in kids}
            for e in matrix[p] if len(kids) <= MAX_RANK else ():
                pair = vals["matrix.pairs"][e]
                i, j = kids[(pair >> 16) - 1], kids[(pair & 0xFFFF) - 1]
                amount = sum(a[e] for a in amounts)
                mates[i].append((-amount, j))
                mates[j].append((-amount, i))
            for c in kids if len(kids) <= MAX_RANK else ():
                need(vals["regions.partner"][c] == min(mates[c], default=(0, 0))[1],
                     f"region {c} has another partner than the matrix gives")
    pairs = by_kind.get("pairs")
    if pairs is None:
        return
    need(pairs["internal"][0] == m.table["edges"], "the root does not hold every pair of the map")
    need(not between or all(map(any, zip(*(pairs[a] for a in between)))), "an entry of matrix.pairs has no pair")
    for a, events in by_kind.get("events", {}).items():
        need(all(e >= p for e, p in zip(events, pairs[a])), f"{a}: fewer events than pairs")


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
    value. `m2` is of `check_statistics`: the whole-file check does not have it."""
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
            for key in ("min", "max", "sum", "hist"):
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
    the whole-file check leaves out below the root, and `m2` within 10^-9 of its value
    (§ 2.4)."""
    for name, layer in m.metadata.layers.items():
        for r, first in enumerate(vals.get("regions.first", [])):
            held = range(first, first + vals["regions.nodes"][r])
            want, has = statistics(vals, name, layer, held), stored(vals, name, layer, r)
            if "sum" in want:
                # Of the values as stored, without a decimal's scale.
                exact = [Fraction(v) for v in values_of(vals, name, layer, held)]
                mean = sum(exact, Fraction(0)) / max(len(exact), 1)
                want["m2"] = rounded(sum((v - mean) ** 2 for v in exact))
            for key, v in want.items():
                good = math.isclose(has[key], v, rel_tol=1e-9) if key == "m2" else has[key] == v
                need(good, f"layer {name}: {key} of region {r} is {has[key]}, and its nodes give {v}")


def check_ties(m, tiles, vals, own):
    """§ 3.6, over the records seen in any tile."""
    par, kind, nn = vals["regions.parent"], vals["regions.kind"], vals["regions.nodes"]
    nested = m.metadata.layout == "nested-discs"
    regs, nods, labs = {}, {}, {}
    for t in tiles:
        s, nr = t["strings"], len(t["regions"])
        for r in t["regions"]:
            need(regs.setdefault(r[0], r) == r, f"region {r[0]}: two different records in two tiles")
        for n in t["nodes"]:
            rec = n[:5] + [s[n[5]]] + n[6:]
            need(nods.setdefault(n[0], rec) == rec, f"node {n[0]}: two different records in two tiles")
        ne = nr + len(t["nodes"])
        for ent, text, *rest in t["labels"]:
            key = ("r", t["regions"][ent][0]) if ent < nr else ("n", t["nodes"][ent - nr][0]) if ent < ne \
                else ("r", t["cover"])
            rec = [s[text], *rest]
            need(labs.setdefault(key, rec) == rec, f"label of {key[0]}{key[1]}: two different records in two tiles")
    for rid, r in regs.items():
        what = f"region {rid}"
        need(r[4] == nn[rid] and r[5] == kind[rid], f"{what} has another count or kind in a tile")
        p = regs.get(par[rid])
        if p is not None:
            need(r[6] == p[6], f"{what} disagrees with its parent: its colour")
            need(r[7] >= p[7], f"{what} disagrees with its parent: its zmin")
            need(not nested or inside(disc(r[1:4], what), disc(p[1:4], what)),
                 f"{what} disagrees with its parent: its disc")
    for nid, n in nods.items():
        what = f"node {nid}"
        need(vals["order.inverse"][nid] in own[n[1]], f"{what} is not at a map position of its region")
        r = regs.get(n[1])
        if r is not None:
            need(n[7] == r[6], f"{what} disagrees with its region: its colour")
            need(not nested or inside(disc(n[2:5], what), disc(r[1:4], what)),
                 f"{what} disagrees with its region: its disc")
            need(n[8] >= r[7], f"{what} disagrees with its region: its zmin")
    for t in tiles:
        where, c = (t["z"], t["x"], t["y"]), t["cover"]
        what = "tile {}/{}/{}".format(*where)
        if not nested:
            need(not c, f"{what} names a covering region, and the layout is not of nested discs")
            continue
        known = lambda rid: rid in regs and covers(*disc(regs[rid][1:4], what), *where)
        need(not c or c not in regs or known(c), f"{what}: the covering region {c} does not cover the tile")
        need(not c or c not in regs or regs[c][7] <= t["z"], f"{what}: the covering region {c} is not drawn yet")
        # Each entity lies under the cover, and no region on the way to it covers the tile
        # (§ 3.6); a region of the tile starts from its parent, a node from its region.
        for ent, a in [(f"region {r[0]}", par[r[0]]) for r in t["regions"]] + \
                      [(f"node {n[0]}", n[1]) for n in t["nodes"]]:
            while a != c:
                need(a, f"{what}: {ent} does not lie under the covering region {c}")
                need(not known(a), f"{what}: region {a}, between {ent} and the covering region {c}, covers the tile")
                a = par[a]


def popping(tiles):
    seen = {}
    for t in tiles:
        for kind, rows in (("r", t["regions"]), ("n", t["nodes"])):
            for r in rows:
                seen.setdefault((kind, r[0]), set()).add(t["z"])
    return sum(1 for zs in seen.values() if len(zs) != max(zs) - min(zs) + 1)


def dump(path):
    m = open_map(path)
    try:
        tiles = list(m.tiles())
        vals = m.values()
        children, names = check_regions(m, vals)
        own = check_order(m, vals, children)
        check_nodes(m, vals)
        check_measures(m, vals, children)
        check_layers(m, vals, children)
        check_ties(m, tiles, vals, own)
        meta, kinds = m.metadata, sorted({k for k in vals["regions.kind"] if k > UNGROUPED})
        shown = {I128: str, I256: lambda v: f"{v % (1 << 256):064x}"}
        return {"info": m.table, "zooms": [m.header["min_zoom"], m.header["max_zoom"]],
                "tile_count": m.header["tiles"], "metadata": meta.said,
                "unknown": m.unknown + [f"region kind {k}" for k in kinds],
                "main": meta.main, "partners": meta.first_is_known, "names": names,
                "sections": [{"name": a.name, "element": a.element, "chunk": a.chunk, "count": a.count}
                             for a in m.arrays.values()],
                "arrays": {n: [*map(shown[a.element], vals[n])] if a.element in shown else vals[n]
                           for n, a in m.arrays.items()},
                "tiles": tiles, "popping": popping(tiles)}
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
