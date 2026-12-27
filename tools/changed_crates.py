#!/usr/bin/env python3
# SPDX-License-Identifier: Apache-2.0 OR MIT
"""The workspace packages that a change touches, and those that depend on them.

A file belongs to the package whose directory holds it (the deepest one). The files are
those that differ between the merge base of BASE and HEAD and the work tree, and the new
files git does not ignore. A changed file outside every package touches every package,
since builds and tests read such files (Cargo.lock, .config/, datasets.toml, oracle/,
docs/): the output is then `--workspace`. Only lab/, design/, viewer/ and docs/research/
touch none. Otherwise the output is one `-p NAME` per line, with the packages that depend
on a touched one, transitively: by normal, dev and build dependencies, and by a source
file that names a file of another package (`#[path = "..."]`, `include_str!`,
`include_bytes!`). Nothing when no package is touched. Standard library only; reads
`cargo metadata`.

With --oracle, it prints which halves of the oracle (oracle/run-ci.sh) the change can
affect, one per line: `corpus` and `seeded`. A half is affected when a changed file is
in a package that its run builds or tests (ORACLE_ROOTS, with their dev dependencies),
in a workspace package those depend on (normal and build dependencies, transitively, and
files named by `#[path]` or `include_*!`), or under ORACLE_FILES. So the list follows
the manifests and cannot drift from them.

Usage: python3 tools/changed_crates.py [--oracle] BASE
"""

import json
import os
import pathlib
import re
import subprocess
import sys

ROOT = pathlib.Path(__file__).resolve().parent.parent
NO_PACKAGE = ("lab/", "design/", "docs/research/", "viewer/")
# The packages each half of oracle/run-ci.sh builds or tests, and the other inputs of
# both: the lock file, the compiler, the registry of datasets, the Python references.
ORACLE_ROOTS = {
    "corpus": ("everygraph-oracle", "everygraph-bench", "everygraph-kernels", "everygraph-query"),
    "seeded": ("everygraph-oracle",),
}
ORACLE_FILES = ("Cargo.lock", "Cargo.toml", "datasets/", "oracle/", "rust-toolchain.toml")
NAMED_FILE = re.compile(r'(?:#\[path\s*=\s*|include_(?:str|bytes)!\(\s*)"([^"]+)"')


def git(*args):
    return subprocess.run(["git", *args], cwd=ROOT, check=True, capture_output=True,
                          text=True).stdout


def changed_files(base):
    merge_base = git("merge-base", base, "HEAD").strip()
    files = git("diff", "--name-only", "--no-renames", merge_base).splitlines()
    files += git("ls-files", "--others", "--exclude-standard").splitlines()
    return sorted(set(files))


def packages():
    """{name: (directory relative to the root, {names of its workspace dependencies},
    {those of them that are normal or build dependencies})}."""
    meta = json.loads(subprocess.run(
        ["cargo", "metadata", "--no-deps", "--format-version", "1", "--locked"],
        cwd=ROOT, check=True, capture_output=True, text=True).stdout)
    names = {p["name"] for p in meta["packages"]}
    out = {}
    for p in meta["packages"]:
        rel = pathlib.Path(p["manifest_path"]).parent.relative_to(ROOT).as_posix()
        deps = {d["name"] for d in p["dependencies"]} & names
        normal = {d["name"] for d in p["dependencies"] if d.get("kind") != "dev"} & names
        out[p["name"]] = (rel, deps, normal)
    for name, (rel, deps, normal) in out.items():
        named = named_packages(rel, out) - {name}
        deps |= named
        normal |= named
    return out


def owner(f, pkgs):
    """The package whose directory holds the file `f` (relative to the root), or None."""
    best = None
    for name, (rel, *_) in pkgs.items():
        if rel != "." and f.startswith(rel + "/"):
            if best is None or len(rel) > len(pkgs[best][0]):
                best = name
    return best


def named_packages(rel, pkgs):
    """The packages that own a file named by a source file under the directory `rel`."""
    out = set()
    for path in (ROOT / rel).rglob("*.rs"):
        for target in NAMED_FILE.findall(path.read_text(errors="replace")):
            f = os.path.relpath(os.path.normpath(path.parent / target), ROOT)
            if (o := owner(pathlib.Path(f).as_posix(), pkgs)) is not None:
                out.add(o)
    return out


def touched(files, pkgs):
    """The names of the packages that hold a file of `files`, or None for every package."""
    hit = set()
    for f in files:
        if f.startswith(NO_PACKAGE):
            continue
        o = owner(f, pkgs)
        if o is None:
            return None
        hit.add(o)
    return hit


def with_dependents(names, pkgs):
    out, todo = set(names), list(names)
    while todo:
        n = todo.pop()
        for name, (_, deps, _) in pkgs.items():
            if n in deps and name not in out:
                out.add(name)
                todo.append(name)
    return out


def oracle_halves(files, pkgs):
    """The halves of the oracle that a change of `files` can affect."""
    out = []
    for half, roots in ORACLE_ROOTS.items():
        reach = {r for r in roots if r in pkgs}
        todo = [d for r in reach for d in pkgs[r][1]]
        while todo:
            n = todo.pop()
            if n not in reach:
                reach.add(n)
                todo += pkgs[n][2]
        dirs = tuple(pkgs[n][0] + "/" for n in reach)
        if any(f.startswith(dirs + ORACLE_FILES) or f in ORACLE_FILES for f in files):
            out.append(half)
    return out


def main():
    args = sys.argv[1:]
    oracle = args[:1] == ["--oracle"]
    if oracle:
        args = args[1:]
    if len(args) != 1:
        sys.exit(__doc__.strip().splitlines()[-1])
    pkgs = packages()
    if oracle:
        print("\n".join(oracle_halves(changed_files(args[0]), pkgs)))
        return
    hit = touched(changed_files(args[0]), pkgs)
    if hit is None:
        print("--workspace")
        return
    for name in sorted(with_dependents(hit, pkgs)):
        print(f"-p {name}")


if __name__ == "__main__":
    main()
