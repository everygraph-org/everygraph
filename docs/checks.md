# How the checks work

Which check runs when and where, and how to run it. The rules that they check are in
`CONTRIBUTING.md`. `tools/gate.sh list` prints the local checks, each with its CI job. The
header of each script says exactly what it proves.

## When each check runs

- A check runs in the cheapest phase that still finds its defects soon, and first on the
  maintainer's machine ("Host" in the table).
- A change of documents alone (`tools/changed_crates.py --documents`) runs the document
  checks and the tests that read a document that differs, in `changed` and in `merge`.
- A gate is red only for its diff. What reads GitHub's issues runs after a merge.
- GitHub runs what that machine lacks (macOS, Windows, Linux aarch64, a clean runner) and the
  scheduled runs. No merge waits for it.

| When | What | Where |
|---|---|---|
| Every push | `gate.sh fast` (the `pre-push` hook); the document checks on a commit that changes `docs/` (`pre-commit`) | Worktree |
| The pull request leaves draft | `gate.sh changed`, once: the tests of the changed packages and of what depends on them, and the oracle's seeded half when the change reaches it | Worktree |
| The same moment, when the change reaches `crates/` or `Cargo.lock` | `ci.yml` on the branch with `only=ready`: the three platforms and the 32-bit tests, the engine's when the branch changes `planner/` | GitHub |
| A merge, of one or more pull requests | `gate.sh merge` in `tools/merge.sh`, with each half of the oracle that the batch reaches (`tools/changed_crates.py --oracle`), and, when what they read changes, the canary (`tools/check_portability_canary.py`), the viewer's checks, the readers of a graph file and of a map file on the fuzz corpora (`tools/check_fuzz_readers.py`) and the tests of the tools. What has a green mark on the same tree does not run again (`tools/green_tree.sh`): the packages that `changed` tested, the steps that an earlier run passed | Host |
| After each merge | The document checks that read the issues: `docs/tools/check_adrs.py`, `check_drift.py` and `check_api_sketch.py`, each with `--github` | Host |
| Daily | `growth`; the oracle's seeded half; the planner's builds whole, at `tier nightly`; `sizes` after a merge of memory accounting, the planner or ingest | Host, queue |
| Each push to `dev` | `ci.yml`: lint, the Linux lanes, the three platforms, the 32-bit tests (the engine's when the push changes `planner/`); Miri and TSan when the push reaches `unsafe` code. `docs.yml`. `viewer.yml` when the push reaches the viewer, also on such a pull request | GitHub |
| Nightly | `fuzz.yml`, an hour a target; `determinism.yml`, the full grid; `oracle.yml`, the nightly suite and the quality of the communities; in `ci.yml`, the no-OOM sizes, the 32-bit tests of the engine and the performance gate (`gate.yml`, `dev` against the last commit it passed) | GitHub |
| Weekly | `matrix validation` on the shape `host`; `tier release` | Host, queue |
| Weekly | Every job of `ci.yml`, with Miri and TSan; `matrix.yml`; the Python package's tests with the wheels of macOS, Windows and Linux (`wheels.yml`); the fuzz canary; the Miri run of the `adjacency` corpus | GitHub |
| The end of a milestone | The whole validation matrix, the seeded bugs, line coverage | Host |
| Before a version | All the mutants of each crate that has them, a crate at a time | Host, queue |
| A release | Every check on the tag; `matrix validation`; the double build (`reproducible.yml`, `-f platforms=manylinux,musllinux,win,macosx`); the wheels, the Python package's tests with them, and the programs to download (`wheels.yml`). One workflow for all of it is #105 | GitHub |

A branch goes to GitHub only for what no gate of this host runs before the merge:
`gh workflow run ci.yml --ref BRANCH`, with `-f only=GROUP` (`ready`, `platforms`, `linux`,
`sanitizers`, `no-oom`), and `-f platform=` and `-f packages=` for the platforms.

## How strict

A check is as strict as its error is hard to see.

- **Full where an error is silent:** results, memory, formats, readers of files, `unsafe`. That is
  properties, seeded faults, and every mutant of the changed lines where mutants say something. In
  the kernels, the communities and the queries the oracle does that work ("Mutation testing").
- **One good example where a person sees the error at once:** words, tables of the terminal, tools.
- **All the mutants of a crate that has them run once before each version,** a crate at a time, and
  not each night in part.

## The long-run queue and the host lock

`tools/longrun.sh` runs the checks too slow for a gate and the measurements of time, one at a
time: `add [--now] [@REF] JOB…`, `start`, `list`. Its header has the jobs, their limits and
the line that each writes to `results.txt`. A job that found nothing to run counts as not
run. `tools/status.py` shows which job is due.

- **A measurement of time** (`time COMMAND…`, or a timed `matrix` subset) goes first, and
  starts by itself when nobody works on the machine. By day nothing stops for it, unless a
  decision waits for it: `add --now`.
- **When nobody works on the machine:** the weekly jobs `matrix validation --shapes host --limit
  32G --jobs 8` and `tier release`, which need its memory.
- **At any time:** `growth`, how the work of each operation grows with the graph
  (`bench/README.md`, "The check of growth"): two to four minutes, and here because a hosted
  runner has no counter of instructions; `gate merge --only oracle-seeded`; the planner's
  builds, which the tier `pr` runs on fewer cases,
  `tier nightly -E package(=everygraph-engine)&test(/^builds::/)`; `sizes`; and, after a merge
  that changes the planner, memory accounting or a kernel, `matrix validation --shapes host
  --limit 32G --ops OP…` on the operations that it reaches. One queued job covers every merge
  before it starts.
- **Mutants** of a whole crate run before a version ("How strict"); those of changed lines, `mutants
  diff last`, when no other job waits: the memory accounting of the core, the crates io, format,
  ingest and engine, and of `everygraph-map` the file (`egmap/`) and the names and layers that it
  takes, where an error is silent. They cost hours. No pull request waits for them.
- **`fuzz`** only reproduces a find of `fuzz.yml`.

A missed mutant or a broken guarantee fails its job and becomes a box that day. The next `mutants
diff` tests other lines, so a run with missed mutants stays red in `tools/status.py`, with their
number and their crates, until an issue has them and says `mutants of COMMIT`. A run in which no
mutant was tested is a failure.

**A matrix job is green on memory** when no run is killed, no process passes its budget,
and every tight-limit run completes. `--limit` is the memory of the cells that run at
once, and `--jobs N` the graphs at once. A timed subset takes `--jobs 1`
(`bench/README.md`, "The validation matrix"; ADR 0035).

**The host lock** (`tools/host_lock.sh`) has two classes: `gate`, the test steps of the
gates of every worktree, a merge gate first, and a suite run by hand (`tools/suite.sh`);
and `long`, the queue and `tools/mutants.sh`.
Runs of one class take turns; the two go at once. `fast` takes no lock.

**The cores.** A gate uses every core. A long run that measures no time has the CPU weight
`idle`: it gets what the others leave. A gate or a suite at that weight is refused, because the
others wait for its turn and its tests have time limits. While a measurement of time runs, it has half of the
cores, and the gates the other half.

## The local gate

- **The core is linted four times** on purpose, once for each configuration: with and
  without `parallel`, 64-bit and 32-bit. The native i686 tests need the 32-bit C runtime
  (`gcc-multilib`). Without it they are skipped, and the Miri run on i686 stands for them.
- **Miri** runs only the tests that reach `unsafe` code, on the nightly of
  `tools/nightly-toolchain`. Those of the adjacency codec run on a sample (`cfg!(miri)`),
  with the scalar decoder and then the SSSE3 one. Those of the core skip the tests named
  `*full_size`.
  The runs on rayon's pool need `-Zmiri-tree-borrows -Zmiri-ignore-leaks`: rayon's
  dependencies break the stricter defaults, our code does not.
- **A test added to a binary that Miri runs** is timed first, alone, with the flags of its
  step in `tools/gate.sh`, and the pull request gives the time:

      NEXTEST_PROFILE=miri-local cargo "+$(cat tools/nightly-toolchain)" miri nextest run \
          -p CRATE --test BINARY -E 'test(=NAME)'

  More than a minute here asks for a smaller size under Miri, unless only that size
  reaches its `unsafe` code. A runner takes 2 to 3 times as long, and has 65 minutes for
  all its binaries.
- **A red test ends the run of nextest here,** and the next run shows the others. On a hosted runner,
  where a run is long to wait for, every test runs and the end of the log has all that failed
  (`EVERYGRAPH_GATE_EVERY_TEST`, set in `.github/actions/gate`).
- **A test that a tool names** must exist (`tools/check_test_names.py`): rename it in both.

## The viewer

`viewer/check.sh` is the whole of it, and `viewer/check.sh firefox` the browser tests in
Firefox (ADR 0041); its header says where the browsers and Xvfb are. It needs Node 24.12 or
later and the network once, for four development packages and the two browsers. The unit
tests hold the reader to `tools/egmap.py`, item by item, on the fixtures of
`everygraph-map` and on copies with damage drawn from fixed seeds
(`viewer/tests/unit/expected.py`). A failed browser test leaves its trace in
`viewer/out/browser/`: `cd viewer && npx playwright show-trace FILE`.

The page that `everygraph open` serves is `crates/everygraph-host/src/serve/viewer.html`, built from
`viewer/` and `design/system/` and kept in the repository, so that `cargo build` needs no Node. A
change of either writes it again with `viewer/check.sh page`; `viewer/check.sh` fails on another one.

## Fuzzing

The targets are in the `fuzz/` package of their crate, outside the workspace
(`tools/fuzz.sh list`): a module of `src/`, its libFuzzer binary in `fuzz_targets/`, its
corpus in `fuzz/corpus/TARGET`. They need `cargo-fuzz` and the pinned nightly.

```sh
tools/fuzz.sh replay                 # every corpus, once: what every CI run runs
tools/fuzz.sh run container 300      # fuzz one target for 300 seconds
tools/fuzz.sh merge container        # then keep only the new inputs that add coverage
tools/fuzz.sh compare                # every corpus in a release and a checked build
```

Every run refuses one allocation above 64 MiB and an input of more than 10 seconds.
`tools/fuzz-harness` also bounds, for each input, the work that the target counts and the
heap it holds beside its ledger, by `a × input length + b`, set per target from its
format. `compare` requires the same digest with and without overflow checks. `canary`
must find an off-by-one planted in the adjacency encoder. `tools/check_fuzz_readers.py`
gives the files to the Rust and the Python readers, and the map files to that of the viewer:
they must agree.

The fault-injection sweep, `everygraph_io::faults` (feature `faults`), fails the k-th
operation of any source or sink; a test runs the work for every k
(`crates/everygraph-format/tests/all/faults.rs`).

## Mutation testing

cargo-mutants, version 27.1.0 (`cargo install cargo-mutants --version 27.1.0 --locked`),
changes the code one small step at a time: a mutant that no test fails on is a test gap.
A run gives way to all other work, under a memory limit of its own.

```sh
tools/mutants.sh diff origin/dev         # the diff of your branch in those crates, and its mutant count
tools/mutants.sh pr 0/1                  # test those mutants (k/n: one shard of n)
tools/mutants.sh crate everygraph-format # every mutant of a crate: before a version
tools/mutants.sh file everygraph-io crates/everygraph-io/src/clock.rs  # those of one file
tools/mutants.sh report                  # the last run as Markdown
```

- **A TIMEOUT is neither caught nor missed,** and the lists give it apart: an endless loop, or
  a host that left the run too little time. No test of these runs has a time limit of its own,
  so a busy host gives more TIMEOUTs, and makes no missed mutant a caught one, unless a test
  measures time.
- **The fast tests run first,** and the first one that fails ends the run of its mutant: the slow
  ones, named in the profile `mutants` of `.config/nextest.toml`, run only for a mutant that the fast
  ones miss. A new test of 10 s or more joins that list.
- Each mutant runs only the tests of its own crate, and no doc test: one that only a doc
  test or another crate would catch is reported as missed.
- The kernels, community and query crates get no whole-crate run: their faults are mostly
  changed algorithms and overflows, which no mutant stands for and the oracle checks.
- **Capacity arithmetic is mutated** (`skip_calls_defaults = false`), since a wrong
  capacity breaks the memory promise. What kills those mutants is a test in the same crate
  that compares the ledger with a counting allocator (`everygraph-memtest`'s, included by
  `#[path]`): `tests/heap.rs` of the core, format, kernels, community and map, and ingest's
  `tests/heap_peak/`.
- What says nothing about a result is not mutated: `exclude_re` in `.cargo/mutants.toml`,
  each pattern with its reason.

## CI

Each workflow's header says when it runs and what its jobs do. The rules of a workflow:

1. One cheap gate, `lint` (at most 3 minutes), that every other job needs.
2. One job per concern, whose name says it. A rerun repeats only that job.
3. A Linux check is a step of `tools/gate.sh`, so that a failure is reproduced here by the
   same command (`tools/gate.sh full --only LANE`).
4. A time limit is the 99th percentile × 1.5 of the measured runs, and at least 10
   minutes before 20 of them. A job that reaches it is a defect.
5. A new job needs a kind of defect that was seen and that no phase catches.
6. A test runs where its property can differ: platform-neutral computation on Linux only.
7. A step that uses the network is a step of its own, retried once.
8. A flaky test is quarantined by a nextest filter and an open issue, and runs nightly. It
   is never retried silently.
9. Nothing but Rust build output goes under `target/`.
10. One aggregate job, `ci-ok`; `tools/promote.sh` moves `main` only to a commit whose push
    run passed.
11. GitHub-hosted runners only. Third-party actions are pinned to a commit. A workflow
    gets `contents: read`, and a job more only when it needs it. Caches are written by
    runs on `dev` only, and by no job whose dependencies build in a small part of its time:
    above 10 GB in all, GitHub deletes the oldest.

**A failed run on `dev` or on a schedule opens an issue,** "WORKFLOW: JOB failed", or adds
a comment to the open one, with the commit and the failing input
(`.github/actions/report-failure`). The pull request that fixes it says `Fixes #N`. When the
cause needs more than a small fix, close the issue with a comment that names the box that
holds the cause.

A job that stopped before what it checks (no runner, the network, a server) has the title
"WORKFLOW: JOB did not reach its tests". It says nothing of the code. Find its cause only
when it comes back within a week. The reporter knows such a job by the name of the step
that failed: a step that prepares a job starts with Install, Cache or Use.

**Miri and TSan on a push** follow `UNSAFE_PATHS` of `ci.yml`: the modules that allow
`unsafe` (`docs/tools/check_drift.py --unsafe`), the safe code that their SAFETY comments
rely on, and what those runs run. A change of any of these updates the list in the same
pull request.

The checks of the checks, and the second readers:

| Script | What it proves |
|---|---|
| `tools/check_portability_canary.py` | Each probe of `tools/canary/` breaks the portability or the allocation rule in one way, and the check it names must fail. A new way around a rule gets a probe in the pull request that closes it |
| `tools/check_tsan.py` | The tests of the parallel code are clean under ThreadSanitizer, and a planted race is found. A crate with parallel state joins its `TESTS` |
| `tools/check_wasm_toy.py`, `tools/check_wasm_codec.py` | A toy kernel, the edge-map framework, the map tree with its layout (on the oracle's corpus) and the `simd128` decoder give the native results in Node |
| `tools/check_list_cost.py`, `tools/check_ingest_cost.py` | A list that is read, and a row that an ingest takes in, cost no more instructions than a limit: counted one by one (`tools/instructions.py`), so the load of the host changes nothing |
| `tools/check_adjacency_python.py` | A writer and a reader of the adjacency in plain Python, written from the specification alone, have the bytes, the lists and the statistics of the Rust ones; a changed bit of an index is refused |
| `tools/check_container_python.py`, `tools/check_columns_python.py` | A Python reader written from the specification alone, pyarrow and Polars read what Rust wrote, damaged files included |

CI builds the core, format, ingest, kernels, engine, community, map and query for wasm32,
without threads (#108).

## The portability rule

No single tool can check it. Each piece covers what stands beside it and no more:

| What is checked | By | What it does not cover |
|---|---|---|
| Named items of `std` that reach the file system (`std::fs`, the querying methods of `Path`), threads, the clock (`now` and `elapsed`), the environment, the process, the network (sockets, name resolution) and the standard streams (including `println!` and friends) | The portability list of `tools/lints.toml`, written into the `clippy.toml` of each crate that takes it, through `disallowed_types`, `disallowed_methods` and `disallowed_macros` | An item that is not on the list. Clippy cannot disallow a module, so the list is kept by hand |
| That those lints cannot be switched off | `#![forbid(…)]` at the crate root: an inner `#[allow]` or `#[expect]`, also of a group such as `clippy::all`, is error E0453 under clippy | Removing the `forbid` line — next row |
| That the `forbid` line is present in every crate root of the core, that every entry of `clippy.toml` names something (clippy only warns about an entry it cannot resolve, and `-D warnings` does not make that an error), that code is compiled only under conditions the lint runs cover (`test`, `feature = "parallel"`, `target_pointer_width`), and that every dependency, direct or transitive, normal or build, is on an allow-list | `tools/check_core_portability.py` | Code pulled in from outside the crate directory with `include!` or `#[path]` |
| Anything under `std::os`, and dependencies that do not compile for the target | `cargo build -p everygraph-core --target wasm32-unknown-unknown --no-default-features` | Everything that compiles for wasm32 and fails when called: all of the rows above |
| System calls and foreign functions declared in the crate itself | `#![deny(unsafe_code)]` at the crate root (an `unsafe extern` block is rejected too); `tools/check_core_portability.py` checks that the line stays, that only `src/node_array/fill.rs` allows `unsafe` (`CONTRIBUTING.md`, "`unsafe`") and that no file declares or exports a foreign function | A foreign declaration the script's pattern does not match |

The rule is enforced in full for `everygraph-core` only. Every other crate that builds for
wasm32 (format, ingest, kernels, engine, community, map, query) takes the same lint list,
which its root forbids to allow, except ingest's module `native`; its dependencies are
checked only by the wasm32 builds and by review.

## The allocation rule

On 64-bit targets a `NodeArray` is one segment; on wasm32 a segment of it, or of a
`SegVec`, is at most 1 GiB. A `ScratchPool` holds one buffer per chunk that can run at
once.

The allocation list of `tools/lints.toml` refuses the ways to size a buffer directly
(`Vec::with_capacity`, `reserve`, `resize`, `vec![x; n]`, …) in the kernel crates
(kernels, engine, community, map, query), whose roots forbid to allow them, and in
`everygraph-io`, which allows them in its fault injection and in one function that copies
a result column. `everygraph-ingest` and `everygraph-format` do not take the list yet.

No lint sees growth by `push`, `extend`, `collect` and `clone`. Small vectors use them; a
large one is a review finding, and what catches it is the counting allocator of the heap
tests, which keeps the heap within `Budget::used()` plus a fixed slack.

## The numerics rule

| What is checked | By |
|---|---|
| No std transcendental (`sin`, `exp`, `ln`, `powf`, `powi`, … on `f64` and `f32`), no `libm::pow`, and no `rand`, `getrandom` or `fastrand` generator in a crate that produces results; use `everygraph_core::math` and `everygraph_core::rng` | The numerics list of `tools/lints.toml`, in the `clippy.toml` of every product crate that has one and in the root `clippy.toml`, which every other crate without a `clippy.toml` of its own reads. `tools/lints.py` writes the copies, and its `--check` (in the lint job) fails if one differs. The canary probes every product crate. The harness has its own `clippy.toml` without lists: its statistics are not results |
| No `rand` except through proptest, no `getrandom` except through `rand_core` and TLS, no `fastrand` | `deny.toml` |
| No float reduced by the edge-map framework's blocks: no `impl Reduce for` a type that holds `f32` or `f64` in a product crate; a float total goes through `ExactSum` | `tools/lints.py --check`, by a scan of the sources (the rule is in `everygraph_kernels::edge_map`, "Determinism") |
| A result does not depend on the thread count, chunking, source or repetition; the edge-map reduction and `par::map_ranges` add in their specified order | `crates/everygraph-determinism` (weighted graphs with weights over 2^-20 to 2^21; order probes), sampled on every pull request, in full in `determinism.yml` |
| The pinned functions, `sqrt`, `mul_add`, `ExactSum` and the generator give the same bits on x86-64, i686, aarch64, macOS, Windows and wasm32 | `crates/everygraph-core/tests/all/numerics_golden.rs` in every test run of the core, and in Node through `tools/check_wasm_toy.py` |
