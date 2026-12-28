#!/usr/bin/env python3
# SPDX-License-Identifier: Apache-2.0 OR MIT
"""The record of a pull request in the issues that it names, on GitHub.

usage: python3 tools/record.py N...            write the record of the merged pull requests N...
       python3 tools/record.py --check N       write nothing; status 1 when N closes an issue
                                               and leaves one of its boxes open, or when one
                                               of its BOX lines names no issue of the plan
       python3 tools/record.py --keywords      the closing keywords of the body on stdin that
                                               count, one per line

tools/merge.sh runs --check before the gate and the record after the merge. The record can
run again, by hand too: what is there already is not written twice. For pull request N:
- each line `- [x] <box> — <evidence>` of its body ticks that box and adds
  ` — done: PR #N: <evidence>`, in an issue that the body closes or is part of (`Closes #M`,
  `Part of #M` at the start of a line, and what GitHub says that N closes). A line may cut
  the end of a long box, after SAME characters or more. The longest fit over all these
  issues wins, and a line that fits two boxes equally ticks none;
- each line `BOX #M: <text>` of its body and of the owner's `Review:` comments, also as an
  item of a list, adds that open box to issue #M, before its "**Depends on**" line, and opens a
  closed #M again. A line in another form (in bold, with a box of its own) is refused;
- each issue that it closes is closed when it has no open box, else it is open: reopened
  when GitHub closed it.
What finds no place is printed. An issue is read again just before its write, which is
refused when the text changed in between, is empty or would lose a line. Only the owner's
account is read and written: a pull request by any other is refused, a comment by any other
is skipped, and an issue by any other is only closed.

Status 0; 1 when a record is not complete (a refusal, a failure of GitHub, a BOX line with
no place); else REOPENED when an issue is open that a pull request closed, or was closed
before its BOX line.
"""

from __future__ import annotations

import datetime as dt
import json
import os
import re
import sys
import time

import issues
from issues import BOX, DEPENDS, Failed, open_boxes, run

KEYWORD = re.compile(r"^\s*(?:[-*]\s+)?(?:\*\*)?((close[sd]?|fix(?:e[sd])?|resolve[sd]?|part of) #(\d+))\b",
                     re.I | re.M)
TICKED = re.compile(r"^\s*- \[[xX]\] (.+)$", re.M)
NEW_BOX = re.compile(r"^\s*(?:[-*]\s+)?BOX #(\d+): (.+?)\s*$", re.M)
LIKE_A_BOX = re.compile(r"^\W*BOX #\d.*$", re.M)
SAME = 60
REOPENED = 3
# GitHub closes the issues of a merged pull request a moment after the merge.
SETTLED = dt.timedelta(seconds=60)
# What this file adds to a box: where it came from, then how it was met.
ADDED = r" \((?:the review of )?PR #\d+\)"
MARKS = re.compile(rf"(?:{ADDED})?(?: — done: PR #\d+.*)?$")
# What may follow a box, or its start, in the line that ticks it: the evidence, or nothing.
REST = re.compile(rf"\.?(?:{ADDED})?\.?\s*(?P<cut>…|\.\.\.)?\s*(?:—\s*(?P<evidence>.*))?")


def words(text: str) -> str:
    return " ".join(text.split())


def keywords(body: str) -> list[tuple[str, bool, int]]:
    """The keywords that start a line of BODY, each once: (its text, whether it closes, the
    issue). A keyword inside a line is a quotation."""
    found = {}
    for text, verb, n in KEYWORD.findall(body):
        found.setdefault(text.lower(), (text, not verb.lower().startswith("part"), int(n)))
    return list(found.values())


def github_closes(view: dict) -> set[int]:
    """The issues of this repository that GitHub closes with the pull request: also those of
    a keyword that `keywords` does not take (`Closes: #N`, a full URL)."""
    here = view["url"].partition("/pull/")[0] + "/issues/"
    return {i["number"] for i in view["closingIssuesReferences"] if i["url"].startswith(here)}


