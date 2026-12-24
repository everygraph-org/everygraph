#!/usr/bin/env python3
"""Tests of check_drift.py: each check fails on a planted example and passes without it.

Usage: python3 docs/tools/test_check_drift.py
"""

import pathlib
import re
import subprocess
import sys
import tempfile
import unittest

sys.path.insert(0, str(pathlib.Path(__file__).resolve().parent))
import check_drift  # noqa: E402


class Repo:
    """A tiny repository: issue 5 closed, issues 7 and 8 open, 8 with the text `issue`."""

    def __init__(self, path):
        self.root = pathlib.Path(path)
        self.issue = "Open work.\n"
        self.write("crates/a/src/x.rs", 'fn f() { g("#1"); }\n')

    def write(self, rel, text):
        p = self.root / rel
        p.parent.mkdir(parents=True, exist_ok=True)
        p.write_text(text, encoding="utf-8")

    def errors(self, closes="", github=True):
        subprocess.run(["git", "init", "-q", str(self.root)], check=True)
        subprocess.run(["git", "-C", str(self.root), "add", "-A"], check=True)
        return check_drift.check(self.root, closes, *(({5}, {7, 8}, {"#8": self.issue}) if github else ()))


class Drift(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.repo = Repo(self.tmp.name)

    def tearDown(self):
        self.tmp.cleanup()

    def assertFails(self, needle, closes=""):
        errors = self.repo.errors(closes)
        self.assertTrue(any(needle in e for e in errors), errors)

    def test_clean_repository_passes(self):
        self.assertEqual(self.repo.errors(), [])

    def test_closed_issue_in_code(self):
        for rel, line in [
            ("crates/a/src/y.rs", "// TODO(#5): grow the buffer\n"),
            ("tools/t.py", 'raise SystemExit("#5 lifts this limit")\n'),
            ("bench/specs/s.toml", 'see = "https://github.com/o/r/issues/5"\n'),
            ("bench/specs/r.toml", 'note = "the rest is #5"\n'),
        ]:
            with self.subTest(rel=rel):
                self.repo.write(rel, line)
                self.assertFails(f"{rel}:1: #5 is closed")
                (self.repo.root / rel).unlink()
        self.assertEqual(self.repo.errors(), [])

    def test_a_closed_issue_that_a_number_comes_from(self):
        self.repo.write("bench/specs/s.toml", 'reference = "#5; docs/FINDINGS.md § A"\n')
        self.repo.write("tools/test_t.sh", 'echo "Closes #5 of the fake gh"\n')
        self.assertEqual(self.repo.errors(), [])

    def test_an_open_issue_on_the_line_keeps_it(self):
        self.repo.write("crates/a/src/y.rs", "// TODO(#5): the rest is #7\n")
        self.assertEqual(self.repo.errors(), [])
        # A number that is no open issue (a pull request, a wrong one) keeps nothing.
        self.repo.write("crates/a/src/y.rs", "// TODO(#5): the rest is #6\n")
        self.assertFails("crates/a/src/y.rs:1: #5 is closed")

    def test_the_pull_request_closes_count_as_closed(self):
        self.repo.write("crates/a/src/y.rs", "// TODO(#7): grow the buffer\n")
        self.assertEqual(self.repo.errors(), [])
        self.assertFails("#7 is closed", closes="Fixes a bug.\n\nCloses #7")

    def test_the_tree_mode_reads_no_github_state(self):
        # An issue that closes on GitHub turns no tree-only run red. A pull request's own
        # "Closes #N" is part of its diff: it counts.
        self.repo.write("crates/a/src/y.rs", "// TODO(#5): grow the buffer\n")
        self.assertFails("#5 is closed")
        self.assertEqual(self.repo.errors(github=False), [])
        self.assertEqual(self.repo.errors("Closes #5", github=False),
                         ["crates/a/src/y.rs:1: #5 is closed; name the open issue that "
                          "holds the rest, or remove the reference"])

    def test_an_old_name_or_a_path_of_the_old_plan(self):
        # Built from parts, so that this file cites none itself.
        plan, name = "pl" "an/", "f2" "-59"
        for cite in [name, f"`{name}-test-suite-time`", f"`{plan}issues/{name}-x.md`",
                     f"../{plan}LATER.md", f"`{plan}`", "x-an" "-03", "v02" "-05", "g" "-01",
                     f"`https://github.com/o/r/blob/dev/{plan}issues`", f"issues/{name}-x", f"see:{name}"]:
            for rel in ["docs/x.md", "crates/a/src/y.rs", "tools/hooks/pre-commit"]:
                with self.subTest(cite=cite, rel=rel):
                    self.repo.write(rel, f"See {cite}.\n")
                    found = re.sub("^(?:https.*dev/|issues/|see:)", "", cite.strip("`"))
                    self.assertFails(f"{rel}:1: cites '{found}' of the old plan")
                    (self.repo.root / rel).unlink()
        self.repo.write("docs/x.md", f"`lab/{name}-x/run.py`, `0123abcd:{plan}LATER.md`, "
                                     f"ring-30x5, `{{repo}}/lab/{name}-x/a.py`, 0123abcd:lab/{name}.\n")
        for record in ["lab/p/README.md", "bench/results/r.md", "docs/research/n.md"]:
            self.repo.write(record, f"See {name}.\n")
        self.assertEqual(self.repo.errors(), [])

    def test_line_number_in_an_open_issue(self):
        for text in ["The loop (`crates/a/src/x.rs` l. 12–14).",
                     "In `x.rs:12-14`, the loop.",
                     "Lines 3, 9 of `x.rs`."]:
            with self.subTest(text=text):
                self.repo.issue = text + "\n"
                self.assertFails("#8:1: cites a line number")
        # Code outside the repository keeps its line numbers.
        self.repo.issue = "Ligra (`ligra.h` l. 236–271).\n"
        self.assertEqual(self.repo.errors(), [])

    def test_an_unsafe_module_says_why_and_its_miri_test(self):
        rel = "crates/a/src/raw.rs"
        self.repo.write(rel, "//! Raw access.\n\n#![allow(unsafe_code)]\n")
        self.assertFails(f"{rel}: allows `unsafe_code`; its module comment (//!) must say "
                         f"why safe code is not enough")
        self.assertFails("must say its Miri test")
        self.repo.write(rel, "//! Raw access.\n//!\n//! Why safe code is not enough: speed.\n"
                             "//!\n//! Miri test: `cargo miri test`.\n\n"
                             "#![allow(unsafe_code)]\n")
        self.assertEqual(self.repo.errors(), [])
        self.assertEqual(check_drift.unsafe_modules(self.repo.root, [rel, "crates/a/src/x.rs"]),
                         [rel])

    def test_unsafe_named_in_a_comment_or_under_lab_is_not_a_module(self):
        self.repo.write("crates/a/src/y.rs", "// no #![allow(unsafe_code)] here\n")
        self.repo.write("lab/p/src/main.rs", "#![allow(unsafe_code)]\n")
        self.assertEqual(self.repo.errors(), [])

    def test_a_cited_card_id_names_a_card(self):
        # Built from parts, so that this file cites no card itself.
        review = "docs/research/review-2026-12"
        card, absent = "zheng-2015-" "flashgraph", "liu-2017-" "graphene"
        link = lambda target: "[card](" + target + ")"
        self.repo.write(f"{review}/r1/cards.md", f"# r1\n\n## {card}\n\nA note.\n")
        self.repo.write(f"{review}/r1/synthesis.md",
                        f"FlashGraph ({card}, {link('cards.md#' + card)}) on sk-2005-sym; "
                        f"`{absent}.pdf`; review-2026-12.\n")
        self.repo.issue = f"As {card} shows.\n"
        self.assertEqual(self.repo.errors(), [])
        self.repo.issue = f"As {absent} shows.\n"
        self.assertFails(f"#8:1: cites '{absent}', which is no card")
        self.repo.issue = "Open work.\n"
        self.repo.write(f"{review}/r2/synthesis.md", link("../r1/cards.md#" + card) + "\n")
        self.assertEqual(self.repo.errors(), [])
        self.repo.write(f"{review}/r2/synthesis.md", link("../r1/cards.md#" + absent) + "\n")
        self.assertFails(f"links ../r1/cards.md#{absent}, which is no heading of "
                         f"{review}/r1/cards.md")

    def test_a_cited_path_or_test_that_history_removed(self):
        def commit():
            self.repo.errors()
            subprocess.run(["git", "-C", str(self.repo.root), "-c", "user.name=t", "-c",
                            "user.email=t@t", "commit", "-qm", "c"], check=True)
        old, new = "crates/everygraph-a/src/old.rs", "crates/everygraph-a/src/new.rs"
        cites = ("See `a/src/old.rs:3`, `old.rs`, `a_test_that_was_renamed()`, `x.rs`,\n"
                 "`results.txt`, `docs/later.md` and `$DATA/old.rs`.\n")
        self.repo.write(old, "#[test]\nfn a_test_that_was_renamed() {}\n")
        self.repo.write("docs/x.md", cites)
        self.repo.write("lab/p/README.md", f"Was in `{old}`.\n")
        commit()
        self.assertEqual(self.repo.errors(), [])
        (self.repo.root / old).unlink()
        self.repo.write(new, "#[test]\nfn a_test_with_its_new_name() {}\n")
        commit()
        errors = self.repo.errors()
        for needle in ["docs/x.md:1: cites `a/src/old.rs`, which no longer exists",
                       "docs/x.md:1: cites `old.rs`, which no longer exists",
                       "docs/x.md:1: cites the test `a_test_that_was_renamed`"]:
            self.assertTrue(any(needle in e for e in errors), errors)
        self.assertEqual(len(errors), 3, errors)
        # An open issue is checked; lab/, a fenced block and a ticked box are not.
        self.repo.write("docs/x.md", f"```\ncat {old}\n```\n")
        self.repo.issue = f"- [x] Was in `{old}`.\n- [ ] Move `{old}`.\n"
        self.assertEqual(self.repo.errors(),
                         [f"#8:2: cites `{old}`, which no longer exists"])


if __name__ == "__main__":
    unittest.main()
