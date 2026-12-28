#!/usr/bin/env python3
# SPDX-License-Identifier: Apache-2.0 OR MIT
"""The workspace packages that a change touches, and those that depend on them.

A file belongs to the package whose directory holds it (the deepest one). The files are
those that differ between the merge base of BASE and HEAD and the work tree, and the new
files git does not ignore. A changed file outside every package touches every package,
since builds and tests read such files (Cargo.lock, .config/, datasets.toml, oracle/):
the output is then `--workspace`. A document (`is_document`) and a file of design/ or
viewer/ touch only the packages that read them. Otherwise the output is the name of one
package per line, with those that depend on a touched one, transitively: by normal, dev
and build dependencies, and by a source file that names a file of another package
(`#[path = "..."]`, `include_str!`, `include_bytes!`). Nothing when no package is touched.
Standard library only; reads `cargo metadata`.

With --documents, it prints `documents` when the change holds documents only, and then, on
a second line, the nextest filter of the tests that read one of them, if any. A change of a
JSON schema in a document is none: tests of many crates check what they print against it.

With --oracle, it prints which halves of the oracle (oracle/run-ci.sh) the change can
affect, one per line: `corpus` and `seeded`. A half is affected when a changed file is
in a package that its run builds or tests (ORACLE_ROOTS, with their dev dependencies),
in a workspace package those depend on (normal and build dependencies, transitively, and
files named by `#[path]` or `include_*!`), or under ORACLE_FILES. So the list follows
the manifests and cannot drift from them.

Usage: python3 tools/changed_crates.py [--oracle | --documents] BASE
"""

import json
import os
import pathlib
import re
import subprocess
import sys

ROOT = pathlib.Path(__file__).resolve().parent.parent
NO_PACKAGE = ("design/", "viewer/")
# The two documents that tests read, and the modules of tests that read more of them than
# their schemas (tools/test_changed_crates.py finds one that is missing here).
CONTRACTS = ("docs/ux-contract.md", "docs/api-sketch.md")
READERS = ("crates/everygraph-cli/tests/all/commands.rs", "crates/everygraph-host/tests/all/render.rs",
           "crates/everygraph-py/tests/test_operations.py")
SCHEMA_READER = "crates/everygraph-fixtures/src/schema.rs"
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


def is_document(f):
    """Whether `f` is a text that no build and no tool reads. Not README.md: the Python
    package runs its quick start, and tools/check_toolchain.sh reads its Rust version."""
    if f.startswith(("docs/tools/", "design/system/tools/")):
        return False
    return (f.startswith(("docs/", "design/")) or
            f.endswith(".md") and f != "README.md" and ("/" not in f or f.startswith(".claude/agents/")))


def schemas(text):
    """The JSON schemas of a document, as the tests take them (SCHEMA_READER)."""
    blocks = (part.split("\n```")[0] for part in text.replace("\r\n", "\n").split("```json\n")[1:])
    return [b for b in blocks if '"$schema"' in b]


def changed_schemas(files, base):
    """The documents of `files` whose schemas differ from those at the merge base."""
    merge_base = git("merge-base", base, "HEAD").strip()
    out = []
    for f in set(files) & set(CONTRACTS):
        before = subprocess.run(["git", "show", f"{merge_base}:{f}"], cwd=ROOT, capture_output=True, text=True).stdout
        now = (ROOT / f).read_text() if (ROOT / f).exists() else ""
        if schemas(before) != schemas(now):
            out.append(f)
    return out


def test_filter(module):
    """The nextest filter of the file `module` of a crate's tests/all/."""
    path = pathlib.PurePosixPath(module)
    return f"package(={path.parts[1]}) & binary(=all) & test(/^{path.stem}::/)"


def packages():
    """{name: (directory relative to the root, {names of its workspace dependencies},
    {those of them that are normal or build dependencies}, {the files its sources name})}."""
    meta = json.loads(subprocess.run(
        ["cargo", "metadata", "--no-deps", "--format-version", "1", "--locked"],
        cwd=ROOT, check=True, capture_output=True, text=True).stdout)
    names = {p["name"] for p in meta["packages"]}
    out = {}
    for p in meta["packages"]:
        rel = pathlib.Path(p["manifest_path"]).parent.relative_to(ROOT).as_posix()
        deps = {d["name"] for d in p["dependencies"]} & names
        normal = {d["name"] for d in p["dependencies"] if d.get("kind") != "dev"} & names
        out[p["name"]] = (rel, deps, normal, named_files(rel))
    for name, (_, deps, normal, named) in out.items():
        owners = {owner(f, out) for f in named} - {name, None}
        deps |= owners
        normal |= owners
    return out


def owner(f, pkgs):
    """The package whose directory holds the file `f` (relative to the root), or None."""
    best = None
    for name, (rel, *_) in pkgs.items():
        if rel != "." and f.startswith(rel + "/"):
            if best is None or len(rel) > len(pkgs[best][0]):
                best = name
    return best


def named_files(rel):
    """The files, relative to the root, that a source file under the directory `rel` names."""
    out = set()
    for path in (ROOT / rel).rglob("*.rs"):
        for target in NAMED_FILE.findall(path.read_text(errors="replace")):
            f = os.path.relpath(os.path.normpath(path.parent / target), ROOT)
            out.add(pathlib.Path(f).as_posix())
    return out


def touched(files, pkgs, new_schemas=()):
    """The names of the packages that hold or read a file of `files`, or None for every
    package. `new_schemas`: the documents whose schemas changed."""
    hit = {name for name, (*_, named) in pkgs.items() if named & set(files)}
    for f in files:
        if f in CONTRACTS:
            hit |= {owner(r, pkgs) for r in READERS + ((SCHEMA_READER,) if f in new_schemas else ())} - {None}
        if f.startswith(NO_PACKAGE) or is_document(f):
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
        for name, (_, deps, *_) in pkgs.items():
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
    what = args.pop(0) if args[:1] in (["--oracle"], ["--documents"]) else ""
    if len(args) != 1:
        sys.exit(__doc__.strip().splitlines()[-1])
    files = changed_files(args[0])
    if what == "--documents":
        if files and all(map(is_document, files)) and not changed_schemas(files, args[0]):
            print("documents")
            if set(files) & set(CONTRACTS):
                print(" | ".join(f"({test_filter(r)})" for r in READERS))
        return
    pkgs = packages()
    if what == "--oracle":
        print("\n".join(oracle_halves(files, pkgs)))
        return
    hit = touched(files, pkgs, changed_schemas(files, args[0]))
    if hit is None:
        print("--workspace")
        return
    for name in sorted(with_dependents(hit, pkgs)):
        print(name)


if __name__ == "__main__":
    main()
