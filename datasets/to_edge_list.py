#!/usr/bin/env python3
# SPDX-License-Identifier: Apache-2.0 OR MIT
"""Turn a registered dataset whose format `everygraph ingest` cannot read into a
tab-separated edge list on standard output.

    to_edge_list.py dimacs-gr FILE.gr.gz   # 9th DIMACS challenge: 'a u v w' -> u, v, w
    to_edge_list.py mtx FILE.tar.gz        # SuiteSparse Matrix Market archive -> u, v
    to_edge_list.py dblp FILE.xml.gz       # dblp XML -> author, paper (a bipartite graph)
    to_edge_list.py osm-pbf FILE.osm.pbf   # OpenStreetMap roads -> node, node, metres
    to_edge_list.py openalex DIR           # OpenAlex works (JSON lines) -> citing, cited

Each output starts with a header line naming the columns. The input may be plain,
gzip, bzip2 or a gzipped tar archive (by suffix). Run it with `python3 -I`: the inputs
are untrusted data.
"""

import bz2
import gzip
import io
import json
import math
import multiprocessing
import os
import re
import struct
import sys
import tarfile
import zlib
from array import array
from bisect import bisect_left, bisect_right
from collections import deque
from concurrent.futures import ProcessPoolExecutor


def open_text(path):
    if path.endswith(".tar.gz"):
        # SuiteSparse puts the matrix in NAME/NAME.mtx, beside auxiliary NAME/NAME_*.mtx.
        archive = tarfile.open(path, "r:gz")
        for member in archive:
            parts = member.name.split("/")
            if len(parts) == 2 and parts[1] == parts[0] + ".mtx":
                return io.TextIOWrapper(archive.extractfile(member), encoding="utf-8", newline="\n")
        sys.exit(f"no NAME/NAME.mtx in {path}")
    if path.endswith(".gz"):
        return gzip.open(path, "rt", encoding="utf-8", newline="\n")
    if path.endswith(".bz2"):
        return bz2.open(path, "rt", encoding="utf-8", newline="\n")
    return open(path, encoding="utf-8", newline="\n")


def dimacs_gr(lines, out):
    """'p sp n m' gives the counts, 'a u v w' one arc; ids are 1-based."""
    out.write("from\tto\tweight\n")
    declared = arcs = 0
    for line in lines:
        if line.startswith("a "):
            _, u, v, w = line.split()
            out.write(f"{u}\t{v}\t{w}\n")
            arcs += 1
        elif line.startswith("p "):
            declared = int(line.split()[3])
    if arcs != declared:
        sys.exit(f"the file declares {declared} arcs and holds {arcs}")


def mtx(lines, out):
    """'%' comments, a line 'rows cols entries', then 'i j' per entry (ids from 1). A
    pattern matrix has no values; a symmetric one lists each edge once."""
    out.write("source\ttarget\n")
    header = None
    entries = 0
    for line in lines:
        if line.startswith("%%MatrixMarket"):
            if "pattern" not in line:
                sys.exit(f"only pattern matrices are supported: {line.strip()}")
            continue
        if line.startswith("%"):
            continue
        if header is None:
            header = line.split()
            continue
        u, v = line.split()
        out.write(f"{u}\t{v}\n")
        entries += 1
    if header is None or entries != int(header[2]):
        sys.exit(f"the header says {header}; the file has {entries} entries")


RECORD = re.compile(
    r"<(article|inproceedings|proceedings|book|incollection|phdthesis|mastersthesis|www|data)"
    r"\s[^>]*\bkey=\"([^\"]+)\""
)
AUTHOR = re.compile(r"<author\b[^>]*>(.*?)</author>")


def dblp(lines, out):
    """Each author of each publication; 'www' records (person pages) and 'data'
    records (research data) are not publications. Ids get an 'a:' or 'p:' prefix so
    that the two sides cannot share one."""
    out.write("author\tpaper\n")
    key = None
    for line in lines:
        m = RECORD.search(line)
        if m:
            key = None if m.group(1) in ("www", "data") else m.group(2)
        if key is None:
            continue
        for name in AUTHOR.findall(line):
            out.write(f"a:{name}\tp:{key}\n")


# ---------------------------------------------------------------- OpenStreetMap PBF
# The format: https://wiki.openstreetmap.org/wiki/PBF_Format (protobuf messages
# BlobHeader, Blob, PrimitiveBlock). Decoded here with the standard library only.

# Highway values a car may use; paths, tracks and footways are not roads of this graph.
ROADS = {
    b"motorway", b"trunk", b"primary", b"secondary", b"tertiary", b"unclassified",
    b"residential", b"living_street", b"service", b"road", b"motorway_link",
    b"trunk_link", b"primary_link", b"secondary_link", b"tertiary_link",
}


