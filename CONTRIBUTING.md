# Contributing to Everygraph

Issues and pull requests are welcome. Before larger work, find the issue for it or open
one: the issues on GitHub are the plan. Run `tools/gate.sh fast` before you push.

What the project asks of every change:

- **Exact results inside the memory budget, on every graph and every machine.**
- **The simplest code that serves a needed feature.** A refactor or a rename that makes it
  clearer is welcome. Complexity comes in only with a measured benefit, and a useful
  feature is never cut to make the code simpler.
- **Production practice first, papers second** (DuckDB, Spark, Neo4j GDS, Polars, …).
- **Few strong tests,** on small graphs of several families.
- **Only the present.** Git history is the archive.

This page has the rules of the product, its code and its numbers. How the work is done is in
[docs/WORK.md](docs/WORK.md); why the engine has this shape, in
[docs/DESIGN.md](docs/DESIGN.md); who decides, in [GOVERNANCE.md](GOVERNANCE.md).

## Checks

`tools/gate.sh` is the one list of the Linux checks; hosted CI runs its steps.

```sh
tools/gate.sh fast      # format, lints, the nested crates: before every push
tools/gate.sh changed   # the tests of the changed packages and of what depends on them
tools/gate.sh merge     # fast, all tests, the document and Python checks: before a merge
tools/gate.sh full      # every Linux x86_64 check of CI; --miri adds Miri and TSan
tools/gate.sh list      # each step, its CI job and its command; --only NAME runs one
```

`git config core.hooksPath tools/hooks` makes `git push` run `fast`. Run a gate under a
hard memory limit: `tools/bound.sh 16G tools/gate.sh changed`. When each check runs:
`docs/WORK.md` § 6. What each one proves and how to run it: the header of its script.

### Tests

- **`cargo nextest run` is the runner,** here and in CI: each test has a process of its own, and
  some count the memory of the whole process. Under `cargo test`, where the tests of a binary
  share one, those fail without a defect. `cargo test` is for the doc tests, and where a tool or
  a workflow names it.
- **One integration-test binary per crate:** `tests/all/main.rs` declares one module per
  file and the shared helpers (`mod support;`). A file has a binary of its own only when
  it sets a `#[global_allocator]`, has `harness = false`, changes or measures state of the
  whole process, or a job or tool selects it by name. A test that runs itself in a child
  process names itself with its module (`container::…`).
- **One size switch,** `EVERYGRAPH_TIER` (`everygraph_oracle::tier`): `pr` in the local
  gate, `nightly` on each push to `dev`, `release` for the exhaustive grids. A test of
  more than 10 s takes its size from `tier().pick(pr, nightly, release)`.
- **Fixtures.** Graphs, corpora and random numbers come from `everygraph-oracle`
  (`corpus`, `generators`, `strategies`, `rng`), which stays below the format and I/O
  crates so that its references never depend on the code they check. Stored graphs, graph
  files and the JSON schemas come from `everygraph-fixtures`. A helper that a second crate
  needs moves to one of the two.
- **Tests of public behaviour** are in the crate's `tests/`; a source file has a
  `#[cfg(test)] mod tests` only for its private items.

### Fuzzing

Code that parses bytes has a fuzz target in its crate's `fuzz/` package, with its corpus
under `fuzz/corpus/TARGET`. The fix of a crash commits its input to the corpus. Code that
writes has a fault-injection sweep (`everygraph_io::faults`). How to run them: the
header of `tools/fuzz.sh`.

### Mutation testing

Each missed mutant is killed by a test or explained. **A mutation score is never shown as
an argument for correctness:** the oracle and its metamorphic relations catch the faults
that no mutant stands for. Capacity arithmetic is mutated: a survivor that makes a
reservation smaller than what it covers is a test gap. Code that needs no test is
excluded by a pattern with its reason in `.cargo/mutants.toml`, never by
`#[mutants::skip]`. How to run it: the header of `tools/mutants.sh`.

## Clean code and honest numbers

**Lints.** Levels are only in `[workspace.lints]` of the root `Cargo.toml`; every crate
has `[lints] workspace = true`. A lower level at a crate's root, and every `allow`, has
its reason beside it.

**Nothing unused, nothing duplicated.** No unused dependency (`cargo machete`), no public
item whose only caller is a test (`tools/unused_pub.py`), no second copy of a helper, no
old implementation beside its replacement. Each crate says what it owns in its crate docs. The
code of an experiment does not enter `dev`: its result goes to the record or the issue that
needed it, and its evidence is cited as `COMMIT:path`, a commit that holds it. The repository
names no host path (`tools/check_host_paths.py`).

