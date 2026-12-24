# How the checks work

`CONTRIBUTING.md` states the coding rules and the rules of CI. This page says which check
runs when and where, and how each rule is checked. `tools/gate.sh list` is the list of the
local checks, each with its CI job.

## When each check runs

Each check runs as rarely as its cost allows, and first on this host, where it is fast.
A gate is red only for its diff: a check that reads state outside the tree (which issues
are closed on GitHub) runs where that state changes, not in a gate. GitHub runs what the
host lacks (macOS, Windows, Linux aarch64, a clean runner) and the scheduled runs;
nothing waits on it. This table is the one list of when each check runs; the rest of this
page says how.

| When | What | Where |
|---|---|---|
| Every push | `gate.sh fast` | Worktree |
| Beside the review | `gate.sh changed`, with the oracle's seeded half when the change reaches it; the oracle's corpus half when a result can change | Worktree |
| Each tick, one batch | `gate.sh merge`, with each half of the oracle that the batch reaches | Host |
| Daily, queue | The oracle's seeded half; the nightly sizes after a memory, planner or ingest merge | Host |
| Each push to `dev` | Lint, tests, the three platforms; Miri and TSan when an `unsafe` module changes | GitHub |
| Nightly | Fuzz 1 h a target; the determinism grid; the oracle's nightly suite; the no-OOM sizes; the performance gate | GitHub |
| Weekly | Matrix `validation` on `host`; the tests at tier `release`; the matrix's runner subset; every CI job, Miri and TSan included; the fuzz canary and the Miri corpus | Host, then GitHub |
| Milestone close | The steps of `CLAUDE.md` § 10 | Host |
| Release | Everything on the tag; the double build; the wheels | GitHub |

- **Every push.** `tools/gate.sh fast`: format, lints, the Windows-target clippy, the
  nested crates, the host-path check. The `pre-push` hook of `tools/hooks` runs it; the
  `pre-commit` hook runs the plan and document checks of the tree on a commit that
  changes `plan/` or `docs/`.
