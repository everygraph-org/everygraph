#!/usr/bin/env -S uv run --script
# SPDX-License-Identifier: Apache-2.0 OR MIT
# /// script
# requires-python = ">=3.11"
# dependencies = ["pmtiles==3.8.1"]
# ///
"""The map file check: the readers agree on what the Rust writer wrote.

`everygraph-map`'s example `egmap_sample` writes the fixtures of its tests
(`crates/everygraph-map/tests/support/fixtures.rs`). For each map that a reader of 1.0
opens:

1. The independent Python reader (`tools/egmap.py`, written from `docs/spec/egmap.md`
   alone) and the Rust reader dump the whole file: the dumps must be equal, value by
   value, and the census must find no popping. The Python reader computes the statistics
   of every layer and region again from the values of the nodes.
2. The official PMTiles reader for Python (`pmtiles` on PyPI) opens the file, reads the
   header and the metadata, and fetches tiles by `(z, x, y)`; each must decode, with the
   Python reader, to the tile of the dumps.
3. The official PMTiles reader for JavaScript (`pmtiles` on npm, in Node) does the same,
   when `node` and `npm` are on the path (CI has them); without them this step is
   reported as skipped.

Both readers refuse each map of the fixtures that breaks a rule, each with the words of
the fixture that name the rule. So they do each damaged copy that this script makes:
header counts that disagree, a section table of another magic, a cut file, a run length of
2, a tile block numbered 0, and a tile whose covering region is taken away.

Usage: uv run --script tools/check_egmap_readers.py
Exit status 0 if the check passes, 1 otherwise.
"""

import gzip
import hashlib
import importlib.util
import json
import os
import pathlib
import shutil
import struct
import subprocess
import sys
import time

from check_fuzz_readers import example
from pmtiles.reader import MmapSource, Reader

ROOT = pathlib.Path(__file__).resolve().parent.parent
WORK = ROOT / "target" / "egmap-check"
# On CI `node_modules` goes under $RUNNER_TEMP: the Rust cache restores target/ only in
# part, and a half-restored `node_modules` breaks the reader.
JS_DIR = pathlib.Path(os.environ["RUNNER_TEMP"]) / "egmap-js" if os.environ.get("RUNNER_TEMP") else WORK / "js"
READER = ROOT / "tools" / "egmap.py"
# The official readers fetch at most this many tiles of a map, spread over it.
FETCHED = 400
PMTILES_JS = "pmtiles@4.5.0"

spec = importlib.util.spec_from_file_location("egmap", READER)
egmap = importlib.util.module_from_spec(spec)
spec.loader.exec_module(egmap)

JS = r"""
import { open } from "node:fs/promises";
import { createHash } from "node:crypto";
import { PMTiles } from "pmtiles";

class FileSource {
  constructor(path) { this.path = path; }
  getKey() { return this.path; }
  async getBytes(offset, length) {
    const f = await open(this.path);
    const buf = Buffer.alloc(length);
    const { bytesRead } = await f.read(buf, 0, length, offset);
    await f.close();
    const data = buf.buffer.slice(buf.byteOffset, buf.byteOffset + bytesRead);
    return { data };
  }
}

const [path, list] = process.argv.slice(2);
const p = new PMTiles(new FileSource(path));
const header = await p.getHeader();
const metadata = await p.getMetadata();
const tiles = {};
for (const [z, x, y] of JSON.parse(list)) {
  const r = await p.getZxy(z, x, y);
  tiles[`${z}/${x}/${y}`] = r ? createHash("sha256").update(Buffer.from(r.data)).digest("hex") : null;
}
console.log(JSON.stringify({ minZoom: header.minZoom, maxZoom: header.maxZoom,
  numTileEntries: header.numTileEntries, tileType: header.tileType, format: metadata.format, tiles }));
"""


def run(command, cwd=ROOT):
    line = " ".join(str(c) for c in command)
    print("$ " + (line if len(line) < 300 else line[:300] + " …"), flush=True)
    result = subprocess.run(command, cwd=cwd, capture_output=True, text=True)
    if result.returncode != 0:
        print(result.stdout + result.stderr)
        raise SystemExit(f"FAILED: exit status {result.returncode}")
    return result.stdout


def npm_install(js):
    """Installs the official JavaScript reader into `js`, with one retry."""
    command = ["npm", "install", "--prefix", js, "--no-audit", "--no-fund", "--silent", PMTILES_JS]
    for attempt in (1, 2):
        shutil.rmtree(js / "node_modules", ignore_errors=True)
        print("$ " + " ".join(str(c) for c in command), flush=True)
        result = subprocess.run(command, cwd=ROOT, capture_output=True, text=True)
        if result.returncode == 0:
            return
        print(result.stdout + result.stderr)
        if attempt == 1:
            print("npm install failed; trying once more in 10 s", flush=True)
            time.sleep(10)
    registry = subprocess.run(["npm", "config", "get", "registry"], capture_output=True, text=True)
    raise SystemExit(f"FAILED: could not install {PMTILES_JS} from the npm registry "
                     f"{registry.stdout.strip() or 'https://registry.npmjs.org/'}")


