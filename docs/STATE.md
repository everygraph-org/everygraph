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
  old names).
- **Finished in F2's lanes:** representations by declaration (#584), most
  of the freed small blocks (#916), a call's whole reserve held from its admission (#979),
  the page tables of the kept blocks counted (#988), the map tree with hard bounds and exact
  measures (#63), the reader and writer of the map file (#461), an admitted build that
  completes at its named budget (#978), the weight of a pair in every operation (#987),
  the graph's identity over the counts of its pairs (#996), a weight column read whole on
  both surfaces (#1003), the layout of the map tree under a budget (#999),
  what decompresses an input is reserved (#953), the text reader's long search and no
  refusal after the plan (#961), shorter tests and CI (#958), the oracle's nightly suite
  (#965, #971), the determinism grid (#899).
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

- **The pace.** The weekly credits are nearly spent and come back in the night between
  Saturday 26 and Sunday 27 December 2026. Until then no new theme starts, at most two
  agents run at once, and none while a time is measured. The coordinator ticks every four
  hours. The owner's representative (the monitor session) tries `dev` as a new user on
  Saturday and sends what it finds.
- **One pull request,** `702-an-ingest-its-plan-admits-completes` (#1001; its worktree is
  `wt-` and the branch's name, in the scratch space): the most threads that fit, the
  unreserved readers deleted, the refusals of a weight column in whole messages. It is in
  its fix round: a build that goes on after a stop, and one asked for more threads than
  its budget holds, take fewer threads instead of a refusal. Then the reviewer of its
  first round reads the fixes, and it merges.
- **The run on Friendster** waits for the class `long`, after the mutants of #981: the map
  tree under 32G, its layout, `verify --deep`. Its script and results are in the scratch
  space, `friendster-map/` (`results.txt` ends with `done`). It serves #67, #280, #41 and
  #308.
- **The long-run queue:** the mutants of #981, `sizes`, the matrix (validation), the tier
  `release`, the mutants of `everygraph-map` (with the layout of #67) and those of the
  diff since 6c5e415cc. A mutant that survives beyond the eight that #981 explains becomes
  a box of #941; those of the map's crate are a box of #944, and of the layout, of #67.
- **`main`** follows a CI run on `dev` with a green `ci-ok` at the next merge
  (`tools/promote.sh`). A macOS job that finds no machine is cancelled and leaves `ci-ok`
  green: never run it again by hand, because the new attempt takes the place of the run
  that `main` could follow.

## Measurements on the quiet host

They run between the last merge and the return of the credits: with the queue stopped, the
lock `long` held and no agent at work. The first run of each case does not count. Each
result goes into its issue with the command, the commit and the load of the host. A
measurement that needs more code than a script is skipped, and its issue says why. The
scripts are in the scratch space, `quiet/`.

1. **Today against the F1 close** (a83a9fd24): ingest, PageRank, components, BFS, k-core,
   triangles and communities on a road, a web, a social and a hub graph, 1 and 16 threads,
   the two programs in turn (`quiet/f1_today.py`).
2. **Today against the best programs:** `bench/specs/references.toml` on orkut, web-google,
   roadnet-ca and rmat-20-a570, 1 and 16 threads, with the tools and the inputs of the
   reference runs' directory in the scratch space. GVE-Leiden and NetworKit serve #259. It
   does not replace the official window (#451).
3. **Ingest** (#439): Friendster, twitter-2010, a graph with text identifiers and a gzip,
   each at two budgets; also the estimate of the disk space, 21 GB against 10.5 GB written.
4. **The Parquet reader against DuckDB** on lj (#33).
5. **k-core on forest-26** (#670), whose cells were stopped at 1800 s.
6. **The precision of the map's coordinates** (#308) on Friendster's tree, and the times of
   the layout on lj, orkut, roadnet-ca and web-google.

Cleaning comes after them: say what can go before a large file is deleted.

## Next

1. **When the credits are back, first the rest of #440,** the critical path: the new
   operations (`distances`, `reach`, `eigenvector`, k-hop), the column that `--top` ranks
   by, `UnknownNode`, the matrix cells, and #641. Then #719.
2. **Beside it,** each finished before the next on its files:
   - Ingest: #33 with #632, then #984.
   - Storage: #566 with #442, and the box left of #916 on blocks below a page.
   - The Command line's block 1, when the engine lane frees its files: #837 with #833
     (`export` writes one row for each stored edge, a correctness finding).
   - The map: the open boxes of #944, then the tiles (#69).
3. **The forms that these need are decided** (#973): `design/preview/operations.md`, O1 to
   O9, and `design/preview/node-types.md`, K1 to K5, with their rows in
   `design/DECISIONS.md`. What the engine represents and what stays outside is ADR 0038.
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
   to GitHub) until F2's close. The runner of the long-run queue was started from a
   worktree that is gone: `wt-461-egmap-reader-and-writer-brought-to` is a link to the
   main checkout for it. Remove the link once that runner has ended.

## Announced, to be done in a later session

- The pre-release (#450): on TestPyPI first, then on PyPI and crates.io,
  when the issues it waits for close (announced on 2026-12-24).
- New repositories of `everygraph-org` (ADR 0036): `everygraph-bench` and the private
  `everygraph-research` at the F2 close. `everygraph-site` exists (public).

## Waiting on the owner's hands

- **TestPyPI** (#82; the wheels are built and checked by `wheels.yml`, and the upload is
  off): on test.pypi.org a pending publisher (project `everygraph`, owner `everygraph-org`,
  repository `everygraph`, workflow `wheels.yml`, environment `testpypi`); on GitHub the
  environment `testpypi` and the variable `PUBLISH_TO_TESTPYPI` = `true`.
- **The domain everygraph.org:** the site is deployed at https://everygraph-site.vercel.app;
  the domain still shows the registrar's parking page until its DNS records name Vercel.
- Accounts with 2FA on PyPI, crates.io and npm, and trusted publishers, at the first
  release (the names are reserved as 0.0.0 placeholders).
- A trademark professional (#122).
- The registries' organizations: npm `@everygraph` created and the PyPI Organization
  `everygraph` requested (2026-12-09; PyPI approves by hand). At the first release:
  `everygraph` into each, the crates.io team, trusted publishers (#841).
- REPORT § 10: multi-socket servers for a day, a run script on the owner's laptop, a
  slow drive, the colour rule of the map (preview first), RAPL access, a second
  release-rights holder (D-20).
