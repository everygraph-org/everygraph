#!/usr/bin/env python3
# SPDX-License-Identifier: Apache-2.0 OR MIT
"""Tests of the lists of tools/changed_crates.py against the files of the repository.

A change of documents only runs the tests that read documents. The source of truth is the
code of the crates: a line of it that names a document in a string must be of a file that
the lists know, and each file of the lists must exist.

usage: python3 tools/test_changed_crates.py
"""

import re
import subprocess
import sys
import unittest

import changed_crates as cc

# A string that is the path of a document or of a directory of them, or a file name of one.
NAMES = r'''"((\.\./)*(docs|design)(/[^" ]*)?|[A-Za-z_-]+\.md)"|\.\./(docs|design)[/"]'''
# What the lists of changed_crates.py need not hold, with the reason.
OTHERS = {
    "crates/everygraph-py/pyproject.toml": "its own README.md, a file of the package",
    "crates/everygraph-py/tests/conftest.py": "the schemas alone: a change of one runs every test",
    "crates/everygraph-py/tests/test_quick_start.py": "README.md, which is no document of `is_document`",
}


class Lists(unittest.TestCase):
    def test_every_file_that_names_a_document_is_known(self):
        found = subprocess.run(["git", "grep", "-nE", NAMES, "--", "crates"], cwd=cc.ROOT,
                               capture_output=True, text=True, check=True).stdout.splitlines()
        files = {line.split(":", 1)[0] for line in found
                 if not re.match(r"\s*(//|#[^!\[])", line.split(":", 2)[2])}
        self.assertEqual(files, {*cc.READERS, cc.SCHEMA_READER, *OTHERS},
                         "a file reads a document, or no longer: correct READERS of tools/changed_crates.py")

    def test_the_contracts_exist_and_hold_schemas(self):
        self.assertTrue(all(cc.schemas((cc.ROOT / f).read_text()) for f in cc.CONTRACTS))

    def test_the_schema_reader_reads_the_contracts_alone(self):
        text = (cc.ROOT / cc.SCHEMA_READER).read_text()
        self.assertEqual({f"docs/{name}" for name in re.findall(r'"([a-z-]+\.md)"', text)}, set(cc.CONTRACTS))

    def test_what_is_a_document(self):
        for f, wanted in {
            "docs/STATE.md": True, "docs/adr/0001-x.md": True, "docs/spec/egmap.md": True, "CLAUDE.md": True,
            "design/preview/page.md": True, "design/system/tokens.css": True, ".claude/agents/reviewer.md": True,
            "README.md": False, "docs/tools/check_adrs.py": False, "design/system/tools/build.py": False,
            ".claude/settings.json": False, "crates/everygraph-py/README.md": False, "datasets/README.md": False,
            "oracle/README.md": False, ".github/pull_request_template.md": False, "Cargo.toml": False,
        }.items():
            with self.subTest(f):
                self.assertEqual(cc.is_document(f), wanted)


class Touched(unittest.TestCase):
    PACKAGES = {
        "everygraph-cli": ("crates/everygraph-cli", set(), set(), set()),
        "everygraph-host": ("crates/everygraph-host", set(), set(), set()),
        "everygraph-fixtures": ("crates/everygraph-fixtures", set(), set(), set()),
        "everygraph-map": ("crates/everygraph-map", set(), set(), {"viewer/tests/shared/widths.json"}),
    }

    def test_a_document_touches_the_packages_that_read_it(self):
        readers = {"everygraph-cli", "everygraph-host"}
        self.assertEqual(cc.touched(["docs/STATE.md"], self.PACKAGES), set())
        self.assertEqual(cc.touched(["docs/ux-contract.md"], self.PACKAGES), readers)
        self.assertEqual(cc.touched(["docs/ux-contract.md"], self.PACKAGES, ["docs/ux-contract.md"]),
                         readers | {"everygraph-fixtures"})

    def test_a_file_that_a_source_names_touches_its_package_wherever_it_is(self):
        self.assertEqual(cc.touched(["viewer/tests/shared/widths.json"], self.PACKAGES), {"everygraph-map"})
        self.assertEqual(cc.touched(["viewer/src/words.ts"], self.PACKAGES), set())


if __name__ == "__main__":
    sys.exit(unittest.main())