def varint(buf, pos):
    result = shift = 0
    while True:
        b = buf[pos]
        pos += 1
        result |= (b & 0x7F) << shift
        if b < 0x80:
            return result, pos
        shift += 7


def fields(buf):
    """(field number, value) per field: an int for varints, a memoryview for bytes."""
    pos, end = 0, len(buf)
    while pos < end:
        key, pos = varint(buf, pos)
        wire = key & 7
        if wire == 0:
            value, pos = varint(buf, pos)
        elif wire == 2:
            n, pos = varint(buf, pos)
            value = buf[pos:pos + n]
            pos += n
        elif wire == 5:
            value = buf[pos:pos + 4]
            pos += 4
        elif wire == 1:
            value = buf[pos:pos + 8]
            pos += 8
        else:
            sys.exit(f"protobuf wire type {wire} is not supported")
        yield key >> 3, value


def packed(buf):
    out, pos, end = [], 0, len(buf)
    while pos < end:
        v, pos = varint(buf, pos)
        out.append(v)
    return out


def packed_delta(buf):
    """Packed sint64 values stored as deltas, decoded to absolute values."""
    out, acc = [], 0
    for v in packed(buf):
        acc += (v >> 1) ^ -(v & 1)
        out.append(acc)
    return out


def pbf_blobs(path):
    """(offset, length) of each OSMData blob."""
    blobs = []
    with open(path, "rb") as f:
        while True:
            head = f.read(4)
            if not head:
                return blobs
            header = f.read(struct.unpack(">I", head)[0])
            kind, size = b"", 0
            for no, value in fields(memoryview(header)):
                if no == 1:
                    kind = bytes(value)
                elif no == 3:
                    size = value
            if kind == b"OSMData":
                blobs.append((f.tell(), size))
            f.seek(size, 1)


def pbf_block(path, offset, size):
    with open(path, "rb") as f:
        f.seek(offset)
        blob = memoryview(f.read(size))
    for no, value in fields(blob):
        if no == 1:
            return memoryview(bytes(value))
        if no == 3:
            return memoryview(zlib.decompress(value))
        if no in (4, 6, 7):
            sys.exit("only raw and zlib PBF blobs are supported")
    sys.exit("a PBF blob holds no data")


def one_way(tags):
    oneway = tags.get(b"oneway")
    if oneway in (b"yes", b"true", b"1"):
        return 1
    if oneway in (b"-1", b"reverse"):
        return -1
    if oneway in (b"no", b"false", b"0"):
        return 0
    if tags.get(b"junction") in (b"roundabout", b"circular"):
        return 1
    return 1 if tags[b"highway"] in (b"motorway", b"motorway_link") else 0


def pbf_roads(job):
    """The road ways of one block: [(direction, refs)]."""
    path, offset, size = job
    block = pbf_block(path, offset, size)
    strings, roads = [], []
    for no, value in fields(block):
        if no == 1:
            strings = [bytes(s) for n, s in fields(value) if n == 1]
        elif no == 2:
            for kind, way in fields(value):
                if kind != 3:
                    continue
                keys = vals = refs = None
                for n, v in fields(way):
                    if n == 2:
                        keys = v
                    elif n == 3:
                        vals = v
                    elif n == 8:
                        refs = v
                if keys is None or refs is None:
                    continue
                tags = {strings[k]: strings[v] for k, v in zip(packed(keys), packed(vals))}
                if tags.get(b"highway") in ROADS and tags.get(b"area") != b"yes":
                    roads.append((one_way(tags), array("q", packed_delta(refs))))
    return roads


NEEDED = array("q")  # sorted ids of the nodes the roads use; shared with the workers by fork


def pbf_coordinates(job):
    """(index in NEEDED, lat, lon) of the needed nodes of one block, in nanodegrees."""
    path, offset, size = job
    block = pbf_block(path, offset, size)
    granularity, lat_offset, lon_offset, groups = 100, 0, 0, []
    for no, value in fields(block):
        if no == 2:
            groups.append(value)
        elif no == 17:
            granularity = value
        elif no == 19:
            lat_offset = value
        elif no == 20:
            lon_offset = value
    found = []
    for group in groups:
        for kind, nodes in fields(group):
            if kind == 1:
                sys.exit("non-dense PBF nodes are not supported")
            if kind != 2:
                continue
            ids = lats = lons = None
            for n, v in fields(nodes):
                if n == 1:
                    ids = packed_delta(v)
                elif n == 8:
                    lats = packed_delta(v)
                elif n == 9:
                    lons = packed_delta(v)
            lo, hi = bisect_left(NEEDED, ids[0]), bisect_right(NEEDED, ids[-1])
            if lo == hi:
                continue
            at = {NEEDED[i]: i for i in range(lo, hi)}
            for node, lat, lon in zip(ids, lats, lons):
                i = at.get(node)
                if i is not None:
                    found.append((i, lat_offset + granularity * lat, lon_offset + granularity * lon))
    return found


