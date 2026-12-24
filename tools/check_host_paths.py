#!/usr/bin/env python3
# SPDX-License-Identifier: Apache-2.0 OR MIT
"""Fail when a tracked file names a host path (a path under the home directories).

The repository names no host path: tools and specs read EVERYGRAPH_DATA and
EVERYGRAPH_SCRATCH, and documents name those variables. Result files are exempt: bench/results/
and any results/ directory, whose rows record the paths of their runs. Standard library only.

Usage: python3 tools/check_host_paths.py
"""

import pathlib
import subprocess
import sys

ROOT = pathlib.Path(__file__).resolve().parent.parent
PATTERN = "/" + "home" + "/"  # split, so that this file does not name one
# A host path starts a word: the same letters inside a URL are not one.
REGEX = "(^|[^A-Za-z0-9._-])" + PATTERN


def main():
    found = subprocess.run(["git", "grep", "-l", "-E", REGEX], cwd=ROOT,
                           capture_output=True, text=True)
    if found.returncode not in (0, 1):
        sys.exit(f"check_host_paths: git grep failed: {found.stderr.strip()}")
    files = {f for f in found.stdout.splitlines()
             if not f.startswith("bench/results/") and "/results/" not in f}
    errors = [f"{f} names a host path ({PATTERN}...): use a variable" for f in sorted(files)]
    for e in errors:
        print(f"check_host_paths: {e}")
    print(f"check_host_paths: {len(errors)} problem(s)")
    return 1 if errors else 0


if __name__ == "__main__":
    sys.exit(main())
