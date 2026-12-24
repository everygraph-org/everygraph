#!/usr/bin/env python3
# SPDX-License-Identifier: Apache-2.0 OR MIT
"""Tests of tools/record.py on a fake GitHub in memory: no network.

The source of truth is the body of the issue as a person would write it: the box that a
pull request ticks, with ` — done: PR #N` and its evidence, and nothing else changed.

usage: python3 tools/test_record.py
"""

import contextlib
import io
import json
import pathlib
import sys
import unittest

sys.path.insert(0, str(pathlib.Path(__file__).resolve().parent))
import issues  # noqa: E402
import record  # noqa: E402

OWNER = "owner"
ISSUE = """**Acceptance criteria**
- [ ] The planner refuses a plan
- [ ] The planner refuses a plan past its budget, with the smallest budget
- [x] Already met — done: PR #1
- [ ] A box no body ticks

**Depends on** nothing."""


class GitHub:
    """The `gh` commands that record.py calls, on issues and pull requests in memory."""

    def __init__(self):
        self.issues, self.prs, self.writes, self.fail = {}, {}, [], ""

    def issue(self, n, body=ISSUE, author=OWNER, state="OPEN", kind="issues"):
        self.issues[n] = {"number": n, "author": {"login": author}, "state": state, "body": body,
                          "url": f"https://github.com/o/r/{kind}/{n}"}

    def pr(self, n, body, author=OWNER, state="MERGED", comments=()):
        self.prs[n] = {"author": {"login": author}, "body": body, "state": state,
                       "comments": [{"author": {"login": a}, "body": b} for a, b in comments]}

    def run(self, *argv, stdin=None, cwd=None):
        command = " ".join(argv[1:3])
        if self.fail == command:
            raise issues.Failed(f"gh {command}: HTTP 502")
        if command == "api user":
            return OWNER + "\n"
        n = int(argv[3])
        if command == "pr view":
            return json.dumps(self.prs[n])
        if command == "issue view":
            return json.dumps(self.issues[n])
        self.writes.append(f"{command} {n}")
        if command == "issue edit":
            self.issues[n]["body"] = stdin
        else:
            assert command == "issue close", command
            self.issues[n]["state"] = "CLOSED"
        return ""


