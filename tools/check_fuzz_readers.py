#!/usr/bin/env python3
# SPDX-License-Identifier: Apache-2.0 OR MIT
"""The readers agree on every file the fuzz corpora reach.

The fuzz package of `everygraph-format` writes the whole file of each corpus input of
its `container` and `egmap` targets (`replay --files`): the input itself, or the valid
file it builds and damages. For each file, the independent Python reader and the Rust
reader must both refuse it, or both read the same thing:

- `.eg`: `tools/eg_container.py list --json` against `everygraph-io`'s example
  `container_sample list` (commit, fallback, graph identity, column digests, statistics,
  results, sections), as `tools/check_container_python.py` compares them;
- `.egmap`: `tools/egmap.py dump` against `everygraph-map`'s example `egmap_sample dump`,
  as `tools/check_egmap_readers.py` compares them.

These two check the whole file, which a viewer never does. So the three readers are held to
each other also as a viewer reads, on each `.egmap`: the open, and if it is no refusal each
tile that a directory names and each array, asked for alone, and the names of the search. The Rust reader does it in
`everygraph-map`'s example `egmap_items`, the one of the viewer in `viewer/tests/corpus.ts`,
where an error of another type than its own, or memory reserved past the limits of
`docs/spec/egmap.md` § 9, is a difference too.

Usage: python3 tools/check_fuzz_readers.py
       (from anywhere; needs cargo, python3 and Node 24.12 or later, nothing else)
Exit status 0 if the readers agree on every file, 1 otherwise.
"""

import json
import os
import pathlib
import re
import shutil
import subprocess
import sys

import egmap as python_egmap

ROOT = pathlib.Path(__file__).resolve().parent.parent
WORK = ROOT / "target" / "fuzz-readers"
FUZZ = ROOT / "crates" / "everygraph-format" / "fuzz"


def run(command, cwd=ROOT, env=None):
    print("$ " + " ".join(str(c) for c in command), flush=True)
    result = subprocess.run(command, cwd=cwd, capture_output=True, text=True, env=env)
    if result.returncode != 0:
        print(result.stdout + result.stderr)
        raise SystemExit(f"FAILED: exit status {result.returncode}")
    return result


def example(package, name):
    """Builds a workspace example and returns its path."""
    out = run(["cargo", "build", "--quiet", "--locked", "-p", package, "--example", name,
               "--message-format=json"]).stdout
    for line in out.splitlines():
        msg = json.loads(line)
        if msg.get("reason") == "compiler-artifact" and msg["target"]["name"] == name and msg.get("executable"):
            return msg["executable"]
    raise SystemExit(f"FAILED: no executable for the example {name}")


def files(target):
    """The whole files of `target`'s corpus, written by the fuzz package's replay."""
    out = WORK / target
    env = dict(os.environ, RUSTFLAGS=os.environ.get("RUSTFLAGS", "") + " --cfg fuzzing")
    run(["cargo", "run", "--quiet", "--locked", "--release", "--example", "replay", "--",
         "--files", out, target, f"corpus/{target}"], cwd=FUZZ, env=env)
    return sorted(out.iterdir())


def read(command):
    result = subprocess.run(command, cwd=ROOT, capture_output=True, text=True)
    try:
        return json.loads(result.stdout)
    except json.JSONDecodeError:
        return {"error": f"exit status {result.returncode}: {result.stderr.strip()[-500:]}"}


def container(rust_reader, path):
    rust = read([rust_reader, "list", path])
    python = read([sys.executable, "-I", ROOT / "tools" / "eg_container.py", "list", path, "--json"])
    keys = ("generation", "recovered", "identity", "columns", "stats", "results", "sections")
    return rust, python, {k: rust.get(k) for k in keys}, {k: python.get(k) for k in keys}


def egmap(rust_reader, path):
    rust = read([rust_reader, "dump", path])
    python = read([sys.executable, "-I", ROOT / "tools" / "egmap.py", "dump", path])
    return rust, python, rust, python


def tried(item):
    """What `tools/egmap.py` reads, or None when it refuses."""
    try:
        return item()
    except python_egmap.EgmapError:
        return None


