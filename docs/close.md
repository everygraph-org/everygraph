# A milestone's close

A milestone ends with its close issue, whose boxes are these steps. Step numbers do not
change: issues and tools cite them. Steps 3 to 6 are lanes, each started with
`tools/start.sh`. The runs of steps 7 and 8 go to the long-run queue (`docs/checks.md`,
"The long-run queue and the host lock"), one at a time, queued early: they are the
longest part. A run outside the queue must fit in the host's memory with the queue, the
gate and the agents (`CLAUDE.md` § 6).

1. **Retrospective.** One agent (xhigh) judges the milestone's design, code, tests, checks
   and process anew. It writes no file: each finding becomes a box or an issue of the
   close, with its lane.
2. **Baseline, and flaky checks first.** `tools/baseline.sh` on `dev`, committed under
   `bench/results/close/`; a lane that must not change the product keeps it equal. Fix
   every test or check that failed in the milestone without a defect, before the lanes: a
   red gate must mean a defect. Queue the mutants of the baseline commit (step 8).
3. **Lanes a, one per group of crates:** moves, names, visibility and shared helpers, from
   the retrospective and a new reading of each module (can it be smaller, with fewer types
   or variants, without losing a needed feature?). No behaviour and no test changes. A
   rename across crates goes first, alone. Evidence: the baseline equal, the same test
   list (`cargo nextest list`), the same mutant count, and a move commit in which
   `git diff --color-moved` shows only moved lines, headers, `mod`, `use` and visibility.
   Tier 1. Few lanes at once on crates that depend on each other: each merge makes the
   others merge `dev` again.
4. **Lanes b, one per group of crates, after its lane a:** tests and comments. Evidence:
   `docs/WORKER.md` § 5, "A pull request that merges, rewrites or deletes tests". Tier 2.
5. **The rules lane,** after the lanes of the tools: `CLAUDE.md`, `docs/WORKER.md`,
   `CONTRIBUTING.md`, `docs/checks.md`, this page, `.claude/agents/` and `README.md`. What
   the milestone taught is written once; a rule that did not pay goes.
6. **A sweep** of the whole close (`docs/WORKER.md` § 3).
7. **The thresholds matrix** on the closing commit: `matrix validation --shapes host` in
   the queue and the subset's other shapes, its rows committed under
   `bench/results/matrix/`; the `runner` subset on GitHub (`matrix.yml`). It confirms what
   the weekly runs saw. A broken guarantee is a bug, fixed before the close. Its rows are
   no timings; the `timing` subset and the official runs wait for an idle host
   (`docs/WORKER.md` § 2).
8. **Full mutants** of core, io, format, ingest and engine, `mutants crate` in the queue,
   on the baseline commit and on the closing one, the large crates in shards. The caught
   sets are compared; each missed mutant is killed or explained. The kernels, community
   and query crates are the oracle's (`docs/checks.md`, "Mutation testing").
9. **The dogfood pass,** beside the lanes: an agent uses the product as a user would, by
   the command line and Python, on real datasets and the stories of `docs/api-sketch.md`.
   What a user meets in the first minutes is fixed before the close; the rest becomes
   boxes. It writes no file.
10. **The plan:** `tools/status.py` finds nothing wrong in it, and each open issue of the
    milestone is moved or closed. The next milestone's issues are studied again, and take
    the lines of the polish list, and of the issues "Ideas not tried" (milestone Research), that now pay.
11. **The report,** `docs/reports/<milestone>.md`; the coordinator runs the numbers it
    cites. It has each exit criterion with its evidence and result file, each gap to the
    best known implementation with its cause and issue, what slipped and why, the
    decisions changed, the reviews with their must-fixes, line coverage per crate
    (`cargo llvm-cov nextest --profile coverage`), and the source and test lines per crate
    (`tools/count_lines.py`), as a record and never a target. Then the official runs, if
    the milestone publishes a number. Summarize the report for the owner.
