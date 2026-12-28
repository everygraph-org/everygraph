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
        self.before = {}  # a command and its number: what another person does just before it

    def issue(self, n, body=ISSUE, author=OWNER, state="OPEN", kind="issues"):
        self.issues[n] = {"number": n, "author": {"login": author}, "state": state, "body": body,
                          "url": f"https://github.com/o/r/{kind}/{n}"}

    def pr(self, n, body, author=OWNER, state="MERGED", comments=(), closes=(), merged="2026-12-01T00:00:00Z"):
        """CLOSES has the issues that GitHub closes at the merge."""
        self.prs[n] = {"author": {"login": author}, "body": body, "state": state, "mergedAt": merged,
                       "url": f"https://github.com/o/r/pull/{n}",
                       "closingIssuesReferences": [
                           {"number": m, "url": f"https://github.com/o/r/issues/{m}"} for m in closes],
                       "comments": [{"author": {"login": a}, "body": b} for a, b in comments]}
        if state == "MERGED":
            for m in closes:
                self.issues[m]["state"] = "CLOSED"

    def run(self, *argv, stdin=None, cwd=None):
        command = " ".join(argv[1:3])
        if self.fail in (command, f"{command} {argv[3]}"):
            raise issues.Failed(f"gh {command}: HTTP 502")
        if command == "api user":
            return OWNER + "\n"
        n = int(argv[3])
        self.before.pop(f"{command} {n}", lambda: None)()
        if command == "pr view":
            return json.dumps(self.prs[n])
        if command == "issue view":
            return json.dumps(self.issues[n])
        self.writes.append(f"{command} {n}")
        if command == "issue edit":
            self.issues[n]["body"] = stdin
        else:
            self.issues[n]["state"] = {"issue close": "CLOSED", "issue reopen": "OPEN"}[command]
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
        self.gh.pr(8, "Part of #40\n- [x] The planner refuses a plan — by hand\n")
        self.record(8)
        self.assertIn("- [x] The planner refuses a plan — done: PR #8: by hand\n", self.body())

    def test_a_line_may_cut_the_end_of_a_long_box_and_no_line_ticks_a_box_by_a_guess(self):
        start = "The text reader holds heap in proportion to what it decodes on "
        self.gh.issue(40, f"- [ ] {start}damaged zstd input (found by the fuzz heap bound).\n"
                          f"- [ ] {start}valid input — in both modes")
        self.gh.pr(12, "Part of #40\n- [x] The text reader holds heap — too short\n"
                       f"- [x] {start}damaged zstd input — `heap_peak::zstd`\n"
                       f"- [x] {start}valid input — `heap_peak::valid`\n"
                       f"- [x] {start}gzip input — another box\n")
        status, said = self.record(12)
        self.assertEqual(self.body().splitlines(), [
            f"- [x] {start}damaged zstd input (found by the fuzz heap bound). — done: PR #12: `heap_peak::zstd`",
            f"- [x] {start}valid input — in both modes — done: PR #12: `heap_peak::valid`"])
        self.assertEqual((status, said), (0, [
            "PR #12: no box matches: The text reader holds heap — too short",
            f"PR #12: no box matches: {start}gzip input — another box"[:len("PR #12: no box matches: ") + 100],
            "PR #12: #40 written"]))
        self.gh.issue(40, f"- [ ] {start}one input\n- [ ] {start}two inputs")
        self.gh.pr(13, f"Part of #40\n- [x] {start}… — `x`\n")
        self.assertEqual(self.record(13)[1], [
            f"PR #13: fits a box of #40 and one of #40 equally; tick it there by hand: {start}… — `x`"])
        self.gh.pr(13, f"Part of #40\n- [x] {start}t — `x`\n- [x] {start}tw… — `y`\n")
        self.assertEqual(self.record(13)[1], [f"PR #13: no box matches: {start}t — `x`", "PR #13: #40 written"])
        self.assertEqual(self.body(), f"- [ ] {start}one input\n- [x] {start}two inputs — done: PR #13: `y`")

    def test_the_longest_fit_over_all_the_named_issues_wins(self):
        # The texts of issues 60 and 67: the same first 62 characters, then a comma.
        start = "The plan's peak is not below the measured peak (the ledger's and"
        leiden = f"{start} the cgroup's) at each of the budgets above, and the scratch the plan names is not below"
        layout = f"{start}, on Linux, the cgroup's) on lj, orkut, roadNet-CA and the hub-heavy graph of #63"
        self.gh.issue(60, f"- [ ] {leiden} the scratch the run writes")
        self.gh.issue(67, f"- [ ] {layout}")
        self.gh.pr(5, f"Part of #60\nPart of #67\n- [x] {layout} — `peak`\n")
        self.assertEqual(self.record(5), (0, ["PR #5: #67 written"]))
        self.assertEqual(self.body(67), f"- [x] {layout} — done: PR #5: `peak`")
        self.gh.pr(6, f"Part of #60\n- [x] {layout} — `peak`\n")
        self.assertIn("no box matches", self.record(6)[1][0])
        self.assertIn("- [ ]", self.body(60))

    def test_a_criterion_that_the_line_relaxes_is_not_met(self):
        self.gh.issue(40, "- [ ] The docs say it.")
        for line in ["The docs say it, except on wasm32 — read", "The docs say it (partly) — read",
                     "The docs say it: on Linux", "The docs say it. Not on wasm32 — read"]:
            self.gh.pr(5, f"Closes #40\n- [x] {line}\n", state="OPEN")
            self.assertEqual(self.record("--check", 5)[0], 1, line)
        self.gh.pr(5, "Closes #40\n- [x] The docs say it — read, except wasm32\n", state="OPEN")
        self.assertEqual(self.record("--check", 5)[0], 0)

    def test_a_box_with_a_full_stop_and_its_origin_is_ticked_with_either_or_both(self):
        box = "The reader names its file."
        for line in [f"{box} (the review of PR #9)", f"{box} (PR #9)", box, box.rstrip(".")]:
            self.gh.issue(40, f"- [ ] {box} (the review of PR #9)")
            self.gh.pr(5, f"Part of #40\n- [x] {line} — `a_test`\n")
            self.assertEqual(self.record(5), (0, ["PR #5: #40 written"]), line)
            self.assertEqual(self.body(), f"- [x] {box} (the review of PR #9) — done: PR #5: `a_test`")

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
        self.gh.pr(9, "Closes #40\n- BOX #41: The reader names its file\n"
                      + "".join(f"- [x] {x} — `t`\n" for x in lines))
        self.gh.fail = "issue close"
        # A failure of one pull request leaves the record of the next.
        self.gh.issue(39, "- [ ] One")
        self.gh.pr(8, "Part of #39\n- [x] One — `o`\n")
        status, said = self.record(9, 8)
        self.assertEqual(status, 1)
        self.assertIn("run it again: tools/record.py 9", said[-2])
        self.assertEqual((said[-1], self.gh.writes.pop()), ("PR #8: #39 written", "issue edit 39"))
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

    def test_a_line_that_fits_two_issues_equally_ticks_neither(self):
        self.gh.issue(40, "- [ ] The docs say it")
        self.gh.issue(41, "- [ ] The docs say it")
        self.gh.pr(5, "Closes #40\nCloses #41\n- [x] The docs say it — read\n", state="OPEN")
        self.assertEqual(self.record("--check", 5), (1, [
            "PR #5: fits a box of #40 and one of #41 equally; tick it there by hand: The docs say it — read",
            "PR #5: closes an issue with an open box: #40: The docs say it",
            "PR #5: closes an issue with an open box: #41: The docs say it"]))

    def test_a_new_box_opens_a_closed_issue_again_in_either_order(self):
        self.gh.issue(40, "- [ ] One")
        for order in [(5, 6), (6, 5)]:
            self.gh.issue(40, "- [ ] One")
            self.gh.pr(5, "BOX #40: A finding\n")
            self.gh.pr(6, "Closes #40\n- [x] One — `o`\n", closes=[40])
            self.assertEqual(self.record(*order)[0], record.REOPENED)
            self.assertEqual(self.gh.issues[40]["state"], "OPEN")
            self.assertEqual(self.body(), "- [x] One — done: PR #6: `o`\n- [ ] A finding (PR #5)")
            self.gh.writes.clear()
            self.record(*order)
            self.assertEqual(self.gh.writes, [])

    def test_a_box_line_in_another_form_is_refused(self):
        self.gh.issue(40, "- [ ] One")
        for line in ("**BOX #40: Two**", "- [ ] BOX #40: Two", "BOX #40 Two"):
            with self.subTest(line):
                self.gh.pr(5, f"Part of #40\n{line}\n", state="OPEN")
                self.assertEqual(self.record("--check", 5), (1, [
                    f"PR #5: a BOX line of PR #5 is not in the form `BOX #N: text`: {line}"]))

    def test_a_closes_left_with_an_open_box_does_not_stay_closed(self):
        self.gh.issue(40, "- [ ] One")
        body = "Closes #40\n- [x] One — `o`\n"
        self.gh.pr(6, body, state="OPEN", closes=[40])
        self.assertEqual(self.record("--check", 6), (0, []))
        self.gh.pr(6, body, closes=[40], comments=[(OWNER, "Review: one more\nBOX #40: Late")])
        self.assertEqual(self.record(6), (record.REOPENED, [
            "PR #6: closes an issue with an open box: #40: Late (the review of PR #6)",
            "PR #6: #40 written", "PR #6: #40 reopened: it has an open box"]))
        self.assertEqual(self.gh.issues[40]["state"], "OPEN")
        # GitHub did not close it, and neither does the record.
        self.gh.pr(7, "Closes #40\n")
        self.assertEqual(self.record(7)[0], record.REOPENED)
        self.assertEqual(self.gh.issues[40]["state"], "OPEN")

    def test_the_record_waits_for_github_to_close_the_issue(self):
        self.gh.issue(40, "- [ ] One")
        self.gh.pr(6, "Closes #40\n", closes=[40], merged=record.dt.datetime.now(record.dt.timezone.utc).isoformat())
        self.gh.issues[40]["state"] = "OPEN"
        real, record.time.sleep = record.time.sleep, lambda _: self.gh.issues[40].update(state="CLOSED")
        self.addCleanup(setattr, record.time, "sleep", real)
        self.assertEqual(self.record(6)[1][-1], "PR #6: #40 reopened: it has an open box")

    def test_what_github_closes_counts_when_no_line_says_it(self):
        self.gh.pr(5, "Closes: #40\n", state="OPEN", closes=[40])
        self.assertEqual(self.record("--check", 5)[0], 1)
        self.gh.prs[5]["closingIssuesReferences"][0]["url"] = "https://github.com/o/another/issues/40"
        self.assertEqual(self.record("--check", 5)[0], 0)

    def test_a_write_never_takes_text_away(self):
        self.gh.issue(40, "- [ ] One\nText.")
        self.gh.pr(5, "Part of #40\n- [x] One — `o`\n")

        def edited():
            self.gh.before["issue view 40"] = lambda: self.gh.issues[40].update(body="- [ ] One\nNew text.")
        self.gh.before["issue view 40"] = edited  # the second read sees the edit
        self.assertEqual(self.record(5), (1, [
            "PR #5: failed: #40 changed since it was read; run it again: tools/record.py 5"]))
        self.assertEqual(self.record(5)[0], 0)
        self.assertEqual(self.body(), "- [x] One — done: PR #5: `o`\nNew text.")
        self.gh.issue(40, "")
        self.gh.pr(6, "BOX #40: x\n")
        self.assertIn("the text of #40 is empty", self.record(6)[1][0])
        self.gh.issue(40, "- [ ] One\nText.")
        real, record.add_box = record.add_box, lambda body, box: f"- [ ] One\n- [ ] {box}"
        self.addCleanup(setattr, record, "add_box", real)
        self.assertIn("#40 would lose a line", self.record(6)[1][0])
        self.assertEqual(self.body(), "- [ ] One\nText.")

    def test_a_body_with_the_line_ends_of_a_browser(self):
        self.gh.issue(40, "Text\u2028more.\r\n- [ ] One\r\n- [ ] Two\r\n\r\n**Depends on** nothing.\r\n")
        self.gh.pr(5, "Part of #40\r\n- [x] One — `o`\r\nBOX #40: Three\r\n")
        self.assertEqual(self.record(5)[0], 0)
        self.assertEqual(self.body(), "Text\u2028more.\n- [x] One — done: PR #5: `o`\n- [ ] Two\n"
                                      "- [ ] Three (PR #5)\n\n**Depends on** nothing.")

    def test_box_lines_go_before_depends_on_and_one_with_no_place_is_said(self):
        self.gh.issue(43, "Text", kind="pull")
        self.gh.pr(11, "Part of #40\nBOX #43: A pull request\n",
                   comments=[(OWNER, "Review: approve, 0 must-fixes\nBOX #40: A test of the refusal")])
        status, said = self.record(11)
        self.assertTrue(self.body().endswith(
            "- [ ] A box no body ticks\n- [ ] A test of the refusal (the review of PR #11)\n\n"
            "**Depends on** nothing."))
        self.assertEqual((status, said), (1, [
            "PR #11: BOX names #43, no issue of the plan: A pull request (PR #11)", "PR #11: #40 written"]))
        self.assertEqual(self.record("--check", 11)[0], 1)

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
        self.gh.pr(7, "Fixes #44\n- [x] The docs say it — y\n")
        self.assertEqual(self.record("--check", 7)[0], 0)
        said = self.record(7)[1]
        self.assertNotIn("Ignore", " ".join(said))
        self.gh.pr(8, "BOX #44: x\n")
        self.assertEqual(self.record(8), (1, ["PR #8: BOX names #44, no issue of the plan: x (PR #8)"]))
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
