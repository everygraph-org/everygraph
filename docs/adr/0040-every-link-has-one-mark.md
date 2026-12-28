# ADR 0040 — Every link of a map has one mark, at every zoom

- **Status:** accepted, partly validated
- **Decision:** § 4 in [DESIGN.md](../DESIGN.md#4-decisions), row D35
- **Date:** 2026-12-26

## Context

The map drew links for a selection only (D25), and since 2026-12-26 all the links of a graph
of at most 2,000. So a graph of 2,001 links opened as a picture of circles, and a large map
never said how its regions are joined until a person clicked. The owner decided that on the
map an edge counts as much as a node, with its measures and its details. Drawing every link
is fog, and tiles that hold links were most of the lab's bytes (`docs/spec/egmap.md` § 10).

## Decision

**Links have levels of detail, as nodes have. Each link has one mark: its own line, or one
band between two sibling regions, or it is inside a closed region.**

1. **Open regions.** A region is open when its members are large enough to carry links: a
   mean radius of 14 px for regions, 6 px for nodes. Each open region, the root included,
   shows the bands between its children; the bands around it stay. Near by, a band gives way
   to its links when the regions under both of its ends are open and the links fit.
2. **Order in a region.** The maximum spanning forest by coupling (the amount over the
   amount expected with the same degrees), then the heaviest; in a leaf the forest is by
   amount. Of two equal links the shorter comes first, then the one of the lower ids, in the
   forest and after it. Coupling is compared exactly, so that every program gives one order.
3. **Limit in a region.** In that order, while the total length of the lines is at most the
   region's area on the screen divided by 24 px, or by 12 px between nodes. In a leaf one
   node has at most 105 lines: 12 px apart on a circle of 200 px. No limit counts the whole
   graph, and none depends on the view: a pan changes no line, and zooming in removes none,
   except a band that gives way to its own links.
   Three bounds keep what a browser reads small, whatever the file holds:
   - **262,144 entries** of the lists for the pairs of one region, and **262,145 members**, else it
     has no line of its own, all that joins its members counts as left out, and a band over it
     stays a band. The targets of so many entries are 1 MiB, and they are sorted while a person
     waits. The places, the ids and the offsets of so many nodes are 5 MiB; the table of the regions
     says how many there are before one is read;
   - **16,384 nodes** under the two ends of a band that gives way, else it stays a band: to know
     that all in them is open, every region under them has to be read;
   - **262,144 links** of a node under the pointer or selected, else none of them is lit: such a
     node has no line of its own, since a band over its region never gives way, and the caption says
     its degree. Of its neighbours in a region with more members than above, the 105 strongest are
     listed, and the amount of the others is said. An outer row of more entries is not read either.
4. **Three exact amounts** are always said: drawn, inside closed regions, left out.
5. **A selection has all its links.** An end off the screen becomes a marker on the border,
   with its region and its amount.
6. **A link is an object:** it is clicked, read, listed and filtered by its amount (#1061).
7. **A line ends at something that is drawn:** at a node, or at the outline of a region. So a
   subdivision keeps its outline, which else goes when its nodes come, until its last band in the
   view has given way to its links. A region of one node has no outline then, and the line ends
   at the node.
8. **The tiles still hold no link.** The file holds what the rule reads, for a graph of any
   size, and no zoom of a line: the adjacency in map order, plain u32; the amounts between
   siblings (`matrix.*`) and between a region and the siblings of the regions around it
   (`outer.*`, new); the disc of each region (`regions.disc`, new); the direction of a link
   and its amounts; the least and the largest amount of each measure. #69 writes them in
   `docs/spec/egmap.md` § 5.3 with both readers, before the builder's code.
9. **The rule is a pure function** of the regions, the amounts and the zoom, apart from what
   draws it, with test data that the viewer (#73) and the static image (#1062) share.

The strength, the width and the shape of a line are in `design/DECISIONS.md` and its preview.

## Evidence

**The study** (2026-12-26, exploratory; the tables are in the comments of #73): ten graphs on
a prototype of the layout of #1047, not on the real builder, in windows of 1200×800. Medians
of five dives, at the top, two middle zooms and the deepest; "share" is of the amount between
siblings that are both on the screen; "all" draws every pair on the screen.

| Graph | Share drawn % | Ink % | Ink % with all | Most KB of a view | Most KB with all |
|---|---|---|---|---|---|
| roadNet-CA | 100, 100, 100, 100 | 1, 0, 1, 1 | 1, 1, 2, 4 | 24 | 8,056 |
| web-google | 35, 75, 98, 76 | 5, 2, 8, 8 | 17, 7, 22, 19 | 58 | 7,366 |
| com-youtube | 72, 92, 99, 84 | 5, 5, 4, 4 | 10, 29, 12, 8 | 67 | 11,662 |
| Wikipedia clicks | 98, 98, 100, 94 | 4, 3, 5, 4 | 3, 20, 19, 5 | 71 | 4,519 |
| com-livejournal | 64, 82, 100, 88 | 6, 3, 3, 5 | 12, 24, 14, 22 | 94 | 127,350 |
| com-orkut | 89, 99, 100, 84 | 5, 6, 3, 4 | 19, 65, 50, 24 | 144 | 503,220 |

- On three graphs a pan changed no band (0 of 2,592), and zooming in removed none (0 of
  29,828) except for its own links. The first round saw at most 1,256 lines in 148 views.
- The forest by coupling first, against the heaviest first, at the top of com-livejournal: 0
  of 64 regions with no band against 23, and all 10 of the tightest pairs against none. It
  costs share: 64 % against 72 %.
- The limit at one node takes a hub of 118,000 leaves from 32 % of ink to 1 %.
- **Equal amounts** are the rule in a graph without weights, where each link of a leaf is 1.
  The first order had the link of the most connected node first, and an almost complete graph
  of 60 nodes, each with 46 to 58 links, then showed six false centres. Medians of 60 leaves
  of each graph (34 on com-youtube) in which not all the links fit; "gap" is half the sum of
  the differences between each node's share of the links drawn and its share of the links that
  exist, 0 when the picture is faithful:

| Graph | Gap, connected first → shorter first | Links drawn % | Nodes with no line % |
|---|---|---|---|
| com-orkut | 0.45 → 0.16 | 17 → 31 | 30 → 0 |
| web-google | 0.37 → 0.14 | 25 → 42 | 7 → 0 |
| com-livejournal | 0.28 → 0.12 | 52 → 65 | 0 → 0 |
| com-youtube | 0.17 → 0.07 | 75 → 86 | 0 → 0 |
| Wikipedia clicks | 0.16 → 0.08 | 74 → 85 | 0 → 0 |

  A fixed order by a hash of the ids was worse than the shorter line on all five. The price:
  at rest, the long links inside a region show last; the caption counts them, and the pointer
  and a selection show them.

**The bytes,** counted again by a second program over the whole of each file (gzip in chunks
of 64 KiB, level 6), rows and targets by node id → by map position:

| Graph | `adjacency.targets`, MB | Entries of the matrix | Entries of the outer rows |
|---|---|---|---|
| roadNet-CA | 9.5 → 8.1 | 242,566 | 151,082 |
| web-google | 26.5 → 7.4 | 113,150 | 374,965 |
| com-youtube | 13.2 → 11.7 | 142,340 | 1,122,674 |
| Wikipedia clicks | 6.0 → 4.5 | 42,715 | 307,304 |
| com-livejournal | 157.8 → 124.3 | 542,233 (study) | 7,302,102 (study) |
| com-orkut | 623.7 → 495.5 | 404,890 (study) | 7,932,116 (study) |

- The matrix and the outer rows of a region add up to its `external` exactly on the four
  graphs where the second program counted them. The outer rows take 0.4 to 12.8 MB (study).
- The links of the deepest view take 1 or 2 requests by map position, and 2 (roads) to 233 by
  node id (study). A gap code saves 4 to 20 % more on most graphs and loses 2 % on roads
  (study): plain u32 is one form for all, and a browser reads it with no decoder (ADR 0039,
  rule 3).

**Not measured:** the real builder; the cost when the lists are larger than the memory (the
prototype held all in memory: 3 s on com-livejournal, 10 s on com-orkut, 4 threads); a graph
with a `float64` weight, whose amounts compress badly; screens of 4K. Only one judge, not a
person, read the images. com-orkut's fullest view (17 % ink) still reads as "all to all", and
web-google's top draws 35 %, because its amounts are nearly flat.

## Consequences

- This takes the place of "links for the selection only" (D25), of the limit of 2,000 links,
  and of 600 links for each frame on a software renderer: there both distances of rule 3 are
  raised by one factor, for the whole map (#77 measures it).
- The renderer has links from its first version (#71), not as a later addition.
- A full map grows by the outer rows and the discs, and shrinks by more: the adjacency in map
  order is smaller on each graph counted. A directed map adds one byte for each entry.
- A summary map applies to `outer.*` what it applies to the matrix, or leaves it out (#196).
- The viewer computes the zoom of a line from the amounts and the discs, and the file does not
  hold it ([ADR 0043](0043-what-a-tile-shows.md)): a filter needs the computation in any case,
  and a better rule then needs no map built again.

## What would change our mind

- #77's measurements, or sessions on built maps, where lines at 24 and 12 px cannot be
  followed or hide the regions: the values change, not the rule.
- A builder that cannot put the lists in map order inside a budget at a cost near that of its
  other stages (#69, #1034): the rows go back to node ids, and a deep view reads more.
- A graph family whose bands say nothing (amounts nearly flat, as at web-google's top): the
  order is studied again.

## Closed by

#73 (the rule on built maps), #77 (the distances, the software renderer, large screens).
