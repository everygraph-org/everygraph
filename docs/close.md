# A milestone's close

Each milestone ends with its close issue ("Data close", "Memory close", …), whose boxes are these
steps. The numbers of the steps do not change: issues and tools cite them.

Steps 3 to 6 are lanes, each started with `tools/start.sh`. The runs of steps 7 and 8 are the
longest part. Queue them early, one at a time (`docs/checks.md`, "The long-run queue and the host
lock"). A run outside the queue must fit in the memory of the host beside the queue, the gate and
the agents (`CLAUDE.md` § 6).

1. **Retrospective.** One agent (xhigh) judges the design, the code, the tests, the checks and the
   process of the milestone anew. Each finding becomes a box or an issue of the close, with its
   lane. The agent writes no file.
2. **Baseline, and flaky checks first.** Run `tools/baseline.sh COMMIT` on the head of `dev` and
   commit its file under `bench/results/close/`, in place of the one of the last close. A lane that
   must not change the product keeps it equal. Fix each test or check that failed without a defect
   before the lanes start: a red gate must mean a defect. When a version follows this close, queue
   the mutants of the baseline commit (step 8).
3. **Lanes a, one per group of crates:** moves, names, visibility, shared helpers and rewrites, from
   the retrospective and a new reading of each module by somebody who did not write it. How would one
   write it today, with all that it must do? Can it be smaller, with fewer types or variants, and lose
   nothing that is needed? No behaviour and no test changes. A rename across crates goes
   first, alone. Run few lanes at once on crates that depend on each other: each merge makes the
   others merge `dev` again. Tier 1. The evidence:
   - the baseline is equal;
   - the list of tests is the same (`cargo nextest list`), and the number of mutants;
   - in the move commit, `git diff --color-moved` shows only moved lines, headers, `mod`, `use` and
     visibility;
   - a rewrite is a commit of its own, reviewed as the tier of its code, and the performance gate and
     the budgets of the memory do not change for the worse.
4. **Lanes b, one per group of crates, after its lane a:** tests and comments. The evidence is in
   `docs/WORKER.md` § 5, "A pull request that merges, rewrites or deletes tests". Tier 2.
5. **The rules lane,** after the lanes of the tools: `CLAUDE.md`, `docs/WORKER.md`,
   `CONTRIBUTING.md`, `docs/checks.md`, this page, `.claude/agents/` and `README.md`. What the
   milestone taught is written once. A rule that did not pay goes.
6. **A sweep** of the whole close (`docs/WORKER.md` § 3).
7. **The validation matrix** on the closing commit: `matrix validation --shapes host` in the queue,
   the other shapes of the subset, and the subsets `runner` and `default` on GitHub
   (`gh workflow run matrix.yml -f subsets="runner default"`). Commit its rows
   under `bench/results/matrix/`. A broken guarantee is a bug, fixed before the close. The rows are
   no timings: the `timing` subset and the official runs wait for an idle host (`docs/WORKER.md`
   § 2).
8. **Seeded bugs and full mutants.** The review of a pull request seeds bugs only in memory
   accounting, the formats, `unsafe` and the readers of files. Here, once, on the merged code, a
   reviewer for each group of crates seeds them in the rest of what the milestone changed: the
   kernels, the communities, the map and its viewer, the planner's choices, the command line, Python.
   A test that misses a seeded wrong result is a box of the close.

   **Full mutants,** only at the close that a version follows (`docs/checks.md`, "How strict"):
   core, io, format, ingest, engine and map, by `mutants crate` in the queue, on the baseline commit and
   on the closing one, the large crates in shards. Compare the two sets of caught mutants. Kill or
   explain each missed one. The kernels, community and query crates are the oracle's
   (`docs/checks.md`, "Mutation testing").
9. **The dogfood pass,** beside the lanes: an agent uses the product as a user would, by the command
   line and Python, on real datasets and the stories of `docs/api-sketch.md`. Fix before the close
   what a user meets in the first minutes. The rest becomes boxes. The agent writes no file.
10. **The plan:** `tools/status.py` finds nothing wrong in it, and each open issue of the milestone
    is moved or closed. Study the issues of the next milestone again. They take the lines of the
    polish list (#966) that now pay.
11. **The report,** a comment on the close issue, headed `Report: MILESTONE`. The coordinator runs
    the numbers that it cites. It has:
    - each exit criterion with its evidence and result file;
    - each gap to the best known implementation, with its cause and issue;
    - what slipped and why, and the decisions that changed;
    - the reviews with their must-fixes;
    - line coverage per crate (`cargo llvm-cov nextest --profile coverage`), and the lines of source
      and tests per crate (`tools/count_lines.py`), as a record and never a target.

    Then make the official runs, if the milestone publishes a number. Summarize the report for the
    owner.