def dumps(rust, path):
    """What the Rust reader, the example at `rust`, and the Python reader say of `path`."""
    commands = [rust, "dump", path], [sys.executable, "-I", READER, "dump", path]
    results = [subprocess.run(c, cwd=ROOT, capture_output=True, text=True) for c in commands]
    for c, r in zip(commands, results):
        if r.returncode != 0:
            raise SystemExit(f"FAILED: {c[0]} on {path}: exit status {r.returncode}\n{r.stderr[-2000:]}")
    return [json.loads(r.stdout) for r in results]


def key(t):
    return f"{t['z']}/{t['x']}/{t['y']}"


def official(path, tiles):
    """The official readers fetch `tiles` (key -> dumped tile) from `path`, and each tile
    decodes, with the Python reader, to the dumped one. Gives the number fetched by JS,
    or None when node and npm are missing."""
    payload_hash = {}
    with open(path, "rb") as f:
        reader = Reader(MmapSource(f))
        if reader.header()["tile_type"].value != 0:
            raise SystemExit(f"FAILED: the official Python reader sees another header in {path}")
        if reader.metadata().get("format") != "everygraph-egmap":
            raise SystemExit(f"FAILED: the official Python reader sees other metadata in {path}")
        for k, want in tiles.items():
            z, x, y = (int(v) for v in k.split("/"))
            data = reader.get(z, x, y)
            if data is None:
                raise SystemExit(f"FAILED: the official Python reader finds no tile {k} in {path}")
            payload = gzip.decompress(data)
            payload_hash[k] = hashlib.sha256(payload).hexdigest()
            if egmap.decode_tile(payload) != want:
                raise SystemExit(f"FAILED: tile {k} from the official Python reader decodes otherwise")
    if not (shutil.which("node") and shutil.which("npm")):
        return None
    js = JS_DIR
    js.mkdir(parents=True, exist_ok=True)
    installed = js / "node_modules" / "pmtiles" / "package.json"
    want = PMTILES_JS.split("@", 1)[1]
    if not installed.exists() or json.loads(installed.read_text()).get("version") != want:
        npm_install(js)
    (js / "check.mjs").write_text(JS)
    listed = json.dumps([[int(v) for v in k.split("/")] for k in tiles])
    out = json.loads(run(["node", js / "check.mjs", path.resolve(), listed], cwd=js))
    if out["tiles"] != payload_hash or out["format"] != "everygraph-egmap" or out["tileType"] != 0:
        raise SystemExit(f"FAILED: the official JavaScript reader reads {path} otherwise")
    return len(tiles)


def difference(a, b, at=""):
    """The first place where two dumps differ."""
    if isinstance(a, dict) and isinstance(b, dict):
        for k in sorted({*a, *b}):
            if a.get(k) != b.get(k):
                return difference(a.get(k), b.get(k), f"{at}.{k}")
    if isinstance(a, list) and isinstance(b, list) and len(a) == len(b):
        i = next(i for i in range(len(a)) if a[i] != b[i])
        return difference(a[i], b[i], f"{at}[{i}]")
    return f"{at}: rust {json.dumps(a)[:500]}, python {json.dumps(b)[:500]}"


