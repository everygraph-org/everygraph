# ADR 0043: from far, a region shows the name of its main node; a tile leaves nothing out

- **Status:** accepted
- **Open:** #77, the bytes of the first view of real maps

## Context

From far a map must show its important nodes, as a map of a country shows the capitals. A tile
must have a bound. The rules, with their arithmetic, are in `docs/spec/egmap.md` § 3; this
record says what was chosen and why.

## Decision

1. **The important node shows as the name of its region.** The label of a region is **one name,**
   that of the first of its main members, with the count of nodes. A name that the user gives
   always wins. An aggregate says how many small groups it is, and a region without a name only
   how many nodes: `48,391 nodes`. The other main members, at most three in all, are in the file
   for the panel.
2. **A member is a main one when chance does not explain its degree.** In a region of `n` nodes
   whose degrees add up to `v`, with `X` a Poisson variable of mean `v / n`, a node of degree
   `d` stands out when `n · P(X ≥ d) < 1`. The main members are the most connected nodes that
   stand out, each with at least a tenth of the degree of the first. The arithmetic is + × ÷
   alone, so every machine writes the same bytes.
3. **The least size of what is drawn is the only limit of a tile:** a radius of 2 pixels for a
   node and 3 for a region. Nothing is left out for its bytes. A tile is at most 1,021,946
   bytes.
4. **A region that fills the one around it is not drawn:** its radius is above 9/10 of that of
   the nearest drawn region that holds it. What it holds is drawn in the region around it. A
   region of the top level is always drawn. The panel of the region around still lists the
   hidden one.
5. **Labels change at each quarter of a zoom,** and a label is there or not, never half there.
6. **The label of a region stands in the middle while what the region holds is not drawn.** Then,
   from a radius of 60 pixels on, it goes to the highest point of the outline, name and count in
   one line, and the outline opens for it. There it overlaps no other label and covers no node of
   another region; it may cross the outline of a neighbour. Where it has no such room it goes
   inside, to the top, and where it has none there it stays. It ends with the outline: when the
   first of its nodes is drawn, the room is free for their names. The record of the region says
   each of these zooms.
7. **A name stands below its node and covers no other node.** One exception: the name of the main
   node of a group may stand first on a filled box on its disc, over nodes of its own group that
   have no name yet. It comes when the label of the group leaves the middle, and before every
   other name of the group: it shows which node gave the group its name. No box comes nearer than
   half the radius to the centre of a node of another group.
8. **The tile says from which quarter a label is there,** and where. A reader places all labels
   from the records, with no rule of its own.
9. **Names go on for 4 zooms past the last tiles,** where the room grows and no new disc comes.
10. **The colour is one of the file.** Two regions of the top level touch when less than the radius
    of the smaller one is between them, and the builder keeps their hues apart. That nine hues are
    enough at this distance is measured, not proved: no two that touch share one on five real maps
    and on 60 random packings. Where nine were not enough, as few pairs as it can would. The
    builder chooses from the discs, in whole numbers, so every machine writes the same hues and a
    checker can compute them again. All in a region has its hue. What an aggregate or the nodes
    without a group hold is grey at any depth, and so are the regions of the top level after the
    256 largest. A tile says the colour of each thing, because a deep one has only the deepest
    region that covers it.

## Why

- **One name, not three.** Three names inside a circle covered what a person wanted to see, and
  said the same thing three times: which group it is. The part of the drawn regions that show a
  name is in no view lower than with three (all figures: the count of the regions that show a
  name, their own or that of their main node, of those that have an outline at the zoom):

  | Map | First view | Zoom 8 | Zoom 9 | Zoom 10 |
  |---|---|---|---|---|
  | com-livejournal, three | 35 of 1,796 | 2,905 of 82,464 | 521 of 9,303 | 500 of 1,531 |
  | com-livejournal, one | 35 | 2,934 | 522 | 500 |
  | com-orkut, three | 34 of 1,288 | 2,997 of 58,867 | 14 of 6,874 | 1 of 511 |
  | com-orkut, one | 36 | 3,059 | 14 | 1 |
  | com-youtube, three | 19 of 356 | 2,400 of 20,834 | 3,647 of 5,523 | 3,627 of 5,178 |
  | com-youtube, one | 19 | 2,426 | 3,648 | 3,627 |
  | web-google, three | 46 of 299 | 1,122 of 6,631 | 1,117 of 4,512 | 1,099 of 3,185 |
  | web-google, one | 46 | 1,130 | 1,117 | 1,099 |
  | roadNet-CA, three | 0 of 459 | 15 of 25,144 | 148 of 3,217 | 159 of 3,095 |
  | roadNet-CA, one | 0 | 16 | 148 | 159 |

  The price is on the regions without a name. `6 nodes` is wider than the key `#7` was, so fewer of
  them say anything. A name or a count show, on roadNet-CA, 54 regions at the first view in place
  of 64, 660 in place of 1,088 at zoom 8, 326 in place of 1,256 at zoom 9, and the same 2,632 at
  zoom 10. A key named nothing that a person could look for.
- **Names, not points.** Points at the important nodes looked like the
  ends of bands, took the room of the names, and repeated them: 28 of 42 in the middle view of
  the Wikipedia clicks.
- **The test of chance says one thing:** a graph without hubs has no names. On the road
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

Tried, and not taken: a short form `48,391` for a region without a name (it reads as the name of a
node); that number only from a radius on (one more rule for few labels); a least size of 3 pixels
for a node (three times as many tiles on two graphs); labels at whole zooms (each new one is half
there in a view between two); a main name always on its box (it hides the disc that it names).

All figures are exploratory.

## Consequences

- The file has an array of the main members of each region, so that a click on a name goes to
  the node. A summary map leaves it out (#196).
- The place of a main member inside a closed region does not show.
- A name can be weak when the graph has nodes that say nothing ("List of…"). A map
  whose regions have the names of a column (`docs/spec/egmap.md` § 5.3) has not that defect.

## What would change it

- A tile of a real graph weighs more than a first view should.
- Sessions on built maps show that people read the names as the whole content of a region.
- The rule of 9/10 hides a region that is not almost all of its parent, or that has other main
  members.
