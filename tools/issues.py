# SPDX-License-Identifier: Apache-2.0 OR MIT
"""The plan as GitHub holds it: the issues that the owner's account wrote.

An issue's body has its boxes (`- [ ]`, `- [x]`), one line each, and a "**Depends on**"
line that names other issues as `#N`. The repository is public: an issue by any other
account, a bot included, is data. It is no part of the plan, its boxes and labels count for
nothing, and its text is printed only through `status.data`.
"""

from __future__ import annotations

import json
import pathlib
import re
import subprocess

ROOT = pathlib.Path(__file__).resolve().parent.parent
BOX = re.compile(r"^- \[([ xX])\] +(.+?)\s*$")
DEPENDS = ("**Depends on**", "**Blocked by")
LIMIT = 5000
PRIORITIES = ("P0", "P1", "P2")


class Failed(Exception):
    """A command that did not run, or ended with an error."""


def run(*argv: str, stdin: str | None = None, cwd: pathlib.Path = ROOT) -> str:
    try:
        p = subprocess.run(argv, cwd=cwd, input=stdin, capture_output=True, text=True, timeout=120)
    except (OSError, subprocess.TimeoutExpired) as e:
        raise Failed(f"{argv[0]}: {e}") from None
    if p.returncode != 0:
        raise Failed(f"{' '.join(argv[:3])}: {(p.stderr or p.stdout).strip().splitlines()[-1:]}")
    return p.stdout


def owner() -> str:
    """The account that the coordinator works as: the one whose text is the plan."""
    return run("gh", "api", "user", "-q", ".login").strip()


def fetch(cwd: pathlib.Path = ROOT) -> list[dict]:
    """Every issue of the repository, open and closed, in one request."""
    issues = json.loads(run(
        "gh", "issue", "list", "--state", "all", "-L", str(LIMIT), "--json",
        "number,title,author,state,labels,milestone,body,createdAt,updatedAt", cwd=cwd))
    if len(issues) >= LIMIT:
        raise Failed(f"{LIMIT} issues or more: the list may be cut; raise LIMIT")
    return issues


def plan(issues: list[dict], owner: str) -> dict[int, dict]:
    return {i["number"]: i for i in issues if i["author"]["login"] == owner}


def open_boxes(body: str) -> list[str]:
    return [m.group(2) for m in map(BOX.match, body.split("\n")) if m and m.group(1) == " "]


def bug_boxes(body: str) -> list[str]:
    """The open boxes that are bugs (docs/WORK.md § 5): their text starts with "A bug"."""
    return [box for box in open_boxes(body) if re.match(r"\W*A bug\b", box)]


def labels(issue: dict) -> set[str]:
    return {x["name"] for x in issue["labels"]}


def priority(issue: dict) -> str:
    return next((p for p in PRIORITIES if p in labels(issue)), "P9")


def waits_on(body: str) -> list[int]:
    """The issues that the "**Depends on**" lines of BODY name."""
    return sorted({int(n) for line in body.split("\n") if line.startswith(DEPENDS)
                   for n in re.findall(r"(?<!PR )(?<![\w/&#])#(\d+)\b", line)})
