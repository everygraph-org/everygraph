# ADR 0017: the layout of a map is nested discs, solved region by region

- **Status:** accepted
- **Open:** #1034, the layout of a graph of 1.8 billion edges under a budget
- **Open:** #1053, a third less work for places as good

## Context

A map needs a place for every node and every region. The places must be the same bytes on every
run, thread count and budget ([ADR 0014](0014-deterministic-by-default.md)), fit a budget on a
graph larger than memory, and be readable: things that are linked are near.

## Decision

- **A region is a disc, and its children are discs inside it.** The area of a disc follows its
  number of nodes. The regions are those of the map tree
  ([ADR 0016](0016-two-community-outputs.md)).
- **One method at every size.** There is no second method for small graphs, and no size at which
  one would begin.
- **Each parent is solved alone.** A stress solve on the sibling graph (30 sweeps) places the
  children, overlaps are pushed apart, and the group is drawn together 4 times by the factor
  0.94. Then all radii grow by one factor to the first contact, and the group is scaled to the
  parent's disc.
- **Children without a link to a sibling are one group beside the others.** Two of them want to
  touch each other, and each wants to be far from the rest.
- **Room before the push.** After the solve the group is scaled up, if needed, until its discs
  cover at most half of the disc around it. Discs that start on top of each other throw each other
  out: so the hub of a star went to the side.
- **A group turns toward its links.** A region is turned, or mirrored and turned, so that the sum
  over its links to other groups of (place of the member · direction of the link) is the largest.
  This has a closed form, of four sums and one root. A region of regions counts the links to its
  siblings only. Their direction is known before anything turns, so one pass over the lists
  serves the regions of every depth.
- **In a leaf, a node is drawn toward the links that leave.** The leaf takes 20 sweeps, turns,
  and in 10 more each node is also drawn to the edge of the group, in the mean direction of its
  links that leave. It turns again at the end, because the pull and the packing move it. The weight
  of this pull is 0.1 × the share of its links that leave × how much they agree (the length of the
  mean of their directions) × the sum of the weights of the node in the stress.
- **Twins are one item.** Three or more nodes of a leaf with the same neighbours in it, linked to
  each other or not, are placed together. When all their neighbours are in one other item, they go
  around it; else they are a disc of their own. Their places have a closed form: the narrowest of
  1 to 6 rings and a spiral. Those with links that leave the leaf are outermost, each where its
  links go. A star is then a hub with its leaves around it, at any size.
- **A leaf of more than 512 items is one spiral,** without a solve: the most linked nodes in the
  middle, those with links that leave outermost.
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

**On large graphs,** against DRGraph, a published layout for them, on the product's own map tree.
NP₁ says how well the nearest nodes on the map agree with the neighbours in the graph, from 0 to
1. The global measure is Spearman's ρ between the distance on the map and the distance in hops.
"Before" is this layout without the rules on small graphs: no room, turn, pull or twins, and a
star cut into parts of 64. All figures here are exploratory. Those of this layout are in
`bench/results/small-graphs/exploratory/`. Those of DRGraph, and the agreement of com-orkut, are
of an earlier record (`git show 3ee50142d:docs/adr/0017-layout-disc-packing.md`).

| Graph | NP₁: before, now, DRGraph | Agreement of the 10 nearest with known communities: before, now, DRGraph | Global measure: before, now, DRGraph | Instructions, now over before |
|---|---|---|---|--:|
| com-livejournal | 0.306, 0.337, 0.015 | 0.800, 0.805, 0.55 | 0.02, 0.02, 0.31 | 0.95 |
| com-orkut | 0.135, 0.143, 0.002 | 0.59, not measured, 0.04 | 0.30, 0.35, 0.55 | 1.17 |
| roadNet-CA | 0.765, 0.763, 0.165 | none known | 0.71, 0.73, 0.11 | 1.17 |
| web-google | 0.316, 0.346, 0.100 | none known | 0.05, 0.09, 0.02 | 0.50 |
| com-youtube | 0.316, 0.378, not measured | 0.285, 0.288, not measured | −0.05, −0.05, not measured | 0.43 |

Among the regions of a level the ten strongest neighbours are kept as well or better at the
deepest level (0.19 to 0.20 on com-livejournal, 0.24 to 0.26 on com-orkut) and at the second. At
the top level, of 26 to 64 regions, no change is larger than two standard errors but that of
web-google, which gains.

It is ahead near a node and behind far from it, which is the claim above. The work falls where the
discs started on top of each other, and grows by the pass that turns the regions. The time of that
pass on the largest graphs is not measured yet.

**On small graphs,** 18 of 24 to 4,039 nodes with straight links, against the layout of
Fruchterman and Reingold in two libraries, at their defaults. `docs/FINDINGS.md`, "The map", has
each graph and the reason of each gap.

