# State of the project

Read this first. It says where the project is now; it is not a journal: what was merged
is in `git log`. Replace what is no longer true, in at most one commit per tick.

## Where we are (2026-12-27)

- **Repository** `everygraph-org/everygraph` (public). `dev` is the fast default branch;
  `main` is the verified branch (`CLAUDE.md` § 2).
- **F1 is closed** (`docs/reports/F1.md`). **F2 is running**: its lanes and the order of
  their blocks are in `docs/ROADMAP.md`, "F2's lanes"; `tools/status.py --ready` lists the
  ready issues, bugs first. F3 and F4 run beside it where their crates are free.
- **The plan is only on GitHub**, cited by number (`docs/research/issue-names.md` has the
  old names).
- **Finished in F2's lanes:** representations by declaration (#584), most
  of the freed small blocks (#916; what is left on Windows is a box of #852), a call's
  whole reserve held from its admission (#979),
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

- **The code starts again in the night of 26 to 27 December** (the owner left the hour to the
  monitor session): when the measurement of #1049 is over, the first lanes start, each in the
  worktree that `tools/start.sh --list` names: #719, #316, #632 (with #282 and #512), #69
  and #71. At most 6 agents that compile, 4 while a job of the queue holds 24 GB or more; no
  lane is added while less than 12 GB of memory are available, or while `some avg300` of
  `/proc/pressure/cpu` stays above 25 %.
- **Before them, the tool of the mutants:** `mutants diff` left a mutated `everygraph-kernels`
  in the build directory of the queue, and `tier release` on ecc7f9fe8 took it as fresh: 12
  of 1,667 tests red, all on weights, none of them a defect of the product. The repair gives
  the mutants a build directory of their own (`scratch/mutants-fix/` until its pull request);
  then the queue's `target/debug` is removed and `tier release` runs again on the new `dev`.
  A red test that is not #1014's goes before everything.
- **The monitor session** ("Pianificazione F2 e sviluppo F4 Everygraph", on this host)
  answers for the owner (the owner's word, 2026-12-25). Visibility, publications, payments,
  credentials and permissions stay with the owner alone.
- **The plan of the engine first is in the roadmap** (#1044): the order of the work, the
  classes of a finished piece, and the speed themes with their place in the lanes. The
  studies behind them are comments of #1038, #438, #1052 and #439.
- **#1049, the form of the short lists, is an open choice:** new bytes (A), or a better
  reader of today's (B). The monitor session measured both in the night of 26 December and
  writes the choice with its table; it goes in #1049, and its lane writes the ADR from it. No
  other theme waits for it but those that name it.
- **The owner's words of 2026-12-26** are in the issues and in the roadmap: the trial of
  the engine is made by the owner and the monitor session, by profiles (#450); the
  publication is #1045, when the owner says so, and nothing waits for it; the
  first map is the product with few functions, its basic choices before its code; an idea
  not tried goes to "Ideas not tried" of its area (#1048, #1055 to #1058).
- **A release and a freeze are two acts** (the owner, 2026-12-26; #1060; `docs/ROADMAP.md`,
  "A release and a freeze"): no release freezes a format or a name. The freeze is #273 and
  #465, when the owner says so, and nothing waits for it; #459 holds the last choices of
  `.egmap` alone. Until then a file of another version is refused with "build it again"
  (#1023, #69), and no reader of an earlier form stays in the code.
- **The edges of the map are decided** (the owner, 2026-12-26; #1065, #1066): links have
  levels of detail as nodes have (ADR 0040), and a default or an option is chosen by the
  rule of ADR 0039. #69 is whole again: its first pull request is the arrays of the edges in
  `docs/spec/egmap.md` § 5.3 with both readers. #71 has a layer of links for each depth. New:
  #1061 (a link as an object), #1062 (a figure without a browser), #1063 (pictures and
  viewers compared) and #1064 (the site), the last two `later`. #312 is a trial inside F4 that
  its close does not wait for.
- **The content of a tile waits for a study** of the monitor session (#69, "One stage
  waits"); the rest of #69 does not. With its result, one pull request of documents: the
  study's rows, and the patent leaves the reasons of the design. The owner's word (26
  December): the best choices for the product, and the patent is for the owner, later. So ADR
  0040 loses "No quota of nodes by importance…" and each form that it chooses for the
  patent, `docs/legal/patent-check.md` keeps only facts (those in #122's comment too), and
  #122 stops nothing.
- **To do before the code of #73:** the preview `design/preview/style/links.html`, which the
  monitor session approves. Its views are the first box of #73; `scratch/links-preview/` has
  a copy of the study's drawing code, an exporter not yet run and the interpreter to use
  (its README). The page takes the place of L1 to L4 of `small-graphs.html`, which are then
  removed.
- **The first map has its last preview** (`design/preview/style/small-graphs.html`,
  approved; its L1 to L4 are replaced by ADR 0040). It waits also for #1047: the places of a small graph. The study is finished and the
  choice is in #1047 with its tests (2026-12-26): its lane writes the ADRs first.
- **The plan was read again,** all open issues (#1040): F2's lanes are in two tables, and
  the issues of the first themes stand by themselves, with the words that they need drawn
  (`design/preview/own-data.md`).
- **The long-run queue** (`scratch/longrun/results.txt`): the matrix (validation) on
  1942e1eac ended well (#525). The mutants of the day are test gaps, not defects, each a box
  that the lane of the crate does with its first theme: 185 of `mutants diff 6c5e415cc` in
  #621, #933, #934, #936 and #941, and 148 of `mutants crate everygraph-map` in #944. `sizes`
  is green. Next: `tier release`, as above.
- **What dies with a session and is made again by the next:** the scheduled tick (every
  hour while code lanes run) and the waits on the queue (one
  that ends when `scratch/longrun/results.txt` has a new line).
- **Communities on Friendster are measured** (#316, its table): the plan asks 158 GB on 16
  threads and the run holds 33; on one thread 104 and 26. Both runs end on 64 GB.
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
| Against the best programs | #451, #670 | k-core first on most graphs; PageRank, BFS, components and SSSP 1.05 to 3 times the best; triangles on a road graph 12.6 times. These are the kernels on raw arrays: the product decodes compressed lists, and on graphs of short lists (roads, web) it is slower (#451) |
| SSSP on roadNet-CA | #1038 | 3 times GAP at 16 threads: too many rounds (a trial gives 36 → 23 ms), and threads on two L3 caches, where 16 are slower than 8 |
| Friendster with 8 GB and 4 cores | #316, #1021, #472 | All within the limit; communities refused also with 64 GB (158 GB asked, 33 held), k-core reads its file 23 times, triangles have no way on disk |
| Ingest at two budgets | #439 | Friendster's gzip in 214 s at 4.5 GB, 159 s at 24 GB; the disk estimate is low on text identifiers |
| Parquet against DuckDB | #1026 | 2.6 to 4.6 times slower |
| k-core on forest-26 | #1021, #670 | 2 s; but under a hard limit below 1.6 GB it reads its file again and again and does not end |
| Friendster's map | #280, #41 | Tree and layout are built; storing the tree needs more than 50 GB |
| The map's precision | #308 | `.egmap` 1.x keeps one f32 frame (at most 2^32 nodes); Friendster confirms it later |
| Memory of communities | #316 | Four graphs: the plan declares 3.3 to 13 times what the run holds; the tables of a worker and the quotient graphs are most of it |

On 26 December, on the same quiet host, the product as a user runs it (the graph file) against
GAP at 16 threads: PageRank 0.97 to 3.4 times, components 2.0 to 2.7, BFS 3.1 to 4.8,
triangles 0.97 to 11, the worst always on the road graph (a comment of #451). The widest gap is
the ingest: kron-25 in 33.3 s, 25.9 with the parts of #1050, and 4.6 in a prototype that does
less (#439).

## Next

1. **The first themes,** on separate crates (`docs/ROADMAP.md`, "F2's lanes"): #719 (Ctrl-C
   in Python and the running line), #316 (the memory of communities; its part in `par.rs`
   when #719 has merged), #632 with #282 and #512 (a text file as it is written; its
   options and words when #719 and #833 have merged or are in review), and #69 (the tiles of
   the map, its arrays of the edges first); then #833 with #837, when #719 has merged. Each
   has its cause, its numbers, its design, its crates and its boxes in the issue.
2. **After them, the rest of the list of #450,** with the speed themes in the same lanes
   (`docs/ROADMAP.md`, "The speed themes"): #1050 after #632 and before #33; #1038 with #838
   after #719; the tasks of `par.rs` (#316) after #719. Then #1021 with #1024, #33 with #1022
   and #1023, #874, #1025, #852; then #450.
3. **The first visible map** beside it: #71, which compiles no Rust, waits for no lane and
   starts with its ADR, which the coordinator reads before the code,
   #1047 after #69 and #316, then #302 (after it #1059, one stored form of every result) and
   #722, with the links at every zoom (#73, after its preview).
4. **The engine first** (the owner, 2026-12-26): right and inside the memory, then fast from
   common pieces, beside it the algorithms that people look for; then the official
   measurements; then the paper, the announcement and the rich viewer. The viewer is
   general, a diagnostic tool for any graph, one feature at a time.
5. **Scratch:** the reference runs' directory (112 G) stays for F2's official window,
   `audit/ingest-partial` for #866, and `plan-snapshot` (the issues before the plan moved
   to GitHub, and those before 26 December) until F2's close. `lane67` (graph files with
   their trees and layouts) and `friendster-map/graph.eg` serve the map's lane; `quiet/`
   has the scripts and the rows of the measurements, `plan-apply/` the log of each change
   of the plan.

## Announced, to be done in a later session

- The pre-release (#1045), when the owner says so: on TestPyPI first, then on PyPI and GitHub, after #450
  (announced on 2026-12-24; on 2026-12-26 crates.io left it, and goes with
  the Rust interface, #723).
- New repositories of `everygraph-org` (ADR 0036): `everygraph-bench` and the private
  `everygraph-research` at the F2 close; #100, #209 and #470 wait for the first.
  `everygraph-site` exists (public).

## Waiting on the owner's hands

- **TestPyPI** (#1045, no hurry; the wheels are built and checked by `wheels.yml`, and the upload is
  off): on test.pypi.org a pending publisher (project `everygraph`, owner `everygraph-org`,
  repository `everygraph`, workflow `wheels.yml`, environment `testpypi`); on GitHub the
  environment `testpypi` and the variable `PUBLISH_TO_TESTPYPI` = `true`.
- **The domain everygraph.org:** the site is deployed at https://everygraph-site.vercel.app;
  the domain still shows the registrar's parking page until its DNS records name Vercel.
- **A decision, after the ingest's theme:** the number of promise 1 (`docs/DESIGN.md` § 2,
  "about 100 M edges a second"), from the measure of the product (#439).
- **A second machine for the official measurements,** or this host alone, as REPORT § 8.3
  says (#451, #100). The monitor asks.
- **A decision:** is a second holder of release rights a condition of 0.1, as
  `GOVERNANCE.md` says, or does it come after, as the plan has it (#105, #115)?
- Accounts with 2FA on PyPI, crates.io and npm, and trusted publishers, at the first
  release (the names are reserved as 0.0.0 placeholders).
- A trademark and a patent professional (#122; one question more since links have a zoom).
- The registries' organizations: npm `@everygraph` created and the PyPI Organization
  `everygraph` requested (2026-12-09; PyPI approves by hand). At the first release:
  `everygraph` into each, the crates.io team, trusted publishers (#841).
- REPORT § 10: multi-socket servers for a day, a run script on the owner's laptop, a
  slow drive, the colour rule of the map (preview first), RAPL access, a second
  release-rights holder (D-20).
