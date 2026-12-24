#!/usr/bin/env python3
"""Check the architecture decision records under docs/adr/ (standard library only).

Checks:
  1. ADR 0000 and one ADR per decision D1..D25 exist, named NNNN-<slug>.md, one per number.
     ADRs numbered above 25 record decisions that are not a D-row (for example the wording
     of a product promise in DESIGN.md section 2): their header names what they decide in
     DESIGN.md, as a decision D1..D25, a promise 1..3, or a section.
  2. Each ADR has a status from the vocabulary of docs/adr/README.md and the required
     sections; an ADR whose status is not `accepted` has a "Closed by" section citing #N.
  3. Each decision row D1..D25 of the table in docs/DESIGN.md links to its ADR.
  4. The index in docs/adr/README.md links every ADR, with the status the ADR states.
  5. With --github only: every #N cited in docs/adr/ is an issue.
  6. Every lab/... path cited in docs/adr/ exists in the repository. A path pinned to a
     commit (`REV:lab/...`, git's revision syntax, for deleted lab code and results) is
     checked at that commit when the clone has it; a glob matches a file at that commit.
  7. With --github only: no closed issue is cited in an ADR's "Closed by" section, in the
     "Closed by" column of the index, or in the status cell of a DESIGN.md decision row:
     those name the work still to do.
  8. No DESIGN.md status cell calls an accepted ADR proposed: the row of ADR N (N <= 25),
     or a cell that links to or names the ADR, says "proposed" only while it is proposed.

The other checks read the tree alone, so they fail only on a change of the tree: they run
in every gate, in docs.yml and in the pre-commit hook. The issues change with no change of
the tree, so checks 5 and 7 run only with --github, after a merge (tools/merge.sh).

Usage: python3 docs/tools/check_adrs.py [--root REPO] [--github]
Exit status 0 when every check passes, 1 otherwise.
"""

import argparse
import fnmatch
import glob
import pathlib
import re
import subprocess
import sys

sys.path.insert(0, str(pathlib.Path(__file__).resolve().parents[2] / "tools"))
import issues  # noqa: E402

N_DECISIONS = 25
STATUSES = ("accepted", "accepted, partly validated", "open — needs experiment", "proposed")
SUPERSEDED = re.compile(r"^superseded by ADR \d{4}$")
SECTIONS = ("Context", "Decision", "Evidence", "Consequences", "What would change our mind")
NAME = re.compile(r"^(\d{4})-[a-z0-9]+(?:-[a-z0-9]+)*\.md$")
STATUS_LINE = re.compile(r"^- \*\*Status:\*\* (.+?)\s*$", re.M)
ISSUE_REF = re.compile(r"(?<![\w/&#])#(\d+)\b")
DECISION_LINE = re.compile(r"^- \*\*Decision:\*\* (?:D(\d+)\b|promise [1-3]\b|§ ?\d).*$", re.M)
LAB_PATH = re.compile(r"(?<![\w/.:-])lab/[A-Za-z0-9_.*/-]+")
PINNED_LAB_PATH = re.compile(r"(?<![\w/.:-])([0-9a-f]{7,40}):(lab/[A-Za-z0-9_.*/-]+)")


def sections(text):
    return {m.group(1).strip() for m in re.finditer(r"^## (.+)$", text, re.M)}


def section_body(text, title):
    m = re.search(r"^## " + re.escape(title) + r"\s*$(.*?)(?=^## |\Z)", text, re.M | re.S)
    return m.group(1) if m else ""