| | Before | Now | NetworkX | igraph |
|---|--:|--:|--:|--:|
| Crossings, geometric mean over "before" | 1 | 0.31 | 1.00 | 0.45 |
| Stress, mean (lower is better) | 0.209 | 0.134 | 0.180 | 0.130 |
| NP₁, mean | 0.56 | 0.58 | 0.35 | 0.44 |

**The constants of the rules.** "Flat" is over 12 small graphs, each in 6 orders of its nodes: the
geometric mean of the crossings moves by less than 1.5 %, and the stress by less than 1.5 %.

- *At most half covered.* Discs of one size cover at most 0.91 of the plane, and pushed at random
  about 0.8, so at half each has a way out. It is flat from 0.33 to 0.71.
- *A pull of 0.1, in the last 10 sweeps.* The sweeps are flat from 5 to 15. The pull is not: it is
  a compromise that rests on these 12 graphs. Without it there are 7 % more crossings, and from
  0.05 to 0.2 the crossings fall by 6 % and NP₁ by 0.02.
- *A gap of 0.7 between two children without a path of links,* as a share of the farthest pair
  with one. At a half, one of the two is at the edge of the group of the other. The small
  graphs are flat from 0.5 to 1.2, so the choice rests on the large ones, and there on web-google
  alone: 0.7 gives it 10 % more area than 1.2, com-youtube and com-livejournal 1 %, and com-orkut
  and roadNet-CA nothing.
- *Three twins.* Two make no ring. Without twins a ring of cliques has 25 % more crossings, karate
  16 % more and Les Misérables 8 % fewer, NP₁ falls by 0.02, and a star has no closed form. From 5
  twins on, in place of 3, there are 1.2 % fewer crossings, and NP₁ falls by 0.012.
- *6 rings, and a spiral with a step of 1.21 radii.* No constant of taste: past 6 rings the spiral is
  the narrowest form for nearly every count, and 1.21 is the least step at which no two of its
  discs overlap, for any disc in the middle.
- *512 items.* The matrices of a thread are then 4 MiB. It is a bound on memory, not on quality.

- **The frame of the parent** keeps the precision at every depth, and lets a region be laid out,
  stored and checked alone.
- **Four rounds of drawing together** give 1.6 to 2.9 times the area for at most 1.6 % of NP₁.
  With 24 rounds NP₁ falls by up to 39 %.
- **Batches and no external sort:** at the least budget the layout takes 17 passes on each of the
  five graphs, one of them for the turns. From 1.4 to 2.0 times that budget it takes 2, the
  fewest.

Tried, and not taken:

- a force embedding or DRGraph: slower, far more memory, and worse near a node;
- cells of a power diagram: 39 to 40 times the area, but worse on every local measure and 2.4 to
  2.9 times the time;
- each disc grown in place: the area of a region would no longer say how many nodes it has;
- a space-filling curve inside a leaf: the solve has at least 1.5 times its NP₁ at every size
  from 64 to 512 nodes, so there is no threshold to choose;
- a cut of a star into parts of 64 nodes: it shows groups that the graph does not have
  ([ADR 0016](0016-two-community-outputs.md));
- six rounds of drawing together in place of four, now that the discs start with room: 2 % more
  crossings;
- a spiral for the children without a link to a sibling: they lie in a loose ring around the
  others.

## Consequences

- The code is `everygraph_map::layout`. The tile builder derives the place on the map from the
  top down.
- **The price of the rules is room.** The nodes cover less of the map on the large graphs: 38 %
  less on web-google, 31 on com-orkut, 24 on com-livejournal and 14 on com-youtube, and the same on
  roadNet-CA. Of the 18 small ones five lose, the most the caterpillar (61 %), Les Misérables
  (26 %) and karate (17 %): a group whose nodes point outwards is long, and a disc around it is
  emptier. The star of 301 nodes gains 69 %.
- The pull costs neighbours on large graphs: NP₁ is 0.003 to 0.006 higher without it. It stays, for
  the small ones.
- **The largest leaf sets the least budget.** All pairs of a leaf are in one batch: at most 16
  bytes a pair and 40 a node. On one thread the least budget of a star of 1,000,001 nodes goes from
  32 to 91 MB.
- To read the pairs of a batch takes 40 bytes a node more than the pairs. A thread needs up to
  4 MiB to place in, in place of 68 KiB. So the least budget grows: with 8 threads from 40 to
  113 MB on web-google, and from 156 to 205 MB on com-livejournal.
- The nodes cover 2 % to 4 % of the map. An empty part at the edge of a map is the shape of its
  graph.
- The bound of 64 children, and that of 512 items in a leaf, keep the cubic part of a solve small.

## What would change it

- A layout with the same cost and determinism that beats this one on four measures, each also
  taken for DRGraph: the neighbours kept among the regions of each level, the agreement of the
  10 nearest nodes with known communities, Spearman's ρ, and the length of the links between top
  regions.
- A layout that covers at least 10 times more of the map and keeps the local measures.