- **Beside the review.** A pull request leaves draft when its block's code is pushed with
  `fast` green, and its review starts at once; the author runs `tools/gate.sh changed`
  beside it, once (`docs/WORKER.md` § 7): at tier `pr`, the tests of the
  packages the branch changes and of those that depend on them, and the oracle's seeded
  half when the change reaches it (next row). The oracle's corpus half (`tools/gate.sh
  merge --only oracle-corpus`) when the change reaches it. For a test change,
  `docs/WORKER.md` § 5.
- **Each tick.** `tools/merge.sh` runs `tools/gate.sh merge` on the merge result of one
  batch, in the kept merge worktree, with `--oracle` (the corpus half, 3 to 4 minutes) and
  `--seeded` (the seeded half, about 200 s) for each half the batch reaches:
  `tools/changed_crates.py --oracle` names a half when a changed file is in a package that
  its run of `oracle/run-ci.sh` builds or tests, in a workspace package those depend on
  (from `cargo metadata`), or in `Cargo.lock`, `Cargo.toml`, `rust-toolchain.toml`,
  `datasets/` or `oracle/`. The corpus half then follows most product crates (io, ingest,
  fixtures, bench and host included); the seeded half, the oracle itself. The gate runs the
  canary too when `rust-toolchain.toml` or `tools/lints.toml` differs. Then the coordinator's record step (`CLAUDE.md`
  § 2) runs, after it closes issues, the document checks of GitHub's state:
  `docs/tools/check_adrs.py --github` and `docs/tools/check_drift.py --github` (a closed
  issue still cited; the line numbers and citations of the open issues). `plan/publish.py`
  runs both, and fails while a closed issue has an open box. Every gate, `docs.yml` and
  the hooks run these two scripts on the tree alone.
- **Daily and weekly, in the queue.** The jobs and when each is due are in "The
  long-run queue and the host lock" below; `plan/status.py` shows which is due.
- **Each push to `dev`.** `ci.yml`: lint; the gate's Linux lanes on clean runners, the
  oracle's two halves included; the platforms (macOS, Windows, Linux aarch64), each with
  the read modes; Miri and TSan only when the push changes an `unsafe` module, the safe
  code its SAFETY comments rely on, what the Miri and TSan steps run, or what they run
  with (`UNSAFE_PATHS`, "CI" below). `docs.yml` on each push to `dev` and each pull request.
- **Nightly.** `fuzz.yml`: an hour a target, the new inputs that add coverage kept;
  `determinism.yml`: the full grid and Miri over many schedules; `oracle.yml`: the
  oracle's nightly suite (`oracle/run-nightly.sh`); `ci.yml`: the no-OOM
  nightly sizes, the performance gate (`gate.yml`: paired rounds of `dev` against the
  last commit it passed, so that no batch goes ungated), and every job when `dev`'s
  commit has no passing push run (else lint only).
- **Weekly.** On this host, in the queue: `matrix validation --shapes host --limit 32G
  --jobs 8` and `tier release` (the workspace's tests at their largest sizes). On GitHub: every job
  of `ci.yml`, Miri and TSan included, which runs every step of `tools/gate.sh full
  --miri` (`tools/gate.sh list` names each step's job); `matrix.yml`, the validation
  matrix's runner subset; `fuzz.yml`'s canary and the Miri run on the `adjacency` corpus.
  The weekly sweep takes a newer stable Rust, when there is one (`rust-toolchain.toml`).
- **Milestone close.** The steps of `CLAUDE.md` § 10.
- **Release.** Everything on the tagged commit, the validation matrix's `validation`
  subset, the double-build check (`reproducible.yml`) and the wheels. The release
  workflow is not built yet (`plan/issues/m8-08-release.md`).

A branch goes to GitHub (`gh workflow run ci.yml --ref BRANCH`) only for what this host
cannot run; `-f only=GROUP` runs one group of jobs (`platforms`, `linux`, `sanitizers`,
`no-oom`), and `platform` and `packages` narrow the platforms job. Nothing waits on that
run. What a later phase finds becomes a box the same day (`CLAUDE.md` § 4).

## The long-run queue and the host lock

`tools/longrun.sh` is the queue of the checks too slow for a gate: `add [@REF] JOB…`
appends a job, `start` starts the runner unless one runs, `list` shows the running job,
the queue and the last results. Its header lists the jobs, the memory and time limits of
a job, and the line each job writes to `results.txt`. A job that finds nothing to
run counts as not run.

The queue keeps what only this host can do, so that a defect is seen within a day or a
week of its merge, not at the milestone close. The whole matrix, `tier release` and the
close's jobs are queued at the end of a session; during one, only `sizes`, the oracle's
seeded half and `matrix … --ops` for a merge, so that the agents keep the host's memory
and cores. The coordinator queues what `plan/status.py` shows as due (it shows a job of
the end of a session as "due at the session's end"):

- Mutants run only at a milestone close (`CLAUDE.md` § 10, step 8), on the baseline and
  the closing commit. During the milestone each tier 2 review seeds the bugs that matter in
  its pull request: a daily run of the diff's mutants cost 6 to 7 hours of a loaded host
  for about 10% missed (2026-12-09). With no earlier run on `dev`, queue `mutants diff COMMIT` once.
- `gate merge --only oracle-seeded`, the oracle's seeded half (about 200 s), daily when
  product code or `oracle/` changed since the last one.
- `sizes`, the no-OOM nightly sizes, after a merge that changes memory accounting, the
  planner or ingest (`SIZES_PATHS` in `plan/status.py`). GitHub runs them every night.
- `matrix validation --shapes host --limit 32G --jobs 8`, the whole subset, weekly, as
  one job, within the queue's 12-hour limit: the F1 close ran the subset on all three of
  its shapes in 4.5 hours at `--jobs 8`, on the whole host (`docs/reports/F1.md`). Without
  `--jobs` the cells run one at a time. After a merge that changes
  the planner, memory accounting or a kernel of an operation the subset runs: `matrix
  validation --shapes host --limit 32G --ops OP…`, the operations the change reaches
  (every one for the planner or memory accounting), and `--only GRAPH…` when the change
  concerns one kind of graph (weighted, directed). One queued job covers every merge
  before it starts: no second one is queued while one waits.
- `tier release`, weekly.
- At a milestone close, the jobs of `CLAUDE.md` § 10, steps 7 and 8.

Fuzzing is not queued: `fuzz.yml` fuzzes every target an hour a night. The job `fuzz`
stays only to reproduce a find of that run.

A missed mutant or a broken guarantee fails its job and becomes a box that day (a broken
guarantee is a correctness box, `CLAUDE.md` § 2). The matrix rows stay under the queue's
`matrix/`. A matrix job
runs on the half of the cores of the class `long`, so the shape `host` has that half's
threads there.

The matrix's options (`bench/README.md`, "The validation matrix"): `--limit` is the
memory of the cells that run at once, together; `--jobs N` runs the cells of up to N
graphs at once within it, and a grid subset (timed) runs with `--jobs 1`. A thresholds
subset (`validation`) runs PageRank for 2 iterations, a grid subset for 20. A matrix job
is green on memory by three things: no kill, no process above its budget, and every
tight-limit run complete (a cold cell of the planner's choice run again under a hard
limit of its peak plus its plan's reserve; one stopped at its timeout is broken, and the
report lists each such cell that no run checked). The kernel's figures of a cell are
recorded, and none is checked against a term of the reserve (ADR 0035, decision 6).

The host lock (`tools/host_lock.sh`) has two classes, each a lock of its own on its own
half of the cores: `gate` (the test steps of `tools/gate.sh merge`, `full` and `changed`,
from any worktree, `tools/merge.sh` included) and `long` (each job of the queue, each run
of `tools/mutants.sh`). Runs of one class take turns; a gate and a long run go at once, so
a long run never holds up a merge. Within `gate`, a merge gate goes first: while it runs, the steps of the other gates wait before they take the lock (`tools/host_lock.sh`). `tools/gate.sh fast` takes no lock. A script that runs
inside a long run does not take the lock again: a nested `flock` deadlocks.

## The local gate

The four clippy runs of the core are not redundant: the core is linted once for each
configuration its code can be compiled under (with and without `parallel`, 64-bit and
32-bit). The i686 runs also do what `cargo check --target i686-unknown-linux-gnu` would.
The native i686 tests need the 32-bit C runtime (`gcc-multilib` on Debian and Ubuntu);
without it the gate lists them as skipped, and the Miri run on i686 (`--miri`) is the
local substitute.

Miri is the way to *run* tests with a 32-bit `usize` on a machine without the 32-bit C
runtime, and the required check for any module that contains `unsafe`. It runs only the
tests that reach `unsafe` code (`CONTRIBUTING.md`, "`unsafe`"): the other tests of the codec's
crate and of the kernels are safe code, which the native runs check. The adjacency
codec's tests run on the scalar decoder, then on the SSSE3 one (compiled in, so that
run-time detection finds it under Miri), on a sample (`cfg!(miri)`): the full corpus takes
about 15 minutes there. The core's runs skip the tests named `*full_size` (the numerics
golden vectors and the exact sum over chunks of 65,536), which take minutes under Miri;
the native test runs on every target cover them.

The runs on rayon's thread pool need `-Zmiri-tree-borrows -Zmiri-ignore-leaks` because of
rayon's dependencies, not because of this code: `crossbeam-epoch` keeps an intrusive list
that Miri's default aliasing model (Stacked Borrows) rejects, and rayon's global pool is
still alive when the test process ends. The other runs check our own code under the
default, stricter settings.

The gate and CI run Miri on the nightly named in `tools/nightly-toolchain` (with the
`miri` and `rust-src` components), not on whatever `nightly` is today, so that a Miri
regression upstream does not turn every run red. Moving the pin is a pull
request of its own.

A Miri job on a CI runner has 45 minutes for all of its binaries, and a runner takes 2 to
3 times as long as this host. So a test added to a binary that Miri runs is timed under
Miri before its pull request opens (`docs/WORKER.md` § 5), alone, with the flags of its
step in `tools/gate.sh`:

    NEXTEST_PROFILE=miri-local cargo "+$(cat tools/nightly-toolchain)" miri nextest run \
        -p CRATE --test BINARY -E 'test(=NAME)'

The pull request states the time. A test that takes more than a minute here gets a
smaller size under Miri (`cfg!(miri)`), unless only that size reaches its `unsafe` code.
The Miri profiles of `.config/nextest.toml` fail a test after 8 minutes here and 20 on a
runner, and end each run with the tests that took longer than a minute here (two on a
runner) and their times; the gate shows that list under each Miri step that passes.

`tools/check_test_names.py`, a step of `merge`, checks that every test a tool names
exists, from the list of `cargo nextest list`: the test targets (`--test`) and the
nextest filters of `tools/gate.sh`, `oracle/run-ci.sh`, the workflows and
`.config/nextest.toml`, and the test targets and tests that `tools/check_tsan.py`
names. A renamed or moved test fails the merge, not a later job that names it.

## Fuzzing

The fuzz targets (`CONTRIBUTING.md`, "Fuzzing") are in a `fuzz/` package of their crate,
outside the workspace: `everygraph-format` has
`adjacency`, `container`, `columns`, `hierarchy` and `egmap` (the map file of
`everygraph-map`), `everygraph-ingest` has `text` and `parquet`, `everygraph-engine` has
`stats` (statistics that lie to the planner). A target is a module of the package's
`src/`, with its libFuzzer binary in `fuzz_targets/`; each target's corpus is committed
under `fuzz/corpus/TARGET`. With `cargo-fuzz` and the pinned nightly:

```sh
tools/fuzz.sh replay                 # every corpus, once: what every CI run runs
tools/fuzz.sh run container 300      # fuzz one target for 300 seconds
tools/fuzz.sh merge container        # then keep only the new inputs that add coverage
tools/fuzz.sh compare                # every corpus in a release and a checked build
```

Every run refuses one allocation above 64 MiB, so that a size an input declares (a zstd
window) cannot become memory, and an input that runs for more than 10 seconds. Around
every target, `tools/fuzz-harness` checks two more bounds on each input: the units of
work the target counts (values decoded, lines read) and the heap bytes held (counted
by a global allocator) stay under `a × input length + b`, with `a` and
`b` set per target from its format, the heap beside what the target's ledger counted
(`Outcome::counted`). It also digests what the target saw: `tools/fuzz.sh
compare` replays each corpus in a release build, which has no overflow checks, and in a
build that has them, and requires the same digest for every input. Each package's
`examples/replay.rs` runs a corpus outside libFuzzer on any toolchain; Miri runs the
`adjacency` corpus through it (`tools/fuzz.sh miri adjacency`), and
`tools/check_fuzz_readers.py` gives the files the `container` and `egmap` corpora reach
to the Rust and the Python readers, which must agree. A build with `--cfg
everygraph_canary` plants an off-by-one in the adjacency encoder; `tools/fuzz.sh canary
SECONDS` must find it from an empty corpus. The replay keeps a crash's input, once committed to the
corpus, fixed. The fault-injection sweep, `everygraph_io::faults` (feature `faults`),
fails the k-th operation of any source or sink, and a test runs the work for every k
(`crates/everygraph-format/tests/all/faults.rs`).

## Mutation testing

cargo-mutants changes the code one small step at a time (a `+` becomes a `-`, a function
returns a default) and runs the tests: a mutant that no test fails on is a test gap. It is
pinned to version 27.1.0 (`cargo install cargo-mutants --version 27.1.0 --locked`), with
cargo-nextest as the test runner. `.cargo/mutants.toml` holds the options every run
shares; `tools/mutants.sh` runs them, on this host only:

```sh
tools/mutants.sh diff origin/dev      # the product-code diff of your branch, and its mutant count
tools/mutants.sh pr 0/1                # test those mutants (k/n: one shard of n)
tools/mutants.sh crate everygraph-format  # every mutant of a crate: the milestone audit
tools/mutants.sh file everygraph-io crates/everygraph-io/src/clock.rs  # the mutants of one file
tools/mutants.sh report                # the last run as Markdown
```

Run them under a hard memory limit, like the tests. Off CI, a run holds the class `long`
of the host lock, so mutant runs take turns and a gate goes on beside them. The results
are in
`target/mutants/mutants.out/` (`missed.txt`, `caught.txt`, a log per mutant).

Why a mutation score is not a correctness argument (`CONTRIBUTING.md`, "Mutation
testing"): most real faults are coupled to some mutant,
but about one in six is coupled to none, mostly changed algorithms and numerical overflow
or NaN (Just et al., FSE'14; `docs/research/sota-testing.md`, challenge 8). Those are the
kernel bugs that the oracle and its metamorphic relations exist to catch.

What is mutated:

- **Each day, in the long-run queue** (`mutants diff last`, "The long-run queue and the
  host lock"), the lines
  `dev` changed since the last such run in the product code of `tools/mutants.sh`
  (`everygraph-kernels`, `-engine`, `-format`, `-ingest`, `-community`, `-query`, and the
  core's `memory` module). Diff-only mutants keep a run to the changed code, most of them
  useful (Petrović et al., TSE'21). No hosted workflow runs mutants: a runner takes 2 to 3
  times as long, and the same mutants run here.
- **At each milestone close**, the whole-crate runs of `CLAUDE.md` § 10, step 8
  (`tools/mutants.sh crate CRATE`). The kernels, community and query crates get no
  whole-crate run: their faults are mostly the changed algorithms and overflows
  that no mutant stands for, and the oracle checks them (its corpus at each merge that
  reaches them, its seeded bugs daily).
- **Capacity arithmetic is kept.** cargo-mutants skips the arguments of `with_capacity`
  by default, as Google treats capacity arithmetic as arid. Here a wrong capacity breaks
  the memory promise, so `skip_calls_defaults = false`. Only a test that compares the
  budget's ledger with what a counting allocator saw can kill them: the format's
  `tests/heap.rs`, ingest's `tests/heap_peak/` and community's `tests/heap.rs` (the
  counting allocator of `everygraph-memtest`, included by `#[path]`) hold such tests for
  every sizing rule of these crates, since a mutant of a crate does not run the no-OOM suite of
  `everygraph-memtest`. The kernels' `tests/heap.rs` holds them for the hop counts of
  `multi_bfs` and the bound of a scan's tasks. The core's `tests/heap.rs` holds them for `par::scatter` and
  `AlignedBuf`; its other small holders are a box of `f2-13-small-untracked-slopes`. A
  survivor that only makes a reservation larger, or a plan more careful, is explained as
  such in the audit (`CONTRIBUTING.md`, "Mutation testing").
