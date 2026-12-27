# ADR 0014 — Deterministic by default, across threads, platforms, budgets and regimes

- **Status:** accepted, partly validated
- **Decision:** D14 in [DESIGN.md](../DESIGN.md#4-decisions)
- **Date:** 2026-11-25
- **Amended:** 2026-11-30, by the review of 2026-12 (`docs/research/review-2026-12/REPORT.md`
  § 4.3, § 4.7; audit D-12; r7 § 2.3): three kernel classes; stale rows corrected; the
  cost cites our own measurements; the trigger on Leiden's cost is judged after r3 E1.
  2026-12-01, by #454 (leiden schedule; ADR 0015, "Amendment"): the phase
  profile of r3 E1 places the cost, and the trigger on Leiden's cost is judged (not
  fired).

## Context

"See it and trust it" (DESIGN § 2, promise 3) needs a result that does not depend on how
it was computed. D14 first promised identity across thread counts and platforms. On
2026-11-25 it was widened (`design/DECISIONS.md`, row "What 'repeatable' promises")
because the planner may run the same call in memory or out of core, and a view as a mask
or materialized: if those choices changed the answer, the memory budget would become a
question of answer, not of time.

## Decision

A deterministic run, the default, returns the same result for any number of threads, on
any platform, **for any memory budget and whichever way the planner executes it** (in
memory or out of core; a view as a mask or materialized). The planner never substitutes a
lower-precision variant by itself: it refuses and offers it. Not covered: results cut
short by `timeout`, and `deterministic=False` (the opt-in `fast` mode for community
detection). If a kernel cannot meet the promise, it is narrowed by a new ADR, not
silently.