def check(root, states=None):
    """Errors and a summary. `states` is the state of each issue, for checks 5 and 7; None
    skips them."""
    errors = []
    adr_dir = root / "docs" / "adr"
    files = {}
    for p in sorted(adr_dir.glob("*.md")):
        if p.name == "README.md":
            continue
        m = NAME.match(p.name)
        if not m:
            errors.append(f"{p.name}: name is not NNNN-<slug>.md")
            continue
        num = int(m.group(1))
        if num in files:
            errors.append(f"ADR {num:04d}: two files ({files[num].name}, {p.name})")
        files[num] = p

    expected = set(range(0, N_DECISIONS + 1))
    for num in sorted(expected - files.keys()):
        errors.append(f"ADR {num:04d}: missing")
    # ADRs above the D-rows are not tied to a decision row; they must say what they decide.
    extra = sorted(files.keys() - expected)

    statuses = {}
    issue_refs, lab_paths, pending_refs, pinned = [], [], [], []
    for num, p in sorted(files.items()):
        text = p.read_text(encoding="utf-8")
        found = STATUS_LINE.findall(text)
        if len(found) != 1:
            errors.append(f"{p.name}: expected one '- **Status:**' line, found {len(found)}")
            status = None
        else:
            status = found[0]
            if status not in STATUSES and not SUPERSEDED.match(status):
                errors.append(f"{p.name}: status '{status}' is not in the vocabulary")
        statuses[num] = status
        present = sections(text)
        for s in SECTIONS:
            if s not in present:
                errors.append(f"{p.name}: missing section '## {s}'")
        if 1 <= num <= N_DECISIONS and not re.search(rf"^- \*\*Decision:\*\* D{num}\b", text, re.M):
            errors.append(f"{p.name}: header does not name decision D{num}")
        if num in extra:
            m = DECISION_LINE.search(text)
            if not m or "DESIGN.md" not in m.group(0):
                errors.append(f"{p.name}: not a decision D1..D{N_DECISIONS}, so the header must "
                              f"name what it decides in DESIGN.md (a D-row, promise 1..3 or a "
                              f"section)")
            elif m.group(1) and not 1 <= int(m.group(1)) <= N_DECISIONS:
                errors.append(f"{p.name}: header names D{m.group(1)}, which DESIGN.md does not have")
        if status and status != "accepted" and not SUPERSEDED.match(status):
            if not ISSUE_REF.search(section_body(text, "Closed by")):
                errors.append(f"{p.name}: status '{status}' but no '## Closed by' citing #N")
        issue_refs += [(p.name, int(n)) for n in ISSUE_REF.findall(text)]
        pending_refs += [(f"{p.name} (Closed by)", int(n))
                         for n in ISSUE_REF.findall(section_body(text, "Closed by"))]
        lab_paths += [(p.name, x) for x in LAB_PATH.findall(text)]
        pinned += [(p.name, rev, x) for rev, x in PINNED_LAB_PATH.findall(text)]

    # 3. DESIGN.md decision table
    design = (root / "docs" / "DESIGN.md").read_text(encoding="utf-8")
    for k in range(1, N_DECISIONS + 1):
        row = re.search(rf"^\| \[D{k}\]\(adr/([^)]+)\) \|", design, re.M)
        if not row:
            errors.append(f"DESIGN.md: row D{k} does not link to an ADR")
            continue
        target = row.group(1)
        if k in files and target != files[k].name:
            errors.append(f"DESIGN.md: D{k} links to {target}, expected {files[k].name}")
        elif not (adr_dir / target).exists():
            errors.append(f"DESIGN.md: D{k} links to missing file {target}")

    # 4. README index
    readme = (adr_dir / "README.md").read_text(encoding="utf-8")
    index = {}
    for m in re.finditer(r"^\| \[(\d{4})\]\(([^)]+)\) \| [^|]+ \| ([^|]+?) \| ([^|]+) \|$", readme, re.M):
        index[int(m.group(1))] = (m.group(2), m.group(3).strip())
        pending_refs += [(f"README.md (Closed by of {m.group(1)})", int(n))
                         for n in ISSUE_REF.findall(m.group(4))]
    for num, p in sorted(files.items()):
        if num not in index:
            errors.append(f"README.md: ADR {num:04d} is not in the index")
            continue
        link, st = index[num]
        if link != p.name:
            errors.append(f"README.md: ADR {num:04d} links to {link}, expected {p.name}")
        if statuses.get(num) and st != statuses[num]:
            errors.append(f"README.md: ADR {num:04d} listed as '{st}', the ADR says '{statuses[num]}'")
    for num, (link, _) in sorted(index.items()):
        if not (adr_dir / link).exists():
            errors.append(f"README.md: index entry {num:04d} links to missing file {link}")
    issue_refs += [("README.md", int(n)) for n in ISSUE_REF.findall(readme)]
    lab_paths += [("README.md", x) for x in LAB_PATH.findall(readme)]
    pinned += [("README.md", rev, x) for rev, x in PINNED_LAB_PATH.findall(readme)]

    # 8. accepted ADRs still called proposed; 5. and 7. the issues cited
    for m in re.finditer(r"^\| \[D(\d+)\]\(adr/[^)]+\) \|.*\| ([^|]*) \|$", design, re.M):
        k, cell = int(m.group(1)), m.group(2)
        pending_refs += [(f"DESIGN.md (status of D{k})", int(n)) for n in ISSUE_REF.findall(cell)]
        if "proposed" in cell:
            for num, status in statuses.items():
                if not status or not status.startswith("accepted"):
                    continue
                if num == k or f"adr/{num:04d}-" in cell or f"ADR {num:04d}" in cell:
                    errors.append(f"DESIGN.md: the status of D{k} says 'proposed', "
                                  f"but ADR {num:04d} is '{status}'")
    if states is not None:
        errors += [f"{name}: #{n} is no issue" for name, n in issue_refs if n not in states]
        errors += [f"{name}: #{n} is closed; name the open issue that holds the rest"
                   for name, n in pending_refs if states.get(n) == "CLOSED"]

    # 6. lab paths
    for name, raw in lab_paths:
        path = raw.rstrip(".,;:")
        hits = glob.glob(str(root / path)) if "*" in path else [p for p in [root / path] if p.exists()]
        if not hits:
            errors.append(f"{name}: cited path {path} does not exist")
    def git(*args):
        return subprocess.run(["git", "-C", str(root), *args], capture_output=True, text=True)
    for name, rev, raw in pinned:
        path = raw.rstrip(".,;:/")
        if git("cat-file", "-e", f"{rev}^{{commit}}").returncode:
            continue  # a shallow clone without the commit
        if "*" in path:
            names = git("ls-tree", "-r", "--name-only", rev, "--",
                        path.split("*")[0].rsplit("/", 1)[0]).stdout.split()
            found = any(fnmatch.fnmatchcase(n, path) for n in names)
        else:
            found = not git("cat-file", "-e", f"{rev}:{path}").returncode
        if not found:
            errors.append(f"{name}: cited path {path} does not exist at commit {rev}")

    linked = len(re.findall(r"^\| \[D\d+\]\(adr/", design, re.M))
    summary = (f"{len(files)} ADRs, {linked} decision rows linked from DESIGN.md, "
               f"{len(index)} index entries, {len(issue_refs)} issue references, "
               f"{len(lab_paths)} lab paths, {len(pinned)} pinned lab paths, "
               + ("the tree only" if states is None else f"{len(states)} issues on GitHub"))
    return errors, summary


def main():
    ap = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    ap.add_argument("--root", type=pathlib.Path,
                    default=pathlib.Path(__file__).resolve().parents[2],
                    help="repository root (default: two levels above this script)")
    ap.add_argument("--github", action="store_true",
                    help="also checks 5 and 7, which read the issues on GitHub")
    args = ap.parse_args()
    root = args.root.resolve()
    states = {i["number"]: i["state"] for i in issues.fetch(root)} if args.github else None
    errors, summary = check(root, states)
    for e in errors:
        print(f"FAIL {e}")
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
