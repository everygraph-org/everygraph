# ADR 0043 — From far, a region has the names of its main members; a tile leaves nothing out

- **Status:** accepted, partly validated
- **Decision:** § 4 in [DESIGN.md](../DESIGN.md#4-decisions), row D37
- **Date:** 2026-12-27
- **Amended:** 2026-12-27, with decision 4, a region that fills the one around it, and with
  decisions 7 to 10 and what the rule of 9/10 hides, measured on the real builder (#69)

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
   budget, and no count of what was left out, because nothing is left out for its bytes. The
   specification has the bound of a tile, which counts the depth of the tree, and shows that it
   is under the 1 MiB of a payload.
4. **A region that fills the one around it is never drawn:** its radius is above 9/10 of that of
   the nearest drawn region that holds it. It has no outline and no label at any zoom, and what
   it holds is drawn in the region around it. A region of the top level is always drawn.
   - *Why:* an open region holds its children, so a chain of 255 regions, each a little smaller
     than the one before, would lie whole in one tile. The regions of a tile alone could then
     take 1.33 MB, and the bound of decision 3 would not hold. With the rule it is 1,047,525
     bytes (`docs/spec/egmap.md` § 3.5).
   - *An only child loses nothing on the map:* its outline would lie along that of its parent,
     and it has most of the same nodes.
   - *A region with siblings loses its name and its count on the map.* The area of a region
     follows its number of nodes, so such a one has more than four fifths of the nodes that its
     parent's children hold. A reader sees its small siblings as regions, and what it holds
     beside them.
   - *What it hides on real graphs* ("Evidence"): ten regions on five graphs, each with 99 % of
     the nodes of its parent and the same main members. Two rings on one another would say less
     than one.
   - *What stays reachable:* its rows in the arrays are as any other's, and `regions.disc` has
     its disc. The panel of the region around it lists it with its name and its count, and a
     selection of it draws the disc (#72).
5. **The viewer computes the zoom of a link.** The file does not hold it. #73 writes the exact
   rule in the specification, with test data that the viewer and the static image (#1062) share.
6. **The file gains `regions.main`,** the main members of each region: a click on a name goes to
   the node, and the panel names it.
7. **Labels change at each quarter of a zoom,** and a view between two has those of the last one
   that it passed. Places chosen at whole zooms must fade over the zoom between: a view at rest
   at zoom 1.8, as the first one of com-livejournal, shows each new label half there, and a label
   that moves twice. Two boxes that do not overlap at a quarter do not overlap before the next,
   so one byte still says when a label comes. A disc still comes in over half a zoom: a shape can
   be half there, and a word cannot be read so.
8. **The label of a region lasts as long as its outline.** That of a subcommunity, which is there
   to keep a large region readable, that of a region of one node and that of a region that holds
   every node end where the first of its nodes is drawn (`design/DECISIONS.md`, "When a region has an outline" and "The size of a node, and rings that
   say nothing"). On a grid the label of a subcommunity covered the middle node of each group, and
   the name of a main member stood twice. The room is then free for the names of the nodes.
   - **The record of a region says that zoom, `z_nodes`,** one byte. A reader cannot find it: the
     first node may be in a tile that it has not read, and no array has the radius of a node.
     Without it two readers, or one reader in two views, would end a label and an outline at
     different zooms.
   - *Not taken:* to end the label half a zoom earlier, where the tiles change, and to write a
     tile wherever a label ends. That needs no byte, but more tiles, and the outline would still
     follow the nodes that a view happens to have.
   - *Not taken:* to end that of a region that holds every node where the region opens. Its nodes
     can be too small to be drawn there: a region of 10,000 nodes would leave an empty map from
     the first view to zoom 9.5.
9. **A name stands below its node and covers no other node, but for that of the main node of a
   group, which may stand on a box first.** The main node is the first of the main members of the
   region that holds it. Its name is the first of its group: the one that the label of the group had,
   which ends there. Where the name would cover a node below its disc, it stands on the middle of the
   disc, on a filled box, over nodes of its own group that have no name yet. As soon as it covers
   none below, it goes there, once. So a name is always at the node that it means.
   - **No box comes nearer than half the radius to the centre of a node of another group,** so the
     centre of that node is always seen, however many names touch it.
   - *Not taken:* the same ban for all. The main node of a group is the node with the most links,
     and it is often in the middle, with others all around it. At zoom 9 of com-livejournal
     80 % of the groups of 8 nodes or more showed its name without a ban, and none with it: the
     names were then those of the nodes at the edge.
   - *Not taken:* no ban for the main nodes. The names of a small group then lie over the nodes of
     the groups beside it. Nor a ban on every part of these nodes: a group is often narrower than its
     name, and at zoom 9 of com-livejournal 78 % of the groups would show their first name, 83 % with
     the rule above and 91 % without one. Of the groups at least as wide as their name 95 % show it.
   - *Not taken:* always on the box. In a deep view the box hides the disc that it names.
   - **The record of a node has two quarters:** from which its name is on, and from which it stands
     below the disc. **That of a region has the quarter at which its label is off,** whatever ends
     it. A reader places all labels from the records of what it draws, with no rule of its own.
   - **What the builder keeps free is what a viewer draws:** the text, 2 pixels around it for the box
     or the edge of the letters, and 2 pixels between two labels. The specification has the number.
10. **Names go on for 4 zooms past the last tiles,** the closest view. No new disc comes there and
    the room grows sixteen times, so a node that has no place for its name at the deepest zoom can
    get one. Its record says from which quarter. The number is in the specification, once.
11. **Grey is a colour of the file.** What an aggregate, an "other" or the nodes without a group
    hold is grey at any depth. A deep tile has only the deepest region that covers it, so a
    reader inside an aggregate cannot find it out, and its nodes would change colour as one zooms
    in.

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

**What the rule of 9/10 hides** (2026-12-27, the real builder, exploratory; counted again from
the parents and the discs alone by a second program):

| | web-google | roadNet-CA | com-youtube | com-livejournal | com-orkut |
|---|---|---|---|---|---|
| Regions | 56,993 | 156,552 | 98,472 | 238,480 | 159,858 |
| Hidden | 1 | 0 | 9 | 0 | 0 |
| Of them only children | 0 | – | 0 | – | – |
| Of them with a drawn sibling | 1 | – | 9 | – | – |
| Nodes of the largest, and of its parent | 9,383 of 9,463 | – | 7,318 of 7,340 | – | – |
| Its siblings, and all their nodes | 1, with 80 | – | 11, with 22 | – | – |

The other eight of com-youtube have 271 to 515 nodes and one sibling of 2 nodes each. Each of the
ten has the main members of its parent, so its names are on the map, on the parent.

**Not measured:** a map with names on a second graph.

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
- On another graph the rule of 9/10 hides a region that is not almost all of its parent, or whose
  main members are not its parent's: its names would be nowhere on the map.

## Closed by

#69 (the numbers on the real builder), #77 (the first view).