**The narrowing ladder for Leiden, fixed in advance.** Deterministic Leiden goes beyond
production practice: Neo4j GDS documents seeded community detection as reproducible
only on one thread (as read, not re-checked), and NetworKit and GVE-Leiden offer no
deterministic mode. If out-of-core Leiden (#60) or its cost at many threads forces a
narrowing, the rungs give way in this order, each by an amendment with its measurement:

1. identity across memory budgets and storage tiers yields first: a run out of core may
   give another partition than in RAM, of the same quality class, and the result's run
   facts say which schedule ran;
2. identity across threads and platforms stays: the same budget and tier on any thread
   count and any supported platform give the same bits.

A rung is given up only for Leiden, never for the kernels of the other classes.

**Float scans: order-free sums first.** Before any lane layout is fixed for float scans
(PageRank's partition-centric form, #22; the fully external form,
#477), fixed-point integer accumulation is evaluated: each term
converted once to a scaled integer and summed exactly, so the sum does not depend on
the order of additions. Leiden's weights already work this way (#58), as do
decomposition-invariant sums in climate models (Hallberg–Adcroft 2014). If it costs less
than a fixed per-destination order with lanes, it is the rule, and the destination
order no longer binds propagation blocking or partition-centric layouts. Pinning the
order of additions per destination costs 16 B per destination in lanes or sorted spills
in the fully external forms (r8 § 2).

"The same input" is the same stored graph, **its stored order included**: the ids and
the order of the lists. The same graph with its ids renumbered (`compact --order`,
#179) is another input, and its communities may differ. A view is the same input
whichever way it runs: a mask over its graph or materialized, its nodes numbered in
view order. Nodes without edges change no community. A map rebuilt with the previous
map's super-level decision (ADR 0016) depends on that decision: it is an input of the
build, so a rebuilt map depends on its history.

## Reproducibility

Each property is guaranteed (a test holds it), shown in the lab only, or not promised.
The tests named are in `crates/everygraph-determinism/tests/` unless a path is given.

| Property | Status | Held by |
|---|---|---|
| Same seed, run again | guaranteed | `suite.rs`: the grid of every kernel of `everygraph run` and of Leiden (default, quality, randomized) ends with its first configuration again; the build test builds its first configuration twice |
| Same thread count | guaranteed | as the row above |
| Any thread count | guaranteed | `suite.rs` `the_build_gives_the_same_bytes_everywhere`, `kernels_give_the_same_bits_everywhere`, `leiden_gives_the_same_bits_everywhere`: 1, 2, 3, 8 and 32 threads (32 on 4 cores in CI); lab: Leiden and Louvain on lj and orkut at 1–32 threads |
| Scheduling order: tasks, chunks, decode batches, the order threads finish | guaranteed | the same tests, at tasks of 64 and 65,536 entries; `everygraph-kernels/tests/framework.rs` `every_source_thread_count_chunk_and_batch_give_the_same_bits`; order probes `suite.rs` `order_probes_reveal_the_specified_summation_tree`. No float reduces over the framework's blocks: there is no `Reduce` for `f32` or `f64` |
| In core vs out of core | build: guaranteed; kernels and Leiden: shown in the lab | build: `the_build_gives_the_same_bytes_everywhere` (in RAM and spilled, and at the smallest budget that builds); every source, the streamed one included: the suite's grid; budgets: `everygraph-community/tests/all/weights.rs` `weighted_results_do_not_depend_on_threads_chunks_sources_or_budgets` (the smallest budget that suffices, and more); out-of-core Leiden on Friendster gave the in-RAM hash (`9f0476a5d069:lab/m1-02-ooc-leiden`); the product test is #60's |
| Across CPUs: x86-64 with any `target-cpu`, aarch64, i686 with SSE2, wasm32 | primitives: guaranteed; the edge-map kernels: guaranteed native against wasm32, shown on five machines; Leiden: x86-64 only so far | `everygraph-core/tests/all/numerics_golden.rs` (the pinned math, the exact accumulator, the counter-based generator) on x86-64, i686 and wasm32 in CI; PageRank, WCC and BFS native against wasm32 in Node by hash, raw and compressed sources (`tools/check_wasm_toy.py`, in CI); PageRank and WCC on web-google and roadNet-CA give one hash on x86-64 Linux (AMD and Intel), arm64 Linux, macOS arm64 (16 KiB pages), Windows and this host, in every regime, at 1 and the default thread count (runner probe, exploratory, `docs/research/review-2026-12/r11-architecture/experiments/runner-probe.md`); Leiden has run on x86-64 only. Hashes of whole results across targets in CI are #54's R15e |
| CPU vs GPU | not promised | no kernel runs on a GPU |
| Bitwise | guaranteed | every test above compares bits: hashes of the output columns, floats by their bits |
| Partition up to renumbering | guaranteed, as bits | the membership is numbered by each community's smallest node, so the same partition has the same bits: `everygraph-community/tests/all/leiden.rs`, `check`, which every result of `deterministic_communities_of_the_corpus_pass_the_checks` and `every_option_gives_valid_communities` passes |
| Same stored order vs a permuted one | not promised | `compact` without `--order` keeps the communities: `leiden_views.rs` `compact_keeps_the_communities`. With the ids renumbered by a locality order, 3 of 5 orders moved 2–3 of 10,000 nodes (#54's probe, on the code before #267) |
| View as a mask vs materialized | guaranteed for every kernel of `everygraph run`, weighted PageRank, eigenvector centrality, SSSP and Leiden; a saved view: not yet (#93) | Identity: `views.rs` `every_kernel_gives_the_same_bits_on_a_view_as_a_mask_and_materialized` (a node view, a pair view and an event view whose pair weights are summed again from the events it keeps, wide weights, every configuration of the grid and every kind of parent source) and `views_of_the_corpus_give_the_same_bits_as_a_mask_and_materialized`. These show that the result does not depend on the form, the threads, the chunking, the parent's source or the read path (scan, frontier, random access); the materialized view is a copy of the mask's own lists, so they do not show that the view holds the right lists. That rests on `everygraph-query/tests/all/views.rs` (views against a model written from their definition) and on `everygraph-kernels/tests/oracle.rs` `kernels_on_views_pass_the_oracle` (every kernel of the oracle plug-in on views of padded corpus graphs, both forms, against the references, NetworkX's among them); exploratory on orkut: PageRank f64 on a 10 % edge view and a 10 % node view gave one hash for both forms at 1 and 16 threads (#93's pull request). Leiden alone, also with the parent's ids kept and the other nodes without edges: `leiden_views.rs` `a_view_as_a_mask_and_materialized_give_the_same_communities` (default, quality, randomized and prolonged), on 10,000 nodes and on 200,000 nodes with holes across rank blocks; `level/tests.rs` `ranks_count_the_nodes_with_an_entry_across_blocks`. Both forms hand the kernels the same lists in the same ids (`everygraph_kernels::edge_map::View`), so they share their reduction blocks |
| Nodes without edges | guaranteed for Leiden | `leiden_views.rs` `nodes_without_edges_change_neither_the_sub_rounds_nor_the_communities`: the sub-round count counts nodes with edges |
| A map after a rebuild | not promised: depends on the previous map | ADR 0016: the super level keeps the previous map's choice while the partition needs 56 to 72 communities to cover 90% of its nodes; a first map depends on the graph and the seed only |
| `fast` mode, `timeout` | not promised | — |

How Leiden keeps the view rows (`everygraph-community/src/level/mod.rs`, "Deterministic
mode"): every draw is counted by a node's place among the nodes with edges, or by its
block of entries of positive weight, not by its id; the sub-round count is a function of
how many they are; ties go by the draws of the
candidate communities; and a community starts named by its smallest node. Labels are
then compared only by their order, which a mask and a materialized view share.

**The price in quality** (exploratory: modularity does not depend on load; production
Leiden, `leiden_bench`, raw source, 8 threads, seeds 0–4, one run each; the pull request of #267). Mean
modularity, deterministic against `fast`:

| graph | 1 iteration (default) | 3 iterations (quality mode) |
|---|---|---|
| lj | 0.7511 against 0.7529 (−0.0017) | 0.7679 against 0.7691 (−0.0012) |
| orkut | 0.6726 against 0.6712 (+0.0014) | 0.6918 against 0.6890 (+0.0028) |

The differences are below the spread from seed to seed (standard deviation 0.0018–0.0048
on either side). So on these two graphs the deterministic default costs no measurable
modularity against production `fast` mode. The lab's gap of about 1 point on orkut
(`9f0476a5d069:lab/m1-04-det-leiden-scaling/README.md`, finding 7) was against the lab's
asynchronous prototype, not against production `fast` mode. The price of the default is time (below).

## Evidence

- **Threads** (FINDINGS § B2 and "Idle-machine re-runs"; idle; lj and orkut;
  `lab/b2-leiden/results/summary.txt`, `lab/b2-leiden/results/scaling/`): deterministic
  Leiden and Louvain give the same hash of all level maps at 1, 2, 4, 8, 16 and 32
  threads; three-iteration Leiden the same hash at 16 and 32 (`lab/b2-leiden/results/quality/`).
- **Platforms.** In the lab (FINDINGS § G; shared; lj), PageRank and components agreed
  across native x86-64, wasm32, wasm64, Node and Chromium at 1–32 threads, compared by
  sum, maximum and component count (`9f0476a5d069:lab/g-wasm/results/`). In the product, the edge-map
  kernels give the same hash native and in wasm32 (CI), and PageRank and WCC give one hash
  on five machines, arm64 and macOS among them (runner probe, row above). Leiden ran on
  native x86-64 only.
- **Map**: layout positions and the PMTiles file are byte-identical across thread counts
  on lj and orkut, after one thread-dependent float merge was fixed (FINDINGS § E; shared;
  `9f0476a5d069:lab/e-map/results/determinism_lj.json`, `9f0476a5d069:lab/e-map/results/determinism_tiles_orkut.json`).
- **Budgets and regimes.** The build is byte-identical in RAM and spilled; every kernel
  gives the in-memory bits over the streamed source, and the planner's streamed plan
  gives the in-memory bits (`everygraph-engine/tests/planner/bits.rs`); Leiden's results do
  not depend on the budget on small graphs (`everygraph-community/tests/all/weights.rs`
  `weighted_results_do_not_depend_on_threads_chunks_sources_or_budgets`); PageRank and WCC give one hash in every regime
  on five machines (runner probe). Leiden and the map tree give at 8 and 16 threads the bits
  of one thread, in the peak of one thread (`everygraph-community/tests/all/memory.rs`). Not
  tested: out-of-core Leiden in the product (#60).
- **Weights**: bit-identity needs exact totals. Leiden scales real weights once to
  integers, each `round(w·2^s)` with `s` from the exact total
  (`everygraph-community/src/weights.rs`, #58), so every sum is exact in any order.
  Wide (2^-20 to 2^20) and `f32` weights give the same bits at 1, 3 and 8 threads, raw
  and compressed, at the smallest budget that suffices and unlimited
  (`everygraph-community/tests/all/weights.rs`), and over the suite's grid (`suite.rs`,
  "weighted"); on orkut at 1, 4 and 8 threads and two budgets (exploratory, #58's pull
  request).
- **Cost** (idle; deterministic ÷ asynchronous wall time at the same thread count;
  `lab/b2-leiden/results/summary.txt`): Leiden at 16 threads 3.02× on lj and 2.43× on
  orkut (2.51× and 1.96× at 8; 3.20× and 3.04× at 32); Louvain at 16 threads 2.00× and
  1.37×. Deterministic Leiden stops scaling at about 8 threads (lj 2.56 s at 8, 2.30 s at
  16, 2.51 s at 32). Modularity: lj 0.7480 vs 0.7497 async, orkut 0.6760 vs 0.6689. Two
  social graphs of 35 M and 117 M edges; never run at 10^9 edges.

## Kernel classes

What determinism costs depends on the class of the kernel (r7 § 2.3; the classes are
from Blelloch et al. 2012 and Shun et al. 2014, and current code uses the same
mechanisms: GAP's BFS and Toggle Tree's k-core write the minimum, as ours do).

| Class | Kernels | What makes it deterministic | Its cost |
|---|---|---|---|
| **Unique answer** | BFS levels, WCC labelled by its smallest node, core numbers, triangle counts, degrees | a canonical output form | none beyond the form. The planner may choose any physical strategy (direction switch, sampling, read mode) without a determinism review |
| **Choice-bearing** | BFS parents, spanning forests, independent sets, colouring, matching | a priority rule: write the minimum, deterministic reservations, seeded priorities | small when the rule runs inside the traversal, as ours does: an atomic minimum in a top-down step, the first frontier node of a sorted in-list in a bottom-up step (GAP's bottom-up step already yields the smallest parent, r2 T5). BFS with parents costs 1.18× [1.14, 1.23] BFS without them on orkut and 1.17× [1.13, 1.26] on roadNet-CA (16 threads, median [min, max] of 5 interleaved rounds, exploratory, `9f0476a5d069:lab/f2-04-bfs-parents/README.md`); before, a third pass made it 5.4× GAP on orkut (official, `bench/results/references/20261127T023349Z-2510b9c16c0a.jsonl`) |
| **Order-sensitive** | float PageRank, eigenvector centrality, Leiden, label propagation, layout | fixed reduction trees, exact or fixed-point sums, synchronous rounds with seeded ties | sums: none measured (the exact accumulator). Synchronous rounds: the only real cost (below) |

Each registry entry (ADR 0032) names its class in its capability sheet. BFS parents in
`everygraph run` name their rule in `docs/spec/graph-semantics.md`.

**Where the cost of determinism is.** Deterministic Leiden costs 2.4–3.0× of async at 16
threads and 0.95–1.24× at 1 thread (lab, lj and orkut; `lab/b2-leiden/results/summary.txt`,
`9f0476a5d069:lab/m1-04-det-leiden-scaling/README.md`). So the price is in the parallel execution,
not in the arithmetic. Like for like, deterministic clustering elsewhere costs 1.16–1.24×
(DetJet and Mt-KaHyPar, hypergraph coarsening, not Leiden; r3 T14, confirmed at the
source by the second reading). Where our time goes: the phase profile of r3 E1
(`docs/research/review-2026-12/r3-communities/experiments/e1.md` § 3; 16 threads, one
iteration, in RAM, exploratory) puts the extra time in the decisions of local moving,
1.6–2.3× the fast mode's at about the same sweep counts, not in barriers or commits:
building and committing the sub-rounds take 4–6% of the run on lj, orkut and twitter-sym,
28% on roadNet-CA, whose levels then hit the sweep cap. On that run deterministic Leiden
took 1.14–1.56× of the fast mode on web-google, lj, orkut and twitter-sym, and 3.06× on
roadNet-CA (2.4× with swap prevention); the 2.4–3.0× above came from a loaded machine.

**What is not new.** Thread- and platform-identical parallel Leiden exists in RAM
(`clust-libreville-rs`; r3 T11, code read). What is new here is the identity across
memory budgets and storage tiers, out of core.

## Tests that hold it

- #54 (`crates/everygraph-determinism`, the table above): hashes at 1, 2, 3, 8 threads
  and oversubscribed, two chunkings, four sources and a repeated run; Leiden on a view
  as a mask and materialized. Left: native vs wasm32 and aarch64 by a full hash, the
  forced regimes and two budgets.
- Every whole-graph kernel, PageRank and components among them, in the same grid of #54.
  The planner's streamed plan gives the bits of the in-memory run
  (`everygraph-engine/tests/planner/choices.rs`
  `edges_that_do_not_fit_are_streamed_within_the_planned_peak`).
- Every kernel identical on a view as a mask or materialized (`views.rs`). Left to #93:
  a view after `save()`, which no view has yet.

## Consequences

- f64 state is the default wherever the result is a float; f32 is offered, never chosen.
- Reductions that carry a result run over reduction blocks of node ranges that are a
  function of the graph, never of the file's blocks, the chunk size, the thread count,
  the budget or the storage format (ADR 0028, A2; `docs/spec/eg-adjacency.md` § 4). For a
  file built by appends, results depend on its batches, not on how its runs are merged
  (ADR 0028, S4; `design/DECISIONS.md`). No float reduces over these blocks: a float
  that carries a result goes through the exact accumulator, whose value does not depend
  on the grouping. So the cut of the blocks, a choice of this version, changes no bit. A
  view hands the kernels the same lists in the same ids as a mask and materialized, so
  both forms have the same blocks anyway.
- Leiden counts its draws by a node's place among the nodes with edges or by its block
  of entries, and compares labels only by their order ("Reproducibility"). A view runs as a mask or materialized
  with the same result. A kernel whose result depends on its draws counts them the
  same way. Components and k-core draw by node id, and their results do not depend on
  the draws.
- The case that could narrow the promise is **out-of-core Leiden** (#60, acceptance:
  "deterministic mode works out of core with the same hash as in RAM"). Streaming
  aggregation combines (community, community, weight) triples in bucket order; the
  fixed-point weights of #58 keep those totals exact in any order.
- **Not to implement** (the review of 2026-11-26, [sota-review-2026-11.md](../research/sota-review-2026-11.md) (index in [docs/research/README.md](../research/README.md))): asynchronous execution, which processes active
  blocks in any order and lets updates of one block feed the next (ACGraph, Grafu), for
  kernels whose result depends on that order: PageRank, Leiden, label propagation.
  An asynchronous I/O pipeline is allowed: reductions follow fixed node blocks, not
  tasks, so the order in which reads complete does not change a result.
- The price for community detection is time; it is stated with the numbers above
  wherever the default is explained.

## What would change our mind

- #60 cannot reach the in-RAM hash out of core under a budget smaller than in RAM: the
  promise is narrowed for community detection beyond RAM, by the first rung of the
  ladder above.
- Deterministic Leiden stays clearly slower than like-for-like deterministic clustering
  elsewhere, and the phase profile shows the cost is inherent to our rounds: the default
  mode for community detection is reconsidered by ADR. **Judged on 2026-12-01 (#454): not
  fired.** On four of five graphs of r3 E1 the cost is 1.14–1.56× of the fast mode, near
  the 1.16–1.24× of DetJet and Mt-KaHyPar; it sits in the decisions on frozen state, not
  in the rounds' barriers and commits. The road graph is the exception (3.06×, 2.4× with
  swap prevention, which the schedule now has; ADR 0015, "Amendment"). Its cost and the
  time of the rest of a level (37–70% of the run on the large graphs) go to
  #259 (performance pass). The lab's 2.4–3.0× on lj and orkut would have fired the
  earlier fixed-ratio form of the trigger; it came from a loaded machine.
- #54 finds float results that cannot be made identical across x86-64 and ARM without a
  cost larger than the order-sensitive class pays today.

## Closed by

#54 (the tests across threads, platforms, budgets and regimes), #60 (the case
that would narrow it).
