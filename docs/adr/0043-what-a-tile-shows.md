# ADR 0043 — From far, a region has the names of its main members; a tile leaves nothing out

- **Status:** accepted, partly validated
- **Decision:** § 4 in [DESIGN.md](../DESIGN.md#4-decisions), row D37
- **Date:** 2026-12-27

## Context

Three questions on the content of a tile were open before its writer is built (#69):

- **From far, does a map show its important nodes,** as a map of a country shows the capitals?
  Regions were named "around X and 2 others", and a node was seen only when its region was
  open.
- **What limits a tile?** The specification had a budget in bytes and three counts of what the
  budget left out (`docs/spec/egmap.md` § 3.5).
- **Is the zoom from which a link shows in the file,** or computed by the viewer (ADR 0040)?

They were chosen on their merit for a reader of the map, by the rule of ADR 0039.

## Decision

1. **The important nodes show as the names of their region, not as points.** A region's label
   is its **main members**, one a line, at most three, as many as fit inside its disc, with the
   count below. A region with no main member has its key and its count. A name that the user
   gives, from a column or a grouping, always wins. The panel and a screen reader say the whole:
   "Brasil, Portugal, Japão and 19,708 other nodes".
2. **A member is a main one when chance does not explain its degree.** Let a region have `n`
   nodes whose degrees add up to `v`, and `X` be a Poisson variable of mean `v / n`. A node of
   degree `d` **stands out** when `n · P(X ≥ d) < 1`: with the same links at random, fewer than
   one node of the region would reach `d`. The main members are the most connected nodes that
   stand out, each with at least a tenth of the degree of the first, at most three, ties by the
   lower id.
   The probability is the quotient of two sums of terms relative to the one of `d`, made with
   + × ÷ alone. There is no `exp`, so each machine writes the same bytes.
3. **The least size of what is drawn is the only limit of a tile.** A node shows from a radius
   of 2 px, a region from 3 px, and at the deepest zoom the smallest node has 2 px. There is no
   budget, and no count of what was left out, because nothing is. The specification has the
   bound of a tile, which counts the depth of the tree, and shows that it is under the 1 MiB of
   a payload.
4. **The viewer computes the zoom of a link.** The file does not hold it. The exact rule is in
   the specification, with test data that the viewer (#73) and the static image (#1062) share.
5. **The file gains `regions.main`,** the main members of each region: a click on a name goes to
   the node, and the panel names it.

## Evidence

**A study on a prototype of the layout of #1047** (2026-12-27, exploratory; five to six graphs;
only the Wikipedia clicks have names that a person can judge). Regions with a name on the
screen, and the part of the bands' ink that lies under words, medians of views of 1200×800:

| Graph | Before, top | Names, top | Before, middle | Names, middle | Names and points, middle |
|---|---|---|---|---|---|
| Wikipedia clicks | 5 / 11 % | 11 / 15 % | 8 / 8 % | 33 / 10 % | 25 / 13 % |
| com-livejournal | 13 / 16 % | 40 / 14 % | 21 / 16 % | 60 / 17 % | 53 / 19 % |
| com-orkut | 16 / 19 % | 40 / 18 % | 31 / 13 % | 76 / 14 % | 61 / 14 % |

- **Points failed.** In the middle view of Wikipedia 28 of 42 repeat the name of a region. They
  look like the ends of bands and take the room of names. Chosen over the whole map, they show
  the best of a dull area.
- **The test of chance, counted again by a second program** without `exp`, on every region of at
  least 100 nodes:

| Graph | Regions | With a main member |
|---|---|---|
| roadNet-CA | 9,882 | 2 |
| Wikipedia clicks | 995 | 995 |
| com-youtube | 4,134 | 4,134 |
| web-google | 3,471 | 3,471 |
| com-livejournal | 16,979 | 16,967 |
| com-orkut | 16,201 | 16,201 |

  So it says one thing: a graph without hubs, a road network, keeps its keys instead of the
  names of junctions taken at random. Where hubs exist almost every region has one. On 2,535
  regions of the six graphs it gave the answer of exact fractions each time.
- A simpler threshold with a square root gives the same names in at least 99 % of the regions of
  100 nodes or more, and loses them below: on com-youtube 52 to 57 % of all the regions agree.
- PageRank gives the same first member in 42 % of the regions of Wikipedia and 84 % of
  com-livejournal, with worse names on the first, and adds a phase.
- **Tiles without a budget,** gzip level 6; the last column has names of 42 characters:

| Graph | Entities of the fullest tile | Heaviest tile, KB | Fullest tile with long names, KB |
|---|---|---|---|
| Wikipedia clicks (a leaf of 118,264 nodes) | 1,827 | 42 | 68 |
| com-youtube (a leaf of 7,318) | 1,374 | 19 | 49 |
| com-orkut | 935 | 19 | 39 |
| com-livejournal | 920 | 15 | 35 |
| web-google | 844 | 14 | 33 |
| roadNet-CA | 599 | 9 | 23 |

- A budget in bytes lets the length of the names decide what one sees: with nodes from 1.5 px,
  32 KB cuts 50 tiles of Wikipedia, and 227 with long names, for the same picture.
- A least size of 3 px for nodes takes the fullest tile of Wikipedia to 1,045 entities, and
  gives Wikipedia and the roads three times as many tiles.
- **The zoom of a link** is 0.01 to 0.12 MB for each measure between regions and 0.1 to 6.4 MB
  inside the leaves: the bytes do not decide. The viewer has the amounts and the discs, and a
  view orders at most 6,318 pairs. A filter needs the computation in any case: with one region
  in ten hidden, up to 5 % of the pairs move by more than half a zoom.

**Not measured:** the real builder; a map with names on a second graph; the bound on a chain of
regions that are each an only child.

## Consequences

- #69 writes this in `docs/spec/egmap.md` § 3 to § 5 with both readers, then builds it. The
  three numbers (2 px, 3 px, a tenth) are measured again there.
- **What is lost.** The place of a main member inside a closed region does not show; the click
  goes there. Nodes under 2 px show one zoom later. Tiles have no flat size. Two programs that
  draw links could differ: the shared test data is what holds them together.
- A name can be weak when the graph has nodes that say nothing ("Lista de…"): the names of a
  column are the answer (#1031).
- The label of a region is up to three times as much text: 0.30 → 0.43 MB on Wikipedia, 1.05 →
  1.95 on com-orkut; `regions.main` is 0.09 to 1.06 MB.
- A summary map, which may not name a node, leaves `regions.main` out (#196).

## What would change our mind

- On the real builder a tile of a real graph weighs more than the first view should (#77).
- The sessions on built maps (#72) show that people read the names as the whole content of a
  region.
- A tree whose chains of single children break the bound: then the rule of what is drawn
  changes, not the cap.

## Closed by

#69 (the bound, the numbers on the real builder), #77 (the first view).
