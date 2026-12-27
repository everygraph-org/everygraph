# ADR 0032 — The operation registry and the engine crate

- **Status:** accepted, partly validated
- **Decision:** § 4 in [DESIGN.md](../DESIGN.md#4-decisions), row D28
- **Date:** 2026-11-30
- **Amended:** 2026-12-01: a holder declares a range `{least, most, elastic}` in place of
  the kind of its bound (ADR 0031, as amended the same day).
  2026-12-09: what an operation touches outside its kernel and its entry, point by point
  ("One declaration per operation, point by point").
  2026-12-25: `weight` is one kind of parameter, which takes a column of the edges too, and
  a pair of the projection has a weight.

## Context

At 8c2e8cdd (`docs/research/review-2026-12/r11-architecture/synthesis.md` § 3.1, code
read; REPORT § 1 item 4, § 7):

- 11 algorithms exist in code; 5 reach the CLI and Python. SSSP, eigenvector centrality,
  multi-source BFS, Leiden, k-hop and views are not wired.
- `run::Operation` lives in `everygraph-kernels`, below `everygraph-community`, so Leiden
  cannot be dispatched at all.
- One operation is written in 8 files: an `Operation` variant and arms in `run.rs`,
  `planner/cost.rs` (memory and time by hand), `planner/mod.rs`, `planner/document.rs`,
  `cli/src/run.rs`, `py/src/{graph,kernels}.rs` and the Python package; the docs by hand.
- Costs are restated by hand per operation, and one `VERSION` covers every result.
- The CLI refuses PageRank and k-core on directed files and on graphs with a weight
  column, with false reasons (audit D-16, D-17).

Production systems wire an operation once. DataFusion, DuckDB and GDAL register a
function in 1–19 lines and derive the rest (r11 T6, r12 T9, code read). Neo4j GDS
requires every algorithm to declare a memory estimate (r11 T7).

## Decision

**One declaration per operation, beside its kernel, collected by a new crate,
`everygraph-engine`,** which sits above `everygraph-kernels` and `everygraph-community`.
Every interface is derived from the registry: the CLI's subcommands, options, help,
completions and JSON usage; the Python methods and their docstrings; the planner's
inputs; the reference documentation.

A registry entry holds:

- **name and version** (the version of the algorithm, which enters the result's cache
  key; `docs/spec/eg-container.md` § 6), and a **category** (centrality, community,
  paths, structure) by which help and the reference documentation group it;
- **parameters** with their type (flag, count, signed integer, real, node, nodes,
  choice, edge property), default, range and doc line, which of them enter the key, and
  a lighter value a refusal may offer. The registry checks a call's values against them
  before anything plans or runs it, and a refusal names the range. A kernel reads a
  value through a typed handle made in a constant, so that a misspelled name or a
  parameter of another type fails to compile;
- **result schema** (ADR 0033); the bytes of the result follow from it;
- **capability sheet:** whether it is deterministic; the regimes it supports; its
  stability tier. Fields return to the sheet with their first reader: the kernel class
  of ADR 0014, exact or approximate, order-free passes;
- **needs:** the representations it reads besides the out-lists, each with how it uses
  it (never, helps, reads when present, needs). The representations are named beside
  the entry, so a crate of algorithms names any of them: the in-lists, the undirected
  projection, the raw copy, each node's degree in the projection, the number of edges of
  each pair, and the column of the edges that a parameter names. The last two reach the
  kernel as one weight per entry: a pair of the projection has the sum of its two
  directions. The parameter `weight` takes `pairs`, `edges` or a column (#440), so no
  entry reads a weight in a way of its own; the engine decides from the column's
  statistics whether it can weigh, before any work;
- **counted work:** state bytes per node, per entry and per worker, per holder; each
  pass over the lists with its access pattern and its count, or a bound on it for
  convergence kernels. These are formulas over the graph statistics, never machine
  constants. The planner reads them (ADR 0031), and `explain` writes the passes in the
  unit of ux-contract P-8;
- **the range of each holder:** the bytes it needs at the least (`least`), the bytes it
  can reach (`most`, or none when no bound is known before the run: SCC's pairs grow
  with the graph's structure), and whether it works in less than its `most` (`elastic`:
  it spills, with the most it then writes to scratch, or it shrinks; Neo4j GDS returns a
  range for the same reason, DuckDB and Velox spill), each a formula. An exact holder
  has `least` equal to `most` (PageRank's state); an upper bound is a `most` the run
  stays under (WCC: 12.54 GiB estimated, 8.53 used at 2^29 nodes, r8 E1). The planner
  puts each holder in a stage of the run (ADR 0031, step 1), plans an elastic holder
  with its least bytes and its scratch, and shows the range. A holder without a `most`
  leaves the plan without a bound, and a stable entry may not have one: its plan is
  refused;
- **run:** the call into the kernel.

**One entry per algorithm.** An entry does not dispatch between algorithms by a
parameter. When the public spelling joins two, a flag names the second entry:
`components(strong=True)` reaches the entry of strong components, whose results keep
the key that spelling gives.

**Stability tiers.** An operation lands as `experimental` and becomes `stable` by the
quality gates of `CONTRIBUTING.md` ("A kernel or a format is done only with"): an oracle
or metamorphic relation, a certificate where one exists, the determinism grid, a mutation
audit, and a recorded like-for-like comparison with the best known implementation.

**Convergence kernels** declare a maximum number of passes; the executor reports the
real count.

**Derived representations are entries too.** The in-lists, the undirected projection,
the oriented lists that triangle counting reads, quotient graphs, the raw tier and the
flat index are built by registry entries of their own, with counted work and a bound
kind like any operation. An operation's capability sheet names the representations it
needs; the planner adds their builders to the plan, under the budget, and `explain`
shows them. A built representation is kept as LAGraph keeps cached properties of a
matrix and Neo4j GDS keeps a projection, and is reused by later calls while it fits.

**The test of the design:** port PageRank and Leiden. Each needs no code for its
operation outside its kernel module and its registry entry, and the CLI and Python list
both without per-operation code.

### One declaration per operation, point by point

Triangles (PR 638), the first operation added on the registry after F0, touched nine
things outside its kernel module and its entry (#641). Production systems wire an
operation once: DuckDB registers a function with one `CreateFunction` that carries its
bind, statistics and documentation; Neo4j GDS generates the catalog, the memory
estimation and the documentation page from one specification class per procedure;
Polars registers an expression in one place. For each point, the decision:

| Point | Decision | Where it stands |
|---|---|---|
| 1. The module line and one line per entry in the crate's `operations()` | **By hand.** The list line is the registration, as a DuckDB extension's `Load` calls `RegisterFunction` once per function. A link-time registry (`inventory`, `linkme`) is a dependency whose platforms must include every target of the core (ADR 0002), for the saving of one line per entry. | built |
| 2. Derived representations are a closed set | **An extension point of the registry.** A derived representation is one declaration that the planner and the session iterate. The engine declares the forms of a graph's lists, which decide the lists a kernel is given (`represent::DERIVED`). An entry declares one that only its kernels understand (`operation::Derived`): its words, the lists it is built from, its counted work as a formula of `Counts` and its build. The planner and the session key both by their value and treat them by the same rules; a run holds what it reads of them to its end, and the session keeps it for later calls while it fits. When a run cannot hold to its end what its entry declares, or could only in a slower regime (in memory, then mapped, then streamed), it builds that for its call alone and frees what the stages of its work no longer read, so that keeping it never raises the smallest budget of a call and never moves a call to a slower regime. | built: the oriented lists of triangles (`FORWARD`), and a toy of the tests |
| 3. A kernel's work has one stage | **An extension point of the registry.** `Work` is a list of stages, each with its step, its holders and its passes, and the planner makes each a stage of the run, as it does for a build. Its peak is its largest stage. | built; the stages of a kernel's work are one phase of the run, which counts the passes of all of them (`docs/ux-contract.md` § 4.1) |
| 4. The framework has no driver that writes one output per entry, and no in-list inside a scan of the out-lists | **An extension point of the framework** (ADR 0012): a scan that gives each node its in-list beside its out-list, and a driver that writes one output per entry; triangles' readers go. | to be filed with the edge-map lock |
| 5. The oracle plug-in and the LDBC test | **By hand, with a check.** A reference stays independent of the registry: the oracle depends on no crate it checks. The plug-in runs each check through the call of the entry that answers it, and the correspondence between a reference and a part of a result is written there; a test fails when an entry of the registry meets no reference (`every_entry_meets_a_reference` in `everygraph-kernels/tests/oracle.rs`). A new reference or metamorphic relation is the kernel author's work. The LDBC test keeps one arm per algorithm of Graphalytics, a list fixed outside the project. | the kernels' plug-in built; the community crate's and the LDBC test's runs through the entries are open in #641 |
| 6. The no-OOM suite lists its kernels | **Derived.** The suite plans and runs, through `run::execute`, each call of an entry's `Entry::variants` on the mapped graph file, undirected or, where the entry runs only there, directed; and the call at its defaults streamed where a stream reads its lists, on the directed file where it builds the projection or its degrees, and on a directed file without in-lists where it builds them (`everygraph_memtest::ops::ops`). The determinism grid already iterates the registry (#54). | built |
| 7. The command line | **Derived** (PR 654, #425). | built |
| 8. The Python stub is checked in | **Generated, with a check.** `tools/python_stubs.py` writes it from the registry, and CI fails when the file differs, as a generated header is. | built |
| 9. Documents restate the operation | **Generated, with a check.** One reference page of the operations is written from the registry's listing, and a check fails when it differs; `docs/api-sketch.md`, the semantics specification, `oracle/README.md`, `bench/results/README.md`, the bench specification and `eg-driver` name an operation and link to that page, and keep only what the registry does not hold (the semantics, a reference's source, a benchmark's inputs). | #641 |

A point marked "#…" is the open box of that issue. The test of the design stays the one
above: a toy operation in a test crate, with only a kernel function and an entry, runs
through the planner (`a_toy_operation_is_listed_planned_and_run_from_its_entry`), Python
and the command line (#641).

## Evidence

- Code read at 8c2e8cdd (r11 § 3.1): the 8-file count above; the tail of 100–200 lines
  per operation was often never paid, which is why 6 of 11 algorithms are not reachable.
- r12 T9: one operation table drives CLI, Python, help and JSON usage in the systems
  read (code read).
- Audit D-16, D-17 (`docs/research/review-2026-12/audit/issues.md`): CLI refusals with
  false reasons, from hand-written per-operation arms.
- The runner probe and r8 E1 (ADR 0031): memory estimates from counted work hold within
  0.3% for PageRank at 2^29 nodes and stay under the measured peak on five machines.

Not measured: the cost of the indirection in the run path (expected none: the entry runs
once per call, not per entry).

## Consequences

- #418 (engine registry) builds the crate and ports every wired operation and Leiden.
  #440 (expose kernels) adds entries for SSSP, eigenvector centrality, multi-source BFS,
  SCC in the CLI, k-hop, point queries and views. #453 (leiden registry) gives Leiden's
  entry its parameters, facts and counted work: every holder is an upper bound.
- The determinism grid (#54), the monotone-estimate test and the validation matrix pick up
  every entry without per-operation code.
- The planner's per-operation code (`planner/cost.rs`, `planner/document.rs` arms) and
  `run.rs`'s dispatch are deleted by the F0 rework (REPORT § 6.13).
- Adding an algorithm is: the kernel on the primitives (ADR 0012), one entry, the oracle
  relation and a certificate. Nothing else is wired by hand.
- Public names come from the registry; `docs/api-sketch.md` follows them.

## What would change our mind

- An operation cannot be expressed as an entry without per-operation code in an
  interface (an interactive command, a streaming result): the registry gains the
  missing field, or that operation keeps its own front end, by an amendment.
- An elastic holder cannot name a smallest working size from the statistics: that
  entry declares a bound measured at run time and the planner reserves at pass
  boundaries.

## Closed by

#54 (the determinism grid driven by the registry); one declaration per operation
everywhere: #641.
