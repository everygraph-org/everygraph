# State of the project

Read this first. It says where the project is now; it is not a journal: what was merged
is in `git log`. Replace what is no longer true, in at most one commit per tick.

## Where we are (2026-12-28)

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

## The pace: four themes at once

The owner's word of 28 December, by the monitor session: start again, neither too much nor too
little. One more lane when the host is under half for an hour with work ready; one less when the
tests of a lane take twice as long, below 12 GB of free memory, or with `cpu some avg300` above
25 %. The owner sees no partial measurement: the work of the plan comes first, and the full
comparisons once, at the end (#100).

## In flight

- **#1047** (`everygraph-map`): small graphs look like what they are. After it #1124.
- **#33** (`everygraph-ingest`), PR #1155: Parquet, whole; one round of fixes
  (7 must-fixes: valid files refused, a budget named that did not work, rows lost with no word).
  After it #1025, #984, #439.
- **#1021** (`everygraph-engine`), PR #1160: what a run reads and counts is said; one round of fixes
  (1 must-fix: a budget named to `--fast` did not work). After it #298, then #434.
- **#838** (`everygraph-kernels`), PR #1162: components, strong components, triangles; in review.
  After it #670, #438.
- **#1149** (the viewer), PR #1163: the page of the map; one round of fixes (10 must-fixes).
- **#1134** (its rule is in `dev`): com-friendster at three budgets is measured
  (`scratch/lane1134/friendster2`; the reads follow the model, the hash is that of the run in
  memory). The times are not: the host was busy, so they run again alone. twitter-2010 holds 29 GB
  and is stopped after 22 runs. Both are `time` jobs of the queue (`scratch/lane1134/again/`), which
  start by themselves when nobody works.
- **The next free place** goes to #1141 (`everygraph-format`), then to #1024 when #1160 is in
  `dev`, then to the issues of Data after #33. #455, then #259 (`everygraph-community`), only when a
  place is left.
- **The graph files of `data/`** are built again in the format of #1154 (`tools/matrix.py rebuild`,
  log in `scratch/window/rebuild2.log`). The old ones are in `scratch/lane1134/data-old`, for the
  branches made before it.
- **The long queue** (`tools/longrun.sh`, the unit `everygraph-queue`; `scratch/longrun/queue` and
  `results.txt`): the planner's builds, `sizes`, the mutants. `matrix validation` of 28 December is
  green (875 cells, 5 skipped). The mutants of the map are done: 433 missed of 5,806, in a comment
  of #1047.
- **#866** (the slow tests) is the next work of the tools, when #1160 and #1155 have freed the
  engine and the ingest. A suite run by hand takes its turn now (`tools/suite.sh`).
- **Red:** nothing on `dev`. #1159 is macOS with no machine: close it by hand when a run finds one.

## What a session must know

- **Memory of a lane:** 12G for a build, 16G for a gate. `everygraph-community` with the feature
  `arms` takes 4.7 GB for one compile, and nextest makes two at once. All that runs is under one
  cap (`tools/bound.sh`); on Linux 7.0 the kernel often ends two processes for one (the header of
  the script): look there before this host changes its kernel.
- **The graph files of `data/` are read-only** (`docs/WORKER.md` § 4): a trial works on a
  copy. Those of the validation matrix are built by `tools/matrix.py rebuild`; the five small ones
  with weights or dates from their first files, by `scratch/window/renewed/again.py`.
- **`main`** follows a CI run on `dev` with a green `ci-ok` at the next merge (`tools/promote.sh`).
  A macOS job that finds no machine is cancelled and leaves `ci-ok` green. Run it again
  (`gh run rerun ID --failed`, once) only when `main` is already at that commit: before, the new
  attempt takes the place of the run that `main` could follow.
- **A release and a freeze are two acts** (`docs/ROADMAP.md`, "A release and a freeze"): no release
  freezes a format or a name. Until the owner says so, a file of another version is refused with
  "build it again", and no reader of an earlier form stays in the code.
- **What dies with a session and is made again by the next:** the scheduled tick (every hour while
  code lanes run, every two hours when nothing waits for a merge) and the waits on the queue.
- **Scratch that stays:** the directory of the reference runs, for the official measurements
  (without the converted graphs: `everygraph-bench run references --prepare-only` makes them
  again), `audit/ingest-partial` (#866), `plan-snapshot` and `plan-apply` (the issues before each
  change of the plan, and its log), `maps-0.2`, `quiet` (scripts and rows of the
  measurements of 25 and 26 December; each result is a comment of its issue), `window` (the
  briefs and the checks of 28 December).

## Next

1. Each queue of `docs/ROADMAP.md` in its order; the themes with a bug before any theme of speed.
2. The previews that the ready issues need, in one pull request; the work does not wait for an
   answer on them (the owner's word of 28 December).
3. The owner's trial of the engine (#450) comes before the first whole map (#722).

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
