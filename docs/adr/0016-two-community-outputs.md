# ADR 0016: the communities and the map tree are two outputs in one artifact

- **Status:** accepted
- **Open:** #1034, the map of a graph of 10^9 edges inside one budget
- **Open:** #1052, a tree that costs less than its communities, with a top level found on the quotient graph
- **Open:** #456, how strong each level and each split is
- **Open:** #78, weak levels shown as weak on the map

## Context

An analysis wants the best partition of the graph. A map wants levels to zoom through, where each
region has few enough parts to draw and to read. One hierarchy cannot serve both: in the one that
community detection finds by itself, a region can have hundreds of thousands of children, and to
limit them while it runs makes the communities worse.

## Decision

**Community detection gives a partition T, and a map tree is built from T.**

**T is kept exactly.** Every region of the tree has a kind: root, super, community, subcommunity
or aggregate. The regions of kind community are the communities of T, at whatever depth. The
answer to "which communities" is read from these flags; it is never a depth of the tree.

**A region has at most 64 children on every graph,** stars and hubs included. `everygraph verify
--deep` refuses a tree that breaks this bound.

**Below T,** every region of more than 64 nodes is split again by Leiden on its own subgraph. Each
region is solved alone, with the seed of the run, so its split depends on its subgraph only.
Leiden maximises modularity there, or, as an option, the Constant Potts Model at the density of
the region.

**A region where Leiden finds one community is one leaf, at any size:** a star, a clique, a random
part, nodes without an edge between them. A leaf of more than 64 nodes therefore says that the
graph has no groups there. A tile holds only what is in its square, and the layout bounds the
matrices of such a leaf. It does not bound its pairs: the largest leaf sets the least budget of a
layout ([ADR 0017](0017-layout-disc-packing.md)).

**Above T there is a super level** when T needs more than 63 communities to cover 90 % of the
nodes that have an edge.

- It is Leiden on the whole graph at a lower resolution. The resolutions 2^-1 to 2^-16 are tried,
  and the largest whose groups cover 90 % with at most 63 is taken. When none does, the try with
  the smallest cover is taken.
- Each community of T goes to the group that holds most of its nodes, so the levels nest.
- When a map is built again, the choice of the map before it is kept while the number of
  communities is between 56 and 72. This band is a heuristic: we found no prior art. A rebuilt map
  therefore depends on the map before it (ADR 0014).

**Tails.** A region with more than 64 children keeps the 63 largest and one aggregate, which the
map draws as one area, "+N smaller communities". An aggregate inside an aggregate is not drawn.
The communities without an edge are one aggregate under the root.

**A drawing aid is never called a community.** Aggregates and the subdivisions of a community are
drawn and labelled as what they are.

**A weak split stays, and is labelled.** A region that is a weak partition stays on the map,
because the user needs it to zoom. The label comes from a measure of strength (#456), not from a
threshold tuned on some graphs.

**What a map shows of the tree is stored beside it:** exact measures of the regions and of their
links (ADR 0037), and summaries of a column of the nodes (`docs/spec/eg-communities.md` §§ 7, 8).

## Why

- **The natural hierarchy cannot be drawn.** Its largest region has 102,821 children on
  com-livejournal and 338,769 on orkut.
- **A limit during the run costs quality:** 1.6 points of modularity on Friendster, 1.9 on
  com-livejournal and 4.3 on orkut. To shape after the run costs T nothing.
- **The shape is what a map needs.** 99.7 % of the regions with children have 4 to 64 of them on
  Friendster (official), and 91 to 99.9 % on four other graphs.
- **A cut that the graph does not have is a false finding.** A star of 301 nodes had five groups
  on the map, and has none in the graph. Leaves of more than 64 nodes
  hold 17.5 % of the nodes of com-youtube (976 leaves), 2.1 % of web-google, 0.4 % of
  com-livejournal, 0.3 % of com-orkut, and none of roadNet-CA (exploratory).

Record: `3ee50142d:bench/results/hierarchy-shaping/`.

**Tried and lost:**

- *A region that Leiden cannot split, cut into runs of 64 nodes* in the order of a breadth-first
  walk. It bounds the leaves, and shows groups where there are none.
- *The natural hierarchy with aggregates,* and *a limit after the run.* Most regions keep 3
  children, and up to 75 % of the nodes are under aggregates.
- *Levels from a series of resolutions.* They end in leaves of 1 to 3 nodes.
- *A super level on every map.* It costs 2.5 points at the top of com-livejournal, 14.7 on orkut
  and 7.5 on Friendster, which do not need one.

## Consequences

- The levels below T are a way to read the map, not findings. When 1 % of the edges is taken away,
  T keeps an agreement (adjusted Rand index) of 0.575 on com-livejournal and 0.696 on com-orkut, and
  the level below it 0.377 and 0.540 (`docs/FINDINGS.md`, "The map").
- The super level has a lower modularity than T, and it appears at a threshold: a small change of
  the graph can add it.
- To build the tree reads the graph several times. On some graphs it takes longer than the
  communities (#1052).

## What would change it

- The levels below T stay less stable than another method gives at the same bounds. The Constant
  Potts Model is then the first candidate for the default.
- A graph where most regions cannot reach 4 to 64 children.
