#!/usr/bin/env python3
"""Check the architecture decision records under docs/adr/ (standard library only).

Checks, on the form that docs/adr/README.md describes:
  1. Each record is named NNNN-<slug>.md, one for each number, and its title has the number. No
     number up to the last is missing but those of LEFT, whose content is in another record.
  2. Its header has one status, `accepted` or `proposed`, and `Open` lines that name an issue,
     and nothing else. A proposed record has at least one. It has the five sections in their
     order; it can have others.
  3. The index of docs/adr/README.md has one row for each record, with its status and the
     issues of its `Open` lines, and no other row.
  4. A path pinned to a commit (`COMMIT:PATH`, a glob too) exists there. A clone without the
     commit skips this.
  5. With --github only: each issue of an `Open` line is open.

Checks 1 to 4 read the tree alone, so they run in every gate, in docs.yml and in the pre-commit
hook. The issues change with no change of the tree, so check 5 runs after a merge.

Usage: python3 docs/tools/check_adrs.py [--root REPO] [--github]
Exit status 0 when every check passes, 1 otherwise.
"""

import argparse
import fnmatch
import pathlib
import re
import subprocess
import sys

sys.path.insert(0, str(pathlib.Path(__file__).resolve().parents[2] / "tools"))
import issues  # noqa: E402

STATUSES = ("accepted", "proposed")
LEFT = {"0000", "0025", "0029", "0042"}
SECTIONS = ["Context", "Decision", "Why", "Consequences", "What would change it"]
NAME = re.compile(r"(\d{4})-[a-z0-9]+(?:-[a-z0-9]+)*\.md")
FIELD = re.compile(r"^- \*\*(.+?):\*\* (.*)$", re.M)
ISSUE = re.compile(r"(?<![\w/&#])#(\d+)\b")
ROW = re.compile(r"^\| \[(\d{4})\]\(([^)]+)\) \| .+ \| (\w+) \| ([^|]*)\|$", re.M)
PINNED = re.compile(r"(?<![\w/.:-])([0-9a-f]{7,40}):([A-Za-z0-9_.*/-]+)")


def record_errors(number, text):
    """What is wrong in the form of one record, its status and its open issues."""
    errors = []
    if not text.startswith(f"# ADR {number}: "):
        errors.append(f"the title does not start with '# ADR {number}: '")
    header = text.partition("\n## ")[0]
    fields = FIELD.findall(header)
    status = [value for name, value in fields if name == "Status"]
    if len(status) != 1 or status[0] not in STATUSES:
        errors.append(f"expected one status, {' or '.join(STATUSES)}, found {status}")
    opened = [value for name, value in fields if name == "Open"]
    errors += [f"an 'Open' line does not start with an issue: {value}"
               for value in opened if not ISSUE.match(value)]
    if status == ["proposed"] and not opened:
        errors.append("it is proposed, and no 'Open' line says what would settle it")
    errors += [f"the header has a line '{name}'" for name, _ in fields
               if name not in ("Status", "Open")]
    found = [name for name in re.findall(r"^## (.+?)\s*$", text, re.M) if name in SECTIONS]
    if found != SECTIONS:
        errors.append(f"of the sections {SECTIONS} it has {found}")
    return errors, status[0] if status else None, {int(n) for v in opened for n in ISSUE.findall(v)}


def pinned_errors(root, text):
    """The paths pinned to a commit that this clone has, and that are not in it."""
    def git(*args):
        return subprocess.run(["git", "-C", str(root), *args], capture_output=True, text=True)
    errors = []
    for commit, path in sorted(set(PINNED.findall(text))):
        path = path.rstrip("./")
        if git("cat-file", "-e", f"{commit}^{{commit}}").returncode:
            continue
        if "*" in path:
            names = git("ls-tree", "-r", "--name-only", commit).stdout.splitlines()
            missing = not any(fnmatch.fnmatchcase(name, path) for name in names)
        else:
            missing = git("cat-file", "-e", f"{commit}:{path}").returncode != 0
        if missing:
            errors.append(f"{path} does not exist at commit {commit}")
    return errors


def check(root, states=None):
    """Errors and a summary. `states` is the state of each issue; None skips check 5."""
    errors, records = [], {}
    folder = root / "docs" / "adr"
    readme = (folder / "README.md").read_text(encoding="utf-8")
    for path in sorted(folder.glob("*.md")):
        if path.name == "README.md":
            continue
        name = NAME.fullmatch(path.name)
        if not name:
            errors.append(f"{path.name}: the name is not NNNN-<slug>.md")
            continue
        number, text = name.group(1), path.read_text(encoding="utf-8")
        if number in records:
            errors.append(f"ADR {number}: two files, {records[number][0]} and {path.name}")
        found, status, opened = record_errors(number, text)
        records[number] = (path.name, status, opened)
        found += pinned_errors(root, text)
        if states is not None:
            found += [f"#{n} is not an open issue" for n in sorted(opened)
                      if states.get(n) != "OPEN"]
        errors += [f"{path.name}: {error}" for error in found]

    last = max((int(number) for number in records), default=-1)
    required = {f"{n:04}" for n in range(last + 1)} - LEFT
    errors += [f"ADR {n}: no file, and LEFT does not name it" for n in sorted(required - records.keys())]
    errors += [f"ADR {n}: LEFT names it, and it has a file" for n in sorted(records.keys() & LEFT)]

    rows = ROW.findall(readme)
    numbers = [row[0] for row in rows]
    errors += [f"README.md: ADR {n} is not in the index" for n in sorted(records.keys() - set(numbers))]
    errors += [f"README.md: two rows for ADR {n}" for n in sorted(set(numbers)) if numbers.count(n) > 1]
    for number, *row in rows:
        listed = (row[0], row[1], {int(n) for n in ISSUE.findall(row[2])})
        if number not in records:
            errors.append(f"README.md: the index has ADR {number}, which has no file")
        elif listed != records[number]:
            name, status, opened = records[number]
            errors.append(f"README.md: the row of ADR {number} must say {name}, {status}, "
                          + (", ".join(f"#{n}" for n in sorted(opened)) or "no issue"))
    summary = (f"{len(records)} records, {sum(len(r[2]) for r in records.values())} open issues, "
               + ("the tree only" if states is None else f"{len(states)} issues on GitHub"))
    return errors, summary


def main():
    ap = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    ap.add_argument("--root", type=pathlib.Path,
                    default=pathlib.Path(__file__).resolve().parents[2],
                    help="repository root (default: two levels above this script)")
    ap.add_argument("--github", action="store_true",
                    help="also check 5, which reads the issues on GitHub")
    args = ap.parse_args()
    root = args.root.resolve()
    states = {i["number"]: i["state"] for i in issues.fetch(root)} if args.github else None
    errors, summary = check(root, states)
    for error in errors:
        print(f"FAIL {error}")
    if errors:
        print(f"{len(errors)} problem(s); checked {summary}")
        return 1
    print(f"OK: {summary}")
    return 0


if __name__ == "__main__":
    try:
        sys.exit(main())
    except issues.Failed as e:
        sys.exit(f"FAIL {e}")
