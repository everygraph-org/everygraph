# ADR 0014: the same question has the same answer, whatever runs it

- **Status:** accepted
- **Open:** #866, two budgets through the planner, the larger graphs, and full results in WebAssembly
- **Open:** #60, Leiden out of core with the same result as in memory
- **Open:** #1037, a view that is saved
- **Open:** #259, the normal mode of communities near the fast one

## Context

A user can trust a result only if it does not depend on how it was computed. The planner may run
one call in memory or from the disk, on 2 threads or 32, on a mask or on a built view. If any of
these changed the answer, the memory budget would become a question of what is true, not of how
long it takes. Floating-point sums and choices between equals make this hard on many threads.

## Decision

**A deterministic run is the default. It gives the same bits for any number of threads, on any
platform, for any memory budget, and whichever way the planner runs it.**

**The rule for an algorithm** ([ADR 0044](0044-two-guarantees.md) has it in the same words):

1. An algorithm that can give the same bits every time does so by default.
2. A form that does not repeat is offered beside it when a person notices what it gains. The caller
   asks for it, and the result says it (`fast`).
3. A useful algorithm that has no repeatable form may enter the product. Its entry, its help and
   its result say so.

**What follows from it:**

- **The planner never takes a less precise form by itself.** It refuses and offers it. State is
  `f64` wherever the result is a float; `f32` is offered, never chosen.
- **Not covered:** a result cut short by `timeout`; `deterministic=False`, the fast mode of
  community detection that the caller asks for; and an algorithm of point 3, of which the product
  has none today.
- **The input is the stored graph with its stored order.** The same graph with other ids
  (`compact --order`, #438) is another input, and its communities may differ.
- **A kernel that keeps only a part of the promise narrows it by an ADR,** never in silence.

**How it holds:**

- **A sum of floats that carries a result goes through an exact accumulator** (`ExactSum`), whose
  value does not depend on the order. No reduction over blocks exists for `f32` or `f64`.
- **Every other reduction runs over blocks of nodes** that are a function of the graph alone,
  never of the file, the tasks, the threads or the budget.
- **Weights in Leiden are integers:** each weight is scaled once, by a scale that comes from the
  exact total, so every sum is exact.
- **A random draw is counted by something the graph gives,** such as the place of a node among
  the nodes with edges. It is never counted by a thread or a task.
- **A tie has a rule** that is written in `docs/spec/graph-semantics.md` or in the kernel.

**Three classes of kernels.** What the promise asks depends on the class:

| Class | Kernels | What makes it deterministic | Its cost |
|---|---|---|---|
| Unique answer | BFS levels, components, core numbers, triangles, degrees | one form of the output | none. The planner may choose any strategy |
| A choice between equals | BFS parents, spanning forests, colouring, matching | a rule of priority, such as the smallest parent | small inside the traversal: BFS with parents takes 1.17 to 1.18 times BFS without |
| Order matters | PageRank, eigenvector centrality, Leiden, layout | exact sums, and rounds in step with seeded ties | none measured for the sums; the rounds are the real cost |

**The ladder for Leiden.** If Leiden out of core (#60) cannot keep the whole promise, it gives way
in this order, each step by an ADR with its measurement:

1. The identity across budgets goes first: a run out of core may give another partition, of the
   same quality, and the result says which schedule ran.
2. The identity across threads and platforms stays.

No other kernel has a ladder.

**Float scans: order-free sums first.** Before a layout is fixed that pins the order of the
additions for each node (#1057, #500), sums of scaled integers are tried. They do not depend on the
order. If they cost less than a pinned order, they are the rule.

## Reproducibility

The tests are in `crates/everygraph-determinism/tests/`, most of them in its folder `all/`, unless
a path is given.

| Property | Promise | Held by |
|---|---|---|
| The same call again, and any number of threads | yes | `suite.rs`: 1, 2, 3, 8 and 32 threads, for the build, every kernel and Leiden |
| Any cut of the work into tasks and batches | yes | `suite.rs`; `everygraph-kernels/tests/framework.rs` |
| In memory, mapped, streamed buffered or direct | yes for the build and the kernels | `suite.rs`; `everygraph-engine/tests/planner/bits.rs`. Leiden out of core is #60 |
| Any budget | yes | `suite.rs` for the build; `everygraph-community/tests/all/weights.rs` for Leiden; #866 for the planner |
| x86-64 and arm64; Linux, macOS and Windows | yes | `read_modes.rs`: recorded hashes of every kernel and of the communities, in CI |
| WebAssembly | yes for PageRank, components and BFS | `tools/check_wasm_toy.py`; the others are #866 |
| A view as a mask or built | yes | `views.rs` and `leiden_views.rs`. A saved view is #1037 |
| The numbers of the communities | yes | a community is numbered by its smallest node, so equal partitions have equal bits |
| Nodes without edges | they change no community | `leiden_views.rs` |
| A map built again after a change of the graph | no | it depends on the map before it (ADR 0016) |
| Another stored order; a GPU; the fast mode; `timeout` | no | |

Every test compares bits.

## Why

- **It is the second guarantee of the product.** Neo4j GDS documents seeded communities as
  repeatable on one thread only, and NetworKit and GVE-Leiden offer no deterministic mode. A
  parallel Leiden with equal results in memory exists (`clust-libreville-rs`); the identity
  across budgets and storage is what this product adds.
- **It costs no quality that can be measured.** Over 5 seeds the default changes the modularity by
  −0.0017 on com-livejournal and +0.0014 on orkut against the fast mode, less than the spread
  between seeds (exploratory).
- **It costs time only in Leiden.** The deterministic mode takes 1.14 to 1.56 times the fast one
  on four graphs, and 2.4 times on a road graph (16 threads, exploratory). The time goes into the
  decisions of the moves, not into the barriers.
- **The fast mode stays while a person notices its gain.** Normal and fast, in seconds: roadnet-ca
  0.56 and 0.24, com-livejournal 3.7 and 2.3, com-orkut 5.9 and 4.0, europe-osm 16 and 9,
  com-friendster 260 and 215, with 18.0 and 14.4 GB (29 December 2026, 8 threads, a loaded host,
  median of 3 runs, 2 for europe-osm and 1 for com-friendster, exploratory). #259 brings the normal
  mode near it.
- **A useful answer that does not repeat is better than none, when it says so.** To leave it out
  sends the person to another tool, which often does not say it.

**Tried and lost:**

- *"Deterministic within 30 % of the asynchronous time"* as a promise. No measurement held it for
  Leiden. The cost is quoted as measured, with its graph.
- *Asynchronous execution,* where the update of one block feeds the next (ACGraph, Grafu), for
  kernels whose result depends on the order. Asynchronous reads are allowed: the order in which
  they end changes nothing.

## Consequences

- Every deterministic entry of the registry is in the grid of the determinism tests, with every
  kind of source. One of point 3 is not, and its declaration says it.
- A file built by appends gives results that depend on its batches, not on how its runs were
  merged (ADR 0028).
- An optimisation that changes a bit of a result is a change of the result, and needs a reason of
  its own.

## What would change it

- No person would notice the gain of the fast mode on any family of graphs, on an idle machine with
  an official result file: `--fast` then leaves (#259).
- Leiden out of core cannot reach the result it has in memory (#60). The ladder then applies.
- The deterministic mode stays clearly slower than deterministic clustering elsewhere (1.16 to
  1.24 times in DetJet and Mt-KaHyPar), and the profile shows that our rounds are the cause.
- A float result cannot be made equal on x86-64 and arm64 at a cost near that of today.
