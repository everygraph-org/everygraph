# ADR 0017: the layout of a map is nested discs, solved region by region

- **Status:** accepted
- **Open:** #1034, the layout of a graph of 1.8 billion edges under a budget
- **Open:** #1047, the places of a small graph
- **Open:** #1053, a third less work for places as good

## Context

A map needs a place for every node and every region. The places must be the same bytes on every
run, thread count and budget ([ADR 0014](0014-deterministic-by-default.md)), fit a budget on a
graph larger than memory, and be readable: things that are linked are near.

## Decision

- **A region is a disc, and its children are discs inside it.** The area of a disc follows its
  number of nodes. The regions are those of the map tree
  ([ADR 0016](0016-two-community-outputs.md)).
- **Each parent is solved alone.** A stress solve on the sibling graph (30 sweeps) places the
  children, overlaps are pushed apart, and the group is drawn together 4 times by the factor
  0.94. Then all radii grow by one factor to the first contact, and the group is scaled to the
  parent's disc. The nodes of a leaf are placed by the same solve as regions.
- **There is no option and no seed.** The solver draws no random number.
- **The layout is a stored result** (`docs/spec/eg-layout.md`): one disc for each region and
  node, in the frame of its parent. Its key is the map tree and the version of the layout.
- **Memory is planned, without scratch space.** The pairs inside the leaves are read in batches
  that fit the budget, with one sequential pass over the lists for each batch. The plan counts
  the passes before the start.
- **What the map claims.** A node is near its neighbours, and a region is near the siblings it
  is most linked to. The distance between large regions carries little meaning, and no text or
  legend of the map may suggest otherwise.

## Why

Against DRGraph, a published layout for large graphs, on the product's own map tree. NP₁ says
how well the nearest nodes on the map agree with the neighbours in the graph, from 0 to 1. The
global measure is Spearman's ρ between the distance on the map and the distance in hops. The
measures are deterministic; the times are exploratory.

| Graph | NP₁, ours and DRGraph | Agreement of the 10 nearest with known communities | Global measure |
|---|---|---|---|
| com-livejournal | 0.305, 0.015 | 0.80, 0.55 | −0.04, 0.31 |
| com-orkut | 0.132, 0.002 | 0.59, 0.04 | 0.34, 0.55 |
| roadNet-CA | 0.758, 0.165 | none known | 0.66, 0.11 |
| web-google | 0.317, 0.100 | none known | 0.05, 0.02 |

It is ahead near a node and behind far from it, which is the claim above. com-orkut takes 28.6 s
on 1 thread and 2.3 s on 16, and its plan is 66.7 MiB at the least budget. DRGraph takes 351 s
on roadNet-CA with 8 threads, where ours takes 1 to 2 s.

- **The frame of the parent** keeps the precision at every depth, and lets a region be laid out,
  stored and checked alone.
- **Four rounds of drawing together** give 1.6 to 2.9 times the area for at most 1.6 % of NP₁.
  With 24 rounds NP₁ falls by up to 39 %.
- **Batches and no external sort:** the least budget gives 17 passes on five graphs, and 1.35
  times that budget gives one.

Tried, and not taken:

- a force embedding or DRGraph: slower, far more memory, and worse near a node;
- cells of a power diagram: 39 to 40 times the area, but worse on every local measure and 2.4 to
  2.9 times the time;
- each disc grown in place: the area of a region would no longer say how many nodes it has;
- a space-filling curve inside a leaf: the solve has at least 1.5 times its NP₁ at every size
  from 64 to 512 nodes, so there is no threshold to choose;
- a pull towards neighbours outside the region: no gain (0.226 with it, 0.223 without).

## Consequences

- The code is `everygraph_map::layout`. The tile builder derives the place on the map from the
  top down.
- The nodes cover 2 % to 6 % of the map. An empty part at the edge of a map is the shape of its
  graph.
- The bounds of the map tree, 64 children and 64 nodes in a leaf by default, keep the cubic part
  of a solve small.

## What would change it

- A layout with the same cost and determinism that beats this one on four measures, each also
  taken for DRGraph: the neighbours kept among the regions of each level, the agreement of the
  10 nearest nodes with known communities, Spearman's ρ, and the length of the links between top
  regions.
- A layout that covers at least 10 times more of the map and keeps the local measures.