**One function, one step.** A function does one thing, which its name says, and reads from top to
bottom without a search for where a value was set. A change that adds a step to a function that
already has several splits it first, in a commit of its own with no change of behaviour. Length is
a sign and not a rule, and nothing has a line limit. A function is not cut only to be short: a piece
that has no meaning of its own is worse than the length.

**The best form known today.** Who works on a module of the product leaves it as one would write it
now, with all that it must do. Nothing enters in a form that we already plan to replace, and a pull
request leaves no known defect or weakness in the lines that it adds or changes. To rewrite a part
that has become hard to read or to change is part of the work, not an extra: it is a commit of its
own, with the same results, memory and speed, and the tests that show it. The scope is the modules
that the work touches, so that a review can still read it. A weakness of form that is seen elsewhere
is a box with a milestone, not a line of polish: the next work on that file does it, and at the
latest the close of that milestone.

**Tests.** A test earns its place by the faults it would catch.

- It names the property that it checks, and a source of truth that is not the code under test.
  A new one names a mutant or a planted bug that it kills. Extend a test before you add one.
- No sleep, and no assertion on the time of the clock.
- Prefer a property, an oracle comparison or a metamorphic relation, on a path, a star, a
  grid, a random and a skewed graph, with duplicates, self-loops and isolated nodes.
- A test that no mutant can make fail is rewritten or removed.
- A writer's output is opened with the strictest reader (`verify --deep`).
- A planner bound is tested against the run's reservation, stage by stage, on a graph
  larger than the block slack.
