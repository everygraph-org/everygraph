#!/usr/bin/env python3
# SPDX-License-Identifier: Apache-2.0 OR MIT
"""The record of a pull request in the issues that it names, on GitHub.

usage: python3 tools/record.py N...            write the record of the merged pull requests N...
       python3 tools/record.py --check N       write nothing; status 1 when N closes an issue
                                               and leaves one of its boxes open
       python3 tools/record.py --keywords      the closing keywords of the body on stdin that
                                               count, one per line

tools/merge.sh runs --check before the gate and the record after the merge. The record can
run again, by hand too: what is there already is not written twice. For pull request N:
- each line `- [x] <box> — <evidence>` of its body ticks that box in an issue that the body
  closes or is part of (`Closes #M`, `Part of #M` at the start of a line), and adds
  ` — done: PR #N: <evidence>`. A line may cut the end of a long box, after SAME characters
  or more;
- each line `BOX #M: <text>` of its body and of the owner's `Review:` comments adds that
  open box to issue #M, before its "**Depends on**" line;
- each issue that it closes, and that has no open box, is closed.
What finds no place is printed. Only the owner's account is read and written: a pull
request by any other is refused, a comment by any other is skipped, and an issue by any
other is only closed.
"""

from __future__ import annotations

import json
import os
import re
import sys

import issues
from issues import BOX, DEPENDS, Failed, open_boxes, run

KEYWORD = re.compile(r"^\s*(?:[-*]\s+)?(?:\*\*)?((close[sd]?|fix(?:e[sd])?|resolve[sd]?|part of) #(\d+))\b",
                     re.I | re.M)
TICKED = re.compile(r"^\s*- \[[xX]\] (.+)$", re.M)
NEW_BOX = re.compile(r"^\s*BOX #(\d+): (.+?)\s*$", re.M)
SAME = 60
# What this file adds to a box: where it came from, then how it was met.
ADDED = r" \((?:the review of )?PR #\d+\)"
MARKS = re.compile(rf"(?:{ADDED})?(?: — done: PR #\d+.*)?$")
BETWEEN = " —–…-:;,."
CUT = re.compile(r"\s*(?:$|[—–…:;,.(]|- )")


def words(text: str) -> str:
    return " ".join(text.split())


def keywords(body: str) -> list[tuple[str, bool, int]]:
    """The keywords that start a line of BODY, each once: (its text, whether it closes, the
    issue). A keyword inside a line is a quotation."""
    found = {}
    for text, verb, n in KEYWORD.findall(body):
        found.setdefault(text.lower(), (text, not verb.lower().startswith("part"), int(n)))
    return list(found.values())


def fit(line: str, box: str) -> int:
    """How many characters of LINE are the start of BOX, when LINE ticks it: the whole box, or
    its first SAME characters or more, then the end of the line or its evidence. Else 0."""
    common = os.path.commonprefix([line, box])
    if common != box:
        common = common.rstrip(BETWEEN + "(")
        if len(common) < SAME:
            return 0
    return len(common) if CUT.match(line[len(common):]) else 0


def tick(body: str, line: str, pr: int, used: set[int]) -> str | None:
    """BODY with the box of LINE ticked by PR, the same when it was ticked before; None when
    LINE fits no box, or two equally. USED holds the rows that other lines have, and gets
    this one."""
    line, lines, fits = words(line), body.splitlines(), []
    for k, m in enumerate(map(BOX.match, lines)):
        box = MARKS.sub("", words(m.group(2)), count=1) if m and k not in used else ""
        n = fit(line, box) if box else 0
        if n:
            fits.append((n, k, n == len(box)))
    fits.sort(reverse=True)
    if not fits or (len(fits) > 1 and fits[0][0] == fits[1][0]):
        return None
    n, k, whole = fits[0]
    used.add(k)
    m = BOX.match(lines[k])
    if m.group(1) == " ":
        rest = re.sub(f"^{ADDED}", "", line[n:])
        evidence = (rest if whole else rest.partition("—")[2]).strip(BETWEEN)
        lines[k] = f"- [x] {m.group(2)} — done: PR #{pr}" + (f": {evidence}" if evidence else "")
    return "\n".join(lines)


def add_box(body: str, box: str) -> str:
    """BODY with the open box BOX before its "**Depends on**" line, or at its end; the same
    when it has that box, open or ticked."""
    lines = body.splitlines()
    if any(m and words(m.group(2)).startswith(words(box)) for m in map(BOX.match, lines)):
        return body
    at = next((k for k, x in enumerate(lines) if x.startswith(DEPENDS)), len(lines))
    while at > 0 and not lines[at - 1].strip():
        at -= 1
    lines.insert(at, f"- [ ] {box}")
    return "\n".join(lines)