def fit(line: str, box: str) -> tuple[int, bool, str] | None:
    """How LINE ticks BOX: how many characters it has of it, whether that is the whole box,
    and its evidence. None when it does not: more than the evidence follows."""
    box = box.rstrip(" .")
    whole = bool(box) and line.startswith(box)
    same = len(box) if whole else len(os.path.commonprefix([line, box]).rstrip(" —–…-:;,.("))
    rest = REST.fullmatch(line[same:])
    if not rest or not whole and (same < SAME or not rest["cut"] and re.match(r"\w\w", box[same - 1:])):
        return None  # no evidence mark, too short, or cut inside a word that no "…" ends
    return same, whole, rest["evidence"] or ""


def ticked(row: str) -> str:
    return row.rstrip().replace("- [ ]", "- [x]", 1) + " — done: PR #"


def tick(line: str, pr: int, bodies: dict[int, str]) -> str:
    """Ticks in BODIES the box that LINE fits best, or finds it ticked. Returns why it did
    not."""
    line, fits = words(line), []
    for n, body in bodies.items():
        for k, m in enumerate(map(BOX.match, body.split("\n"))):
            found = fit(line, MARKS.sub("", words(m.group(2)), count=1)) if m else None
            if found:
                fits.append((found[:2], n, k, found[2]))
    if not fits:
        return "no box matches"
    fits.sort(reverse=True)
    if len(fits) > 1 and fits[0][0] == fits[1][0]:
        return f"fits a box of #{fits[1][1]} and one of #{fits[0][1]} equally; tick it there by hand"
    _, n, k, evidence = fits[0]
    lines = bodies[n].split("\n")
    m = BOX.match(lines[k])
    if m.group(1) == " ":
        lines[k] = ticked(lines[k]) + str(pr) + (f": {evidence}" if evidence else "")
        bodies[n] = "\n".join(lines)
    return ""


def add_box(body: str, box: str) -> str:
    """BODY with the open box BOX before its "**Depends on**" line, or at its end; the same
    when it has that box, open or ticked."""
    lines = body.split("\n")
    if any(m and words(m.group(2)).startswith(box) for m in map(BOX.match, lines)):
        return body
    at = next((k for k, x in enumerate(lines) if x.startswith(DEPENDS)), len(lines))
    while at > 0 and not lines[at - 1].strip():
        at -= 1
    lines.insert(at, f"- [ ] {box}")
    return "\n".join(lines)


def keeps(old: str, new: str) -> bool:
    """Whether NEW has each line of OLD, in order, as it was or as a box now ticked."""
    rows = iter(new.split("\n"))
    return all(any(row == line or row.startswith(ticked(line)) for row in rows)
               for line in old.split("\n"))


def reviews(comments: list[dict], owner: str) -> list[str]:
    """The owner's `Review:` comments: no other account's text is a record."""
    return [c["body"] for c in comments if c["author"]["login"] == owner and c["body"].startswith("Review:")]


def read(n: int) -> dict:
    issue = json.loads(run("gh", "issue", "view", str(n), "--json", "number,author,state,body,url"))
    issue["body"] = issue["body"].replace("\r\n", "\n").rstrip("\n")
    return issue


def read_closed(n: int, merged_at: str) -> dict:
    """Issue N once GitHub closed it, or as it is SETTLED after the merge."""
    until = dt.datetime.fromisoformat(merged_at.replace("Z", "+00:00")) + SETTLED
    while (issue := read(n))["state"] == "OPEN" and dt.datetime.now(dt.timezone.utc) < until:
        time.sleep(3)
    return issue


def write(n: int, old: str, new: str) -> None:
    if not old.strip():
        raise Failed(f"the text of #{n} is empty")
    if not keeps(old, new):
        raise Failed(f"#{n} would lose a line")
    if read(n)["body"] != old:
        raise Failed(f"#{n} changed since it was read")
    run("gh", "issue", "edit", str(n), "--body-file", "-", stdin=new)


