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
  the page tables of the kept blocks counted (#988), an ingest that takes the most threads
  its budget holds (#1001), the map tree with hard bounds and exact
  measures (#63), the reader and writer of the map file (#461), an admitted build that
  completes at its named budget (#978), the weight of a pair in every operation (#987),
  the graph's identity over the counts of its pairs (#996), a weight column read whole on
  both surfaces (#1003), the layout of the map tree under a budget (#999), no
  wrong graph in silence from identifiers with a zero first, Matrix Market and two kinds
  of node (#1012), what a run cannot write or keep said before the work (#1011),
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

- **The pace.** The weekly credits come back in the night between Saturday 26 and Sunday
  27 December 2026; on the evening of 25 December they are near their end. Nothing new
  starts before: no lane, no agent, only what turns red. The coordinator ticks every four
  hours.
- **#1018** (Windows does not shorten a file that is mapped, so a failed write leaves
  bytes that nobody reads; it closes #1016 and #1017): it is tried on a hosted Windows
  machine, which also runs the 622 tests that the red run left out, and merges when that
  is green. Then the push run on `dev` must be green on every platform: the last green one
  is 730602c18, where `main` is.
- **The trial of `dev` as a new user** (25 December; its words are in
  `design/preview/first-use.md`): U1 to U5 are built (#1011, #1012), and the monitor
  session tried them again with success. U6 (#444) and U7 (#833) are not built.
- **The long-run queue** runs through the night: the matrix (validation), the mutants of
  the diff since 6c5e415cc and those of `everygraph-map` (with the layout of #67), the
  tier `release` again (its one red test needed more time: #1014), and the no-OOM sizes. A
  mutant of the map's crate that survives becomes a box of #944, and of the layout, of
  #67.
- **The planner's tests on builds** take twice the time since #1001: two limits went up
  (#1014, #1015), and the tests themselves are a box of #866.
- **The graph files of the data root** were built again on 25 December, because those of 1
  December had no identity and kept no result. `ldbc-*` and `sk-2005` stay as they were:
  no source that ingest reads.
- **`main`** follows a CI run on `dev` with a green `ci-ok` at the next merge
  (`tools/promote.sh`). A macOS job that finds no machine is cancelled and leaves `ci-ok`
  green: never run it again by hand, because the new attempt takes the place of the run
  that `main` could follow.

## Measured on the quiet host (2026-12-25, on 58542dc38)

Exploratory: they do not replace the official window (#451). Each result is a comment of
its issue, and what it found is a box.

| What | Issue | In short |
|---|---|---|
| Today against the F1 close | #451 | Four losses, each with its cause: communities on directed graphs (#259: the ledger's lock, repaired by #1011, and the tasks of the quotient), components (#444: PR #890), triangles (#933: where the code lies in the binary, 11 %), small ingests (#439: the sample of the plain copy) |
| Against the best programs | #451, #670 | k-core first on most graphs; PageRank, BFS, components and SSSP 1.05 to 3 times the best; triangles on a road graph 12.6 times |
| SSSP on roadNet-CA | #670 | 3 times GAP at 16 threads: too many rounds (a trial gives 36 → 23 ms), and threads on two L3 caches, where 16 are slower than 8 |
| Friendster with 8 GB and 4 cores | #259, #444, #472 | All within the limit; communities refused also with 64 GB (158 GB asked, about 38 used), k-core reads its file 23 times, triangles have no way on disk |
| Ingest at two budgets | #439 | Friendster's gzip in 214 s at 4.5 GB, 159 s at 24 GB; the disk estimate is low on text identifiers |
| Parquet against DuckDB | #33 | 2.6 to 4.6 times slower |
| k-core on forest-26 | #444, #670 | 2 s; but under a hard limit below 1.6 GB it reads its file again and again and does not end |
| Friendster's map | #280, #67, #41 | Tree and layout are built; storing the tree needs more than 50 GB |
| The map's precision | #308 | Holds to about 10^9 nodes, by extrapolation |

## Next

1. **When the credits are back,** two lanes at once: **the memory that the plan of
   communities asks for** (#259, the first box) and **Ctrl-C in Python** (#719, the first
   box, with its design; alone and before if it changes a public signature of `par.rs`).
   Then the other losses, whose causes are found: the tasks of the quotient (#259),
   components (#444: the first run samples again in memory), the rounds of SSSP (#670),
   the hot loops (#933), small ingests (#439). Then the name of the input in the `.eg`
   without its path (#936, a format change), the wrong words (#833), the warning about a
   file that is read again and again (#444), and #282 (columns by position,
   `--skip-invalid`). Then **the rest of #440,** the critical path: the new operations
   (`distances`, `reach`, `eigenvector`, k-hop), the column that `--top` ranks by,
   `UnknownNode`, the matrix cells, and #641. Then the rest of #719.
2. **Beside it,** each finished before the next on its files:
   - Ingest: #33 with #632, then #984.
   - Storage: #566 with #442, and the box left of #916 on blocks below a page.
   - The Command line's block 1: the rest of #837 with #833
     (`export` writes one row for each stored edge, a correctness finding).
   - The map: the open boxes of #944, the store of the tree in one scan (#280), which
     Friendster's map waits for, then the tiles (#69).
3. **The forms that these need are decided** (#973): `design/preview/operations.md`, O1 to
   O9, and `design/preview/node-types.md`, K1 to K5, with their rows in
   `design/DECISIONS.md`. What the engine represents and what stays outside is ADR 0038.
4. **Ingest's memory:** Friendster builds with 4.42 GB on 16 threads, and the
   end of the build sets that figure; its `.events` section written in parts would need
   about 1.6 GB (estimate; #439).
5. **The pre-release goes out before F2 ends** (#450), when the issues it waits for close.
6. **The viewer is general** (the owner, 2026-12-24): a diagnostic tool for any graph. The
   engine, its runs under stress and its speed come first; then the map's base, then one
   feature at a time. The order is decided: the `map` command (#722) once the tiles (#69)
   and the viewer's core (#71) are built, then the freeze (#459), then the export (#75).
7. **Scratch:** the reference runs' directory (112 G) stays for F2's official window,
   `audit/ingest-partial` for #866, and `plan-snapshot` (the issues before the plan moved
   to GitHub) until F2's close.
   `lane67` (graph files with their trees and layouts) and `friendster-map/graph.eg` serve
   the map's lane; `quiet/` has the scripts and the rows of the measurements.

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