def metres(lat1, lon1, lat2, lon2):
    """Haversine distance between two points given in nanodegrees, on a sphere of the
    mean Earth radius (6,371,008.8 m)."""
    p1, p2 = math.radians(lat1 * 1e-9), math.radians(lat2 * 1e-9)
    dp, dl = p2 - p1, math.radians((lon2 - lon1) * 1e-9)
    a = math.sin(dp / 2) ** 2 + math.cos(p1) * math.cos(p2) * math.sin(dl / 2) ** 2
    return 2 * 6371008.8 * math.asin(math.sqrt(a))


def on_every_cpu(function, jobs):
    """The result of FUNCTION for each of JOBS, in their order, from a process for each CPU that
    this one may use. No more results wait than there are processes. A process that the kernel
    ends for memory is an error here; a multiprocessing.Pool would wait for its result for ever."""
    count = len(os.sched_getaffinity(0)) if hasattr(os, "sched_getaffinity") else os.cpu_count()
    with ProcessPoolExecutor(count, multiprocessing.get_context("fork")) as pool:
        waiting = deque()
        for job in jobs:
            if len(waiting) == count:
                yield waiting.popleft().result()
            waiting.append(pool.submit(function, job))
        while waiting:
            yield waiting.popleft().result()


def osm_pbf(path, out):
    """One arc per pair of consecutive nodes of a road way, in each direction it may be
    driven, weighted by its length in metres. Ids are OpenStreetMap node ids."""
    global NEEDED
    jobs = [(path, offset, size) for offset, size in pbf_blobs(path)]
    roads = [r for block in on_every_cpu(pbf_roads, jobs) for r in block]
    NEEDED = array("q", sorted({node for _, refs in roads for node in refs}))
    lat, lon = array("q", bytes(8 * len(NEEDED))), array("q", bytes(8 * len(NEEDED)))
    seen = bytearray(len(NEEDED))
    for block in on_every_cpu(pbf_coordinates, jobs):
        for i, a, b in block:
            lat[i], lon[i], seen[i] = a, b, 1
    if seen.count(0):
        sys.exit(f"{seen.count(0)} road nodes have no coordinates in {path}")
    out.write("from\tto\tmetres\n")
    for direction, refs in roads:
        at = [bisect_left(NEEDED, node) for node in refs]
        for (u, i), (v, j) in zip(zip(refs, at), zip(refs[1:], at[1:])):
            w = f"{metres(lat[i], lon[i], lat[j], lon[j]):.1f}"
            if direction >= 0:
                out.write(f"{u}\t{v}\t{w}\n")
            if direction <= 0:
                out.write(f"{v}\t{u}\t{w}\n")


# ---------------------------------------------------------------- OpenAlex


def openalex_file(path):
    # The bytes of the rows, not a list of strings, which takes four times their size.
    rows = bytearray()
    prefix = "https://openalex.org/W"
    with gzip.open(path, "rt", encoding="utf-8") as lines:
        for line in lines:
            work = json.loads(line)
            citing = work["id"].removeprefix(prefix)
            for cited in work.get("referenced_works") or ():
                rows += f"{citing}\t{cited.removeprefix(prefix)}\n".encode()
    return bytes(rows)


def openalex(directory, out):
    """Each work of the gzipped JSON-lines files of DIRECTORY cites each of its
    referenced_works. Ids are the numbers of the OpenAlex ids (W123 -> 123)."""
    paths = [os.path.join(directory, n) for n in sorted(os.listdir(directory)) if n.endswith(".gz")]
    out.write("from\tto\n")
    for rows in on_every_cpu(openalex_file, paths):
        out.write(rows.decode())


def main():
    convert = {"dimacs-gr": dimacs_gr, "mtx": mtx, "dblp": dblp}
    whole = {"osm-pbf": osm_pbf, "openalex": openalex}
    if len(sys.argv) != 3 or sys.argv[1] not in convert.keys() | whole.keys():
        sys.exit(__doc__)
    out = open(sys.stdout.fileno(), "w", encoding="utf-8", buffering=1 << 20, closefd=False)
    if sys.argv[1] in whole:
        whole[sys.argv[1]](sys.argv[2], out)
    else:
        with open_text(sys.argv[2]) as lines:
            convert[sys.argv[1]](lines, out)
    out.flush()


if __name__ == "__main__":
    main()