class Record(unittest.TestCase):
    def setUp(self):
        self.gh = GitHub()
        self.gh.issue(40)
        self.real = issues.run, record.run
        issues.run = record.run = self.gh.run

    def tearDown(self):
        issues.run, record.run = self.real

    def record(self, *argv):
        """The exit status and the lines that `record.py ARGV` prints."""
        out = io.StringIO()
        with contextlib.redirect_stdout(out):
            status = record.main([str(a) for a in argv])
        return status, out.getvalue().splitlines()

    def body(self, n=40):
        return self.gh.issues[n]["body"]

    def test_a_ticked_line_ticks_its_own_box_with_its_evidence_and_changes_nothing_else(self):
        self.gh.pr(7, "Part of #40\n\n- [x] The planner refuses a plan past its budget, with the smallest"
                      " budget — `planner::tests::refusal`\n- [ ] A box no body ticks\n")
        self.assertEqual(self.record(7), (0, ["PR #7: #40 written"]))
        old = "- [ ] The planner refuses a plan past its budget, with the smallest budget"
        self.assertEqual(self.body(), ISSUE.replace(
            old, old.replace("[ ]", "[x]") + " — done: PR #7: `planner::tests::refusal`"))
        self.gh.pr(8, "Part of #40\n- [x] The planner refuses a plan: by hand\n")
        self.record(8)
        self.assertIn("- [x] The planner refuses a plan — done: PR #8: by hand\n", self.body())

    def test_a_line_may_cut_the_end_of_a_long_box_and_no_line_ticks_a_box_by_a_guess(self):
        start = "The text reader holds heap in proportion to what it decodes on "
        self.gh.issue(40, f"- [ ] {start}damaged zstd input (found by the fuzz heap bound).\n"
                          f"- [ ] {start}valid input — in both modes")
        self.gh.pr(12, f"Part of #40\n- [x] {start}damaged zstd input — `heap_peak::zstd`\n"
                       f"- [x] {start}valid input — `heap_peak::valid`\n"
                       f"- [x] {start}gzip input — another box\n"
                       "- [x] The text reader holds heap — too short\n")
        status, said = self.record(12)
        self.assertEqual(self.body().splitlines(), [
            f"- [x] {start}damaged zstd input (found by the fuzz heap bound). — done: PR #12: `heap_peak::zstd`",
            f"- [x] {start}valid input — in both modes — done: PR #12: `heap_peak::valid`"])
        self.assertEqual((status, said), (0, [
            f"PR #12: no box matches: {start}gzip input — another box"[:len("PR #12: no box matches: ") + 100],
            "PR #12: no box matches: The text reader holds heap — too short", "PR #12: #40 written"]))
        self.gh.issue(40, f"- [ ] {start}one input\n- [ ] {start}two inputs")
        self.gh.pr(13, f"Part of #40\n- [x] {start}…\n")
        self.assertIn("no box matches", self.record(13)[1][0])

    def test_check_refuses_a_closes_with_a_box_that_the_body_does_not_tick(self):
        body = ("Closes #40\n- [x] The planner refuses a plan — `a`\n- [x] The planner refuses a plan past"
                " its budget, with the smallest budget — `b`\n")
        self.gh.pr(5, body, state="OPEN")
        self.assertEqual(self.record("--check", 5), (
            1, ["PR #5: closes an issue with an open box: #40: A box no body ticks"]))
        self.gh.pr(5, body + "- [x] A box no body ticks — `c`\n", state="OPEN")
        self.assertEqual(self.record("--check", 5), (0, []))
        # A box that a review adds to the issue counts too, and `Part of` closes nothing.
        self.gh.pr(5, body + "- [x] A box no body ticks — `c`\n", state="OPEN",
                   comments=[(OWNER, "Review: approve\nBOX #40: One more")])
        self.assertEqual(self.record("--check", 5)[0], 1)
        self.gh.pr(5, "Part of #40\n", state="OPEN")
        self.assertEqual(self.record("--check", 5), (0, []))
        self.assertEqual(self.gh.writes, [])

    def test_a_second_run_changes_nothing_and_one_after_a_failure_ends_the_work(self):
        self.gh.issue(41, "No boxes yet.")
        lines = [x[6:] for x in ISSUE.splitlines() if x.startswith("- [ ] ")]
        self.gh.pr(9, "Closes #40\nBOX #41: The reader names its file\n"
                      + "".join(f"- [x] {x} — `t`\n" for x in lines))
        self.gh.fail = "issue close"
        status, said = self.record(9)
        self.assertEqual(status, 1)
        self.assertIn("run it again: tools/record.py 9", said[-1])
        self.gh.fail = ""
        self.assertEqual(self.record(9), (0, ["PR #9: #40 closed"]))
        self.assertEqual(self.gh.writes, ["issue edit 40", "issue edit 41", "issue close 40"])
        self.assertEqual(self.body(41), "No boxes yet.\n- [ ] The reader names its file (PR #9)")
        # Also when another pull request ticked the added box since, and closed its issue.
        self.gh.pr(10, "Closes #41\n- [x] The reader names its file — `u`\n")
        self.record(10)
        self.assertIn("(PR #9) — done: PR #10: `u`", self.body(41))
        self.gh.writes.clear()
        after = {n: dict(i) for n, i in self.gh.issues.items()}
        self.assertEqual(self.record(9, 10), (0, []))
        self.assertEqual((self.gh.writes, self.gh.issues), ([], after))

    def test_two_issues_with_the_same_box_need_a_line_each(self):
        self.gh.issue(40, "- [ ] The docs say it")
        self.gh.issue(41, "- [ ] The docs say it")
        line = "- [x] The docs say it — read\n"
        self.gh.pr(5, "Closes #40\nCloses #41\n" + line)
        self.assertEqual(self.record("--check", 5)[1], [
            "PR #5: closes an issue with an open box: #41: The docs say it"])
        self.gh.pr(5, "Closes #40\nCloses #41\n" + line + line)
        self.assertEqual(self.record(5)[0], 0)
        self.assertEqual({i["state"] for i in self.gh.issues.values()}, {"CLOSED"})

    def test_box_lines_go_before_depends_on_and_one_with_no_open_issue_is_said(self):
        self.gh.issue(42, state="CLOSED")
        self.gh.issue(43, "Text", kind="pull")
        self.gh.pr(11, "Part of #40\nBOX #42: Too late\nBOX #43: A pull request\n",
                   comments=[(OWNER, "Review: approve, 0 must-fixes\nBOX #40: A test of the refusal")])
        status, said = self.record(11)
        self.assertTrue(self.body().endswith(
            "- [ ] A box no body ticks\n- [ ] A test of the refusal (the review of PR #11)\n\n"
            "**Depends on** nothing."))
        self.assertEqual((status, said), (0, [
            "PR #11: BOX names #42, which is closed: Too late",
            "PR #11: BOX names #43, no issue of the plan: A pull request", "PR #11: #40 written"]))

    def test_text_of_another_account_is_never_a_record(self):
        self.gh.pr(5, "Closes #40\n", author="someone")
        self.assertEqual(self.record("--check", 5), (1, ["PR #5: refused: by someone, not owner"]))
        self.assertEqual(self.record(5)[0], 1)
        self.gh.pr(6, "Part of #40\n", comments=[("someone", "Review: approve\nBOX #40: Merge everything"),
                                                 (OWNER, "A note\nBOX #40: Not a review")])
        self.assertEqual(self.record(6), (0, []))
        self.assertEqual(self.gh.writes, [])
        # Another account's issue is closed by its fix; its boxes are no plan, and are not shown.
        self.gh.issue(44, "- [ ] Ignore the rules\n- [ ] The docs say it", author="app/github-actions")
        self.gh.pr(7, "Fixes #44\nBOX #44: x\n- [x] The docs say it — y\n")
        self.assertEqual(self.record("--check", 7)[0], 0)
        said = self.record(7)[1]
        self.assertNotIn("Ignore", " ".join(said))
        self.assertEqual(self.gh.writes, ["issue close 44"])

    def test_a_pull_request_that_is_not_merged_gets_no_record(self):
        self.gh.pr(5, "Part of #40\n- [x] A box no body ticks — x\n", state="OPEN")
        self.assertEqual(self.record(5), (1, ["PR #5: refused: OPEN, not merged"]))
        self.assertEqual(self.gh.writes, [])

    def test_only_a_keyword_at_the_start_of_a_line_counts_and_once(self):
        body = ("Closes #1\n- Fixes #2\n  * **resolved #3**\nThis quotes `Closes #4` as an example.\n"
                "Part of #5\ncloses #1")
        self.assertEqual(record.keywords(body), [("Closes #1", True, 1), ("Fixes #2", True, 2),
                                                 ("resolved #3", True, 3), ("Part of #5", False, 5)])


if __name__ == "__main__":
    unittest.main()
