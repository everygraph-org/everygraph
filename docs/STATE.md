# State of the project

Read this first. It says where the project is now; it is not a journal: what was merged
is in `git log`. Replace what is no longer true, in at most one commit per tick.

## Where we are (2026-12-28)

- **Repository** `everygraph-org/everygraph` (public). `dev` is the fast default branch;
  `main` is the verified branch (`CLAUDE.md` § 2).
- **The plan has a new structure:** a milestone is what a person gets (Data, Memory, Speed,
  Questions, Groups, Map, Product with version 0.1, Proof, then Insight, Live, Scale, Growth,
  Reach, Catalog; Project and Research beside them), and an issue is one theme, one pull
  request. The issues and the milestones on GitHub have it. The documents get it with #1130:
  until it merges, `docs/ROADMAP.md` and others name the old milestones, and the checks of
  the documents with `--github` are red for that reason alone.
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

- **#1049, pull request #1078,** the short lists: approved; the same reviewer checks its last
  two commits (counts of bytes that passed 4 GiB in `usize` on 32 bits). It merges when that
  check and the hosted `gate (i686)` are green. After the merge, in this order:
  1. `scratch/plan-apply/np_1049.py` moves the open boxes of #1049 to #438, #525 and #621, and
     #1049 closes.
  2. `python3 -I scratch/window/renew-data.py NEW-PROGRAM` under `tools/bound.sh 24G` makes every
     graph file of `data/` again: the format changes, and no job of the queue may read `data/`
     with an older program then.
  3. The merge deletes the branch: push `measure-lines` at the merge commit, and write that name in
     the eight jobs of the queue that name the branch.
- **#1050, the input of an ingest as columns:** the lane works on files that #1078 does not touch;
  it merges `dev` after #1078 and then takes `build/`.
- **#73, the links of the map, pull request #1122.** `scratch/maps-0.2/` has four real maps.
- **The documents of the plan, pull request #1130.**
- **#1134, Leiden from disk,** the largest risk of version 0.1: an experiment on its own branch, with
  no pull request until its answer. Friendster at three budgets is a script for the long queue's
  half of the machine, after `data/` is made again.
- **#61, its first part:** the routine that measures the quality of groups, and the references, in
  `oracle/`.
- **The one exception, agreed on 28 December:** on Windows an ingest or an export can write over its own
  input through a hard link (the first box of #837). One small pull request in `everygraph-host`
  right after #1078, without the rest of #837: its test fails on the Windows runner with the old
  comparison, and where the system gives no file index the output is refused or compared in
  another safe way, never taken as another file in silence.
- **After #1130, one small pull request of the coordinator:** a box of a bug starts with "A bug:",
  and `tools/status.py` counts only those (today it counts every box of a `correctness` issue);
  the words of the rules that the last sweep proposed.
- **The long queue** (`tools/longrun.sh`, the unit `everygraph-queue`; `scratch/longrun/queue` and
  `results.txt`): the mutants of the map, `matrix validation` (after #1078), `mutants diff last`,
  then the times of the two formats, which hold no merge (#476).
- **Red:** the nightly comparison of speed (#1096: a counter in a loop on one thread, repaired by
  #1080; the next nightly run closes it), and the fuzz job of 28 December (#1135: its old limit of
  time, repaired by #1120).

## What a session must know

- **Memory of a lane:** 12G for a build, 16G for a gate. `everygraph-community` with the feature
  `arms` takes 4.7 GB for one compile, and nextest makes two at once. All that runs is under one
  cap (`tools/bound.sh`); on Linux 7.0 the kernel often ends two processes for one (the header of
  the script): look there before this host changes its kernel.
- **The graph files of `data/` are read-only** (`docs/WORKER.md` § 4): a trial works on a copy.
- **`main`** follows a CI run on `dev` with a green `ci-ok` at the next merge (`tools/promote.sh`).
  A macOS job that finds no machine is cancelled and leaves `ci-ok` green: never run it again by
  hand, because the new attempt takes the place of the run that `main` could follow.
- **A release and a freeze are two acts** (`docs/ROADMAP.md`, "A release and a freeze"): no release
  freezes a format or a name. Until the owner says so, a file of another version is refused with
  "build it again" (#1023), and no reader of an earlier form stays in the code.
- **What dies with a session and is made again by the next:** the scheduled tick (every hour while
  code lanes run, every two hours when nothing waits for a merge) and the waits on the queue.
- **Scratch that stays:** the directory of the reference runs (112 G, for the official measurements),
  `audit/ingest-partial` (#866), `plan-snapshot` and `plan-apply` (the issues before each change of
  the plan, and its log), `lane67` and `friendster-map/graph.eg` (trees and layouts for the map),
  `maps-0.2`, `links-preview`, `quiet` (scripts and rows of the measurements of 25 and 26 December;
  each result is a comment of its issue), `window` (the two sets of graph files for the queue).

## Next, when the owner says go

1. Three lanes together: what a run shows and writes (#837 with #1024), then #1021; the groups
   with weights (#302); the places of a small graph (#1047), which come before the first map.
2. Then each queue in the order of the roadmap, the themes with a bug before any theme of speed.
   The ingest goes on after #1050 with #1023, #33 and #1022, then #1025.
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
- **The domain everygraph.org:** the site is deployed at https://everygraph-site.vercel.app;
  the domain still shows the registrar's parking page until its DNS records name Vercel.
- **A decision, after the ingest's theme:** the number of promise 1 (`docs/DESIGN.md` § 2,
  "about 100 M edges a second"), from the measure of the product (#439).
- **A second machine for the official measurements,** or this host alone, as REPORT § 8.3
  says (#451, #100). Version 0.1 does not wait for it.
- **A decision:** is a second holder of release rights a condition of 0.1, as
  `GOVERNANCE.md` says, or does it come after, as the plan has it (#105, #115)?
- Accounts with 2FA on PyPI, crates.io and npm, and trusted publishers, at the first
  release (the names are reserved as 0.0.0 placeholders).
- A trademark and a patent professional (#122), when the owner chooses.
- The registries' organizations: npm `@everygraph` created and the PyPI Organization
  `everygraph` requested (2026-12-09; PyPI approves by hand). At the first release:
  `everygraph` into each, the crates.io team, trusted publishers (#1045).
- REPORT § 10: multi-socket servers for a day, a run script on the owner's laptop, a
  slow drive, the colour rule of the map (preview first), RAPL access.