- A golden text comes from inputs that do not depend on the platform (read mode, page
  size, thread count, the system's error texts).

**A kernel or a format is done only with:**

- an independent oracle or metamorphic relation that would catch a wrong answer;
- a fuzz target replayed in CI, if it parses bytes;
- fault injection, if it writes;
- a mutation audit with no surviving mutant left unexplained;
- an interleaved A/B against the best known implementation, not only against our own
  previous code.

**Performance changes: the paired-round gate.** Faster, slower or no detectable change is
a verdict of A and B in paired, interleaved rounds inside one harness run
(`run --interleave --compare-by`, `bench/README.md`, "The regression gate"), never of a
number from another day.

**The validation-matrix rule.** No default, constant or threshold rests on a few graphs or
one machine (ADR 0030). A fixed constant needs a result that is flat across the
validation matrix (`bench/README.md`, "The validation matrix"); else the value comes from
counts of the graph and the operation, rates measured in the run, or the user's budget.
The pull request names the matrix run that supports it. **When a solution helps one kind of
graph and harms another** (ADR 0039): first one that is good for both; else the engine
chooses, by such a count and never by a family's name; else the smaller harm in the worst
case. An option is added only when it changes what a result means or promises, or when the
user knows what the engine cannot; one that serves only to go faster is a defect.

**No numeric bars.** No criterion says "within N×" or "under N seconds". A change is accepted on
the two guarantees and on a recorded comparison with the best known implementation, like for
like. A gap is a finding with an issue, not a failed bar.

## Numbers

- **Every number is official or exploratory, and says which.** *Official*: an idle machine, the
  benchmark harness, a result file. The documentation, a paper and a release use no other as the
  speed of the product. *Exploratory*: taken beside other work; only a ratio of interleaved
  runs, a count that the load does not change, or a quality that is always the same.
- **Every number names its source,** or says that it is an estimate.
- **A measured number stands beside its result file,** in `docs/FINDINGS.md` or `docs/DESIGN.md`.
  The README quotes none: a number on a front page goes stale.
- **Compare like with like,** and say it beside the number: algorithm, precision, threads, kernel
  or whole call, durability, form of the file. Check what a reference tool really ran.
- **Never speak in general from one kernel, one graph or one machine.** Name the case.
- **Say what failed and what was not done** as plainly as what worked.
- A trial of an operation that starts from a node uses at least 16 sources, drawn from a seed
  that is written down before the measurement. On one graph, three sources gave the opposite
  answer to 16.

## Crates

What each crate owns is in its crate docs. Python for the oracle's references is in
`oracle/`, and no engine crate depends on it. A crate with no content has no
dependencies. A crate that uses the core depends on it with `default-features = false`:
only the artifacts that ship with threads (the command and the Python extension) enable
`everygraph-core/parallel`.

**Adding an algorithm** is its kernel and one declaration (ADR 0032): an
`everygraph_kernels::operation::Entry` in a file beside the kernel (`pagerank/entry.rs`
is one) with its parameters, result columns, capability sheet, counted work and run, and
one line in its crate's `operations()`. The engine, the planner, the determinism grid,
Python and the command line pick it up. It lands `experimental`.
`tools/python_stubs.py` writes its stub.

## The portability rule

`everygraph-core` does not open files, map memory, start threads, read the clock or the
environment, or call the operating system (ADR 0002). Code above it reaches bytes
through `ByteSource` and threads through `everygraph_core::par`; `everygraph-io` is the
one crate for the system's I/O.

- The lint lists (portability, allocation, numerics) are in `tools/lints.toml`;
  `tools/lints.py` writes each `clippy.toml` from it. A new crate is one line there.
- A new dependency of the core goes, with its own, into `ALLOWED_DEPENDENCIES` of
  `tools/check_core_portability.py`, with what it does on a target without a system. It is
  pure Rust. Rayon is a direct dependency of the core only, memmap2 of `everygraph-io`
  only.
- A new `cfg` condition in the core goes into `ALLOWED_CFG`, with a clippy step of
  `tools/gate.sh` that compiles it.
- **Code in the core must not block** (`Mutex::lock`, `Condvar::wait`, `recv`): a
  browser's main thread may not wait. Nothing checks it.

No single tool can check the rule. Each piece covers what stands beside it and no more:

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

CI builds the core, format, ingest, kernels, engine, community, map and query for wasm32, without
threads (#108).

## The allocation rule

Every large buffer is reserved against the user's memory budget before it is allocated
(ADR 0035). Code that allocates takes a `Memory` handle and holds memory through the
core's types that own the buffer and its reservation: `NodeArray` (fixed length), `SegVec`
(grows), `ScratchPool` (per thread), and as the last resort a `Reservation` beside
anything else. A refusal is a typed error (`MemoryError::Budget`), never an abort. A plan
adds up the sizes first (`bytes_for`, in `u64`), so that a kernel is refused before it
allocates.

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

A result has the same bits on every supported platform (ADR 0014), by the rules R1–R15
of `docs/spec/numerics.md`; the docs of `everygraph_core::math` and
`everygraph_core::rng` say how. No lint sees these: `Iterator::sum` on floats (use
`math::sum`), `f64::max` where signed zeros or NaN can tie (use `total_cmp`), and a float
sum whose order depends on the schedule (use `ExactSum`, or integers).

| What is checked | By |
|---|---|
| No std transcendental (`sin`, `exp`, `ln`, `powf`, `powi`, … on `f64` and `f32`), no `libm::pow`, and no `rand`, `getrandom` or `fastrand` generator in a crate that produces results; use `everygraph_core::math` and `everygraph_core::rng` | The numerics list of `tools/lints.toml`, in the `clippy.toml` of every product crate that has one and in the root `clippy.toml`, which every other crate without a `clippy.toml` of its own reads. `tools/lints.py` writes the copies, and its `--check` (in the lint job) fails if one differs. The canary probes every product crate. The harness has its own `clippy.toml` without lists: its statistics are not results |
| No `rand` except through proptest, no `getrandom` except through `rand_core` and TLS, no `fastrand` | `deny.toml` |
| No float reduced by the edge-map framework's blocks: no `impl Reduce for` a type that holds `f32` or `f64` in a product crate; a float total goes through `ExactSum` | `tools/lints.py --check`, by a scan of the sources (the rule is in `everygraph_kernels::edge_map`, "Determinism") |
| A result does not depend on the thread count, chunking, source or repetition; the edge-map reduction and `par::map_ranges` add in their specified order | `crates/everygraph-determinism` (weighted graphs with weights over 2^-20 to 2^21; order probes), sampled on every pull request, in full in `determinism.yml` |
| The pinned functions, `sqrt`, `mul_add`, `ExactSum` and the generator give the same bits on x86-64, i686, aarch64, macOS, Windows and wasm32 | `crates/everygraph-core/tests/all/numerics_golden.rs` in every test run of the core, and in Node through `tools/check_wasm_toy.py` |

## Integers

Node ids are `u32`, edge offsets `u64`, and `usize` is only an index into memory
(ADR 0003). Use `NodeId` and `EdgeOffset`, whose narrowing returns an error; clippy
refuses an `as` that can lose a value. Sizes of data (file lengths, byte offsets, budgets)
are `u64` on every target.

## `unsafe`

`unsafe` is only in the modules that `python3 docs/tools/check_drift.py --unsafe` lists.
Every other crate root forbids it; the root of a crate that holds one denies it, and so
does a heap test, which includes the counting allocator of `everygraph-memtest`.

To add a module, in one pull request with an independent review:

1. Take `#![forbid(unsafe_code)]` from the crate's root; the workspace still denies it.
2. Put the code in one module with a safe public interface, `#![allow(unsafe_code)]`, and
   a module comment with a paragraph "Why safe code is not enough:" (with the
   measurement, if the reason is speed) and one "Miri test:" with its command, or why none
   is possible.
3. Each block has one unsafe operation and a `// SAFETY:` comment with the invariant it
   relies on.
4. Tests reach every block and pass under Miri.
5. Add its Miri run to `tools/gate.sh` (`--miri`) and to the sanitizers job of `ci.yml`,
   and to that workflow's `UNSAFE_PATHS` the module, the safe code its SAFETY comments
   rely on, and its tests.

## Comments and documents

- **Simple Technical English** everywhere: short sentences, one idea each, common words,
  active voice.
- A document describes the project as it is: no history, and no plan but the issues and
  `docs/ROADMAP.md`.
- A comment says only what the code cannot: why, an invariant, a reference. It names no
  pull request, closed issue or experiment, and keeps no measurement: that goes to
  `docs/FINDINGS.md` or an ADR.
- Each rule is written once; other files link to it.
- A docstring or a help text cites no section of a document: its reader cannot open it.
- An issue is cited as `#N`, with a few words when the number alone does not tell.

## Rust version

`rust-toolchain.toml` pins the release that builds, lints and tests everything, and
`rust-version` in the workspace manifest is the same (`tools/check_toolchain.sh`). A newer
one is a pull request of its own, with the fixes its lints ask for; so is a move of the
nightly (`tools/nightly-toolchain`). The code needs 1.100 or newer: `SegVec` uses
`std::alloc::Allocator` and `Vec::new_in`.

## Builds

Benchmark numbers come from the release profile (fat LTO, one codegen unit). Nothing sets
`target-cpu=native`: code that wants AVX2 or NEON detects it at run time. Run tests
without `--release`: the `dev` profile has `opt-level = 1` and no debug info; for the
lines of a backtrace, set `CARGO_PROFILE_DEV_DEBUG=line-tables-only`.

## Dependencies and licences

Every source file starts with `// SPDX-License-Identifier: Apache-2.0 OR MIT`. `deny.toml`
lists the licences a dependency may carry; adding one is a licensing decision, not a build
fix. `Cargo.lock` is committed, and `cargo update` is a pull request of its own. The core
takes no C or C++ dependency (ADR 0001). A new build script or procedural macro, or one
that changes, updates its row in [docs/dependencies.md](docs/dependencies.md).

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
  `crates/`) are CC BY 4.0. [LICENSE-DOCS](LICENSE-DOCS) says exactly which
  paths it covers; code inside those files stays `Apache-2.0 OR MIT`.
- Code written by someone else is accepted only under a licence that `deny.toml` allows,
  with its copyright notice kept and an entry in
  [THIRD-PARTY-NOTICES.md](THIRD-PARTY-NOTICES.md). Say in the pull request where it
  came from. Copyleft code is not accepted.

### Who submits a change answers for it

Whatever tools helped to write it, the person who submits a pull request is its author: they
have read and understood the change, they answer for it in review, and they confirm that it
does not reproduce code under a licence the project cannot accept.

### Review

Every change reaches `dev` through a pull request that follows
`.github/pull_request_template.md`, is reviewed and is merged by squash. Kernels, file formats,
readers of data from outside, `unsafe`, the planner and the accounting of memory need an
independent review.

- The pull request says what changed, each box of its issue with its evidence, and what is left.
- A box that you cannot meet is not made easier: leave it open, with the measured value.
- A decision merges with its code: its record, its row in `docs/adr/README.md` and, when a user
  sees it, the document that owns the subject (`design/DECISIONS.md` has the list). What a user
  sees or types is designed before it is built.
- A rework holds no optimization. One of a kernel shows its A/B per list on a graph of low degree
  (a road graph) before the review.

Behaviour follows the [code of conduct](CODE_OF_CONDUCT.md); security problems are reported
privately, as [SECURITY.md](SECURITY.md) says.

### What the project commits to

- The format specifications are public and versioned: every format the engine writes
  is specified in this repository under CC BY 4.0, with a version in the format itself.
- No feature is held back for a paid edition.
- No telemetry: the software does not send anything anywhere unless the user asks it to.
