# ADR 0017 — Layout by hierarchy-constrained disc packing

- **Status:** accepted, partly validated
- **Decision:** D17 in [DESIGN.md](../DESIGN.md#4-decisions)
- **Date:** 2026-11-25
- **Amended:** 2026-11-26, with the result of #175 (comparison with published layouts,
  narrower claim, stress solve per parent, new re-decision trigger); 2026-12-25, with the
  layout of the product (#67: what is stored, how siblings are packed, no curve, the
  measures on the product's map tree)

## Context

The map needs positions for every node at every level, computed in minutes for 10^9
edges, identical across runs and thread counts (ADR 0014), and readable: nearby things
should be related.

## Decision

The layout is a hierarchy-constrained disc packing (each community a disc with area
proportional to its node count, a small force solve per parent), deterministic.

## Evidence

From the map experiment (FINDINGS § E; shared machine; `9f0476a5d069:lab/e-map/results/`):
- **Cost**: lj (4.0 M nodes) 3.3 s at 32 threads, 23.1 s at 1 thread (7×); orkut 8.1 s and
  51.3 s; peak RSS 0.88 and 2.1 GB (`9f0476a5d069:lab/e-map/results/layout_lj_t32.json`,
  `9f0476a5d069:lab/e-map/results/layout_lj_t1.json`, `9f0476a5d069:lab/e-map/results/layout_orkut_t32.json`).
- **Edge length** (median edge length ÷ median random-pair distance; lower is better):
  0.014 for disc packing on lj against 0.244 for a FastRP-like embedding with PCA, a
  featureless blob (`9f0476a5d069:lab/e-map/results/eval_lj_hcl.json`,
  `9f0476a5d069:lab/e-map/results/eval_lj_fastrp.json`). On orkut disc packing gives 0.074
  (`9f0476a5d069:lab/e-map/results/eval_orkut_hcl.json`), which DESIGN does not quote.
- **Determinism**: positions byte-identical across thread counts on lj and orkut after one
  fix (`9f0476a5d069:lab/e-map/results/determinism_orkut.json`).
- **Wasted area**: node discs cover "about 1–3%" of the map (`9f0476a5d069:lab/e-map/REPORT.md`, an
  estimate).
- "Readable" is the experiment's visual judgment, not a metric.
- **At 10^9 edges**: 2–4 minutes and about 20 GB of RAM — an extrapolation, not measured
  (FINDINGS § E). *Replaced 2026-11-25 by a measurement* (#15, FINDINGS § M1-01; idle;
  Friendster, 1.8 B edges, 32 threads, capped Louvain hierarchy, 11.35 M tree nodes;
  `bench/results/tracer/20261125T122609Z-3e764d115d86.jsonl`):
  69.6 s with 17.7 GiB anonymous, graph in the heap, 56 GiB limit (rows 22–23). Under
  16 GiB it is killed with the graph in the heap and completes with the graph
  memory-mapped, 405.1 s and 3.7 GiB anonymous, re-reading 733 GB with default readahead
  (rows 18–19). On the
  plain Louvain hierarchy (a parent with 18.7 M children) it is killed even with 56 GiB
  (rows 20–21): memory for a parent with millions of children was not bounded. The map
  tree bounds the children of a region now (ADR 0016), and the layout has a plan (below).

## Consequences

- The layout is `everygraph_map::layout` (#67), over the map tree of ADR 0016.
- The "pull towards external neighbours" term showed no measurable gain (mean ratio 0.226
  with it, 0.223 without; `9f0476a5d069:lab/e-map/results/eval_lj_hcl_noext.json`) and is redesigned or
  dropped in #21.
- #15 measured the 1.8 B-edge layout end to end (above); no claim about it goes beyond
  that run until the product's layout is measured there (2026-12-25, below).

## What would change our mind

- A layout with the same cost and determinism occupies at least 10× more of the map (the
  nodes' share is 1.7% to 6.2% on four graphs, 2026-12-25) and
  keeps NP₁, NP@10 and 10-NN agreement. Power-diagram cells give 39–40× the area but lose
  all three ("Area and the global gap", below).
- A layout with the same cost and determinism beats ours on the four measures of the
  amendment below (NP@10 per quotient level, ground-truth 10-NN agreement, Spearman, length
  of edges between top regions), each measured against DRGraph.

## Amendment (2026-11-26, #175): compared with published layouts

The decision stays: hierarchy-constrained disc packing. Four things change.

**1. The evidence now includes published layouts** (FINDINGS § M1-18;
`9f0476a5d069:lab/m1-18-layout-baseline/results/README.md`, `9f0476a5d069:lab/m1-18-layout-baseline/results/table.md`).
Same hierarchy (`data/hier/<g>`), lj and orkut, 8 threads unless stated, hard memory
limits. The baselines are DRGraph@4f3fda2 with its README options, and ForceAtlas2 in
cuGraph 26.10 on the GPU (a reference only; the product needs no GPU). The metrics are
deterministic (fixed seeds, one script for every layout). All times and memory figures are
exploratory: the machine was shared, load average 14–62.

- **Ahead on local and community structure.** NP₁ is 16–50× DRGraph's and FA2's (lj 0.247
  against 0.015; orkut 0.102 against 0.002). NP@10 per quotient level is 4–50× DRGraph's
  on lj L0–L4 and 2–90× on orkut L0–L3. Agreement of the 10 nearest nodes with SNAP's
  ground-truth communities is 0.79 against 0.55 (lj) and 0.52 against 0.04 (orkut).
- **Behind on global structure.** Spearman's ρ between layout distance and hop distance is
  0.03 on both graphs, the same as a random layout; DRGraph gives 0.31 (lj) and 0.55
  (orkut). 21% (lj) and 24% (orkut) of edges cross between top regions. In our layout
  their median length is 0.98 and 1.27 of a random pair; in DRGraph 0.23 and 0.16. On
  orkut even the median edge ratio is behind (0.088 against 0.070).
- **Not completed under 24 GiB on lj:** Graphviz sfdp 14.1.2 and OGDF FM³
  (foxglove-202510) were killed before they produced a layout. BatchLayout@d2e260d with its
  default greedy start was killed at 16 GiB. With a random start it ran 4,795 s and stayed
  close to random (median edge ratio 0.80). This is not a fair picture of the method.
- **Cost, exploratory:** ours 4–12 s and at most 1.2 GB; DRGraph 700 s and 7.0 GB (lj),
  919 s and 18.4 GB (orkut).

**2. The claim is narrower.** The layout places nodes near their neighbours and
communities near their strongest neighbours. Distance between large regions carries
little meaning. The map's text and legend must not suggest otherwise. Do not judge the
layout on the mean or p90 edge ratio alone.

**3. The per-parent solve becomes stress on the quotient graph** (`--solve stress`,
`9f0476a5d069:lab/e-map/gmap/src/stress.rs`). It is deterministic: the output is byte-identical at 3
and 8 threads on lj. It costs about 1.8× the solve CPU (interleaved A/B on lj,
`9f0476a5d069:lab/m1-18-layout-baseline/results/ab_lj.jsonl`). It raises NP₁ and NP@10 on both graphs.
On orkut it brings Spearman from 0.03 to 0.33 and the top crossing edges from 1.27 to 0.88
of a random pair. On lj, where each top region links to 44 of the other 70, it gives no
global gain. #67 adopts it.

**4. The re-decision trigger changes** (see "What would change our mind"). It is now four
measures, each against DRGraph: NP@10 per quotient level, ground-truth 10-NN agreement,
Spearman, and the length of edges between top regions.

**Area and the global gap (#21, `9f0476a5d069:lab/m1-07-layout-area/results/README.md`,
exploratory).** Power-diagram cells give node discs 39–40× the area of nested discs and
3.1–3.4× smaller tile sets, but cost 2.4–2.9× the time at 1 thread and lower NP₁, NP@10
and 10-NN on lj and orkut; they do not fit the approved bubble style. The global gap does
not come from where members sit inside a region: members link outward in their region's
own direction, and boundary-aware placement moves the region's centroid with its children
(facing stays at about 0.02 on lj). It comes from which top regions are neighbours,
together with compact regions. Nested discs with stress per parent stay; the narrowed
claim above stands.

## Amendment (2026-12-25, #67): the layout of the product

**1. What is stored.** The layout is the result `results/layout/<key>` of the graph file
(`docs/spec/eg-layout.md`): for every region and every node a disc **in the frame of its
parent**. So the precision does not fall with the depth, and a region is laid out, stored
and checked alone. The key holds the map tree's result and the version of the layout. It
holds no seed and no option: the solver draws no random number. A second layout of one tree
is a second key. The tile builder derives the frame of the map from the top down.

**2. Siblings are drawn together a little, not packed as closely as they go.** After the
stress solve, overlaps are pushed apart and the group is drawn together 4 times by the
factor 0.94. Then all radii are scaled by one factor, to the first contact, and the group to
the parent's disc. The candidate of #21, disc packing with compaction, is 24 such rounds: it
loses. The nodes' share of the map, NP₁, and NP@10 at the deepest level (8 threads, the same
map tree for every arm):

| Graph | No drawing | 4 rounds | 24 rounds |
|---|---|---|---|
| lj | 2.0%, 0.307, 0.198 | 4.1%, 0.305, 0.194 | 7.9%, 0.261, 0.184 |
| roadNet-CA | 0.6%, 0.763, 0.594 | 1.7%, 0.758, 0.581 | 6.8%, 0.467, 0.506 |
| web-google | 3.7%, 0.322, 0.263 | 6.2%, 0.317, 0.258 | 9.2%, 0.296, 0.236 |

Four rounds give 1.6 to 2.9 times the area and cost at most 1.6% of NP₁. (The two other
columns have a coarser centre of the group, which takes up to a tenth off their areas.) They
were chosen on these three graphs, between 0, 1, 2, 3, 4, 6, 8 and 24 rounds: 8 rounds cost
up to 5% of NP₁ and 24 up to 39%. The small shares are products over 5 to 8 levels: the
children of a region cover 0.26 to 0.66 of it (mean by nodes, by graph and level).

- *Not taken:* to grow each disc in place to its first contact. It keeps NP, but the area of
  a region no longer follows its number of nodes, which the map says it does.
- The group is centred on its smallest enclosing disc. A cap of the map that stays empty (the
  top of roadNet-CA) is the shape of the graph.
- The number of sweeps, the gap between linked discs and the sweeps of the stress solver are
  flat: NP₁ on lj is 0.302, 0.307 and 0.311 with 10, 30 and 100 sweeps of the solver.

**3. No space-filling curve.** The nodes of a leaf are placed by the same solve as regions.
The issue proposed a curve above some size of leaf. With leaves of at most 64, 128, 256 and
512 nodes, on web-google, roadNet-CA, a forest and an R-MAT graph of 2^20 ids, and lj (to
256), the solve has a higher NP₁ than a curve at every size, by 1.5 times or more:

| NP₁, solve and the better curve | leaf 64 | leaf 512 (lj: 256) |
|---|---|---|
| web-google | 0.322, 0.198 | 0.157, 0.102 |
| roadNet-CA | 0.763, 0.238 | 0.688, 0.163 |
| forest-20 | 0.774, 0.447 | 0.713, 0.423 |
| rmat-20-a570 | 0.101, 0.047 | 0.066, 0.018 |
| lj | 0.307, 0.117 | 0.195, 0.083 |

So there is no threshold to tune. A threshold that depends on the budget, the issue's other
form, would give other bytes at another budget (ADR 0014). The map tree's bounds, 64
children and 64 nodes of a leaf by default, keep the cubic part of the solve small.

**4. Memory: batches of leaves, and no spill.** The pairs inside the leaves are read in
batches that fit the budget, one sequential pass over the lists for each batch, and the
plan counts the passes. At the smallest budget a batch holds a sixteenth of the pairs, or
the largest leaf when that is more, but whole leaves only: 17 passes on the five graphs
measured, and up to about twice as many on a small graph, whose leaves fill the batches
badly. 1.2 times that budget gives 2 passes and at most 1.35 times gives one, so an external
sort would save nothing at a budget that a user gives. The bytes do not depend on the budget.

**5. The measures on the product's map tree** (#67; exploratory times, deterministic
metrics; `hcls` is the lab's layout of amendment 1, on the same tree; DRGraph as there):

| Graph, layout | NP₁ | NP@10, deepest | NP@10, top | 10-NN | Spearman | top edges |
|---|--:|--:|--:|--:|--:|--:|
| lj, product | 0.305 | 0.194 | 0.082 | 0.802 | −0.04 | 1.11 |
| lj, `hcls` | 0.298 | 0.176 | 0.076 | 0.803 | 0.02 | 1.05 |
| lj, DRGraph | 0.015 | 0.003 | 0.228 | 0.553 | 0.31 | 0.29 |
| orkut, product | 0.132 | 0.236 | 0.301 | 0.589 | 0.34 | 0.96 |
| orkut, `hcls` | 0.134 | 0.228 | 0.247 | 0.591 | 0.24 | 1.07 |
| orkut, DRGraph (#175) | 0.002 | | | 0.036 | 0.55 | 0.16 |
| roadNet-CA, product | 0.758 | 0.581 | 0.549 | | 0.66 | 0.33 |
| roadNet-CA, `hcls` | 0.564 | 0.415 | 0.429 | | 0.57 | 0.33 |
| roadNet-CA, DRGraph | 0.165 | 0.083 | 0.062 | | 0.11 | 0.02 |
| web-google, product | 0.317 | 0.258 | 0.085 | | 0.05 | 1.03 |
| web-google, `hcls` | 0.320 | 0.208 | 0.079 | | 0.03 | 1.01 |
| web-google, DRGraph | 0.100 | 0.108 | 0.139 | | 0.02 | 0.58 |

NP@10 is on the regions of the deepest level and of the top level. 10-NN is the agreement
with SNAP's communities, which roadNet-CA and web-google do not have. "Top edges" is the
median length of the edges between top regions over that of a random pair. The orkut
row of DRGraph is #175's, on the lab's own hierarchy: its NP@10 is left out and its top
edges are between other regions. The 10-NN and Spearman of DRGraph on lj are #175's too. Four
nodes to which DRGraph gave no place on web-google count at the centre.

- **Against `hcls`:** NP@10 is higher at the deepest and the top level on the four graphs.
  Behind by at most 0.003 in NP₁ (web-google, orkut) and 0.002 in 10-NN. On lj both have no
  Spearman to speak of, and the edges between top regions are 6% longer.
- **Against DRGraph:** ahead on NP₁ everywhere, on 10-NN, and on Spearman on roadNet-CA.
  Behind on Spearman on lj and orkut, on the edges between top regions on every graph, and
  on NP@10 at the top level of lj and web-google. This is the global gap of amendment 1, and the
  narrower claim stands: distance between large regions carries little meaning.
- **Cost** (exploratory, load average 19 to 68): orkut in 28.6, 17.4, 8.6, 4.4 and 2.3 s on
  1, 2, 4, 8 and 16 threads (medians of 3 interleaved rounds), 12 times faster on 16. Its
  plan on 8 threads is 66.7 MiB at the least budget and 88.7 MiB for one pass, where the
  lab's layout held 1.2 GB. DRGraph took 155 s on web-google and 351 s on roadNet-CA on 8
  threads, the product 1 to 2 s.

## Closed by

#1034, the map tree of Friendster and the layout on it.
