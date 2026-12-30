# SPDX-License-Identifier: Apache-2.0 OR MIT
"""Follows an ingest from a small budget through each one that a refusal names, to the one that it
completes in: `corpus.py BINARY OUT_DIR FILE [THREADS] [OPTIONS...]`. One line: the file, the budgets
in bytes, how it ends, and how many plans were compared (LAB_COMPARED)."""

import json
import os
import subprocess
import sys

binary, out, file, threads, *options = sys.argv[1:]
budget, named = 1_000_000, []
count, graph = os.path.join(out, "compared"), os.path.join(out, "graph.eg")
plans = 0
while True:
    run = [binary, "ingest", file, "-o", graph, "--memory", f"{budget}B", "--threads", threads]
    done = subprocess.run(
        [*run, "--json", *options],
        capture_output=True,
        text=True,
        env={**os.environ, "LAB_COMPARED": count},
        check=False,
    )
    if os.path.exists(count):
        plans += int(open(count, encoding="utf-8").read().split()[0])
        os.unlink(count)
    if done.returncode == 0:
        print(f"{file} {named} completes, {plans} plans")
        break
    said = [line for line in (done.stderr + done.stdout).splitlines() if "needs_bytes" in line]
    if not said:
        print(f"{file} {named} FAILS: {done.stderr[-600:]}")
        break
    needs = json.loads(said[-1])
    while "needs_bytes" not in needs:
        needs = next(v for v in needs.values() if isinstance(v, dict))
    needs = needs["needs_bytes"]
    if needs <= budget:
        print(f"{file} {named} REFUSED AT ITS OWN BUDGET, asks {needs}")
        break
    budget = needs
    named.append(needs)