# What is wrong with a search and no look-up sees, as `UNSEEN` of `viewer/tests/unit/agrees.ts`.
UNSEEN = re.compile(r"a node is twice in search\.0|array search\.\d+: the chunk|"
                    r"a page of search\.\*: (?:it is not about the pages below it|a bound is not between|whether its last text goes on)")


def by_item(rust_reader, maps, said):
    """How many files the Rust reader reads in another way than `tools/egmap.py`, item by item."""
    opened = refused = differ = 0
    lines = {line["map"]: line for line in map(json.loads, said.open())}
    for rust in map(json.loads, run([rust_reader, maps, said]).stdout.splitlines()):
        name = rust["map"]
        # `MapReader::open` takes a header that counts no tile, against § 2.1 (#459).
        is_refused = "error" in rust or rust["count"] == 0
        m = tried(lambda: python_egmap.open_map(maps / name))
        wrong = [] if is_refused == (m is None) else ["the open"]
        if m and not is_refused:
            opened += 1
            line = lines[name]
            search = line["dump"]["search"] if "dump" in line else line.get("search")
            error = search.get("error") if isinstance(search, dict) else None
            alike = (rust["search"] == (None if error else search)) if "search" in rust else search is None
            wrong += [] if alike or error and UNSEEN.match(error) else ["the search"]
            for (place, _), payload in zip(line.get("tiles", ()), rust["tiles"], strict=True):
                if place[0] > m.header["max_zoom"]:
                    # The one refuses it, and the other says that it is not there.
                    alike = payload == ""
                else:
                    tile = payload and python_egmap.decode_tile(bytes.fromhex(payload))
                    alike = tile == tried(lambda: m.tile(*place))
                wrong += [] if alike else [f"tile {place}"]
            # Of an array of no value the Rust reader has no chunk to read.
            chunks = {n: "" if a.count == 0 else tried(lambda: (m.array(n), b"".join(m._chunks(a)).hex())[1]) for n, a in m.arrays.items()}
            wrong += [n for n in chunks.keys() | rust["arrays"].keys() if chunks.get(n, "") != rust["arrays"].get(n, "")]
        else:
            refused += 1
        if m:
            m.close()
        if wrong:
            differ += 1
            print(f"DIFFER {name}, item by item: {', '.join(wrong)[:1000]}; rust: {rust.get('error')}")
    print(f"egmap, item by item: {opened} files opened by both, {refused} refused, {differ} read differently")
    return differ


def viewer(maps, said):
    """Whether the viewer reads each file of the directory `maps` as `tools/egmap.py` does."""
    return subprocess.run(["node", ROOT / "viewer" / "tests" / "corpus.ts", maps, said], cwd=ROOT).returncode == 0


def main():
    shutil.rmtree(WORK, ignore_errors=True)
    WORK.mkdir(parents=True)
    checks = [
        ("container", example("everygraph-io", "container_sample"), container),
        ("egmap", example("everygraph-map", "egmap_sample"), egmap),
    ]
    failed = 0
    for target, reader, compare in checks:
        paths = files(target)
        refused = differ = 0
        for path in paths:
            rust, python, r, p = compare(reader, path)
            if "error" in rust and "error" in python:
                refused += 1
            elif "error" in rust or "error" in python or r != p:
                differ += 1
                print(f"DIFFER {target} {path.name}")
                print("  rust:  ", json.dumps(rust)[:1000])
                print("  python:", json.dumps(python)[:1000])
        print(f"{target}: {len(paths)} files: {refused} refused by both, "
              f"{len(paths) - refused - differ} read alike, {differ} read differently")
        failed += differ
    maps, said = WORK / "egmap", WORK / "egmap.jsonl"
    with said.open("w") as out:
        subprocess.run([sys.executable, "-I", ROOT / "viewer" / "tests" / "unit" / "expected.py", ROOT / "tools" / "egmap.py", maps, "each"],
                       cwd=ROOT, stdout=out, check=True)
    failed += by_item(example("everygraph-map", "egmap_items"), maps, said)
    alike = viewer(maps, said)
    if failed or not alike:
        print("FAILED: the readers differ")
        return 1
    shutil.rmtree(WORK)
    return 0


if __name__ == "__main__":
    sys.exit(main())
