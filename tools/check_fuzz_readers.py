#!/usr/bin/env python3
# SPDX-License-Identifier: Apache-2.0 OR MIT
"""The Rust and the Python readers agree on every file the fuzz corpora reach.

The fuzz package of `everygraph-format` writes the whole file of each corpus input of
its `container` and `egmap` targets (`replay --files`): the input itself, or the valid
file it builds and damages. For each file, the independent Python reader and the Rust
reader must both refuse it, or both read the same thing:

- `.eg`: `tools/eg_container.py list --json` against `everygraph-io`'s example
  `container_sample list` (commit, fallback, graph identity, column digests, statistics,
  results, sections), as `tools/check_container_python.py` compares them;
- `.egmap`: `tools/egmap.py dump` against `everygraph-map`'s example `egmap_sample dump`,
  as `tools/check_egmap_readers.py` compares them.

Usage: python3 tools/check_fuzz_readers.py
       (from anywhere; needs cargo and python3, nothing else)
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
    if failed:
        print(f"FAILED: the readers differ on {failed} files")
        return 1
    shutil.rmtree(WORK)
    return 0


if __name__ == "__main__":
    sys.exit(main())
