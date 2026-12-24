---
title: Compressed or raw, weights and views: each representation rule rests on the matrix's families
milestone: F2 · Engine on every machine
labels: type:experiment, area:engine, P0, risk:medium, size:M
---
**Goal.** Three rules that choose how the engine holds a graph are measured on the families of the validation matrix, not only on four social graphs: compressed against raw adjacency (ADR 0004), a weight column against the unweighted kernel and the `.events` multiplicity (ADR 0009, ADR 0028), and a view as a mask or materialized (ADR 0010, ADR 0030). Each rule is kept, changed or removed by the result.

**Context.** Moved out of {{#f2-42-planner-evidence}} on 2026-12-08, which keeps the planner's budget, thread and read-mode rules: the two are separate lanes of about one agent each. The view rule must be written before views ship through {{#f2-07-expose-kernels}}. `Filtered::hold` (`crates/everygraph-query/src/views.rs`) passes all the memory free to `planner::view_form`, not what the work leaves beside the view (from {{#f1-36-planner-v2-leftovers}}): the rule this issue writes replaces it.

**Acceptance criteria**
- [ ] Compressed against raw adjacency on the web, weighted and directed graphs of the matrix (ADR 0004 is validated on four social graphs only): PageRank, components, BFS and k-core in RAM, interleaved, ratio with interval per graph; ADR 0004 amended if a family loses (moved from {{#f1-12-close}}, which ADR 0004 named and which holds no such check; 2026-12-06)
- [ ] Weighted PageRank on a per-pair weight column against the unweighted kernel, on the weighted graphs of the matrix, interleaved (ADR 0009's open measurement; moved from {{#f2-05-kernel-gaps}}'s PageRank arm and from {{#f1-12-close}}, 2026-12-06)
- [ ] Multiplicity from the `.events` section against a per-pair multiplicity column: an interleaved A/B of weighted PageRank with `weight=True` and no weight column, on one temporal graph with repeated pairs. The result decides whether the build stores a per-pair multiplicity column before the `.eg` format freezes ({{#m2-36-format-freeze}}), and `docs/spec/eg-columns.md` § 6 states the answer (moved from {{#m3-04-pagerank}})
- [ ] The view rule: the crossover measurement on orkut, twitter-sym and one web graph from the matrix, at 1, 5, 10, 25, 50 and 90% selectivity, for PageRank, BFS and components, mask against materialized, build time and memory included; the rule written from it into planner v2, replacing the provisional `planner::view_form` (ADR 0010, ADR 0030), before views ship in 0.1 through {{#f2-07-expose-kernels}}. The crossover results and the rule are in a result file and in ADR 0010 (moved from {{#m7-04-views}}, 2026-12-06); `Filtered::hold` passes the room the work leaves beside the view
- [ ] ADR 0028's build-side check: on a temporal graph with repeated pairs, the product build's `.events` section measured in bits per pair against `3 + log2 r` (r the pair's multiplicity), and its build time; ADR 0028 amended if it is above (2026-12-06) (from {{#f2-06-ingest-product}}, 2026-12-24)

**Depends on** nothing.