- **Arid code is not mutated**: `Display` and `Debug` implementations (message text) and
  the build's progress output (`exclude_re` in `.cargo/mutants.toml`). Add a pattern
  there, with its reason, rather than `#[mutants::skip]` in product code.
- Each mutant runs only the tests of its own crate, so the oracle's seeded-bug suite
  (about 90 s) never runs per mutant. nextest does not run doc tests: a mutant that only a
  doc test would catch is reported as missed.

## CI

Each workflow says in its header comment when it runs and what its jobs do; each job's
`name:` says its concern. `tools/gate.sh list` names the CI job of each local step.

**A failed run on `dev` opens an issue.** Every workflow that runs on `dev` (`ci.yml`,
which calls `gate.yml`, `docs.yml`, `fuzz.yml`, `matrix.yml`, `determinism.yml`,
`oracle.yml`) ends
with a job `issue`, which runs only when another job of the run failed or was stopped at
its time limit, and the run was scheduled, started by hand on `dev`, or (`ci.yml`,
`docs.yml`) a push (never on a pull request or a branch). `ci.yml` reports its lint and Linux jobs
(`issue-linux`) and its sanitizer jobs (`issue-sanitizers`) as soon as each group ends,
and the rest from `issue`, so that a fast failure does not wait for the platforms. Each
calls `.github/actions/report-failure`: for each job that failed or was stopped at its time
limit (not one cancelled with its run), the open issue
titled "WORKFLOW: JOB failed" gets a comment with the run, the commit and the failing
input; when none is open, a new one is opened with the same. The failing input is the
commits since `main` and the failed no-OOM records (`ci.yml`), the inputs that crashed
(`fuzz.yml`), or the matrix cells broken outside the known list (`matrix.yml`). Close the issue with the fix. When the next run is green and the cause needs more than
a small fix (a flaky test, a figure of one platform), close it with a comment that names
the box that holds the cause. The next failure opens a new one. Only the reporting jobs get `issues: write`.

