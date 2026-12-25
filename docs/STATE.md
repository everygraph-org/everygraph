# State of the project

Read this first. It says where the project is now; it is not a journal: what was merged
is in `git log`. Replace what is no longer true, in at most one commit per tick.

## Where we are (2026-12-25)

- **Repository** `everygraph-org/everygraph` (public). `dev` is the fast default branch;
  `main` is the verified branch (`CLAUDE.md` § 2).
- **F1 is closed** (`docs/reports/F1.md`). **F2 is running**: its lanes and the order of
  their blocks are in `docs/ROADMAP.md`, "F2's lanes"; `tools/status.py --ready` lists the
  ready issues, bugs first. F3 and F4 run beside it where their crates are free.
- **The plan is only on GitHub**, cited by number (`docs/research/issue-names.md` has the
  old names). The rules, the role files and the merge scripts are new since #964: this is
  the first session that starts with them.
- **Finished before the lanes start again:** representations by declaration (#584), most
  of the freed small blocks (#916), what decompresses an input is reserved (#953), the
  text reader's long search and no refusal after the plan (#961), shorter tests and CI
  (#958), the oracle's nightly suite (#965, #971), the determinism grid (#899).
- **The memory model is closed** (ADR 0035 as amended by #949; `design/DECISIONS.md`,
  2026-12-10): the engine's ledger is exact; the reserve has the fixed part and two
  kernel terms (the page tables, the page cache's index by read mode with the session's
  `left`); a kind of kernel memory gets a term only when it grows with the data and has
  killed a run, at its budget or under its tight limit. The matrix decides by no OOM, the
  process within its budget, and a tight-limit second run of each cold cell of the
  planner's choice; refusals, forced in-memory, other thread counts and default cells run
  warm.
- **This host's work area** is `~/everygraph-work/` (`data/`, `scratch/`, `merge-wt/`,
  `library/`), named in `.env.local` and the user settings.

## In flight

- **Four lanes,** each started by `tools/start.sh` (its `--list` says what each holds; the
  worktree is `wt-` and the branch's name, in the scratch space):
  - `916-freed-small-blocks-are-not-kept`: the last box of #916 (xhigh). It holds core and
    the engine: the Engine lane's block 2 (#440) starts when it is in review.
  - `702-an-ingest-its-plan-admits-completes` (draft #978): the rest of #702 and the
    callers' boxes of #836. Its last commit, which deletes the unreserved readers, and the
    box on the most threads need files of the engine: it gets them when #916 is in review,
    and merges second. #33 follows it.
  - `82-wheels-two-stable-abi-wheels-per` (draft #976): #82.
  - `461-egmap-reader-and-writer-brought-to`: #461, on the text of ADR 0037 (#975).
- **Pull request #973:** the previews that #440, #833 and #837 wait for
  (`design/preview/operations.md`, O1 to O7). It waits for the owner's eyes; then the
  chosen forms get their rows in `design/DECISIONS.md` there, and it merges.
- **In the long-run queue,** each on `dev` as it is when the job starts: the build cells of
  the matrix (running), `tier release`, and the k-core cells. The build cells of
  dblp-author-paper and osm-italy-2026-01 at their smallest budgets tick the first open
  box of #916. `sizes` is green at 06dffe86f.
- **Waiting for GitHub:** #914 (no-OOM sizes) and the fifth box of #916 close on a green
  run: the last red one, on 69e4baf5f, failed only the long search that #961 fixed, and a
  run on 445bcced2 started on 2026-12-25 at 01:30. The oracle's nightly box of #866 is
  ticked with the time of its first green run (51684839321 on 1a84ef788 runs).

## Next

1. **The fix lane of #916 comes first,** then the review of its pull request: a mapped run
   can be killed at a budget that the planner names. The box has the figures and the
   command.
2. **Beside it the first themes,** each finished before the next on its files:
   Engine block 2 (#440 with #719 and the boxes of #641), the critical path; Ingest (the
   rest of #702, then #33 with the rest of #836); Packages (#82); and the map's format:
   #969 (documents), then #461. After them the Command line's block 1 (#837 with #833),
   Storage's blocks 2 and 3 (#566 with #442, #446 with #41) and the documents (#569).
3. **After the previews' approval** (#973): #440's public names, the boxes of #833 and #837
   that wait on O4 to O7.
4. **Ingest's memory:** Friendster builds with 4.42 GB in 256 s on 16 threads, and the
   end of the build sets that figure; its `.events` section written in parts would need
   about 1.6 GB (estimate; #439).
5. **The pre-release goes out before F2 ends** (#450), when the issues it waits for close.
6. **The viewer is general** (the owner, 2026-12-24): a diagnostic tool for any graph. The
   engine, its runs under stress and its speed come first; then the map's base, then one
   feature at a time. The order is decided: the `map` command (#722) once the tiles (#69)
   and the viewer's core (#71) are built, then the freeze (#459), then the export (#75).
7. **Scratch:** the reference runs' directory (112 G) stays for F2's official window,
   `audit/ingest-partial` for #866, and `plan-snapshot` (the issues before the plan moved
   to GitHub) until F2's close. The runner of the long-run queue was started from the
   worktree `wt-f2-67-plan-on-github-short-rules`: remove it once the queue is empty.

## Announced, to be done in a later session

- The pre-release (#450): on TestPyPI first, then on PyPI and crates.io,
  when the issues it waits for close (announced on 2026-12-24).
- New repositories of `everygraph-org` (ADR 0036): `everygraph-bench` and the private
  `everygraph-research` at the F2 close. `everygraph-site` exists (private, 2026-12-09).

## Waiting on the owner's hands

- A TestPyPI project with its trusted publisher (the pull request of #82 will say what to set).
- The site at everygraph.org (repository `everygraph-site`): Vercel's free plan does not
  deploy from a private repository of a GitHub organization, so the owner first makes the
  repository public (or takes a paid plan), then imports it and adds the domain with its
  DNS records. PyPI's request for the organization's URL need not wait for the site: the
  page of `everygraph-org` on GitHub may do.
- The choices O1 to O7 of #973.
- Accounts with 2FA on PyPI, crates.io and npm, and trusted publishers, at the first
  release (the names are reserved as 0.0.0 placeholders).
- A trademark professional (#122).
- The registries' organizations: npm `@everygraph` created and the PyPI Organization
  `everygraph` requested (2026-12-09; PyPI approves by hand). At the first release:
  `everygraph` into each, the crates.io team, trusted publishers (#841).
- REPORT § 10: multi-socket servers for a day, a run script on the owner's laptop, a
  slow drive, the colour rule of the map (preview first), RAPL access, a second
  release-rights holder (D-20).
