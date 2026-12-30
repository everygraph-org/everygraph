# SPDX-License-Identifier: Apache-2.0 OR MIT
"""The quick start of `README.md` and of the package's page (`crates/everygraph-py/README.md`):
one text in both, whose commands run and whose Python prints what the page shows."""

from __future__ import annotations

import os
import pathlib
import re
import shlex
import subprocess
import sys

import pytest

ROOT = pathlib.Path(__file__).resolve().parents[3]
PAGES = ("README.md", "crates/everygraph-py/README.md")
CLI = os.environ.get("EVERYGRAPH_CLI")


def section(page: str) -> str:
    text = (ROOT / page).read_text(encoding="utf-8")
    return re.search(r"^## Quick start\n.*?(?=^## )", text, re.S | re.M)[0]


def block(language: str) -> str:
    """The one block of the quick start in this language."""
    [text] = re.findall(rf"^```{language}\n(.*?)^```$", section(PAGES[0]), re.S | re.M)
    return text


def test_both_pages_have_the_same_quick_start():
    assert section(PAGES[0]) == section(PAGES[1])


@pytest.mark.skipif(not CLI, reason="EVERYGRAPH_CLI names no built command")
def test_each_command_of_the_quick_start_runs(tmp_path):
    (tmp_path / "messages.csv").write_text(block("csv"), encoding="utf-8")
    # The one in the text below the blocks too.
    [explain] = re.findall(r"`(everygraph explain [^`]*)`", section(PAGES[0]))
    for line in [*block("sh").splitlines(), explain]:
        name, *arguments = shlex.split(line)
        assert name == "everygraph"
        done = subprocess.run([CLI, *arguments], cwd=tmp_path, capture_output=True, encoding="utf-8", check=False)
        assert done.returncode == 0, f"{line}: {done.stderr}"
    rows = (tmp_path / "communities.csv").read_text(encoding="utf-8").splitlines()
    assert rows[0] == "node,community" and len(rows) == 1 + 8


def test_the_python_of_the_quick_start_prints_what_the_page_shows(tmp_path):
    (tmp_path / "messages.csv").write_text(block("csv"), encoding="utf-8")
    environment = {**os.environ, "PYTHONIOENCODING": "utf-8"}
    done = subprocess.run([sys.executable, "-c", block("python")], cwd=tmp_path, env=environment,
                          capture_output=True, encoding="utf-8", check=False)
    assert done.returncode == 0, done.stderr
    assert done.stdout == block("text")
