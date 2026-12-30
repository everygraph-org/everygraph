# State of the project

Read this first. It says where the project is now; it is not a journal: what was merged
is in `git log`. Replace what is no longer true, in at most one commit per tick.

## Where we are (2026-12-30)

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

## The pace: full, four or five lanes of Rust

The owner's word of 30 December, by the monitor session: the whole plan, in its order, in parallel
where it shortens the longest chain, without a host that is too full; a pull request that can be
merged is merged. At most four or five lanes that compile Rust, reviewers counted within six agents;
the viewer and the documents are on top. One less when the tests of a lane take twice as long, below
12 GB of free memory, or with `cpu some avg300` above 25 %. Trials and mutants run with
`tools/bound.sh --weight idle`. The owner sees no partial measurement: the full comparisons come once,
at the end (#100).

- **A stacked pull request** runs its whole gate only after the lower one is merged.
- **A form of table that was wrong in `dev` before #1190** stops no merge: it is a box of #1207.
- **The order until the trial version:** #1190, #1191 and #1207 (#984); then, together, the ingest lane (the
  memory of a Parquet file with very many row groups and #1205, the disk of #1022, #839 with #837), #840 and
  after it #722, and #434 (it holds #60, #472, #448, #53, #54); #1025; the rest of #298 and #1027; the
  default of #455; #450; #1045. When #1204 is in: #1031 with #1126 on `everygraph-map`.
- **One night with a free host** is for the times of #1134 (#60 waits for them): no lane then.
- The lines of `design/DECISIONS.md`, `docs/api-sketch.md`, ADR 0038 and ADR 0046 (igraph) come after
  #1190 and #1191: `scratch/plan-apply/after-1190-1191.patch` and its `.NOTE`.

## In flight

- **The blocks before the trial of the package** (`docs/ROADMAP.md`, "The queues"): a pull request
  takes one mechanism from every issue that has some. At least two of the four themes are of these.
  - *A budget that is named always works* (#298, #874, #1022, #1027). What a plan counts is in (#1182),
    and one refusal for an opening (#1187, #874 closed). Next, when `everygraph-ingest` is free: the
    memory of a Parquet file with very many row groups that no reservation counts (a bug box of #1022, a
    broken guarantee: first and alone, as soon as #1190 is in; `scratch/lane298/rowgroups-on1190.patch`).
    Then the disk (#1022), when #1191 is in too: the local branch `1022-disk` in `scratch/wt-1022-try` has
    all but the checks of an ingest (design: `scratch/lane298/disk-design2.txt`; the page for a person:
    `design/preview/disk.md` there). Then the open boxes of #298.
  - *Text and identifiers* (`everygraph-ingest`): #984 in three pull requests. #1190, how tables are
    read, closes the rule of a column without a name as a list, after four checks that each found a usual
    table with a wrong graph and nothing said. Such a column is passed over only when it is the first and
    counts from 0 or 1, when it is the quoted first column of R, or when it has no value; two names of a
    direction decide before that; with exactly two columns left, those are the ends; every other table is
    refused with the pairs, and a first line that is one name short, with a blank name that is an end, is
    refused with `give each column a name`. The rule is not opened again: one check of the difference, then the merge. Fable
    writes it, because Opus missed the same finding twice. #1191 is approved at 364cf55a6 (the types of
    node, the sets of the dictionary, format 0.3); it takes the final #1190 and enters after it. The third is #1207 (a draft): a column that gives the type of each row, the headers of
    `neo4j-admin`, `--top N --node-type T` (approved from `design/preview/node-types.md`), lines
    such as `0 -> 1`, and the ends that are a guess (`user,score,item`), with the boxes of the verdicts. The files of `data/` are built again once, after #839.
  - *Results and options* is done (#1024, #1178).
  - *The trial on three systems*: the default budget is in (#852). #450 is last.
  - Then *columns and values* (#839, U+FFFD of #837) and *data in memory* (#1025): both wait for
    `everygraph-ingest`, which #984 holds.
- **Communities with weights** are kept in the file and checked (#1192, #302 closed). So #722, the map
  from the command line, waits for #1047 only, and for `everygraph-cli` and `-host`, which #984 holds.
- **The format is 0.2** (#1170), and the files of `data/` are all in it. The next time that the format
  changes: `scratch/window/again5.sh`, with the program of before in `scratch/rebuild-old`. The times
  of the check of the blocks on a quiet host are a box of #100: the branch `measure-blocks` and
  `scratch/blocks-data` stay for it.
- **#1047,** its last box (the mutants of the layout), with those of `everygraph-map` that say nothing to
  a person (#621): #1204.
- **The viewer:** #72 with #1032, the longest chain to 0.1 (#72, #1039, #76, #462); worktree
  `wt-72-a-person-selects-a-region-or`. It holds no crate.
- **#455:** the variants, the cause on europe-osm and the new default, then the quality mode in a second
  pull request: in work, `wt-455-the-default-and-the-quality-mode`.
- **#1125** (the command line to download): the archives and their check are in (#1189, ADR 0045), and
  nothing publishes. Two boxes are left: the attestation, and the words of macOS and of Windows, which a
  person must see.
- **#838** is open for one time only (strong components), a `time` job of the queue.
- **#866:** the first part is in (#1206). The slow tests of ingest, engine and community, the inputs of the
  fuzzing and `gate.sh changed` wait for their crates.
- **#1134** (its rule is in `dev`): com-friendster at three budgets is measured
  (`scratch/lane1134/friendster2`; the reads follow the model, the hash is that of the run in
  memory). The times are not: the host was busy, so they run again alone. twitter-2010 holds 29 GB
  and is stopped after 22 runs. Both are `time` jobs of the queue (`scratch/lane1134/again/`), which
  start by themselves when nobody works.
- **#438**: the check of growth is in (#1193; the job `growth` of the queue, each day). The limit of the
  memory is stopped, with its first counts in a comment there; the graphs in other orders are in
  `scratch/lane438/g` (20 GB).
- **The graph files of `scratch/lane1134/data-old`** have the format before #1154, for the two `time`
  jobs of #1134.
- **The long queue** (`tools/longrun.sh`, the unit `everygraph-queue`; `scratch/longrun/queue` and
  `results.txt`): `sizes` and three `time` jobs. On 28 December `matrix validation` (875
  cells), `sizes` and the planner's builds were green, and `sizes` again on the 29th. The mutants of the
  map are done: 433 missed of 5,806, in a comment of #1047.
- **Red:** #1205, a property test of the planner of builds: on a random input the budget named for all the
  threads is 0.11 % above the need, and the test permits 0.1 %. A bug box of #298, for the ingest lane, as
  its first item. It does not hold `main`.

## What a session must know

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
3. The questions on nodes (#840) and the map from the command line (#722) come before the trial of the
   package (#450).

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
