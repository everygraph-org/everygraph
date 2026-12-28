#!/usr/bin/env python3
# SPDX-License-Identifier: Apache-2.0 OR MIT
"""Every test that a tool names exists: a renamed or moved test fails here, at the merge,
not later in the job that names it.

It reads the workspace's tests from `cargo nextest list` (after the nextest step of the
gate, which built them) and checks what these files name:

- a test target (`-p PACKAGE ... --test NAME` on one command line) in tools/gate.sh,
  oracle/run-ci.sh and .github/workflows/*.yml: a binary of the package;
- each predicate of a nextest filter (`-E '...'` in those files, `filter` and
  `default-filter` in .config/nextest.toml): `test(...)`, `binary(...)`,
  `binary_id(...)` and `package(...)`, under `not` too, must match some test of the
  packages its command names with `-p` (of any package without one); each word of a
  regular expression that is only words joined by `|` must match one;
- the test targets and test names of tools/check_tsan.py (libtest filters: a part of a
  name), in the binaries it runs.

Usage: python3 tools/check_test_names.py [--list FILE]
       FILE: the JSON of `cargo nextest list --workspace --message-format json`.
Exit status 0 when every name matches, 1 otherwise.
"""

import fnmatch
import importlib.util
import json
import pathlib
import re
import shlex
import subprocess
import sys

ROOT = pathlib.Path(__file__).resolve().parent.parent
SCRIPTS = ["tools/gate.sh", "oracle/run-ci.sh"]
FILTER_ARG = re.compile(r"""-E\s+(?:'([^']*)'|"([^"]*)")""")
FILTER_TOML = re.compile(r"""^(?:default-)?filter\s*=\s*(?:\"\"\"(.*?)\"\"\"|'([^']*)'|"([^"]*)")""",
                         re.S | re.M)
PREDICATE = re.compile(r"\b(test|binary_id|binary|package)\(")


def tests(listing):
    """(package, binary id, binary name, test name) of every test listed."""
    for suite in listing["rust-suites"].values():
        for name in suite["testcases"]:
            yield suite["package-name"], suite["binary-id"], suite["binary-name"], name


def matcher(kind, text):
    """A function of one string, as nextest matches `text` in a predicate of `kind`."""
    if text.startswith("="):
        return lambda s: s == text[1:]
    if text.startswith("/") and text.endswith("/"):
        pattern = re.compile(text[1:-1])
        return lambda s: pattern.search(s) is not None
    if text.startswith("~"):
        return lambda s: text[1:] in s
    if text.startswith("#"):
        return lambda s: fnmatch.fnmatchcase(s, text[1:])
    if kind == "test":
        return lambda s: text in s
    return lambda s: fnmatch.fnmatchcase(s, text)


def parsed(expression):
    """(kind, argument) of each predicate of a filter, the argument up to its balanced
    closing parenthesis."""
    for found in PREDICATE.finditer(expression):
        depth, start = 1, found.end()
        for at in range(start, len(expression)):
            depth += {"(": 1, ")": -1}.get(expression[at], 0)
            if depth == 0:
                yield found.group(1), expression[start:at]
                break


def predicates(expression):
    """Each predicate of a filter, split into one per word of a regular expression made
    only of words joined by `|`."""
    for kind, text in parsed(expression):
        body = text[1:-1] if text.startswith("/") and text.endswith("/") else None
        if body is not None and "|" in body and re.fullmatch(r"[\w:]+(\|[\w:]+)+", body):
            for word in body.split("|"):
                yield kind, f"/{word}/"
        else:
            yield kind, text


def matches(listing, kind, text, packages):
    """Whether a predicate matches a test, or for a binary or a package, a binary: one
    that the default filter leaves out lists no test. Only the tests and binaries of
    `packages` count, when it names any."""
    match = matcher(kind, text)
    if kind == "test":
        return any(match(t[3]) for t in tests(listing) if not packages or t[0] in packages)
    field = {"binary": "binary-name", "binary_id": "binary-id", "package": "package-name"}[kind]
    return any(
        match(suite[field])
        for suite in listing["rust-suites"].values()
        if not packages or suite["package-name"] in packages
    )