def main():
    shutil.rmtree(WORK / "maps", ignore_errors=True)
    maps = WORK / "maps"
    maps.mkdir(parents=True)
    rust_reader = example("everygraph-map", "egmap_sample")
    run([rust_reader, "fixtures", maps])
    good = sorted(p for p in maps.iterdir() if not p.name.startswith("refused-"))
    good = [p for p in good if p.suffix == ".egmap"]
    bad = {maps / f"refused-{name}.egmap": words
           for name, words in json.loads((maps / "refused.json").read_text()).items()}
    if not good or not bad:
        raise SystemExit("FAILED: no fixtures")
    for path in good:
        rust, python = dumps(rust_reader, path)
        if "error" in rust or rust != python:
            raise SystemExit(f"FAILED: the Rust and the Python reader read {path.name} differently: "
                             + difference(rust, python))
        read = egmap.open_map(path)
        try:
            egmap.check_statistics(read, read.values())
        except egmap.EgmapError as e:
            raise SystemExit(f"FAILED: {path.name}: {e}") from None
        finally:
            read.close()
        if rust["popping"] != 0:
            raise SystemExit(f"FAILED: {path.name} pops ({rust['popping']} entities)")
        tiles = rust["tiles"]
        picked = {key(t): t for t in tiles[::max(1, -(-len(tiles) // FETCHED))] + tiles[-1:]}
        js = official(path, picked)
        print(f"ok: {path.name}: {len(tiles)} tiles, {len(rust['sections'])} arrays, "
              f"{len(rust['unknown'])} unknown names: the two readers agree; the official ones fetched "
              f"{len(picked)} tiles (Python{', JavaScript' if js is not None else '; JavaScript skipped: no node and npm'})")

    # One that the crate's writer wrote, whose tile entries follow each other.
    data = (maps / "directed.egmap").read_bytes()
    counts = bytearray(data)
    counts[80] ^= 1
    table = bytearray(data)
    table[127 + struct.unpack_from("<Q", data, 16)[0]] ^= 0x20
    for name, words, damaged in (
        ("header-counts-that-disagree", "contents differ", bytes(counts)),
        ("section-table-of-another-magic", "not a map", bytes(table)),
        ("cut-file", "outside the file", data[:-1]),
        ("run-length-of-2", "repeats a tile", with_root(data, run_of_two)),
        ("tile-block-number-0", "block", retile(data, block_zero)),
        ("tile-without-its-covering-region", "covering region", retile(data, uncovered)),
    ):
        path = maps / f"damaged-{name}.egmap"
        path.write_bytes(damaged)
        bad[path] = words
    wrong = 0
    for path, words in sorted(bad.items()):
        said = [d.get("error", "it was read") for d in dumps(rust_reader, path)]
        if not all(words in s for s in said):
            wrong += 1
            print(f"{path.name}: not refused by both for {words!r} (rust: {said[0]}; python: {said[1]})")
    if wrong:
        raise SystemExit(f"FAILED: {wrong} of {len(bad)} maps that break a rule")
    print(f"ok: both readers refuse {len(bad)} maps that break a rule, for the same reason")


def varint(b, p):
    v, s = 0, 0
    while True:
        x = b[p]
        p += 1
        v |= (x & 0x7F) << s
        s += 7
        if x < 0x80:
            return v, p


def put_varint(v):
    out = bytearray()
    while v >= 0x80:
        out.append((v & 0x7F) | 0x80)
        v >>= 7
    out.append(v)
    return bytes(out)


def with_root(data, edit):
    """`data` with its root directory decoded, changed by `edit` (a list of columns: ids,
    runs, lengths, stored offsets), encoded and compressed in place; the section table
    moves with it."""
    root_len = struct.unpack_from("<Q", data, 16)[0]
    raw = gzip.decompress(data[127:127 + root_len])
    n, p = varint(raw, 0)
    cols = []
    for _ in range(4):
        col = []
        for _ in range(n):
            v, p = varint(raw, p)
            col.append(v)
        cols.append(col)
    edit(cols)
    root = gzip.compress(put_varint(n) + b"".join(put_varint(v) for col in cols for v in col), mtime=0)
    table_at = 127 + root_len
    entries = struct.unpack_from("<I", data, table_at + 12)[0]
    table = data[table_at:table_at + 48 + 64 * entries]
    out = bytearray(data)
    out[127:16384] = bytes(16384 - 127)
    out[127:127 + len(root)] = root
    out[127 + len(root):127 + len(root) + len(table)] = table
    out[16:24] = struct.pack("<Q", len(root))
    return bytes(out)


def run_of_two(cols):
    cols[1][0] = 2


def retile(data, pick):
    """`data` with one tile's payload changed: `pick(payload)` returns the changed payload
    of the first tile it accepts, or None. The tile data, with the changed tile, moves to
    the end of the file."""
    tiles_at, tiles_len = struct.unpack_from("<QQ", data, 56)
    root_len = struct.unpack_from("<Q", data, 16)[0]
    raw = gzip.decompress(data[127:127 + root_len])
    n, p = varint(raw, 0)
    for _ in range(2 * n):
        _, p = varint(raw, p)
    lengths = []
    for _ in range(n):
        v, p = varint(raw, p)
        lengths.append(v)
    at = 0
    for k, length in enumerate(lengths):
        changed = pick(bytearray(gzip.decompress(data[tiles_at + at:tiles_at + at + length])))
        if changed is not None:
            break
        at += length
    else:
        raise SystemExit("FAILED: no tile to change in the sample")
    packed = gzip.compress(bytes(changed), mtime=0)
    tiles = data[tiles_at:tiles_at + tiles_len]
    moved = tiles[:at] + packed + tiles[at + length:]

    def edit(cols):
        cols[2][k] = len(packed)

    out = bytearray(with_root(data, edit) + moved)
    out[56:72] = struct.pack("<QQ", len(data), len(moved))
    return bytes(out)


def block_zero(payload):
    """The first block numbered 0 (bit 31 kept)."""
    payload[48:52] = struct.pack("<I", 0x80000000)
    return payload


def uncovered(payload):
    """A tile with a covering region and no label of it, its cover set to 0."""
    tile = egmap.decode_tile(bytes(payload))
    entities = len(tile["regions"]) + len(tile["nodes"])
    if not tile["cover"] or not entities or any(label[0] == entities for label in tile["labels"]):
        return None
    payload[20:24] = bytes(4)
    return payload


if __name__ == "__main__":
    main()