def record(pr: int, body: str, reviews: list[str], plan: dict[int, dict]) -> tuple[list[str], list[str]]:
    """Applies the record of pull request PR to the bodies of PLAN, the owner's issues.
    Returns what it could not place, and each issue that it closes with a box still open."""
    said = []
    named = [(closes, n) for _, closes, n in keywords(body)]
    used = {n: set() for n in plan}
    for line in TICKED.findall(body):
        for n in (n for _, n in named if n in plan):
            ticked = tick(plan[n]["body"], line, pr, used[n])
            if ticked is not None:
                plan[n]["body"] = ticked
                break
        else:
            said.append(f"no box matches: {words(line)[:100]}")
    for source, text in [(f"PR #{pr}", body)] + [(f"the review of PR #{pr}", r) for r in reviews]:
        for n, box in ((int(n), box) for n, box in NEW_BOX.findall(text)):
            if n not in plan:
                said.append(f"BOX names #{n}, no issue of the plan: {box[:80]}")
                continue
            added = add_box(plan[n]["body"], f"{words(box)} ({source})")
            if added != plan[n]["body"] and plan[n]["state"] == "CLOSED":
                said.append(f"BOX names #{n}, which is closed: {box[:80]}")
                continue
            plan[n]["body"] = added
    unmet = []
    for n in (n for closes, n in named if closes and n in plan):
        unmet += [f"#{n}: {box[:100]}" for box in open_boxes(plan[n]["body"])]
    return said, unmet


def reviews(comments: list[dict], owner: str) -> list[str]:
    """The owner's `Review:` comments: no other account's text is a record."""
    return [c["body"] for c in comments if c["author"]["login"] == owner and c["body"].startswith("Review:")]


def handle(pr: int, owner: str, check: bool) -> bool:
    """The record of one pull request, or its check. Whether it is as it must be."""
    say = lambda text: print(f"PR #{pr}: {text}")  # noqa: E731
    view = json.loads(run("gh", "pr", "view", str(pr), "--json", "author,body,comments,state"))
    if view["author"]["login"] != owner:
        say(f"refused: by {view['author']['login']}, not {owner}")
        return False
    if not check and view["state"] != "MERGED":
        say(f"refused: {view['state']}, not merged")
        return False
    texts = reviews(view["comments"], owner)
    named = [(closes, n) for _, closes, n in keywords(view["body"])]
    numbers = {n for _, n in named} | {int(n) for t in [view["body"], *texts] for n, _ in NEW_BOX.findall(t)}
    seen = {}
    for n in sorted(numbers):
        seen[n] = json.loads(run("gh", "issue", "view", str(n), "--json", "number,author,state,body,url"))
        seen[n]["body"] = seen[n]["body"].replace("\r\n", "\n").rstrip("\n")
    seen = {n: i for n, i in seen.items() if "/issues/" in i["url"]}  # not a pull request
    plan = issues.plan(list(seen.values()), owner)
    before = {n: i["body"] for n, i in plan.items()}
    said, unmet = record(pr, view["body"], texts, plan)
    said += [f"names #{n}, which is no issue" for _, n in named if n not in seen]
    for line in said:
        say(line)
    for box in unmet:
        say(f"closes an issue with an open box: {box}")
    if check:
        return not unmet
    for n, issue in plan.items():
        if issue["body"] != before[n]:
            run("gh", "issue", "edit", str(n), "--body-file", "-", stdin=issue["body"])
            say(f"#{n} written")
    for closes, n in named:
        if closes and n in seen and seen[n]["state"] == "OPEN" and not (n in plan and open_boxes(plan[n]["body"])):
            run("gh", "issue", "close", str(n))
            say(f"#{n} closed")
    return True


def main(argv: list[str]) -> int:
    if argv == ["--keywords"]:
        print("\n".join(text for text, _, _ in keywords(sys.stdin.read())))
        return 0
    check = argv[:1] == ["--check"]
    numbers = argv[1:] if check else argv
    if not numbers or not all(x.isdigit() for x in numbers):
        print(__doc__.split("\n\n")[1], file=sys.stderr)
        return 2
    try:
        owner = issues.owner()
        return 0 if all([handle(int(n), owner, check) for n in numbers]) else 1
    except Failed as e:
        print(f"record: GitHub failed: {e}; run it again: tools/record.py {' '.join(argv)}")
        return 1


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
