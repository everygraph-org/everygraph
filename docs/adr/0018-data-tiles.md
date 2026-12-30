# ADR 0018: a map is one file of data tiles, with every link beside them

- **Status:** accepted
- **Open:** #722, the command that builds a map
- **Open:** #1034, the map of a 1.8-billion-edge graph under a budget, and what the scratch
  costs
- **Open:** #77, the viewer on integrated graphics and on other browsers
- **Open:** #74, a map with a live engine behind it

## Context

A map must open from a static address, show exact numbers at every level, and send few bytes.
Pixels drawn in advance fix the style and lose the numbers. The whole graph does not fit a
network.

## Decision

- **A map is one PMTiles v3 file.** It holds a pyramid of data tiles (places, sizes, names) and
  arrays that a reader takes a chunk at a time. A viewer with no dependency draws them with
  WebGL 2. The bytes are `docs/spec/egmap.md`; [ADR 0037](0037-what-a-map-says-of-its-data.md)
  decides what the file says of its data, [ADR 0043](0043-what-a-tile-shows.md) what a tile
  shows.
- **The tiles hold no link. The file holds all of them, always,** in arrays by position on the
  map, with the amounts between siblings and from each region to the siblings of each region
  around it. [ADR 0040](0040-every-link-has-one-mark.md) decides what is drawn from them.
- **A tile that shows nothing new is not in the file.** A tile is there when an entity or a line
  of a label begins in it, and tile 0 always. A reader that finds none draws the nearest tile
  above that is there.
- **The builder is a pipeline of stages:** the names, the order of the map, the layers, the
  links, the measures, the labels, the tiles, the metadata. Each is a function of what the stages
  before it made. Its plan says, before the start, the least budget, the ranges, the scratch space
  and the passes.
- **A node is found by its identifier in the file itself.** The names of all nodes are a sorted
  table in pages, with levels of pages above it, so that a look-up is one request a level on any
  static host. A caller can leave it out, and the plan says how many bytes it has.
- **Links larger than the memory are cut into ranges of map positions.** One pass over the graph
  writes each link to the run of its range in the scratch space; then each run is read once,
  sorted and written. With one range there is no scratch. The bytes of the map are the same for
  every number of ranges and threads.
- **The builder writes to a sink that its caller gives.** The head of the file comes last, so a
  build that stops leaves no map (`docs/ux-contract.md` § 5.1).
- **The format has one number,** the same in the tiles, the table and the metadata. Its major
  part is 0 until the formats freeze (#273). A reader opens its own number and refuses every
  other as a map of another version, never as a damaged one.
- **Damage to any byte is found when a reader reads it:** a gzip member ends with its checksum,
  and the section table has one of the header, the root directory and itself. A chunk index has
  none: it gives the bounds of such members, which do not fit them when it is damaged.

## Why

- **A map is small to open.** The map of com-friendster (1.8 billion edges) made by a prototype
  opened with 163 kB in 18 requests, and its median tile was 6.8 kB. The first view does not
  grow with the graph.
- **Links by map position, not by node id.** The nodes of a region are one interval, so its
  links are one run of bytes. By node id the deepest view took up to 233 requests, by position 1
  or 2.
- **The amounts from a region to those around it are stored** because a viewer cannot add up the
  links of a region of a million nodes, and the siblings alone give 5 % to 33 % of them below
  the first levels of a social graph. They also prove the file: the amounts of a region add up
  to all that crosses its edge.
- **Tiles that show nothing new are 64 % to 86 % of the tiles of five graphs,** and 28 % to 62 %
  of their bytes. The record of an entity is the same at every zoom, so the tile above has all
  that the missing one would hold. This also bounds the number of tiles whatever the depth: an
  entity begins in at most 4 tiles. tippecanoe leaves out such tiles in the same way.
- **One pass and scratch, not a pass for each range:** com-friendster has 3.6 billion entries,
  29 GB of scratch by arithmetic, or 8 passes that would decode them all each time.

Tried or weighed, and not taken:

- links inside the tiles: 47 % of the edge weight of com-livejournal, and 90 % of com-orkut,
  stayed undrawn at the deepest zoom;
- optional links: a viewer could not tell a map without them from a graph without them;
- an array of links for every measure: it is the largest part of a file, for amounts that a
  viewer shows of one measure at a time;
- one external sort of the entities at the deepest zoom: it suits a map in which every tile is
  written, and here the discs fit in memory.

Source: `3ee50142d:docs/adr/0040-every-link-has-one-mark.md`.

## Consequences

- The builder is `everygraph_map::builder`, and its plan counts every holder of memory.
- One figure of the plan is a loose bound: the entries of the amounts to the regions around. On
  com-livejournal it says 30.2 million and 7.3 million are there. So a build near its least
  budget can take scratch space that it did not need.
- A view can need tiles of more than one zoom, and a reader draws once an entity that it finds
  in two of them.
- The code of the format has no rule of the builder.

## What would change it

- Integrated graphics cannot hold 30 frames a second with data tiles under any limit for one
  frame: then the overview needs pixels drawn in advance.
- The first view of the com-friendster map costs more bytes and requests than a viewer of ready
  pixels, compared on the same map.
- The scratch of the links costs more than all other stages together, or a pass for each range
  costs less than writing and reading the runs: the passes then replace the scratch.