The job `plan` of `ci.yml` decides which jobs a run starts ("When each check runs"; the
header of `ci.yml` has the details). A merged commit gets every job but Miri and TSan in
the first push run that starts after it. Miri and TSan run on a push when it changes a
module that allows `unsafe` (`python3 docs/tools/check_drift.py --unsafe`, and the rest
of a module that is a directory), the safe code that its SAFETY comments rely on (`par.rs`
for the core's `node_array/fill.rs`, io's `claim.rs` and `mmap.rs` for the file maps of
`sys/`), the code and tests that the Miri and TSan steps run (the kernels' unit tests,
Leiden's shared state, memtest's readers), or what they run with (`UNSAFE_PATHS` in
`ci.yml`); every job runs every Sunday. A SAFETY comment that comes to rely on another
module, or a Miri or TSan step that comes to run other code, adds it to `UNSAFE_PATHS` in
the same pull request. The performance gate (`gate.yml`) runs in the nightly and weekly
runs, `dev` against the last commit it passed, not on each push. Every job waits for lint to pass: a lint error fails one cheap job, not
every job of every platform.

The caches (`Swatinem/rust-cache`, sccache's entries in the GitHub Actions cache
(`SCCACHE_GHA_RW_MODE`), and `astral-sh/setup-uv`'s cache of the oracle's Python
packages) are written by runs on `dev` and read by every branch. The jobs that need more
than `contents: read` (`CONTRIBUTING.md`, "CI"): the job `plan` of `ci.yml` reads
Actions runs; each `issue` job reads Actions runs and writes issues; the fuzz `corpus` job
pushes its branch.

