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

- **Full pace** (the owner, 27 December, evening): the credits are the owner's concern and hold
  nothing back. So that a sudden stop loses nothing, each lane commits and pushes to its draft
  often. Two aims decide what goes first: the owner's trial of the engine (#450), then the first
  whole map (#73, #1047, #302, #722).
- **Until `scratch/window/rows/free.log` ends with ` done`** (about midnight of 27 December) nobody
  compiles; agents read and write.
- **The lanes of now:** #1078, below; #73 (`wt-73-…`: first the box of the software renderer, as a
  pull request of its own); the sweep (`wt-sweep`), with the repair of `tools/record.py` and the
  platforms run on the branch when a pull request leaves draft.
- **#1049, draft #1078, is the critical path:** it holds the crates that the next lanes need. Part
  2 (every reader takes the lists from the lines) is written and reviewed: the form, the results
  and the reads of damaged bytes held. The rows of the quiet host are in #1049: no kernel and no
  random read loses. One must-fix is open: `gather` and `materialize` of a sparse compressed graph
  hold memory that the budget does not count. After it: three tests, `dev` merged once, the check
  of the fixes by the same reviewer (only the must-fix and the tests). Then, without holding the
  merge, the limit from which the read-ahead works (`are_far`): on lists near each other it costs
  up to 10 %. Its author builds nothing until the trials have ended, and is then resumed. It
  changes the format: after its merge every graph file of `data/` is built again
  (`scratch/window/lines-data.py` does it for 14 graphs in five minutes, with the options of the
  old files).
- **Done today:** #71 (the map is drawn, #1086), the memory of communities (#1080; #316
  closes with the repair of #1117), #833 with most of #837 (the words of a new user, the faithful export,
  #1098). What stays open of #837 and #1024 is one pull request after #1078, on the command line,
  the host and Python. The viewer goes on with #73, its first box first (at rest a software
  renderer draws everything); `scratch/maps-0.2/` has four real maps for it.
