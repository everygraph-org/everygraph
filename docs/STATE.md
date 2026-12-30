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
- **Only the features of the trial version** are built now: #839, #1022, #1025, #837, #298, #1027, #840, #722,
  #455 and #450, with #1226 (the memory of a build) and #1216 (the layout of a text). Nothing else is added to it.
- **Nothing provisional** (the owner's word, `CLAUDE.md` § 4): what a pull request adds or changes has its final
  form and no known defect or weakness when it enters.
- **The estimate given to the owner:** the features in `dev` on 5 or 6 January, then the whole reading. Say it to
  the monitor session when something moves it by more than half a day.
- **Then development stops for one whole reading** (#1227, the owner's word of 30 December): all the code of the
  product and all its tests, by readers who did not write them, written again where one would write it otherwise
  today. Then the pre-release (#1045). #434, with #60, #472, #448, #53 and #54, and the rest of the viewer
  (#77, #1061, #1127) come after.
- **No limit on the length of a function,** by a lint or by a list (the owner's word). `CONTRIBUTING.md` has the
  two rules: "One function, one step" and "The best form known today".
- **One window with a free host,** at the start of #1227, is for the times of #1134, the quality on twitter-2010,
  com-friendster and the baseline of speed.

## In flight

- **The blocks before the trial of the package** (`docs/ROADMAP.md`, "The queues"): a pull request
  takes one mechanism from every issue that has some. At least two of the four themes are of these.
  - *A budget that is named always works* (#298, #874, #1022, #1027). What a plan counts is in (#1182), and one
    refusal for an opening (#1187), the bitmap of the identifiers and a Parquet file with very many row groups
    (#1219). In review: #1229, six small boxes of #1022 on rare Parquet files, and the build that was refused in the
    middle at a budget that its plan admitted. Then the disk (#1022), built and tried on the branch
    `298-every-plan-counts-the-memory-its` on top of #1229. Then the open boxes of #298.
  - *The memory of a build, declared once* (#1226, ADR 0047 in #1234): a stage is a table of terms, the plan sums them
    and the run can reserve only through one. The author writes the record again in this one form, for every stage; a
    reviewer tries the prototype. The first pull request comes straight after the disk, before #839 and #1025.
  - *The layout of a text in one form* (#1216): the design is approved, and the code begins in new files
    (`text/layout/`). It joins the old files when #1229 and the disk are in. The columns of #839 come on top of it,
    and the stage of the readers of #1226 comes last.
  - *Results and options* is done (#1024, #1178).
  - *The trial on three systems*: the default budget is in (#852). The first part of #450 is #1232 (licences in the
    wheels, the tests of Python on Windows and macOS), a draft: on Windows the path of a graph is shown with
    `\\?\`, and the repair needs `everygraph-ingest`; the trial by profiles is last.
  - *The previews* of #1027, #839, #837, #1025, #722 and #1022 are in (#1233): `design/preview/`.
  - Then *columns and values* (#839, U+FFFD of #837) and *data in memory* (#1025): both come after
    #1022 on `everygraph-ingest`.
- **#722**, the map from the command line: its plan is approved. The new files (the four steps of a map, the server on
  127.0.0.1 with a secret in its address, the page inside the program) are on the local branch `722-new-files`; the
  shared files wait for #1229, and the map file for #1230.
- **The format is 0.3** (#1191). The files of `data/` have 0.2, which `dev` refuses: they are built again once,
  after #839 (`scratch/window/again5.sh`, with the program of before in `scratch/rebuild-old`); until then a
  trial on them uses a program of before #1191. The times of the check of the blocks on a quiet host are a
  box of #100: the branch `measure-blocks` and `scratch/blocks-data` stay for it.
- **The map:** the layers and the names of a map are in (#1212). #1230, the index of the names (#70, format 0.4 of the
  map file), is in its fix round. Then one pull request finishes the file: `regions.partner` leaves it, the checksum
  of the header, and what #459 and #966 hold on `everygraph-map`. #1230 sets the digests of
  `a_map_holds_the_same_on_each_platform` again, after #1224. #1209 comes after #455.
- **#840:** `everygraph query` with five questions, and the same from Python, is in (#1214). Its author finishes it in a
  small pull request (how many rows leave and in which order, on each surface). Its boxes of times need a free host
  and the files of `data/` built again.
- **The viewer:** the search by the names of groups, the colours and the figure are in (#1217). Next, on the index of
  #70: a node is found by its identifier. Then only bugs and what #722 needs.
- **#455:** `--quality low|normal|high` and the rule for a graph of several parts are in (#1208, #1224). One more pull
  request closes it: a true bound for the memory of a level's refinement, and the trial of the joint gain at high
  resolutions. The worktree `wt-455-quality` stays while the large graphs run (their figures go to #60).
- **Red on `dev`:** #1237, a test of the heap on macOS, which #1229 repairs; `main` waits for it. The mutants of the last
  diff are in the queue (#621).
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
  `results.txt`): `sizes` (due) and four `time` jobs. On 28 December `matrix validation` (875
  cells), `sizes` and the planner's builds were green, and `sizes` again on the 29th. The mutants of the
  map are done: 433 missed of 5,806, in a comment of #1047.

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
- **The shared compile cache can lose its job tokens** when a command is stopped: it then compiles one crate
  at a time while all wait. `python3 -I scratch/window/sccache-tokens.py` says the free ones, and with a
  number gives them back (a box of #866). A gate has time limits: it never runs at idle weight.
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