What the checks of the checks in `tools/gate.sh` are for:

- **`tools/check_portability_canary.py`** breaks the portability rule on purpose. Each
  file under `tools/canary/portability/` is a probe (direct `std::fs`, file access
  through `Path`, clock reads, a DNS lookup, a thread, an inner `allow`, a
  `cfg(not(clippy))` block, a platform `cfg`, `std::os`, an I/O dependency); the
  script adds it to a scratch copy of the core under `target/portability-canary/`,
  runs the check the probe names, and fails unless that check fails with the message
  the probe expects. A check that has quietly stopped checking — `clippy.toml` moved,
  a list entry deleted, an allow-list widened — is caught this way. A new way around the
  rule gets a probe in the pull request that closes it. The probes under
  `tools/canary/allocation/` do the same for the allocation rule (below; `CONTRIBUTING.md`, "The allocation rule") in each kernel
  crate.
- **`tools/check_wasm_toy.py`** runs a toy kernel (degrees of a generated graph,
  through `ByteSource`, `NodeId` and `par`; `tools/wasm-toy/`) and the edge-map
  framework's kernels (PageRank, the proof WCC, BFS over the raw and the compressed source)
  natively with rayon and as wasm32 in Node, and compares the hashes.
- **`tools/check_wasm_codec.py`** applies the wasm toy's pattern to the adjacency codec:
  the `simd128` decoder in Node must agree with the scalar one.
