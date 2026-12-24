---
title: Adding an operation touches only its kernel module and its registry entry
milestone: F2 · Engine on every machine
labels: type:feature, area:engine, P1, risk:medium, size:L
---
**Goal.** A new operation is one kernel module and one registry entry. Everything else that names the operation is derived from the registry, or the design says why it is not.

**Context.** The owner's rule (CLAUDE.md, "What the owner wants") is that adding an algorithm is one declaration and its kernel, and that anything more is a defect of the design. Triangles ({{#m3-08-triangles}}, PR #638) was the first operation added on the registry after F0. Its author recorded what it had to touch outside the kernel module and its entry:
1. `everygraph-kernels/src/lib.rs`: the module line and two lines in `operations()`.
2. Derived representations are a closed set (the `Rep` enum, the builders of `represent.rs`, `Session`, the wiring of `run.rs` and `Lanes`, the planner's `cost.rs`). ADR 0032 names the oriented lists as one, but the kernel had to build its forward lists itself, so a second call does not reuse them.
3. A kernel's work has one stage: arrays that live at different times were grouped by hand into one upper holder.
4. The edge-map framework has no driver that writes one output per entry, and gives no access to the in-lists inside a scan of the out-lists; the kernel made its own readers, which partly repeat the private `edge_map::view::by_chunks`.
5. The oracle plug-in (`tests/oracle.rs`) and the LDBC test needed code for the kernel.
6. The no-OOM suite (`everygraph-memtest`) keeps a hand-written list of kernels: triangles is not in it.
7. The command line is derived from the registry (PR #654); what is left of it is in {{#f1-08-cli-planner}}.
8. The generated Python stub is checked in.
9. Documents restate the operation by hand: `docs/api-sketch.md`, the semantics specification, `oracle/README.md`, `bench/results/README.md`, the `eg-driver` subcommand and the bench specification.

**Design.** Production practice first: how DuckDB registers a function (one `CreateFunction` with its bind, its statistics and its documentation), how Neo4j GDS declares a procedure (one specification class from which the catalog, the memory estimation and the docs page are generated), how Polars registers an expression. For each of the nine points decide: derive from the registry (a test iterates the registry: the no-OOM suite, the oracle harness, the determinism grid, the bench specification, the reference pages of the documents), make it an extension point of the registry (a derived representation declared by the entry and cached by the session; stages in a kernel's work), or keep it by hand with its reason (a new metamorphic relation is the kernel author's work). This issue is an input of {{#f2-26-architecture-review}}.

**Acceptance criteria**
- [x] A decision for each of the nine points, recorded in ADR 0032 (amended) — done: PR #938: `docs/adr/0032-operation-registry.md`, "One declaration per operation, point by point"; `docs/tools/check_adrs.py` OK.
- [x] The no-OOM suite, the oracle harness and the determinism grid run every operation of the registry without a list of names: a test fails when an operation is registered and not covered — PR #938: the no-OOM suite (`everygraph_memtest::ops::ops` takes each entry's calls from `Entry::variants`; `every_budget_completes_or_refuses_cleanly`), the determinism grid (`the_grid_runs_every_deterministic_operation`) and the kernels' entries in the oracle (`every_entry_meets_a_reference`). What it left, `communities` in an oracle plug-in and the LDBC test, is the two boxes of PR #938 below
- [ ] A test adds a toy operation in a test crate with only a kernel function and an entry, and runs it through the planner, Python and the command line
- [ ] The operation pages of the documents are generated from the registry, or a check fails when they differ

**Slices.** Slice 1, the second box, is met (PR #938): the no-OOM suite, the oracle harness and the determinism grid iterate the registry, so {{#f2-07-expose-kernels}} and {{#m4-09-label-propagation}} no longer wait for this issue. The forward lists and the stages are {{#f2-30-representations-by-declaration}}'s since 2026-12-24. The boxes left go with {{#f2-07-expose-kernels}}'s block (the toy operation through Python and the command line, the generated pages, the community crate's checks, the LDBC test) and, for the driver, with the block of {{#f2-15-frontier-out-of-core}}, which holds the `edge-map` lock.
- [ ] The community crate's checks of Leiden run through the `communities` entry, and a test over `everygraph_engine::operations()` fails when an entry meets no oracle reference or crate check (the kernels' crate has `every_entry_meets_a_reference`) (PR #938)
- [ ] The LDBC test (`everygraph-kernels/tests/ldbc.rs`) runs each Graphalytics algorithm through the call of the entry that answers it, as the oracle plug-in does (PR #938)
- [ ] The edge-map framework gets a driver that writes one output per entry and reads the in-lists beside a scan of the out-lists (ADR 0032 point 4, decided in PR #938; needs the `edge-map` lock) (the review of PR #938) (from {{#f2-70-exposure-findings}}, 2026-12-24)

**Depends on** {{#m3-08-triangles}}, {{#f1-08-cli-planner}}, {{#f2-30-representations-by-declaration}}