def handle(pr: int, owner: str, check: bool) -> int:
    """The record of one pull request, or its check. The exit status."""
    say = lambda text: print(f"PR #{pr}: {text}")  # noqa: E731
    view = json.loads(run("gh", "pr", "view", str(pr), "--json",
                          "author,body,comments,state,url,mergedAt,closingIssuesReferences"))
    if view["author"]["login"] != owner:
        say(f"refused: by {view['author']['login']}, not {owner}")
        return 1
    if not check and view["state"] != "MERGED":
        say(f"refused: {view['state']}, not merged")
        return 1
    by_github = github_closes(view)
    closes = {n for _, closing, n in keywords(view["body"]) if closing} | by_github
    named = sorted(closes | {n for _, _, n in keywords(view["body"])})
    texts = [(f"PR #{pr}", view["body"])]
    texts += [(f"the review of PR #{pr}", r) for r in reviews(view["comments"], owner)]
    boxes = [(int(n), f"{words(box)} ({source})") for source, text in texts for n, box in NEW_BOX.findall(text)]

    seen = {n: read_closed(n, view["mergedAt"]) if n in by_github and not check else read(n)
            for n in sorted({*named, *(n for n, _ in boxes)})}
    seen = {n: i for n, i in seen.items() if "/issues/" in i["url"]}  # not a pull request
    plan = issues.plan(list(seen.values()), owner)
    bodies = {n: i["body"] for n, i in plan.items()}
    for n in named:
        if n not in seen:
            say(f"names #{n}, which is no issue")

    ticks = {n: bodies[n] for n in named if n in plan}
    for line in TICKED.findall(view["body"]):
        why = tick(line, pr, ticks)
        if why:
            say(f"{why}: {words(line)[:100]}")
    bodies.update(ticks)
    status, keep_open = 0, set()
    for source, text in texts:
        for line in LIKE_A_BOX.findall(text):
            if not NEW_BOX.match(line):
                say(f"a BOX line of {source} is not in the form `BOX #N: text`: {words(line)[:80]}")
                status = 1
    for n, box in boxes:
        if n not in plan:
            say(f"BOX names #{n}, no issue of the plan: {box[:80]}")
            status = 1
            continue
        bodies[n] = add_box(bodies[n], box)
        if any(words(x).startswith(box) for x in open_boxes(bodies[n])):
            keep_open.add(n)
    for n in sorted(closes & set(plan)):
        for box in open_boxes(bodies[n]):
            say(f"closes an issue with an open box: #{n}: {box[:100]}")
            keep_open.add(n)
    if check:
        return 1 if closes & keep_open else status

    for n, issue in plan.items():
        if bodies[n] != issue["body"]:
            write(n, issue["body"], bodies[n])
            say(f"#{n} written")
    for n, issue in seen.items():
        if n in keep_open and issue["state"] == "CLOSED":
            run("gh", "issue", "reopen", str(n))
            say(f"#{n} reopened: it has an open box")
            status = status or REOPENED
        elif n in keep_open and n in closes:
            say(f"#{n} not closed")
            status = status or REOPENED
        elif n in closes and issue["state"] == "OPEN":
            run("gh", "issue", "close", str(n))
            say(f"#{n} closed")
    return status


def main(argv: list[str]) -> int:
    if argv == ["--keywords"]:
        print("\n".join(text for text, _, _ in keywords(sys.stdin.read())))
        return 0
    check = argv[:1] == ["--check"]
    numbers = argv[1:] if check else argv
    if not numbers or not all(x.isdigit() for x in numbers):
        print(__doc__.split("\n\n")[1], file=sys.stderr)
        return 2
    results = set()
    for n in numbers:
        try:
            results.add(handle(int(n), issues.owner(), check))
        except Failed as e:
            print(f"PR #{n}: failed: {e}; run it again: tools/record.py {'--check ' * check}{n}")
            results.add(1)
    return 1 if 1 in results else max(results)


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
