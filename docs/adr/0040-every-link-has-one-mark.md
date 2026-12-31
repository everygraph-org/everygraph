# ADR 0040: every link of a map has one mark, at every zoom

- **Status:** accepted
- **Open:** #1034, the rule tried on large real maps
- **Open:** #77, the distances between lines on a software renderer and on large screens

## Context

On a map a link counts as much as a node, with its measures and its details. A map that draws no
link looks like a picture of circles. A map that draws every link is fog.

## Decision

**Links have levels of detail, as nodes have. Each link has one mark: its own line, or a band
between two sibling regions, or it is inside a closed region, or it is counted as left out.**

`docs/spec/egmap.md` § 3.8 has the rule step by step, with its arithmetic. Its parts:

1. **Open regions.** A region is open when its members are large enough to carry lines. An open
   region shows the bands between its children. A band gives way to its links when all under its
   two ends is open and the links fit.
2. **Order.** In a region, first the maximum spanning forest by coupling (the amount over the
   amount expected from the same volumes), then the largest amounts. Of equal links the shorter
   comes first.
3. **Room.** In that order, lines are drawn while their total length is at most the area of the
   region divided by 24 pixels, or 12 between nodes, and at most 105 lines at one node of a
   leaf. No limit counts the whole graph, and none depends on the view.
4. **Three exact amounts** are always said: drawn, inside closed regions, left out.
5. **A selection shows all its links.** An end outside the view becomes a marker on the border.
6. **The rule is a pure function** of the regions, the amounts and the zoom, apart from what
   draws it. The viewer and the static image (#1062) share its test data. The map file holds
   what the rule reads ([ADR 0018](0018-data-tiles.md)) and no result of it.

The look of a line is in `design/system/SPEC.md`, "Lines". A link as an object that a person clicks, lists
and filters is #1061.

## Why

- **A pan changes no line,** and going closer takes none away but a band, for its links. On
  three graphs a pan changed 0 of 2,592 bands.
- **Little ink says most of it.** On six graphs (roadNet-CA, web-google, com-youtube, the
  Wikipedia clicks, com-livejournal, com-orkut) the lines take 0 % to 8 % of the ink and show
  35 % to 100 % of the amount between the siblings on the screen. All the links would take up to
  65 % of the ink and 503 MB for one view of com-orkut, against 144 kB (exploratory, on a
  prototype of the layout).
- **The forest by coupling first.** With the largest amounts first, 23 of the 64 top regions of
  com-livejournal had no band at all; with the forest, none. It costs share: 64 % against 72 %.
- **The shorter line first.** In a graph without weights all links of a leaf are equal. With the
  most connected node first, an almost complete graph showed false centres. A fixed order by a
  hash was worse than the shorter line on five graphs.
- **The limit at one node** takes a hub of 118,000 leaves from 32 % of the ink to 1 %.
- **Bounds on what is read** (262,144 entries for a region or a node, 262,145 members of a
  region, 16,384 nodes under a band) keep a browser responsive whatever the file holds: so many
  entries are 1 MiB and are sorted while a person waits, and the places, the ids and the offsets
  of so many members are 5 MiB. What they leave out is counted.
- **The viewer computes from which zoom a line shows.** A filter needs this in any case, and a
  better rule then needs no map built again.
- **Lists in plain 32-bit integers,** by map position: a code of the gaps saves 4 % to 20 % more
  on most graphs and loses 2 % on roads, and a browser needs no decoder for the plain form.

## Consequences

- A full map holds the adjacency in map order, the amounts between siblings and to the regions
  around, and the disc of each region.
- At rest, the long links inside a region show last. The caption counts them, and the pointer
  and a selection show them.
- Two programs that draw one map draw the same lines. The shared test data holds them together.
- A program can raise the two distances of the room by one factor for the whole map, for a slow
  renderer.

## What would change it

- Sessions on built maps, or measurements, where lines at 24 and 12 pixels cannot be followed or
  hide the regions: the values change, not the rule.
- A family of graphs whose bands say nothing because the amounts are nearly flat, as at the top
  of web-google, where 35 % is drawn: the order is studied again.
