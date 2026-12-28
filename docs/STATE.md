# State of the project

Read this first. It says where the project is now; it is not a journal: what was merged
is in `git log`. Replace what is no longer true, in at most one commit per tick.

## Where we are (2026-12-28)

- **Repository** `everygraph-org/everygraph` (public). `dev` is the fast default branch;
  `main` is the verified branch (`CLAUDE.md` § 2).
- **The plan** is in the issues, by milestones that say what a person gets, one issue for one
  theme and one pull request. All their texts were written again on 28 December, but those of
  #1050, #61 and #1134, whose texts are written when their pull requests are in `dev`, and #292,
  which closes with the documents (`apply.py` in the monitor's folder). `docs/ROADMAP.md` has the
  old order until the pull request of the documents; the issues have the new one.
- **The memory model is closed** (ADR 0035 as amended by #949; `design/DECISIONS.md`,
  2026-12-10).
- **This host's work area** is `~/everygraph-work/` (`data/`, `scratch/`, `merge-wt/`,
  `library/`), named in `.env.local` and the user settings.
- **The monitor session** ("Pianificazione F2 e sviluppo F4 Everygraph", on this host)
  answers for the owner (the owner's word, 2026-12-25). Visibility, publications, payments,
  credentials and permissions stay with the owner alone.

## The pace: finish what has started, start nothing new

The owner's word of 28 December, by the monitor session. It holds until the owner says go. The
only exception is a bug that gives a wrong result, loses data or breaks `dev`, decided with the
monitor. The monitor tests the product as its users would and sends one list of findings: they
go into the issues, and nothing of them is built now.

## In flight

- **#1050, the input of an ingest as columns, pull request #1136:** its gates are green; it is with
  the independent reviewer, then one round of fixes.
- **#61, its first part, pull request #1137:** the routine that measures the quality of groups, the
  references and their table. Approved; it waits for its two hosted runs.
- **#837, only its first open box, pull request #1140:** on Windows an output that is a hard link of
  the input is refused. Approved, with one short round of fixes; it waits for its hosted run. The
  rest of #837 waits for the owner's go.
- **#1134, Leiden from disk,** the largest risk of version 0.1: the refinement reads the store
  between 1.1 and 1.7 times where it read it 16 to 54 times, with the same quality. com-friendster
  and twitter-sym under three budgets wait for the long queue's half of the machine
  (`scratch/lane1134/friendster/run.sh`, its `run.log`); then the independent review.
- **After #1137, one bug alone (#455, P0):** Leiden ends a level too early, and on nested groups the
  default gives much worse groups with nothing said. A small pull request with the ending rule, a
  test on nested blocks and the recorded values, and an independent review. The choice of the
  default and of the quality mode in #455 waits for the owner's go.
- **After those four, one pull request on the tools,** with an independent review: the jobs of the
  queue that measure no time take the cores that the gates leave free, and the gates take all;
  measurements of time are first in the queue and start when no lane works; the heavy tests of
  `tests/planner/builds.rs` have a small form in a gate and the whole one each day; a change of
  documents alone runs the document checks and the tests that read those files; `merge` does not
  repeat the tests that `changed` passed on the same tree; no agent waits in a loop of `sleep`. It
  brings the times before and after, and what a mutant finds on a free and on a busy machine.
- **The lines of the map (#73) are in `dev`.** To show the owner, because the approved page does not
  have it: the `Connections` button in the caption, and the panel that opens by itself after a
  first selection. The pictures are in `scratch/maps-0.2/pictures`, beside the four real maps.
- **The text of the repository is made clean** (the owner's request of 28 December), by the monitor
  session in a copy of its own: only the present, and the reasons without the dates. It gives its
  branches when #1136, #1137 and the repair of #837 are in `dev`: the documents, then
  `docs/spec` (with an independent reviewer), then the comments of the code. Until then no lane
  rewrites those texts. `docs/research`, `docs/reports` and the old results leave the tree; git
  keeps them. The working files (`CLAUDE.md`, `.claude/`, this page, the tools) stay here. The
  first of these pull requests must bring `.github/ISSUE_TEMPLATE`, `CITATION.cff` and the new
  `GOVERNANCE.md`: #1045 and #105 count them as done.
- **The long queue** (`tools/longrun.sh`, the unit `everygraph-queue`; `scratch/longrun/queue` and
  `results.txt`): `matrix validation` on the new files of `data/`, `mutants diff last`, then the
  times of the two formats, which hold no merge (#476). The mutants of the map are done: 433
  missed of 5,806, in a comment of #1047.
- **Red:** the nightly comparison of speed (#1096: a counter in a loop on one thread, repaired by
  #1080; the next nightly run closes it).

## What a session must know

- **Memory of a lane:** 12G for a build, 16G for a gate. `everygraph-community` with the feature
  `arms` takes 4.7 GB for one compile, and nextest makes two at once. All that runs is under one
  cap (`tools/bound.sh`); on Linux 7.0 the kernel often ends two processes for one (the header of
  the script): look there before this host changes its kernel.
- **The graph files of `data/` are read-only** (`docs/WORKER.md` § 4): a trial works on a copy. All
  58 were made again on 28 December in the format of #1078, and the five small ones with weights or
  dates from their first files, by `scratch/window/renewed/again.py`.
- **`main`** follows a CI run on `dev` with a green `ci-ok` at the next merge (`tools/promote.sh`).
  A macOS job that finds no machine is cancelled and leaves `ci-ok` green: never run it again by
  hand, because the new attempt takes the place of the run that `main` could follow.
- **A release and a freeze are two acts** (`docs/ROADMAP.md`, "A release and a freeze"): no release
  freezes a format or a name. Until the owner says so, a file of another version is refused with
  "build it again" (#1023), and no reader of an earlier form stays in the code.
- **What dies with a session and is made again by the next:** the scheduled tick (every hour while
  code lanes run, every two hours when nothing waits for a merge) and the waits on the queue.
- **Scratch that stays:** the directory of the reference runs, for the official measurements
  (without the converted graphs: `everygraph-bench run references --prepare-only` makes them
  again), `audit/ingest-partial` (#866), `plan-snapshot` and `plan-apply` (the issues before each
  change of the plan, and its log), `maps-0.2`, `quiet` (scripts and rows of the
  measurements of 25 and 26 December; each result is a comment of its issue), `window` (the two
  sets of graph files for the queue).

## Next, when the owner says go

1. Three lanes together: what a run shows and writes (#837 with #1024), then #1021; the groups
   with weights (#302); the places of a small graph (#1047), which come before the first map.
2. Then each queue in the order of the roadmap, the themes with a bug before any theme of speed.
   The data go on after #1050 with #1023, then #1141 (a damaged file never gives a number), #1022,
   #1142, #33 and #1025.
3. The owner's trial of the engine (#450) comes before the first whole map (#722).

## Announced, to be done in a later session

- The pre-release (#1045), when the owner says so: on TestPyPI first, then on PyPI and GitHub,
  after #450.
- New repositories of `everygraph-org` (ADR 0036): `everygraph-bench` and the private
  `everygraph-research`; #100, #209 and #470 wait for the first. `everygraph-site` exists (public).

## Waiting on the owner's hands

- **TestPyPI** (#1045, no hurry; the wheels are built and checked by `wheels.yml`, and the upload is
  off): on test.pypi.org a pending publisher (project `everygraph`, owner `everygraph-org`,
  repository `everygraph`, workflow `wheels.yml`, environment `testpypi`); on GitHub the
  environment `testpypi` and the variable `PUBLISH_TO_TESTPYPI` = `true`.
- **A decision, after the ingest's theme:** the number of promise 1 (`docs/DESIGN.md` § 2,
  "about 100 M edges a second"), from the measure of the product (#439).
- **A second machine for the official measurements,** or this host alone, as REPORT § 8.3
  says (#451, #100). Version 0.1 does not wait for it.
- Accounts with 2FA on PyPI, crates.io and npm, and trusted publishers, at the first
  release (the names are reserved as 0.0.0 placeholders).
- A trademark and a patent professional (#122), when the owner chooses.
- The registries' organizations: npm `@everygraph` created and the PyPI Organization
  `everygraph` requested (2026-12-09; PyPI approves by hand). At the first release:
  `everygraph` into each, the crates.io team, trusted publishers (#1045).
- REPORT § 10: multi-socket servers for a day, a run script on the owner's laptop, a
  slow drive, the colour rule of the map (preview first), RAPL access.