- **`tools/check_container_python.py`** has `everygraph-io`'s example `container_sample`
  write a container. `tools/eg_container.py`, a reader in Python written from
  `docs/spec/eg-container.md` alone, must then agree with the Rust reader, on the sample
  and on files patched to exercise the reading rules (fallback past a damaged or
  rule-breaking table, the tie between header blocks, required features of the older
  block). It must also verify the hashes and report a damaged section.
- **`tools/check_columns_python.py`** has the example `columns_sample` write property
  columns of every type (`docs/spec/eg-columns.md`). pyarrow, on a slice of a memory map
  of the file, must read the values given to the writer, with every buffer in the map at
  a multiple of 4096 where the layout section says; the statistics must equal those it
  recomputes exactly (`fractions.Fraction`); Polars must read the same values; and the
  sections pinned by the golden test of `crates/everygraph-format/tests/all/columns.rs` must
  be among those read. Then the same reading of every column of three graphs built by
  `everygraph ingest --weight --time` (one per `duplicates` option), which must also
  agree with the input as the script reads it. `--big` runs the 2^27-row check of the
  research decision B17
  (about 3 GB of memory, two minutes).
- **`tools/check_tsan.py`** runs the tests of the parallel code under ThreadSanitizer
  on the pinned nightly (`-Zsanitizer=thread -Zbuild-std`): the core's with default
  features (rayon), the edge-map framework's (`everygraph-kernels`, its unit tests and
  `tests/framework.rs`) and three tests of Leiden (`everygraph-community`). Then
  `tools/canary/tsan/`, a toy kernel on `par` with a deliberate data race, must be
  reported. A crate with parallel state joins by a line in the script's `TESTS`.

