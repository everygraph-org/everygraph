# ADR 0010 — Views: mask or materialize, chosen by the planner

- **Status:** open — needs experiment
- **Decision:** D10 in [DESIGN.md](../DESIGN.md#4-decisions)
- **Date:** 2026-11-25

## Context

Filtered views ("edges above 10 ETH", "only 2024", "only this community") must work with
every kernel. A view can be a mask over the full graph or a materialized filtered
adjacency. A rule of a bitset mask above ~25% selectivity and a materialized view below it
has no measurement behind it (Evidence).

## Decision

Kept: both representations exist and the planner chooses between them. **Not ratified:**
the ~25% selectivity threshold. The evidence below does not support it, so the planner
rule waits for a measurement.

## Evidence

From the properties and views experiment (FINDINGS § F1; shared machine; orkut; one
PageRank iteration and one BFS; time relative to the unfiltered graph;
`9f0476a5d069:lab/f1-query/results/props_orkut_t32.json`, `9f0476a5d069:lab/f1-query/results/props_orkut_t4.json`):

| selectivity | entry-bitset mask, PR iter (32 / 4 threads) | materialized, PR iter (32 / 4) | materialized build (32 / 4) |
|---|---|---|---|
| 1% | 1.03× / 1.02× | 0.090× / 0.087× | 47 ms / 293 ms |
| 10% | 0.98× / 2.09× | 0.17× / 0.091× | 69 ms / 142 ms |
| 50% | 1.42× / 1.69× | 0.81× / 0.36× | 135 ms / 595 ms |
| 90% | 0.91× / 0.98× | 0.69× / 0.75× | 111 ms / 242 ms |

- A plain bitset mask never clearly beats the unfiltered scan (0.91–2.09×), as FINDINGS
  says. A Roaring mask did at 1% (0.59× at 32 threads).
- The materialized view runs PageRank at 0.09× for 1–10% selectivity at 4 threads; at 32
  threads it is 0.09× at 1% and 0.17× at 10%.
- **Where the rule is not supported:** there is no measurement between 10% and 50%, and
  at every selectivity measured the materialized view was faster per PageRank iteration
  than the mask. Over 20 iterations it also wins with its build time included, at 50%
  (32 threads: mask 20 × 77 ms = 1.54 s; materialized 135 ms + 20 × 44 ms = 1.01 s) and at
  90%. The mask wins only for few-pass work (BFS at 50%, 32 threads: 0.23 s masked vs
  0.28 s build plus BFS) and on memory (the 50% materialized view takes 493 MB, the
  bitset 29 MB). The choice therefore depends on the number of passes and on the memory
  budget, not on selectivity alone.

## Consequences

- The planner rule comes from a crossover measurement (#93), not from the ~25% figure.
- Both exist: `everygraph_kernels::edge_map::View` is a mask (a node and an entry
  bitset, a rank directory, the map to parent ids and the view's offsets) until it
  copies its lists into a `Raw` copy. Until the measurement, the planner's rule
  (`planner::view_form`) is provisional and follows the evidence above: materialized
  when the work reads every list twice or more and the copy takes at most 90% of the
  free budget, a mask otherwise. The measurement is `bench/specs/views.toml`.
- Exploratory, on the product code (#93's pull request; orkut, raw CSR in the heap, 16
  threads, PageRank f64 for 20 iterations, two interleaved rounds on a shared machine):
  on a 5% edge view (2.39 M of 3.07 M nodes, 11.7 M entries) the mask took 1.20–1.31×
  the time of the whole graph, and the materialized view 0.20–0.22× for the kernel and
  0.32–0.35× with its build and materialization. The view keeps 78% of the nodes, whose
  per-node work each iteration does not shrink with the edges. The command, once per
  form and round: `target/release/examples/view_bench --graph
  "$EVERYGRAPH_DATA"/csr/orkut --select edges --keep 5 --form whole|mask|materialized
  --kernel pr64 --threads 16 --reps 3`.
- The determinism promise covers views either way (ADR 0014): a kernel returns the same
  result on a mask or a materialized view.

## What would change our mind

This ADR moves to `accepted` when a measurement on at least two graphs (orkut and
twitter-sym), idle machine, 16 threads, at 1, 5, 10, 25, 50 and 90% selectivity, gives
the crossover for PageRank (20 iterations), BFS and components, including build time and
memory, and the planner rule is written from it.

## Closed by

#713 (the measurement above and the planner rule written from it, before views ship in 0.1;
#713). #93 builds saved views and views that skip work.
