# State of the project

Read this first. It says where the project is now; it is not a journal: what was merged
is in `git log`. Replace what is no longer true, in at most one commit per tick.

## Where we are (2026-12-31)

- **Repository** `everygraph-org/everygraph` (public). `dev` is the fast default branch;
  `main` is the verified branch (`CLAUDE.md` § 2).
- **The plan** is in the issues, by milestones that say what a person gets, one issue for one
  theme and one pull request, in the order of `docs/ROADMAP.md`.
- **The memory model is closed** (ADR 0035).
- **This host's work area** is `~/everygraph-work/` (`data/`, `scratch/`, `merge-wt/`,
  `library/`), named in `.env.local` and the user settings.
- **The monitor session** ("Pianificazione F2 e sviluppo F4 Everygraph", on this host)
  answers for the owner (the owner's word, 2026-12-25). Visibility, publications, payments,
  credentials and permissions stay with the owner alone.

## The pace: what is open is finished, and nothing new starts

The owner's word of 30 December in the evening, by the monitor session: the development slows down, then
pauses. There is no date any more. Each theme below is finished in its final form, with its review and its
merge; a lane that ends takes no next theme, and no new agent takes its place.

- **To finish:** #1216 (the layout of a text, #1248), and #722 (the map from the command line, #1250).
- **Then one theme more: no wrong result with nothing said.** One lane, one pull request, after #1216 and #722, on the same
  files: of #839 two columns of one name, a position read by name in the other files of a Parquet folder, and the
  weight 9007199254740993; of #837 `run --out` that writes U+FFFD, and the weights that round to 0 in communities when
  a small graph shows it. What needs the design of the columns of #839 is left out, and the monitor session is told.
- **Not to start:** #839, #837, #1025, #1027, the rest of #298, #1022, #450 and #840, the stages of #1226, and every
  other issue. A theme that shows a need which is new and large stops at a point that is whole, and the monitor session
  is told.
- **A red run, or a wrong result in `dev`, is still repaired at once.** `main` reaches `dev` before the pause.
- **Then what is not good is written again,** code and tests: the owner's word of 31 December, by the monitor session. New
  features stay stopped. No code of it before the baseline, which is what proves that the results, the time and the memory
  are the same or better.
  - Meanwhile, on paper: when the pages of a zone are there, one design page for it says what the zone owns, its types and
    functions, what is deleted, and which tests hold its promises from outside. The monitor session reads it before any code.
  - The first zone is the common base: one place that opens a graph, one driver for an ingest, a call and a map (the phases
    of #1250 are its first user), one planner, typed errors and plans in place of JSON inside. Then from the worst zone to
    the best. A zone is code and tests, and is done when the old form is gone.
  - The defects that the readers find are boxes, tried right after the baseline. The two of the graph file (#1131: a commit can
    be lost after a sync that failed; a damaged newest header block) are then repaired first, in one pull request with a test
    for each. The two of the ledger (#298: the page tables of what is kept; the records of kept results) are repaired in the
    design of the common base.
- **The reading of the code has begun** (31 December), beside the last lanes. Its guide is
  `scratch/monitor-newuser/pausa/READING.md`; the brief of the readers, their pages and the notes are in
  `scratch/window/reading/`, on a fixed tree (`scratch/reading-tree`, 93993b23c). Readers run nothing and change nothing. Part 0
  (the whole) is accepted. Now 6, 7, 8a (core) and 10a (the edge map); then 8b (io), 10b (the kernels), 18, 17, 19, 21 and 22,
  at most four at once; the parts that an open lane touches (1 to 5, 9, 11 to 16) after it is in; 20, and 23 last.
  Tell the monitor session when only the last pull request is left.
- **The baseline** (parts 0, 1 and 2 of `scratch/window/base/RUNS.md`, whose scripts are beside it) runs on one commit where
  `dev` and `main` are the same and green. The monitor session wants only the numbers that change, before the first run.
  In the runs of time nobody compiles or tests; readers stay on the cores 0-7 and 16-23, and stop when the rounds of a run
  differ more than on a quiet host. A fault that is found is a bug box, not a repair: the commit stays. Its part 3 is left
  out: it stays written in #1134 and #455, with the jobs of `scratch/longrun/after-the-pause`.
- **Nothing provisional** (the owner's word, `CLAUDE.md` § 4): what a pull request adds or changes has its final
  form and no known defect or weakness when it enters.
- **No limit on the length of a function,** by a lint or by a list (the owner's word). `CONTRIBUTING.md` has the
  two rules: "One function, one step" and "The best form known today".
- **The host:** at most six agents that compile, one less below 12 GB of free memory or with `cpu some avg300` above
  25 %. Trials and mutants run with `tools/bound.sh --weight idle`. A stacked pull request runs its whole gate only
  after the lower one is merged. The owner sees no partial measurement.

## In flight

- **`main`** is at b49a2f676 (#1256), green on every system. `gate (wasm)` of `dev` was red after #1249, by a program of the
  checks outside the workspace; #1258 repairs it, and `main` moves with the next green run.
- **#1248** (the layout of a text in one form, `text/layout/`) is approved. One last repair is in work, of what the check
  found on its lines: one search for the start of a table. Then it enters.
- **The last theme** (no wrong result with nothing said) is on the branch `839-every-column-of-the-table-reaches`, on top of
  #1248, in local commits: what does not need the files of #1250 is done. The words for a weight that is rounded still say
  "above 2^53", so the branch does not go out before they change.
- **#450:** its first part is in (#1232), and the licences are in the wheels of every system.
- **The previews** of #1027, #839, #837, #1025, #722 and #1022 are in (#1233): `design/preview/`.
- **#722**, the map from the command line: the engine side is in (#1249: a run of communities keeps its levels, a map of a
  graph with weights has a layout). The commands `map` and `open`, the server on 127.0.0.1 and the page inside the program
  (the draft #1250) are in their fix round; its must-fix is that another user could open the map first, by the address in
  the arguments of the browser.
- **The format is 0.3** (#1191). The files of `data/` have 0.2, which `dev` refuses: they are built again once,
  as the first run of the baseline (`scratch/window/again5.sh`, with the program of before in `scratch/rebuild-old`); until
  then a trial on them uses a program of before #1191. The times of the check of the blocks on a quiet host are a
  box of #100: the branch `measure-blocks` and `scratch/blocks-data` stay for it.
- **The map:** the layers and the names of a map are in (#1212), and so is the index of the names (#70, #1230, format 0.4
  of the map file), with the search for a node in the viewer. The file has its final form (#1247, format 0.5).
- **#840:** `everygraph query` with five questions, and the same from Python, is in (#1214, #1238). Its open boxes are
  times and the dictionary kept open for Python.
- **The viewer:** the search by the names of groups and by the identifiers of nodes, the colours and the figure are in
  (#1217, #1230). Now only bugs and what #722 needs.
- **#455 is closed** (#1246): the memory of a level is planned by its largest sub-round (51 bytes a node for 89 on
  com-livejournal). #1209 can start after the pause.
- **The mutants** of the last diff are stopped, and the queue is empty: 11,501 were too many for one run. What they found
  in the engine is in `scratch/window/reading/input-9-mutants.log` (#621).
- **#1125** (the command line to download): the archives and their check are in (#1189, ADR 0045), and
  nothing publishes. Two boxes are left: the attestation, and the words of macOS and of Windows, which a
  person must see.
- **#838** is open for one time only (strong components), one of the timed runs that wait for the pause.
- **#866:** the first part is in (#1206). The slow tests of ingest, engine and community, the inputs of the
  fuzzing and `gate.sh changed` wait for the pause.
- **#1134** (its rule is in `dev`): com-friendster at three budgets is measured
  (`scratch/lane1134/friendster2`; the reads follow the model, the hash is that of the run in
  memory). The times are not: the host was busy, so they run again alone. twitter-2010 holds 29 GB
  and is stopped after 22 runs. Both wait for the pause (`scratch/lane1134/again/`).
- **#438**: the check of growth is in (#1193; the job `growth` of the queue, each day). The limit of the
  memory is stopped, with its first counts in a comment there; the graphs in other orders are in
  `scratch/lane438/g` (20 GB).
- **The graph files of `scratch/lane1134/data-old`** have the format before #1154, for these two
  runs of #1134.
- **The long queue** (`tools/longrun.sh`, the unit `everygraph-queue`; `scratch/longrun/queue` and
  `results.txt`): the mutants of the last diff, 11,501, which would take about six days (#621); the run is stopped before
  the baseline. On 28 December `matrix validation` (875 cells), `sizes` and the planner's builds were green, and `sizes`
  again on the 30th. The mutants of the map are done: 433 missed of 5,806, in a comment of #1047.

## What a session must know

- **`CLAUDE.md` § 4 changed in #1235:** a session that began before it ends at the next quiet point (`CLAUDE.md` § 9).
- **Memory of a lane:** 12G for a build, 16G for its gate, 20G for the merge gate. When the compile
  cache holds nothing of a change, `everygraph-community` takes 3.4 GB in each of three forms at once.
  The cache's server is the unit `everygraph-sccache`: when a command has started it, it compiles inside
  that command's limit (`scratch/window/sccache-own.sh` moves it). The crate with the feature `arms`
  takes 4.7 GB for one compile, and nextest makes two at once. All that runs is under one cap
  (`tools/bound.sh`); on Linux 7.0 the kernel often ends two processes for one (the header of the
  script): look there before this host changes its kernel.
- **The graph files of `data/` are read-only** (`docs/WORKER.md` § 4): a trial works on a
  copy.
- **`main`** follows a CI run on `dev` with a green `ci-ok` at the next merge (`tools/promote.sh`).
  A macOS job that finds no machine is cancelled and leaves `ci-ok` green. Run it again
  (`gh run rerun ID --failed`, once) only when `main` is already at that commit: before, the new
  attempt takes the place of the run that `main` could follow.
- **A release and a freeze are two acts** (`docs/ROADMAP.md`, "A release and a freeze"): no release
  freezes a format or a name. Until the owner says so, a file of another version is refused with
  "build it again", and no reader of an earlier form stays in the code.
- **The shared compile cache can lose its job tokens** when a command is stopped: it then compiles one crate
  at a time while all wait. `python3 -I scratch/window/sccache-tokens.py` says the free ones, and with a
  number gives them back (a box of #866).
- **What dies with a session and is made again by the next:** the scheduled tick (every hour while
  code lanes run, every two hours when nothing waits for a merge) and the waits on the queue.
- **Scratch that stays:** the directory of the reference runs, for the official measurements
  (without the converted graphs: `everygraph-bench run references --prepare-only` makes them
  again), `audit/ingest-partial` (#866), `plan-snapshot` and `plan-apply` (the issues before each
  change of the plan, and its log), `maps-0.2`, `quiet` (scripts and rows of the
  measurements of 25 and 26 December; each result is a comment of its issue), `window` (the
  briefs and the checks of 28 December).

## Next

1. What "The pace" above lists, in the order in which it is ready.
2. `main` at `dev`, then the pause. The order of `docs/ROADMAP.md` stands until the pause changes it.

## Announced, to be done in a later session

- The pre-release (#1045), when the owner says so: on TestPyPI first, then on PyPI and GitHub,
  after #450.
- A new repository of `everygraph-org` (ADR 0036): `everygraph-bench`; #100, #209 and #470 wait
  for it. `everygraph-site` exists (public).

## Waiting on the owner's hands

- **TestPyPI** (#1045, no hurry; the wheels are built and checked by `wheels.yml`, and the upload is
  off): on test.pypi.org a pending publisher (project `everygraph`, owner `everygraph-org`,
  repository `everygraph`, workflow `wheels.yml`, environment `testpypi`); on GitHub the
  environment `testpypi` and the variable `PUBLISH_TO_TESTPYPI` = `true`.
- **A second machine for the official measurements,** or this host alone (#451, #100). Version 0.1
  does not wait for it.
- Accounts with 2FA on PyPI, crates.io and npm, and trusted publishers, at the first
  release (the names are reserved as 0.0.0 placeholders).
- A trademark and a patent professional (#122), when the owner chooses.
- The registries' organizations: npm `@everygraph` created and the PyPI Organization
  `everygraph` requested (2026-12-09; PyPI approves by hand). At the first release:
  `everygraph` into each, the crates.io team, trusted publishers (#1045).
- Hardware for the trials: multi-socket servers for a day, a run script on the owner's laptop, a
  slow drive, access to the energy counters (RAPL).
