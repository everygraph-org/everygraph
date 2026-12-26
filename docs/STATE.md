# State of the project

Read this first. It says where the project is now; it is not a journal: what was merged
is in `git log`. Replace what is no longer true, in at most one commit per tick.

## Where we are (2026-12-26)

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

- **No code lane is open, by the owner's word (2026-12-26):** the project is put in order
  first. Code starts again only when the owner writes that it does, which is expected in
  the night of 26 to 27 December. Until then a tick only reads: a red CI run is repaired
  without asking; for a red long-run result, write to the monitor session which it is and
  its probable cause, before a fix.
- **The monitor session** ("Pianificazione F2 e sviluppo F4 Everygraph", on this host)
  answers for the owner (the owner's word, 2026-12-25). Visibility, publications, payments,
  credentials and permissions stay with the owner alone.
- **The plan of the engine first is #1044, a draft.** The issues are already changed; the
  pull request has the order of the work and waits for its last part, the speed themes. The
  monitor writes that part, the third of its document PIANO, from its studies in
  `scratch/monitor-newuser/speed/` (the document is beside them). Then, in the same pull
  request: the issues of the speed themes, their lane in the tables of the roadmap, the
  merge. The studies are evidence only, until what they found is in the issues. The limits
  on that lane: the speed of the text reader is an issue of its own after #632; the kernels
  that use `edge_map/` start after #719; a gain at 16 threads is protected by a count;
  times at 1 to 32 threads need a window with no lane.
- **The owner's words of 2026-12-26** are in the issues and in #1044: the trial of the
  engine is made by the owner and the monitor session, by profiles (#450); the publication
  is #1045, frozen until the owner speaks of it, and nothing waits for it; the first map is
  the product with few functions, its basic choices before its code; an idea not tried goes
  to "Ideas not tried" of its area (#473; the first ones come with the speed part).
- **The first map has its last preview** (`design/preview/style/small-graphs.html`,
  approved). It waits also for #1047: the places of a small graph. The study is finished and the
  choice is in #1047 with its tests (2026-12-26): its lane writes the ADRs first.
- **The plan was read again,** all open issues (#1040): F2's lanes are in two tables, and
  the issues of the first themes stand by themselves, with the words that they need drawn
  (`design/preview/own-data.md`).
- **The long-run queue:** the matrix (validation) on 1942e1eac ended well on 26 December:
  886 cells, no guarantee broken (#525). The next jobs, and what to do with each result:
  - `mutants diff 6c5e415cc` stops at its limit of 12 hours, at 14:32 on 26 December, and
    is written as failed: that is no defect. Copy `missed.txt`, `timeout.txt` and
    `caught.txt` from `scratch/longrun/wt/target/mutants/mutants.out/` to
    `scratch/mutants-6c5e415cc/` before the next mutants job writes over them. The
    survivors become one box for each crate: map and layout #944, ingest #621, engine #933
    or #934, format #936, community #941. The lane that holds the crate does it with its
    first theme. The mutants that were not tried go to the queue again in smaller parts.
    A timeout between 12:02 and 12:05 comes from another load of the host: try it again.
  - **Then the queue is held** for a quiet window of the monitor's measurements:
    `scratch/quiet-hold/hold.sh` has the lock of the queue. No build, gate, merge or agent
    in that time. When the monitor writes that the queue is free, make the file
    `scratch/quiet-hold/release`; without it the hold ends after 3 hours.
  - `mutants crate everygraph-map`: its survivors are a box of #944.
  - `tier release`: green is expected (its one red test needed more time: #1014).
  - `sizes`: a refusal or a kill is a bug of the crate it names, in its lane's issue.
- **What dies with a session and is made again by the next:** the scheduled tick (every
  4 hours in this phase, every hour when code lanes run) and the waits on the queue (one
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

## Next

1. **When the owner says to start again,** the first themes, on separate crates
   (`docs/ROADMAP.md`, "F2's lanes"): #719 (Ctrl-C in Python and the running line), #316
   (the memory of communities), #632 with #282 and #512 (a text file as it is written);
   then #833 with #837, when #719 has merged. Each has its cause, its numbers, its design,
   its crates and its boxes in the issue, and was read by an agent that had only the issue
   and the code (#1041).
2. **After them, the rest of the pre-release's list:** #1021 with #1024, #33 with #1022
   and #1023, #874, #1025, #852; then #450.
3. **The first visible map** beside it, where the crates are free: #71 and #69, then #302,
   #722, and the links of a small graph (#73).
4. **The engine first** (the owner, 2026-12-26): right and inside the memory, then fast from
   common pieces, beside it the algorithms that people look for; then the official
   measurements; then the paper, the announcement and the rich viewer (#1044). The viewer is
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
- A trademark professional (#122).
- The registries' organizations: npm `@everygraph` created and the PyPI Organization
  `everygraph` requested (2026-12-09; PyPI approves by hand). At the first release:
  `everygraph` into each, the crates.io team, trusted publishers (#841).
- REPORT § 10: multi-socket servers for a day, a run script on the owner's laptop, a
  slow drive, the colour rule of the map (preview first), RAPL access, a second
  release-rights holder (D-20).
