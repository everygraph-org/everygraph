#!/usr/bin/env python3
# SPDX-License-Identifier: Apache-2.0 OR MIT
"""Tests of the lists of tools/changed_crates.py against the files of the repository.

A change of documents only runs the tests that read documents. The source of truth is the
code of the crates, the tools and the viewer: a line of it that names a document in a string
(`NAMES`) must be of a file that the lists know, and each file of the lists must exist. The
limit: a path whose words `docs` or `design`, or whose file name, stand in no string of the
code, as one that is put together from an argument or found by a walk, is not seen.

usage: python3 tools/test_changed_crates.py
"""

import re
import subprocess
import sys
import unittest

import changed_crates as cc

# A string that ends in the path of a document or of a directory of them, or in a file name of
# one, in the quotes of Rust, Python, the shell or TypeScript.
NAMES = r'''["'}/](docs|design)(/[^"'` ]*)?["'`]|["'}/][A-Za-z0-9_-]+\.md["']|["'}/](docs|design)/'''
# What such a line names, one by one.
NAMED = r"\b(?:docs|design)\b(?:/[\w./-]*)?|[\w-]+\.md\b"
# What the lists of changed_crates.py need not hold: the documents that a file may name, with the
# reason. None is any: the file makes up its names.
OTHERS = {
    "crates/everygraph-py/pyproject.toml": ({"README.md"}, "its own, a file of the package"),
    "crates/everygraph-py/tests/conftest.py":
        ({"docs", "ux-contract.md"}, "the schemas alone: a change of one runs every test"),
    "crates/everygraph-py/tests/test_operations.py":
        ({"docs", "api-sketch.md"}, "the measures of `top`; no test of nextest: ci.yml runs it on a push of that document"),
    "crates/everygraph-py/tests/test_quick_start.py": ({"README.md"}, "no document of `is_document`"),
    "crates/everygraph-cli/tests/all/queries.rs":
        ({"query-piped.md", "query-terminal.md"}, "its golden files, in the crate"),
    "crates/everygraph-cli/tests/all/map.rs": ({"map.md"}, "its golden file, in the crate"),
    "crates/everygraph-cli/tests/all/parquet.rs": ({"README.md"}, "a file beside the data, which the test makes"),
    "crates/everygraph-bench/src/datasets/markdown.rs": ({"README.md"}, "datasets/README.md, which is none either"),
    "tools/changed_crates.py": (None, "the lists themselves"),
    "tools/merge.sh": ({"docs/tools/"}, "it runs the document checks"),
    "tools/programs.py":
        ({"README.md", "RELEASE.md", "release.md"}, "what an archive and the page of a release hold: wheels.yml runs it"),
    "tools/check_columns_python.py":
        ({"docs/spec/eg-columns.md"}, "the specification that a function follows, in its docstring"),
    **dict.fromkeys(("tools/test_changed_crates.py", "tools/test_gate.sh", "tools/test_merge.sh"),
                    (None, "names of documents that the test makes up or makes")),
    "tools/test_status.py":
        ({"docs/checks.md", "docs/a.md"}, "a step of the job `docs`, which a change of documents runs; one made up"),
    "viewer/scripts/build.ts": ({"design/system"}, "a change of it runs the steps of the viewer"),
    "viewer/tests/browser/colours.spec.ts": ({"design/system/tokens.css", "design/system/tools/color.mjs"}, "the same"),
    "viewer/tests/unit/hues.test.ts":
        ({"design/system/tokens.css", "design/system/pages/assets/region-family.js"}, "the same"),
    "viewer/tests/fonts.conf": ({"design/system/fonts"}, "the same"),
}


class Lists(unittest.TestCase):
    def test_every_file_that_names_a_document_is_known(self):
        found = subprocess.run(["git", "grep", "-nE", NAMES, "--", "crates", "tools", "viewer", ":!*.md"], cwd=cc.ROOT,
                               capture_output=True, text=True, check=True).stdout.splitlines()
        files = {}
        for name, _, line in (line.split(":", 2) for line in found):
            if not re.match(r"\s*(//|#[^!\[])", line):
                files.setdefault(name, set()).update(re.findall(NAMED, line))
        self.assertEqual({*files}, {*cc.READERS, cc.SCHEMA_READER, *OTHERS},
                         "a file reads a document, or no longer: correct READERS of tools/changed_crates.py")
        for name, (documents, _) in OTHERS.items():
            with self.subTest(name):
                self.assertEqual(files[name], files[name] if documents is None else documents,
                                 "it names another document: is it a reader?")

    def test_the_ways_to_name_a_document(self):
        for line in ('"docs"', '"docs/STATE.md"', 'concat!(ROOT, "/../../docs/adr")', 'format!("{root}/docs/STATE.md")',
                     '"0030-validation-matrix.md"', "root / 'docs' / name", 'f"{ROOT}/docs/spec/egmap.md"',
                     'cat "$root/docs/STATE.md"', '`${root}/design/system/tokens.css`', '"../design/system"'):
            with self.subTest(line):
                self.assertRegex(line, NAMES)

    def test_the_contracts_exist_and_hold_schemas(self):
        self.assertTrue(all(cc.schemas((cc.ROOT / f).read_text()) for f in cc.CONTRACTS))

    def test_the_schema_reader_reads_the_contracts_alone(self):
        text = (cc.ROOT / cc.SCHEMA_READER).read_text()
        self.assertEqual({f"docs/{name}" for name in re.findall(r'"([a-z-]+\.md)"', text)}, set(cc.CONTRACTS))

    def test_what_is_a_document(self):
        for f, wanted in {
            "docs/STATE.md": True, "docs/adr/0001-x.md": True, "docs/spec/egmap.md": True, "CLAUDE.md": True,
            "design/preview/map.md": True, "design/system/tokens.css": True, ".claude/agents/reviewer.md": True,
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
