# State of the project

Read this first. It says where the project is now; it is not a journal: what was merged
is in `git log`. Replace what is no longer true, in at most one commit per tick.

## Where we are (2026-12-29)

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

- **The blocks before the trial of the package** (`docs/ROADMAP.md`, "The queues"): a pull request
  takes one mechanism from every issue that has some. At least two of the four themes are of these.
  - *A budget that is named always works* (#298, #874, #1022, #1027; `everygraph-engine`): the first
    pull request is what a plan counts, the second the strong components, Python and #874. One heap
    test of the ingest fails now and then: a build holds 17 to 34 KB that nothing reserved while
    it copies the dictionary. The cause is sought there.
  - *Text and identifiers* (#1142, then #984; `everygraph-ingest`), draft PR #1180.
  - *Results and options*: #1024 is done. Next is #1178 (`everygraph-kernels`): `degrees` in each
    direction, and an error that names its file.
  - Then *columns and values* (#839, U+FFFD of #837) when #1170 is in, #1025, and #450 with #852.
- **#1141** (`everygraph-format`), PR #1170: a damaged file never gives a number. Each block of 4 KiB has its
  XXH3-64, checked before it is used; the format goes to 0.2, so the files of `data/` are built
  again after the merge (`tools/matrix.py rebuild`; twitter-2010 and sk-2005 by
  `scratch/window/again3.py`: the text of sk-2005 with its 14 lone nodes is in `window/again3`).
  One round of fixes (2 must-fixes: `verify` calls a file that lost a commit intact, and a function of
  Python raises an error of no public class), then the check of the fixes and one hosted run.
- **#1047** is open for its box of mutants only; then #1124, the two bugs of the map.
- **#838** is open for one time only (strong components), a `time` job of the queue.
- **#866:** the slow tests, which set the length of every gate, when their crates are free.
- **#1134** (its rule is in `dev`): com-friendster at three budgets is measured
  (`scratch/lane1134/friendster2`; the reads follow the model, the hash is that of the run in
  memory). The times are not: the host was busy, so they run again alone. twitter-2010 holds 29 GB
  and is stopped after 22 runs. Both are `time` jobs of the queue (`scratch/lane1134/again/`), which
  start by themselves when nobody works.
- **Kernels, map and groups** (#670, #438, #1124, #455) start only when those blocks cannot use the
  place, but for a bug.
- **The graph files of `data/`** are all in the format of #1154. The old ones are in
  `scratch/lane1134/data-old`, for the two `time` jobs of #1134.
- **The long queue** (`tools/longrun.sh`, the unit `everygraph-queue`; `scratch/longrun/queue` and
  `results.txt`): `sizes` and three `time` jobs. On 28 December `matrix
  validation` (875 cells), `sizes` and the planner's builds were green. The mutants of the map are
  done: 433 missed of 5,806, in a comment of #1047.
- **Red:** nothing of ours. `main` moves after the first green run on `dev` that has #1174. GitHub gives
  the macOS job no machine now and then (#1177).

## What a session must know

- **Memory of a lane:** 12G for a build, 16G for its gate, 20G for the merge gate. When the compile
  cache holds nothing of a change, `everygraph-community` takes 3.4 GB in each of three forms at
  once. The cache's server is the unit `everygraph-sccache`: when a command has started it, it
  compiles inside that command's limit (`scratch/window/sccache-own.sh` moves it). The crate with the feature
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
