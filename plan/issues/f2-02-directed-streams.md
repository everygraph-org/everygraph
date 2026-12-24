---
title: Streams of the in-lists and of the undirected projection of a directed graph
milestone: F2 · Engine on every machine
labels: type:feature, area:engine, P0, risk:medium, size:M
---
**Goal.** Every kernel that reads the in-lists or the undirected projection of a directed graph runs in the streamed regime, so no such kernel is mapped without a guard or refused because its input must sit in the heap.

**Context**
- Cliff C4 (`docs/research/review-2026-12/audit/cliffs.md`): a directed file with in-lists streams only components. PageRank, BFS, strong components and degrees go to the mapped regime, which the ledger does not bound.
- Cliff C8: the undirected projection (k-core, BFS in both directions on a directed graph) must fit in the heap; there is no streamed form, so a large directed graph is refused at any budget.
- Limit L6 of the audit and REPORT § 3.2: `Plan::with_pair` already exists for kernels that take two inputs.
- Code: `crates/everygraph-kernels/src/edge_map/compressed.rs`; the in-adjacency is written at ingest (`crates/everygraph-ingest/src/build/transpose.rs`).

**Design.** The production practice is a merge of sorted inputs read sequentially, as external-memory systems do for joins (GridGraph and X-Stream scan edge blocks; a database merges two sorted runs). The simplest form:
- A stream of the in-lists is the same compressed stream over the in-adjacency section. Kernels that take both directions get a pair of streams through `Plan::with_pair`; each holder is declared in the registry entry's counted work.
- The undirected projection is derived on the fly: a merge of a node's out-list and in-list, both sorted, read by positional reads, deduplicated as the projection's semantics say (`docs/spec/graph-semantics.md`). It is a derived representation of the sealed source ({{#f1-04-source-seal}}), never materialized.
- The read mode of {{#f1-04-source-seal}} and the resident share of {{#f2-01-read-mode-residency}} apply to each stream.

**Acceptance criteria**
- [ ] PageRank, BFS (out, in, both), strong components, k-core and degrees on a directed graph run in the streamed regime when the edges do not fit; the plan names each stream as a holder with its bytes.
- [ ] The projection's lists equal those of a materialized projection on the oracle corpus (property test), including kept loops and repeated pairs.
- [ ] Result hashes equal the in-memory run for every kernel above, at two budgets and 1 and 16 threads ({{#m3-11-determinism-ci}}).
- [ ] The no-OOM suite runs each of these kernels streamed on directed generated graphs ({{#m3-10-no-oom-ci}}).
- [ ] Bytes read per pass recorded for twitter-2010 (directed) streamed under a budget below its edges: each stream read once per pass.
- [ ] The capability sheet says every entry runs in every regime, but the planner refuses a stream of a call that reads the in-lists (`NoStreamIn`): the no-OOM suite skips those streams by `needs().reads_in()`; the sheet or the planner says it once (PR #938) (from {{#f2-70-exposure-findings}}, 2026-12-24)

**Depends on** {{#f1-04-source-seal}}, {{#f1-07-planner-v2}}, {{#f2-30-representations-by-declaration}}