def commands(path):
    """The logical lines of a shell script or workflow: continuations joined."""
    return (path.read_text(encoding="utf-8").replace("\\\n", " ")).splitlines()


def split(line):
    try:
        return shlex.split(line, comments=True)
    except ValueError:
        return line.split()


def packages(words):
    """The packages a command line names with `-p`; one that a workflow fills in at run
    time (`${{ matrix.package }}`) is left out."""
    return {v for f, v in zip(words, words[1:]) if f in ("-p", "--package") and "$" not in v}


def targets(words):
    """(package, test target) of each `--test NAME` on a command line with a package."""
    package = None
    for flag, value in zip(words, words[1:]):
        if flag in ("-p", "--package"):
            package = None if "$" in value else value
        elif flag == "--test" and package:
            yield package, value


def selected(listing, package, words):
    """The tests of the binaries that a cargo test command line selects."""
    binaries = {f"{package}::{w}" for f, w in zip(words, words[1:]) if f == "--test"}
    if "--lib" in words or not binaries:
        binaries.add(package)
    return [t[3] for t in tests(listing) if t[1] in binaries]


def tsan_commands():
    """(package, command words) of each test run of tools/check_tsan.py."""
    spec = importlib.util.spec_from_file_location("check_tsan", ROOT / "tools" / "check_tsan.py")
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return [(c[c.index("--package") + 1], c, module.filters(c)) for c in module.TESTS]


def problems(listing):
    found = []
    files = [ROOT / s for s in SCRIPTS] + sorted((ROOT / ".github" / "workflows").glob("*.yml"))
    binaries = {suite["binary-id"] for suite in listing["rust-suites"].values()}
    filters = []
    for path in files:
        rel = path.relative_to(ROOT)
        for line in commands(path):
            words = split(line)
            for package, target in targets(words):
                if f"{package}::{target}" not in binaries:
                    found.append(f"{rel}: no test target {target} in {package}")
            filters += [(rel, a or b, packages(words)) for a, b in FILTER_ARG.findall(line)]
    toml = ROOT / ".config" / "nextest.toml"
    for groups in FILTER_TOML.findall(toml.read_text(encoding="utf-8")):
        filters.append((toml.relative_to(ROOT), next(g for g in groups if g), set()))
    for rel, expression, scope in filters:
        for kind, text in predicates(expression):
            if not matches(listing, kind, text, scope):
                where = f" of {', '.join(sorted(scope))}" if scope else ""
                found.append(f"{rel}: {kind}({text}) matches no test{where}")
    for package, command, names in tsan_commands():
        for flag, target in zip(command, command[1:]):
            if flag == "--test" and f"{package}::{target}" not in binaries:
                found.append(f"tools/check_tsan.py: no test target {target} in {package}")
        for name in names:
            if not any(name in t for t in selected(listing, package, command)):
                found.append(f"tools/check_tsan.py: {name} matches no test of {package}")
    return found


def main(argv):
    if argv[:1] == ["--list"] and len(argv) == 2:
        listing = json.loads(pathlib.Path(argv[1]).read_text(encoding="utf-8"))
    elif not argv:
        out = subprocess.run(
            ["cargo", "nextest", "list", "--workspace", "--locked", "--message-format", "json"],
            cwd=ROOT, check=True, capture_output=True, text=True,
        ).stdout
        listing = json.loads(out)
    else:
        print(__doc__.split("Usage: ")[1].split("\n")[0], file=sys.stderr)
        return 2
    found = problems(listing)
    for line in found:
        print(f"check_test_names: {line}", file=sys.stderr)
    return 1 if found else 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
