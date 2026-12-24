# Contributing to Everygraph

Issues and pull requests are welcome. In short:

1. Before larger work, find the issue for it or open one. The planned work is a set of
   issue files under `plan/issues/`, published as GitHub issues.
2. One pull request per lane: the work of one or more issues on the same crates
   (`docs/WORKER.md` § 7). Run `tools/gate.sh fast` before you push ("Checks").

What the project asks of every change:

- **Exact results inside the memory budget, on every graph and every machine.** No
  default or constant rests on a few graphs or on one host ("Clean code and honest
  numbers").
- **The simplest code that serves a needed feature.** Nothing unused, nothing duplicated,
  no old path left beside its replacement. A large refactor or a rename is welcome when
  the result is clearer. Complexity comes in only with a measured benefit, and a useful
  feature is never cut to make the code simpler.
- **Production practice first, papers second,** as the source of a design (DuckDB, Spark,
  Neo4j GDS, Polars, …).
- **Few strong tests,** on small graphs of several families: property, oracle and
  metamorphic tests rather than many hand-written cases.
- **Only the present.** Code comments and documents describe what is; git history is the
  archive.

This file holds the coding and test rules of the Rust workspace and the rules of CI. Which
check runs when, and how each rule is checked, is in [docs/checks.md](docs/checks.md). How
work is planned, reviewed and merged is in [CLAUDE.md](CLAUDE.md) and
[docs/WORKER.md](docs/WORKER.md); why the engine
is shaped this way is in [docs/DESIGN.md](docs/DESIGN.md). Licensing, review, the code of
conduct and the security policy are in the last section, "Licensing and review".

## Checks

`tools/gate.sh` is the one list of the Linux checks, on current stable Rust; each step
names the CI job that runs it, and hosted CI runs its steps with `--only`:

```sh
tools/gate.sh fast            # fmt, the lint job, the Windows-target clippy, the nested crates
tools/gate.sh changed         # the tests of the changed packages and their dependents; the oracle's
                              # seeded half when the change reaches what it builds
tools/gate.sh merge           # fast, tests, doctests, the document checks, Python checks
tools/gate.sh full            # merge and every other Linux x86_64 check of ci.yml and docs.yml
tools/gate.sh merge --oracle  # and the oracle's corpus half; --seeded, its seeded half
tools/gate.sh full --miri     # and the Miri and ThreadSanitizer runs, on the pinned nightly
tools/gate.sh list            # each step: its tier, its CI job, its command
```

Run `fast` before every push (`git config core.hooksPath tools/hooks` makes the `pre-push`
hook run it) and run a gate under a hard memory limit
(`systemd-run --user --scope -p MemoryMax=16G -p MemorySwapMax=0 -p OOMPolicy=continue`:
a test the kernel kills for memory fails alone, not the whole gate). Which check runs at
each phase (a push, a pull request, a merge, the long-run queue, GitHub, a milestone
close, a release) is in `docs/checks.md`, "When each check runs"; why the clippy runs,
Miri and the pinned nightly are set up as they are is in its "The local gate". Offline,
`cargo deny check bans licenses sources` skips the advisories. Moving the nightly pin
(`tools/nightly-toolchain`) is a pull request of its own.

### Tests

- **One integration-test binary per crate:** `tests/all/main.rs` declares one module
  per file and the shared helpers once (`mod support;`), so a crate links one test
  binary, not one per file. A file keeps a binary of its own only when it sets a
  `#[global_allocator]`, has `harness = false`, changes or measures state of the whole
  process (the process's ledger, a job object: `cargo test` runs a binary's tests in one
  process), or a CI job, a tool or `.config/nextest.toml` selects it by name
  (`--test NAME`, `binary(NAME)`). A test
  that runs itself in a child process names itself with its module (`container::…`).
- **One size switch,** `EVERYGRAPH_TIER` (`everygraph_oracle::tier`): `pr` (or unset)
  in the local gate, `nightly` in hosted CI on each push to `dev` (before `main`
  moves), `release` for the exhaustive grids (the determinism workflow, the oracle's
  nightly run). A test of more than 10 s takes its size from
  `tier().pick(pr, nightly, release)`, smaller at `pr`; no other variable sets a size.
- **Fixtures:** graphs, corpora and random numbers come from `everygraph-oracle`
  (`corpus`, `generators`, `strategies`, `rng`). What needs the format and I/O crates
  comes from `everygraph-fixtures`: a graph in every storage the sources read
  (`Stored`), a graph file as a build writes it (`file`), the JSON schemas of the docs
  (`schema`). The oracle stays below the format and I/O crates, so that their tests can
  use it and its references never depend on the code they check. A crate's
  `tests/support` holds only what is its own; a helper that a second crate needs moves
  to one of the two.

### Fuzzing

Code that parses bytes has a fuzz target ("Clean code and honest numbers") in a `fuzz/`
package of its crate, with its corpus committed under `fuzz/corpus/TARGET`. A crash leaves
its input under `fuzz/artifacts/TARGET`; the fix commits it to the corpus. Code that
writes has a fault-injection sweep (`everygraph_io::faults`). The commands, the bounds of
each run and the checks around the targets are in `docs/checks.md`, "Fuzzing".

### Mutation testing

**A mutation score is never presented as a correctness argument.** It measures how
strongly the tests react to small changes; the oracle and its metamorphic relations catch
the faults no mutant couples to. Each missed mutant is killed by a new test or explained.
Capacity arithmetic is mutated: a survivor that makes a reservation smaller than what it
covers is a test gap. Arid code is excluded by a pattern with its reason in
`.cargo/mutants.toml`, never by `#[mutants::skip]` in product code. The commands
(`tools/mutants.sh`), when each run happens, the heap tests that kill capacity mutants
and the pinned version are in `docs/checks.md`, "Mutation testing".

## CI

GitHub Actions, the workflows under `.github/workflows/`, on GitHub-hosted runners only.
When each workflow runs is in `docs/checks.md`, "When each check runs". The workflows
follow these rules:

1. One cheap gate, `lint` (at most 3 minutes), that every other job needs, the other
   platforms included.
2. One job per concern. Its name says the concern in a few words. A rerun repeats only
   that job.
3. A Linux check is a step of `tools/gate.sh`, and a Linux job runs a lane of it
   (`tools/gate.sh full --only LANE`), so a failure is reproduced locally with the same
   command.
4. Time limits come from measurement: the 99th percentile × 1.5, rounded up, and at
   least 10 minutes until the job has 20 measured runs. A job that reaches its limit is
   a defect to fix.
5. A check runs in the cheapest phase that still finds its defects soon. A new job needs
   a kind of defect that was seen and that no phase catches today.
6. A test runs where its property can differ. Platform-neutral computation runs on Linux
   only. Miri runs only the tests that reach `unsafe` code ("`unsafe`" below).
7. Steps that use the network are separate steps, retried once.
8. A flaky test is quarantined: a nextest filter and an open issue, and it runs nightly.
   It is never retried silently.
9. Nothing but Rust build output goes under `target/`.
10. One aggregate job, `ci-ok`.

A failed run on `dev` or on a schedule opens an issue. Third-party actions are pinned to a commit, with the version in a comment; workflows get `contents: read` and
nothing else unless a job needs more. The `issue` job, the caches, the permissions, the
checks of the checks and the wasm32 builds are in `docs/checks.md`, "CI".

## Clean code and honest numbers

These rules hold for every pull request. Existing code has no exemption.

**Lints.** Lint levels live only in `[workspace.lints]` of the root `Cargo.toml`, each
with its reason, and every crate has `[lints] workspace = true`. A crate lowers a level
at its root only with the reason beside it (the binaries allow printing). `dead_code`
and the other unused-code warnings are errors under `-D warnings`. Every `allow` names
its reason in a comment beside it.

**Nothing unused, nothing duplicated.** A pull request leaves behind no unused dependency
(`cargo machete` reports nothing; `tools/gate.sh` and the `lint` job of CI run it), no
public item whose only caller is a test, no second copy of a helper (move it to the crate
both callers depend on), no old implementation beside its replacement, and no branch,
scratch directory or prototype once the product has the feature. Each crate states what
it owns in its crate docs. A `lab/` directory stays only while a benchmark spec or a tool
builds or runs its code, and it is frozen: not extended, its bugs not fixed. Then it is
deleted, and evidence from it is cited as `COMMIT:path`, the last commit that holds the
file (`git show COMMIT:path`). The repository
names no host path: tools and documents use the variables of `.env.local.example`
(`tools/check_host_paths.py`). There is no line
limit: the question is whether each piece serves a needed feature in its simplest form.

**Tests.** A test earns its place by the faults it would catch (`docs/WORKER.md` § 5).
Prefer a property, an oracle comparison or a metamorphic relation, run on small graphs of
several families (a path, a star, a grid, a random and a skewed graph, with duplicates,
self-loops and isolated nodes). Mutation testing makes tests stronger, not more numerous:
a test that no mutant can make fail is rewritten or removed. A writer's tests open its own
output with the strictest reader (`verify --deep`). A planner bound that drops is tested
against the run's reservation, stage by stage, on a graph larger than the block slack. A
golden transcript or an expected text comes from inputs that do not depend on the
platform (read mode, page size, thread count, the system's error texts). Tests of public
behaviour go in the
crate's `tests/` directory; a source file keeps a `#[cfg(test)] mod tests` only for its
private items; shared helpers live once.

**A kernel or a format is done only with:**

- an independent oracle or metamorphic relation that would catch a wrong answer;
- a fuzz target replayed in CI, if it parses bytes;
- fault injection, if it writes;
- a mutation audit with no surviving mutant left unexplained;
- an interleaved A/B against the best known implementation, not only against our own
  previous code.

**Performance changes: the paired-round gate.** A claim that a change is faster or
slower comes from A and B run in paired, interleaved rounds inside one harness run, with
one of three verdicts: faster, slower, or no detectable change (`run --interleave
--compare-by`, `bench/README.md` "The regression gate"; `gate.yml` nightly, `dev` against
the last commit it passed). Never compare against a stored
number from another day. `docs/WORKER.md` § 1 says which numbers are official.

**The validation-matrix rule.** No default, constant or threshold rests on a few graphs
or on one machine (ADR 0030). A fixed constant (a segment, block, window or grain size) is accepted only where the result is flat
across the validation matrix (`bench/matrix.toml`, `tools/matrix.py`, `bench/README.md`
"The validation matrix"); otherwise the value comes from counts of the graph and the
operation, rates measured during the run, or the user's budget. The pull request names
the matrix run that supports it, with its calibration and validation subsets.

**No numeric bars.** No criterion is written as "within N×" or "under N seconds": what
acceptance is, is in `docs/WORKER.md` § 1.

## Crates

What each crate owns is in its crate docs (`src/lib.rs`; `src/main.rs` of
`everygraph-cli`). `everygraph-io` is the one crate for OS I/O. The oracle's reference
implementations are Python in `oracle/` (a `uv` project with a lock file); Python lives
there and nowhere else, and no engine crate depends on it. `oracle/run-ci.sh` is the
oracle's part of the checks.

A crate with no content has no dependencies. A crate that uses the core depends on it
with `default-features = false`: a library does not decide whether threads exist. The
artifacts that ship with threads (the `everygraph` command and the Python extension)
enable `everygraph-core/parallel`; feature unification turns it
on for everything they link. `parallel` is a default feature of the core, so a user of
the core alone gets threads.

**Adding an algorithm** is its kernel and one declaration (ADR 0032): an
`everygraph_kernels::operation::Entry` in a file beside the kernel (`pagerank/entry.rs`
is one) with its parameters, result columns, capability sheet, counted work and run, and
one line in its crate's `operations()`. The engine, the determinism grid, the planner,
Python (a `Graph` method, `everygraph/_operations.py`) and the command line (`run` and
`explain`, `everygraph-cli/src/operations.rs`) pick it up. A new entry lands
`experimental`. Run `tools/python_stubs.py` to write its stub, which CI checks.

## The portability rule

`everygraph-core` does not open files, map memory, start threads, read the clock or the
environment, or call the operating system (DESIGN D2; FINDINGS § G). Code above it reaches bytes
through `ByteSource` and threads through `everygraph_core::par`. The rule is checked in
pieces, each with a known gap: `docs/checks.md`, "The portability rule".

**The lint lists** (portability, allocation, numerics) are written once, in
`tools/lints.toml`, with the crates that take each; `tools/lints.py` writes every
`clippy.toml` from it, and its `--check` fails when one differs. Every crate that builds
for wasm32 takes the portability list. A new crate is one line there.

- **Adding a dependency to `everygraph-core` is a portability decision.** Read what it
  does on a target without an OS, add it and its own dependencies to
  `ALLOWED_DEPENDENCIES` in `tools/check_core_portability.py` in the same pull request,
  and say why. Everything on that list is pure Rust (DESIGN D1). `deny.toml`: rayon is a
  direct dependency of the core only; memory maps come from memmap2, only in
  `everygraph-io`.
- **Adding a `cfg` condition to the core needs a lint run that compiles it:** add it to
  `ALLOWED_CFG` with a clippy step of `tools/gate.sh` that selects it.
- **Code in the core must not block** (`Mutex::lock`, `Condvar::wait`, `Barrier::wait`,
  a channel's `recv`): a browser's main thread may not wait. Nothing verifies it today.

## The allocation rule

Every large buffer is reserved against the user's memory budget before it is allocated
(DESIGN D11). Code that allocates takes a `Memory` handle and holds memory through the
core's types that own both the buffer and its reservation: `NodeArray` (fixed length),
`SegVec` (grows; growth reserves first), `ScratchPool` (per-thread scratch), and a
`Reservation` beside anything else, as the last resort. A refusal is a typed error
(`MemoryError::Budget`), never an abort. A plan adds up the sizes first
(`bytes_for`, in `u64`), so a kernel is refused before it allocates. The lints that
enforce this in the kernel crates, and what they miss: `docs/checks.md`, "The allocation
rule".

## The numerics rule

A result has the same bits on every supported platform (DESIGN D14). The rules are
R1–R15 of `docs/research/sota-numerics.md` § 4; the module docs of
`everygraph_core::math` and `everygraph_core::rng` say how to follow them; what is
checked is in `docs/checks.md`, "The numerics rule". To change the numerics list, edit
`tools/lints.toml` and run `tools/lints.py`. Not checked by any lint: `Iterator::sum` on floats
(use `math::sum`), `f64::max` where signed zeros or NaN can tie (use `total_cmp`), and
float sums whose order depends on the schedule (use `ExactSum`, or integers).

## Integers

Node ids are `u32`, edge offsets are `u64`, and `usize` is only an index into memory
(DESIGN D3). Use `NodeId` and `EdgeOffset` and their conversions; widening is infallible
and narrowing returns an error. A bare `as` that can truncate or change sign is a clippy
error (`cast_possible_truncation`, `cast_possible_wrap`, `cast_sign_loss`): on wasm32 and i686 it is a silent bug. Sizes that describe data rather than memory
(file lengths, byte offsets, memory budgets) are `u64` on every target.

## `unsafe`

`unsafe` is allowed only in the modules that `python3 docs/tools/check_drift.py --unsafe`
lists: the Rust files outside `lab/` that allow `unsafe_code`. Each says in its module
comment why safe code is not enough and which Miri test reaches its `unsafe` code; the
check fails when one does not. Every other crate root (each `lib.rs`, `main.rs`, and file
under `tests/` and `examples/`) forbids `unsafe_code`; the root of a crate that holds one
of them denies it instead, and so does a heap test, which includes the counting allocator
of `everygraph-memtest` by `#[path]` and has no `unsafe` of its own.

To add one, in a single pull request:

1. Remove `#![forbid(unsafe_code)]` from that crate's root. The workspace lint
   `unsafe_code = "deny"` still applies to the rest of the crate.
2. Put the `unsafe` code in one module with a safe public interface, and start that
   module with `#![allow(unsafe_code)]` and a module comment (`//!`) with a paragraph
   "Why safe code is not enough:", with the measurement if the reason is speed, and one
   "Miri test:" that names the command (or why none is possible).
3. Give every `unsafe` block a `// SAFETY:` comment that states the invariant it relies
   on, and one unsafe operation per block (`undocumented_unsafe_blocks` and
   `multiple_unsafe_ops_per_block` are `deny`).
4. Add tests that reach every `unsafe` block and pass under `cargo +nightly miri test`.
5. Add its Miri run as a step of `tools/gate.sh` (`--miri`), to a part of the sanitizers
   job of `ci.yml`, and to that workflow's `UNSAFE_PATHS` the module, the safe code its
   SAFETY comments rely on, and its tests.
   The pull request gets the independent review that CLAUDE.md § 4 requires.

`everygraph-core` has one `unsafe` module, `node_array/fill.rs` (the parallel first
write of a per-node array); its other disjoint parallel writes go through the safe
`par::scatter`. The Python bindings forbid `unsafe` in their own code (PyO3 generates the
glue).

## Comments and documents

- Everything in the repository and on GitHub is in **Simple Technical English**: short
  sentences, one idea each, common words, active voice.
- Documents describe the project as it is: no history, no plans outside `plan/`.
- A code comment says only what the code cannot: why, an invariant, a reference. It names
  no pull request, closed issue or `lab/` path, says nothing is "provisional", and keeps
  no measurement history: a measurement goes to `docs/FINDINGS.md` or its ADR.
- Each rule is written in one place; other files link to it.

## Rust version

`rust-toolchain.toml` pins the Rust release that this repository is built, linted and
tested with, on every machine and in every workflow, and `rust-version` in the workspace
manifest is the same release: while nothing is published, one version is simpler than a
minimum of its own (`tools/check_toolchain.sh`). A newer release is a pull request of its
own, with the fixes its lints ask for and `tools/gate.sh full --only canary` green: a
release can rename a function that `tools/lints.toml` names, and the lint then sees
nothing. The code needs 1.100 or newer: it stabilizes `std::alloc::Allocator` and
`Vec::new_in`, which `SegVec` segments need without `unsafe`.
The threaded browser build (#108) will pin its own nightly in its script.

## Builds

The release profile uses fat LTO and one codegen unit; benchmark numbers come from it
(without LTO, PageRank took 1.6× the CPU time; exploratory, interleaved, 2026-11-26).
Nothing sets `target-cpu=native`: code that wants AVX2 or NEON detects it at run time.
The `dev` profile, which tests use, has `opt-level = 1` (a quarter of the test CPU time of
opt-level 0, and no LTO on rebuild) and no debug info, whose names made most of each test
binary: run tests without `--release`, and use `--release` for measurements only. A panic
names its file and line; for the lines of a backtrace, run the failing test with
`CARGO_PROFILE_DEV_DEBUG=line-tables-only`. `lab/` is outside the workspace and keeps its
own flags.

## Dependencies and licences

Everygraph is licensed `Apache-2.0 OR MIT` (DESIGN D23). Every source file starts with
`// SPDX-License-Identifier: Apache-2.0 OR MIT`. `deny.toml` lists the licences a
dependency may carry (dev-dependencies included); adding one is a licensing decision,
not a build fix.

`Cargo.lock` is committed and CI passes `--locked`. Updating dependencies
(`cargo update`) is a pull request of its own; the resolver respects `rust-version`. The
core takes no C or C++ dependency (DESIGN D1, checked by the portability allow-list); for
the other crates nothing checks it yet.

### What dependencies do at build time

[docs/dependencies.md](docs/dependencies.md) holds the audit of every build script and
procedural macro in `Cargo.lock`. A pull request that adds a crate with a build
script or a macro, or a `cargo update` that changes what one does, updates its row there.

## Licensing and review

### Under which licence a contribution comes in

Inbound equals outbound: you license your contribution under the same terms the project
uses for that kind of file, and you keep your copyright. There is no contributor licence
agreement.

- Code — source, scripts, build files, workflows, code samples anywhere — is
  `Apache-2.0 OR MIT`: everyone who receives it may choose either licence. Your
  contribution must therefore be offered under both. Apache-2.0 adds an explicit patent
  licence from each contributor for their contribution (its section 3); MIT is shorter
  and compatible with GPL-2.0. Section 5 of Apache-2.0 says the same about inbound terms.
- Documentation and format specifications (`docs/`, `design/`, and Markdown outside
  `crates/` and `lab/`) are CC BY 4.0. [LICENSE-DOCS](LICENSE-DOCS) says exactly which
  paths it covers; code inside those files stays `Apache-2.0 OR MIT`.
- Code written by someone else is accepted only under a licence that `deny.toml` allows,
  with its copyright notice kept and an entry in
  [THIRD-PARTY-NOTICES.md](THIRD-PARTY-NOTICES.md). Say in the pull request where it
  came from. Copyleft code is not accepted.

### AI-assisted contributions

Welcome, on the same terms as any other. The person who submits the pull request is its
author for every purpose here: they have read and understood the change, they answer for
it in review, and they confirm that the output does not reproduce code under a licence
the project cannot accept. Say in the pull request which tools were used. (The project itself is developed
by AI agents under [CLAUDE.md](CLAUDE.md); [GOVERNANCE.md](GOVERNANCE.md) explains who
is responsible for that work.)

### Review

Every change of code or of a specification reaches `dev` through a pull request that
follows `.github/pull_request_template.md` and passes the checks under "Checks". How a
pull request is scoped, reviewed and merged is in [CLAUDE.md](CLAUDE.md) § 2 and § 4.
Pull requests are merged by squash. A rework pull request holds no optimization. Its
author runs the per-list A/B on a low-degree graph (a road graph) before review. Who
decides, and how that changes as more people join, is in [GOVERNANCE.md](GOVERNANCE.md).
Behaviour in the project follows the [code of conduct](CODE_OF_CONDUCT.md); security
problems are reported privately as described in [SECURITY.md](SECURITY.md).

### What the project commits to

- The format specifications are public and versioned: every format the engine writes
  is specified in this repository under CC BY 4.0, with a version in the format itself.
- No feature is held back for a paid edition.
- No telemetry: the software does not send anything anywhere unless the user asks it to.