- **The free days have a script,** which needs no session: `scratch/window/free.py`, the unit
  `everygraph-free` of the user's systemd, started on 27 December at 19:52. It waits until the host
  is quiet for ten minutes, holds the locks `gate` and `long` for at most 21 hours, and then starts
  the long queue. Its course is `scratch/window/rows/free.log`; each row says the share of the CPUs
  that others used. What it gives, in order:

  | Rows | What they decide |
  |---|---|
  | `window/rows/busy32.txt` | done: the busiest thread at 32 threads has 1.1 to 1.5 times the mean (#316) |
  | `lane-1049/ahead.txt`, `reads.txt`, `kernels.txt` | done: the comment of 27 December in #1049 |
  | `window/rows/sssp.txt` | the box of #670: SSSP before and after #1088, 16 sources |
  | `window/rows/triangles.txt` | the box of #838: triangles on one thread before and after #1088 |
  | `longrun/results.txt` | then the queue: `sizes`, `tier release`, the seeded oracle, the mutants of the map, `matrix validation` (better after #1078), `mutants diff last`; last the times, which hold no merge: `matrix calibration` and `matrix timing` on six graphs, on the branch `measure-lists-v1` (`dev` before #1078) with the graphs of `window/data-v1/` (hard links to the old files), and on the branch of #1078 with those of `window/data-lines/` (does the planner choose worse than the best mode? #476; the two formats at each budget and thread count) |

  A first look at `matrix timing`, on a loaded host: with little memory the planner sometimes
  takes for `wcc` a mode up to 1.6 times slower than the best; the rows of the free days say it.
- **The quiet window of 27 December is done** (`scratch/window/`): the tables of communities,
  the lists in lines (faster than version 1 everywhere) and the kernels of #1088 are decided.
  Friendster's communities end at 1 thread (985 s) and at 16 (113 s) with the same result.
- **Red: the nightly comparison of speed on 0142c07d6** (#1096): a counter in a loop on one
  thread, repaired by #1080; the nightly run closes it.
- **Red: macOS on `dev`** (#1117): the product is right, a test asks for too much where a page has
  16 KiB. The repair is a commit of the local branch `1117-the-smallest-budget-on-every-page`
  (`scratch/wt-1117`), which holds the last figures of #316 too. When the trials of the free days
  have ended: push it, run the platforms on it, merge it; `main` moves after that. It has the
  repair of two tests that fail on Windows too (#1118).
- **All that runs is under one memory cap** (#1101): `tools/bound.sh LIMIT COMMAND…`, a slice with
  4/5 of the host's memory. On Linux 7.0 the kernel often ends two processes for one (the header
  of the script): look there before this host changes its kernel. The server of the shared compile cache is a service in it, on the
  lanes' half of the cores. Until 14:40 of 27 December it ran on the queue's half: times taken
  there beside lanes that compiled, before that hour, prove nothing close to 1 (the repeats for
  #1088 are boxes of #670 and #838).
- **A merge gate goes before the lanes' work** (`tools/merge.sh`, #1082), and a pull request that
  GitHub would refuse is a `conflict` before the gate.
- **The graph files of `data/` are read-only** (`docs/WORKER.md` § 4): `run` keeps its result
  in the graph's file, and a later timing would read it. A trial works on a copy.
- **What `run` says and leaves in the file is decided** (`design/DECISIONS.md`, 2026-12-27):
  the words are in (#1098); `--no-keep` and `compact --drop-results` are #1079.
- **`tier release` is green** on b3c67df38 (1,667 tests), after the repair of the mutants'
  build directory (#1067): the red tests of 26 December were the tool's. The
  seeded oracle is green too (af90ff49e).
- **The monitor session** ("Pianificazione F2 e sviluppo F4 Everygraph", on this host)
  answers for the owner (the owner's word, 2026-12-25). Visibility, publications, payments,
  credentials and permissions stay with the owner alone.
- **The plan of the engine first is in the roadmap** (#1044): the order of the work, the
  classes of a finished piece, and the speed themes with their place in the lanes. The
  studies behind them are comments of #1038, #438, #1052 and #439.
- **#1049, the form of the short lists, is decided:** the adjacency in lines of 48 nodes (ADR
  0042, #1068), by the monitor session's measurement, whose rows are in `lab/lines/`. The
  specification is a comment of #1049. The components, the community orders and the triangles
  of #838 come after it, with #438.
- **The owner's words of 2026-12-26** are in the issues and in the roadmap: the trial of
  the engine is made by the owner and the monitor session, by profiles (#450); the
  publication is #1045, when the owner says so, and nothing waits for it; the
  first map is the product with few functions, its basic choices before its code; an idea
  not tried goes to "Ideas not tried" of its area (#1048, #1055 to #1058).
- **A release and a freeze are two acts** (the owner, 2026-12-26; #1060; `docs/ROADMAP.md`,
  "A release and a freeze"): no release freezes a format or a name. The freeze is #273 and
  #465, when the owner says so, and nothing waits for it; #459 holds the last choices of
  `.egmap` alone. Until then a file of another version is refused with "build it again"
  (#1023), and no reader of an earlier form stays in the code.
- **The edges of the map are decided** (the owner, 2026-12-26; #1065, #1066): links have
  levels of detail as nodes have (ADR 0040), and a default or an option is chosen by the
  rule of ADR 0039. New:
  #1061 (a link as an object), #1062 (a figure without a browser), #1063 (pictures and
  viewers compared) and #1064 (the site), the last two `later`. #312 is a trial inside F4 that
  its close does not wait for.
- **The content of a tile is decided** (ADR 0043, #1071): from far a region has the names of
  its main members, a tile leaves nothing out, the viewer computes the zoom of a link. The
  builder follows it (`docs/spec/egmap.md`). The patent note has only facts, and #122 stops nothing.
- **The preview of the links is approved** (`design/preview/style/links.html`, #1070): of equal
  links the shorter comes first. `scratch/links-preview/` has
  the exporter of the page's data.
- **The places of a small graph** (#1047) come before the first map: the study is finished and
  the choice is in the issue with its tests; its lane writes the ADRs first.
- **The plan was read again,** all open issues (#1040): F2's lanes are in two tables, and
  the issues of the first themes stand by themselves, with the words that they need drawn
  (`design/preview/own-data.md`).
- **The long-run queue** (`scratch/longrun/results.txt`): the matrix (validation) on
  1942e1eac ended well (#525). The mutants of the day are test gaps, not defects, each a box
  that the lane of the crate does with its first theme: 185 of `mutants diff 6c5e415cc` in
  #621, #933, #934, #936 and #941, and 68 of `mutants crate everygraph-map` on 6dfa835ac in #944. The
  crate runs again in four parts on the code of #1081. `sizes` is green.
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

1. **Now:** the repair of #1117 and #1118 with #316; #1078, then `data/` built again.
2. **When #1078 is merged, three lanes together:** the engine and the command line (#1021 with
   #1024 and the two boxes of #837, then #874); the ingest (#1050, then #33 with #1022 and #1023,
   then #1025); the communities and the map (#302, then #1047, then #722). In the viewer, after
   #73: #1032, and #72 after #70.
3. **Small, when a place is free:** #852, the quick start of the README (#450), the limit of
   `are_far` (#1049), #1079. The speed themes go on in the same lanes (`docs/ROADMAP.md`, "The
   speed themes"), and #450 closes the list.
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
- A trademark and a patent professional (#122), when the owner chooses.
- The registries' organizations: npm `@everygraph` created and the PyPI Organization
  `everygraph` requested (2026-12-09; PyPI approves by hand). At the first release:
  `everygraph` into each, the crates.io team, trusted publishers (#841).
- REPORT § 10: multi-socket servers for a day, a run script on the owner's laptop, a
  slow drive, the colour rule of the map (preview first), RAPL access, a second
  release-rights holder (D-20).
