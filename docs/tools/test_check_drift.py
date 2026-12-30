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
        self.repo.write("docs/x.md", f"`0123abcd:{plan}LATER.md`, ring-30x5, 0123abcd:lab/{name}.\n")
        self.repo.write("bench/results/r.md", f"See {name}.\n")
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

    def test_unsafe_named_in_a_comment_is_not_a_module(self):
        self.repo.write("crates/a/src/y.rs", "// no #![allow(unsafe_code)] here\n")
        self.assertEqual(self.repo.errors(), [])

    def test_a_private_name_in_a_document(self):
        for name in ["DESIGN D9", "`docs/DESIGN.md` D14", "§ M1-13", "`REPORT.md` § 8", "sota-kernels",
                     "r5 E1", "r9-dynamic § 3", "milestone F2"]:
            with self.subTest(name=name):
                self.repo.write("docs/x.md", f"As {name} says.\n")
                self.assertFails("docs/x.md:1: has the private name")
        # A pinned path keeps its words, and so do a record and the code.
        self.repo.write("docs/x.md", "ADR 0009, `0123abcd:docs/research/sota-kernels.md`, issue #7, "
                                     "the bytes `F2 01`, R6, sk-2005.\n")
        for rel in ["bench/results/r.md", "crates/a/src/y.rs"]:
            self.repo.write(rel, "// DESIGN D9\n")
        self.assertEqual(self.repo.errors(), [])

    def test_a_specification_with_another_version_than_the_code(self):
        self.repo.write("crates/a/src/map.rs", 'pub const OPERATION: &str = "map";\n/// Its version.\n'
                                               "pub const VERSION: u32 = 5;\n")
        spec = "docs/spec/a.md"
        self.repo.write(spec, "The result (operation `map`, version 5).\n")
        self.assertEqual(self.repo.errors(), [])
        for said, message in (("`map`, version 4", "gives version 4 of the operation `map`; the code has 5"),
                              ("`map`", "gives version none of the operation `map`; the code has 5"),
                              ("`cut`, version 1", "the code has no such operation")):
            with self.subTest(said):
                self.repo.write(spec, f"The result (operation {said}).\n")
                self.assertFails(message)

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
        # An open issue is checked; a fenced block and a ticked box are not.
        self.repo.write("docs/x.md", f"```\ncat {old}\n```\n")
        self.repo.issue = f"- [x] Was in `{old}`.\n- [ ] Move `{old}`.\n"
        self.assertEqual(self.repo.errors(),
                         [f"#8:2: cites `{old}`, which no longer exists"])


if __name__ == "__main__":
    unittest.main()