Not in CI yet: the threaded wasm32 build (issue #108, which describes the job).

For wasm32, CI builds the core and `everygraph-ingest` for wasm32, and builds and lints `everygraph-format`, `everygraph-kernels`,
`everygraph-engine`, `everygraph-community`, `everygraph-map` and `everygraph-query` for it.

## The portability rule

No single tool can check the portability rule, so it is checked in pieces. Each piece covers what
is written next to it and nothing more:

| What is checked | By | What it does not cover |
|---|---|---|
| Named items of `std` that reach the file system (`std::fs`, the querying methods of `Path`), threads, the clock (`now` and `elapsed`), the environment, the process, the network (sockets, name resolution) and the standard streams (including `println!` and friends) | The portability list of `tools/lints.toml`, written into the `clippy.toml` of each crate that takes it, through `disallowed_types`, `disallowed_methods` and `disallowed_macros` | An item that is not on the list. Clippy cannot disallow a module, so the list is kept by hand |
| That those lints cannot be switched off | `#![forbid(…)]` at the crate root: an inner `#[allow]` or `#[expect]`, also of a group such as `clippy::all`, is error E0453 under clippy | Removing the `forbid` line — next row |
| That the `forbid` line is present in every crate root of the core, that every entry of `clippy.toml` names something (clippy only warns about an entry it cannot resolve, and `-D warnings` does not make that an error), that code is compiled only under conditions the lint runs cover (`test`, `feature = "parallel"`, `target_pointer_width`), and that every dependency, direct or transitive, normal or build, is on an allow-list | `tools/check_core_portability.py` | Code pulled in from outside the crate directory with `include!` or `#[path]` |
| Anything under `std::os`, and dependencies that do not compile for the target | `cargo build -p everygraph-core --target wasm32-unknown-unknown --no-default-features` | Everything that compiles for wasm32 and fails when called: all of the rows above |
| System calls and foreign functions declared in the crate itself | `#![deny(unsafe_code)]` at the crate root (an `unsafe extern` block is rejected too); `tools/check_core_portability.py` checks that the line stays, that only `src/node_array/fill.rs` allows `unsafe` (`CONTRIBUTING.md`, "`unsafe`") and that no file declares or exports a foreign function | A foreign declaration the script's pattern does not match |

The rule is enforced in full for `everygraph-core` only. Clippy reads the `clippy.toml`
nearest to the crate it checks, so `tools/lints.py` writes the same portability list into
the `clippy.toml` of every crate that builds for wasm32 (format, ingest, kernels, engine,
community, map, query), and `tools/lints.py --check` fails when a copy differs. Their
roots forbid the lints, except ingest, whose module `native` (a feature wasm32 builds
leave out) is allowed with its reason. The canary probes each of these crates. The script
does not check them, and their dependencies are checked only by the wasm32 builds and by
review. The list does not apply to `everygraph-io` (`CONTRIBUTING.md`, "Crates").

## The allocation rule

The rule is in `CONTRIBUTING.md`, "The allocation rule". The core's types size their
segments for the target: a `NodeArray` is one segment on 64-bit targets, and a
`NodeArray` or a `SegVec` has segments of at most 1 GiB on wasm32; a `ScratchPool` holds
one buffer per chunk that can run at once (the plan's thread count).

In the kernel crates (`everygraph-kernels`, `everygraph-engine`, `everygraph-community`,
`everygraph-map`, `everygraph-query`) and in `everygraph-io`, the allocation list of
`tools/lints.toml` disallows the ways of sizing a buffer directly —
`Vec::with_capacity`, `reserve`, `resize`, `vec![x; n]`, `HashMap::with_capacity` and
the like. Each kernel crate root forbids the lint, so it cannot be allowed locally; io
allows it in its fault injection and in one function that copies a result column into
an Arrow array. `tools/check_portability_canary.py` checks that each crate still
catches every entry. What no lint sees: growth through `push`, `extend`, `collect` and
`clone`. Small vectors use those; a large one is a review finding, and what catches it
is a counting global allocator in the kernel tests that asserts heap bytes ≤
`Budget::used()` plus a fixed slack (#53). `everygraph-ingest` and `everygraph-format`
do not take the list yet: about 200 places in them size a buffer directly.

## The numerics rule

| What is checked | By |
|---|---|
| No std transcendental (`sin`, `exp`, `ln`, `powf`, `powi`, … on `f64` and `f32`), no `libm::pow`, and no `rand`, `getrandom` or `fastrand` generator in a crate that produces results; use `everygraph_core::math` and `everygraph_core::rng` | The numerics list of `tools/lints.toml`, in the `clippy.toml` of every product crate that has one and in the root `clippy.toml`, which every other crate without a `clippy.toml` of its own reads. `tools/lints.py` writes the copies, and its `--check` (in the lint job) fails if one differs. The canary probes every product crate. The harness has its own `clippy.toml` without lists: its statistics are not results |
| No `rand` except through proptest, no `getrandom` except through `rand_core` and TLS, no `fastrand` | `deny.toml` |
| No float reduced by the edge-map framework's blocks: no `impl Reduce for` a type that holds `f32` or `f64` in a product crate; a float total goes through `ExactSum` | `tools/lints.py --check`, by a scan of the sources (the rule is in `everygraph_kernels::edge_map`, "Determinism") |
| A result does not depend on the thread count, chunking, source or repetition; the edge-map reduction and `par::map_ranges` add in their specified order | `crates/everygraph-determinism` (weighted graphs with weights over 2^-20 to 2^21; order probes, R15b), sampled on every pull request, in full in `determinism.yml` |
| The pinned functions, `sqrt`, `mul_add`, `ExactSum` and the generator give the same bits on x86-64, i686, aarch64, macOS, Windows and wasm32 | `crates/everygraph-core/tests/all/numerics_golden.rs` in every test run of the core, and in Node through `tools/check_wasm_toy.py` |
