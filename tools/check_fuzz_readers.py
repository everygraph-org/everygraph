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

Then the reader of the viewer is held to the Python one on each `.egmap`, by
`viewer/tests/corpus.ts`: the whole content of a map that both of the others read, and of
one that they refuse each tile and array alone, as a viewer asks for them. An error of
another type than its own, or memory reserved past the limits of `docs/spec/egmap.md` § 9,
is a difference.

Usage: python3 tools/check_fuzz_readers.py
       (from anywhere; needs cargo, python3 and Node 24.12 or later, nothing else)
Exit status 0 if the readers agree on every file, 1 otherwise.
"""

import json
import os
import pathlib
import shutil
import subprocess
import sys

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


def viewer(maps):
    """Whether the viewer reads each file of the directory `maps` as `tools/egmap.py` does."""
    said, tests = WORK / "egmap.jsonl", ROOT / "viewer" / "tests"
    with said.open("w") as out:
        subprocess.run([sys.executable, "-I", tests / "unit" / "expected.py", ROOT / "tools" / "egmap.py", maps, "each"],
                       cwd=ROOT, stdout=out, check=True)
    return subprocess.run(["node", tests / "corpus.ts", maps, said], cwd=ROOT).returncode == 0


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
    alike = viewer(WORK / "egmap")
    if failed or not alike:
        print("FAILED: the readers differ")
        return 1
    shutil.rmtree(WORK)
    return 0


if __name__ == "__main__":
    sys.exit(main())
