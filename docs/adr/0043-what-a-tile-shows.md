# ADR 0043: from far, a region shows the names of its main members; a tile leaves nothing out

- **Status:** accepted
- **Open:** #1047, maps with leaves of thousands of nodes
- **Open:** #77, the bytes of the first view of real maps

## Context

From far a map must show its important nodes, as a map of a country shows the capitals. A tile
must have a bound. The rules, with their arithmetic, are in `docs/spec/egmap.md` § 3; this
record says what was chosen and why.

## Decision

1. **The important nodes show as the names of their region.** The label of a region is its
   **main members,** at most three, one a line, with the count of nodes below. A region without
   a main member shows its key and its count. A name that the user gives always wins.
2. **A member is a main one when chance does not explain its degree.** In a region of `n` nodes
   whose degrees add up to `v`, with `X` a Poisson variable of mean `v / n`, a node of degree
   `d` stands out when `n · P(X ≥ d) < 1`. The main members are the most connected nodes that
   stand out, each with at least a tenth of the degree of the first. The arithmetic is + × ÷
   alone, so every machine writes the same bytes.
3. **The least size of what is drawn is the only limit of a tile:** a radius of 2 pixels for a
   node and 3 for a region. Nothing is left out for its bytes. A tile is at most 1,033,451
   bytes.
4. **A region that fills the one around it is not drawn:** its radius is above 9/10 of that of
   the nearest drawn region that holds it. What it holds is drawn in the region around it. A
   region of the top level is always drawn. The panel of the region around still lists the
   hidden one.
5. **Labels change at each quarter of a zoom,** and a label is there or not, never half there.
6. **The label of a region ends with its outline.** When the first of its nodes is drawn, the
   room is free for the names of the nodes. The record of the region says that zoom.
7. **A name stands below its node and covers no other node.** One exception: the name of the
   main node of a group may stand first on a filled box on its disc, over nodes of its own group
   that have no name yet. No box comes nearer than half the radius to the centre of a node of
   another group.
8. **The tile says from which quarter a label is there,** and where. A reader places all labels
   from the records, with no rule of its own.
9. **Names go on for 4 zooms past the last tiles,** where the room grows and no new disc comes.
10. **Grey is a colour of the file.** What an aggregate or the nodes without a group hold is
    grey at any depth, because a deep tile has only the deepest region that covers it.

## Why

- **Names, not points.** With names, 40 regions of the top view of com-livejournal had a name,
  and 13 with a label "around X and 2 others". Points at the important nodes looked like the
  ends of bands, took the room of the names, and repeated them: 28 of 42 in the middle view of
  the Wikipedia clicks.
- **The test of chance says one thing:** a graph without hubs keeps its keys. On the road
  network roadNet-CA 2 of 9,882 regions have a main member; on five graphs with hubs almost all
  have one. A threshold with a square root loses the names of small regions. PageRank adds a
  phase and gives worse names.
- **No budget in bytes.** A budget lets the length of the names decide what one sees. Without
  it, the heaviest tile of six graphs has 1,827 entities in 42 kB, and 68 kB with names of 42
  characters.
- **The rule of 9/10** gives a tile its bound: a chain of 255 regions, each a little smaller
  than the one before, would lie whole in one tile. On five graphs built by the product it hides
  ten regions, each with 99 % of the nodes of its parent and the same main members.
- **The exception for the main node** is there because the most connected node is often in the
  middle of the others. At zoom 9 of com-livejournal, a ban for all left none of the groups with
  its first name, and with this rule 83 % have it.

Tried, and not taken: a least size of 3 pixels for a node (three times as many tiles on two
graphs); labels at whole zooms (each new one is half there in a view between two); a main name
always on its box (it hides the disc that it names).

All figures are exploratory.

## Consequences

- The file has an array of the main members of each region, so that a click on a name goes to
  the node. A summary map leaves it out (#196).
- The place of a main member inside a closed region does not show.
- A name can be weak when the graph has nodes that say nothing ("List of…"). The names of a
  column are the answer (#1031).

## What would change it

- A tile of a real graph weighs more than a first view should.
- Sessions on built maps show that people read the names as the whole content of a region.
- The rule of 9/10 hides a region that is not almost all of its parent, or that has other main
  members.
