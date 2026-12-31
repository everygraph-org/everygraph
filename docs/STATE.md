# State of the project

Read this first. It says where the project is now; it is not a journal: what was merged
is in `git log`. Replace what is no longer true, in at most one commit per tick.

## Where we are (2026-12-31)

**The development is paused, by the owner's word of 31 December 2026.** Nobody writes code, and it starts
again only when the owner says so. `main` goes to the commit of `dev` as soon as the checks of every system are
green there (`tools/promote.sh`). It waits for one test that is wrong on macOS since #1250
(`a_tree_falls_to_the_threads_that_fit`): repaired beside the baseline, when nothing is timed.

- **Repository** `everygraph-org/everygraph` (public). `dev` is the default branch; `main` is the verified one.
- **The rules** are one page, `docs/WORK.md`, since 31 December.
- **The plan** was written again on 31 December: 70 issues in place of 166, in the order of `docs/ROADMAP.md`.
  Each says what is done, what is decided, and which old boxes each point holds, word for word. The design
  and the figures of before are in its first comment of that day. Each closed issue says where it goes on.
- **The code was read whole once, but for twelve parts.** The pages are comments of #1131, #1226, #298, #866,
  #1027, #1261 and #1227; the parts that nobody has read are boxes of #1227, with the brief in a comment.
- **The monitor session** ("Pianificazione F2 e sviluppo F4 Everygraph", on this host) answers for the owner
  (the owner's word, 2026-12-25). Visibility, publications, payments, credentials and permissions stay with
  the owner alone.
- **This host's work area** is `~/everygraph-work/` (`data/`, `scratch/`, `merge-wt/`, `library/`), named in
  `.env.local` and the user settings.

## What still runs: the baseline

Before any code is written again, one commit is measured: results, time, memory, limits. A later change
is compared with it. One script goes through all the runs, needs nobody, and writes a row as each ends.

- **It is** the unit `everygraph-baseline`: `scratch/window/base/all.sh COMMIT`, of the commit in `start.log` beside it.
  The runs, with their reasons, are in `RUNS.md` there. Parts 0 to 2 take about a day, and up to four hours more for each cell that the time limit
  stops; then the runs that waited (#60, #259): com-friendster, twitter-2010.
- **Where it is:** `scratch/window/base/COMMIT/`: `running` (the step of now), `steps.txt` (a line for each step that
  ended, with its status and seconds), `logs/`, the rows (`*.jsonl`), `SUMMARY.md` (the tables), `PARTS-0-2` when the
  parts 0 to 2 are complete, `END` when all is, or when something stopped it.
- **If it stopped** (a restart of the host, a signal), the same command goes on from the rows that are there:

      systemd-run --user --collect --unit=everygraph-baseline --slice=everygraph.slice -E PATH -E HOME \
        bash ~/everygraph-work/scratch/window/base/all.sh COMMIT

- **While part 1 runs** nobody builds, tests or runs a gate on this host. The step `1.9-summary` ends it.
- A step with a status that is not 0 is a fact of the baseline and not a reason to stop: its log says why. A wrong
  result or a broken guarantee that it shows is a box "A bug".
- **The program of the baseline and its graph files are kept** (`COMMIT/kept/`): a verdict on a time comes from old
  and new run in turn, never from today's figure.

- **During part 2 one reader at a time reads,** and changes nothing: the parts 14, 15, 2 and 5 of #1227, in this order, on
  which the base stands. Each page becomes a comment there. The other parts wait.

## When the work starts again

1. Read the baseline, and write each defect that it shows in the issue of its zone.
2. The order is in `docs/ROADMAP.md`, "The order". **The first change** is the pair of repairs of #1131 and #298: a
   commit that a failed sync can lose, and one owner for each file that is written.
3. The second is a small weight beside a large one, and rows put in order by a rounded number (#1227, point 1).
4. The tools of the old rules are deleted in one change (#1261, point 2). Until then `docs/WORK.md` § 11 says what they ask.

## What a session must know

- **Memory:** 12G for a build, 16G for a gate, 20G for the merge gate. When the compile cache holds nothing of a
  change, `everygraph-community` takes 3.4 GB in each of three forms at once. The cache's server is the unit
  `everygraph-sccache`: when a command has started it, it compiles inside that command's limit. The crate with the
  feature `arms` takes 4.7 GB for one compile, and nextest makes two at once. On Linux 7.0 the kernel often ends two
  processes for one (the header of `tools/bound.sh`): look there before this host changes its kernel.
- **The shared compile cache can lose its job tokens** when a command is stopped: it then compiles one crate at a
  time while all wait. `python3 -I scratch/window/sccache-tokens.py` says the free ones, and with a number gives them back (#866).
- **`main`** follows a CI run on `dev` with a green `ci-ok` (`tools/promote.sh`). A macOS job that finds no machine
  is cancelled and leaves `ci-ok` green. Run it again (`gh run rerun ID --failed`, once) only when `main` is already at
  that commit: before, the new attempt takes the place of the run that `main` could follow.
- **A release and a freeze are two acts** (`docs/ROADMAP.md`): a file of another version is refused with "build it
  again", and no reader of an earlier form stays in the code.
- **Formats:** the graph file 0.3, the map file 0.5. All files of `data/` have the form of today.
- **Scratch that stays:** `window/base` (the baseline), `window/reading` and `window/plan` (the pages, the decisions and
  the copy of all issues of before, `backup-20261231.tar.xz`), `lane1134` and `wt-1134-run` (the last runs of the baseline),
  `lane438/g` (graphs in other orders, #438), `blocks-data` with the branch `measure-blocks` (#100), the reference runs,
  `audit/ingest-partial` (#866), `quiet` (the measurements of 25 and 26 December).

- **Branches on GitHub that are no open work:** `fuzz-corpus` (the inputs of the fuzz targets, `fuzz.yml`), `measure-blocks`
  (#100), `measure-lines` and `measure-lists-v1` (the programs of the comparison of the two forms of the lists), and
  `design-previews-archive` (pictures of old previews).

## Announced, to be done in a later session

- The pre-release (#1045), when the owner says so: on TestPyPI first, then on PyPI and GitHub.
- A new repository of `everygraph-org` (ADR 0036): `everygraph-bench`; #100, #104 and #209 wait for it.
  `everygraph-site` exists (public).

## Waiting on the owner's hands

- **TestPyPI** (#1045, no hurry; the wheels are built and checked by `wheels.yml`, and the upload is
  off): on test.pypi.org a pending publisher (project `everygraph`, owner `everygraph-org`,
  repository `everygraph`, workflow `wheels.yml`, environment `testpypi`); on GitHub the
  environment `testpypi` and the variable `PUBLISH_TO_TESTPYPI` = `true`.
- **A second machine for the official measurements,** or this host alone (#438, #100). Version 0.1
  does not wait for it.
- Accounts with 2FA on PyPI, crates.io and npm, and trusted publishers, at the first
  release (the names are reserved as 0.0.0 placeholders).
- A trademark and a patent professional (#122), when the owner chooses.
- The registries' organizations: npm `@everygraph` created and the PyPI Organization
  `everygraph` requested (2026-12-09; PyPI approves by hand). At the first release:
  `everygraph` into each, the crates.io team, trusted publishers (#1045).
- Hardware for the trials: multi-socket servers for a day, a run script on the owner's laptop, a
  slow drive, access to the energy counters (RAPL).
