# ADR 0018 — Data tiles in PMTiles v3 and a dependency-free WebGL2 viewer

- **Status:** accepted, partly validated
- **Decision:** D18 in [DESIGN.md](../DESIGN.md#4-decisions)
- **Date:** 2026-11-25
- **Amended:** 2026-12-25 by [ADR 0037](0037-what-a-map-says-of-its-data.md); 2026-12-26 by
  [ADR 0040](0040-every-link-has-one-mark.md); 2026-12-27, with the arrays of the edges, the
  builder's stages and their memory, the number of the format, and the tiles that are not in
  the file (#69)

## Context

The map must open from a static URL, show exact numbers at every level, and stay small
over the network. Pre-rendered pixels fix the style and lose the numbers; shipping the
whole graph does not scale.

## Decision

The map is a pyramid of data tiles (positions, sizes, aggregates), not pixels, stored in
one PMTiles v3 file and drawn by a dependency-free WebGL2 viewer, in a static mode (file
only) and a live mode (engine behind it).

The file also says what its numbers count, where its regions and layers come from, how it
was laid out and which part of the graph it shows, so that one format serves any graph and
any grouping ([ADR 0037](0037-what-a-map-says-of-its-data.md)).

The tiles hold no edge. The file always holds all of them beside the tiles, in arrays that a
viewer reads a chunk at a time, for a graph of any size (the amendment of 2026-12-27).

## Evidence

From the map experiment (FINDINGS § E and R5; shared machine; sizes are unaffected by
load; `9f0476a5d069:lab/e-map/results/tiles_lj_t32.json`, `9f0476a5d069:lab/e-map/results/tiles_orkut_t32.json`,
`9f0476a5d069:lab/e-map/results/viewer_lj.json`, `9f0476a5d069:lab/e-map/results/viewer_orkut.json`,
`9f0476a5d069:lab/e-map/results/viewer_lj_software.json`):
- **Format**: a PMTiles v3 file with a custom payload opened in the official Python
  reader.
- **Network** (lj / orkut): first view 152 / 143 KB in 18 requests; tile gzip median
  4.2 / 5.9 KB, maximum 20.5 / 21.6 KB; cold search 2 requests (47 / 44 KiB); a
  zoom-to-node session 5.0 / 3.9 MB in 546 / 454 requests.
- **Build**: 8.5 / 15.0 s at 32 threads; 851 / 460 MB in one file.
- **Exactness**: 1,403,208 lj community aggregates matched the community experiment with 0
  mismatches.
- **Drawing**: 16.67 ms frames on the RTX 4090 (vsync-capped); with software rendering
  (SwiftShader) 29–136 ms mean and 567 ms worst — not interactive without a GPU.
- **What the lab's edges in tiles gave**: fog inside giant communities; 47% of edge weight
  undrawn at the deepest zoom on lj, 90% on orkut (DESIGN § 5, item 4). ADR 0040 replaces
  them.
- **Not measured**: live mode; Firefox and Safari; integrated GPUs; any graph above
  117 M edges. At 10^9 edges, 9–13 GB of tiles is an extrapolation (FINDINGS § E).
- **Friendster, measured 2026-11-25** (#15, FINDINGS § M1-01; idle; 1.8 B edges, 32
  threads, capped Louvain hierarchy;
  `bench/results/tracer/20261125T122609Z-3e764d115d86.jsonl`), replacing that extrapolation: 847,925 tiles,
  zmax 11, a 6.84 GB file (5.79 GB of gzip tiles, 1.05 GB search index), tile median
  6.8 KB and maximum 32.8 KB gzip, built in 244.5 s with 29.1 GiB anonymous under 56 GiB
  (row 29). Under 16 GiB the builder, which keeps every tile and each zoom level's
  working state in RAM (13.9 GiB anonymous), was cut by the 60-minute timeout before the
  last zoom level (row 27; #69). Viewer on the RTX 4090
  (row 31): first view 163,184 B in 18 requests, a zoom-to-node session 5,624,158 B in 577
  requests, cold search 289,056 B in 2 requests; frames vsync-capped at 16.67 ms. 7.4% of
  edge weight is drawn at the deepest zoom.

## Consequences

- The tile format is `docs/spec/egmap.md` (#68); #69 builds tiles, #71 the viewer, #74
  live mode.
- Which line is drawn is ADR 0040's; what the file holds for it is below.
- The first view of a 1 B-edge graph is measured on the Friendster map and compared
  with the best known map viewers, not assumed from lj. The tracer (#15) measured
  163,184 B in 18 requests.

## What would change our mind

- #77 shows integrated GPUs cannot hold 30 fps with data tiles under any per-frame cap
  (#26 set the software-renderer caps, `design/DECISIONS.md`),
  so an overview of pre-rendered pixels becomes necessary.
- The first view of the Friendster map costs more bytes and requests than a viewer of
  pre-rendered pixels for the same map, in a like-for-like comparison.
- Putting the lists in map order through scratch costs more than the other stages together
  (#69, #1034), or a pass over the graph for each range of positions costs less than writing
  and reading the runs: the passes then replace the scratch.

## Amendment (2026-12-27, #69): the edges in the file, and the builder

**1. What the file holds of the edges** (`docs/spec/egmap.md` § 5.3, § 5.5), in every full map
of a graph with nodes, and never left out:

| Arrays | What they say |
|---|---|
| `positions`, `adjacency.offsets`, `adjacency.targets`, `adjacency.dir`, `adjacency.loops` | the place and the neighbours of every node in map order, a neighbour by its map position as a plain u32, with its direction |
| `measures.<name>.links` | the amount of each link, for the main measure when it is not `pairs` |
| `matrix.*` | the amount between each two siblings |
| `outer.*` | the amount from each region to each sibling of each region around it |
| `regions.disc` | the disc of each region |
| the least and the largest amount of each measure, in the metadata | one scale of widths |

- **By map position, not by node id.** The nodes of a region are one interval, so its lists
  are one run of bytes, and the region of a neighbour is found with no read. By node id the
  deepest view took up to 233 requests, by position 1 or 2 (ADR 0040, "Evidence").
- **The outer rows follow from the lists, and are stored** because a viewer cannot add up
  the lists of a region of a million nodes. The matrix alone names 5 to 33 % of the links of a
  region below the first levels of the social graphs (#69).
- **What the check proves.** Of an exact measure, the matrix and the outer row of a region add
  up to all that crosses its edge, and the outer rows of a region's children add up to its
  own. So a wrong amount, or an amount given to the wrong region, does not pass, where the
  children of the regions hold all their nodes. The links are not added up to the regions by
  the check: the builder's tests do that against the graph.
- *Not taken:* the outer rows as ranks, as in the matrix (an entry would need its parent, and
  a column of a million values gives a parent more children than 16 bits number); arrays of
  links for every measure (the largest part of a file with a `float64` weight, for amounts
  that a viewer shows of one measure at a time); optional arrays (a viewer that finds no
  links cannot tell a map without them from a graph without them).

**2. The builder is a pipeline.** Each stage is a function from one artifact to the next, with
a test of its own, and the module of the format has no rule of the builder:

| Stage | Reads | Gives | Passes over the graph's lists |
|---|---|---|---|
| Frame and map order | the map tree, the layout | the region table, `regions.disc`, `order.*`, `regions.first`, `positions` | 0 |
| Regions | the measures of the tree | the region arrays and the matrix of every measure | 0 |
| Main members | `order.map`, the degrees that the graph file holds | `regions.main` | 0 |
| Links | the graph's lists and the weight column, `order.inverse` | `adjacency.*`, `links`, the outer rows, the least and the largest amounts | 1 |
| Entity records | the region table, the places, the names, the degrees | one record a region and a node | 0 |
| Content of the tiles | the records | which entity is in which tile, by the rules of the specification's § 3 | 0 |
| Labels | the content | the labels of each zoom | 0 |
| Order of the tiles | content and labels | the tiles in the order of the file | 0 |
| Writer | tiles, then arrays | the file | 0 |

- **One sort orders every zoom:** the id of a tile within its zoom is a Hilbert index, and
  that of the tile above it is the same shifted right by two bits. So the entities are
  sorted once, at the deepest zoom, and each zoom is a stream over them; the zooms follow
  one another in the file.
- **What a tile shows** is ADR 0043, and its rules are the specification's § 3. Each of the
  three stages of the tiles is a function of the records before it and holds no tile.
- **The main members** come from one walk over the map positions, on which only the regions
  that are open hold a sum of degrees and three nodes; a region that closes gives them to
  its parent.
- **The writer** compresses tiles and chunks in parallel and writes them in order, with the
  bytes of one thread. The file is `NAME.egmap.partial` until it is complete and durable, then
  it is renamed; a stop or a failed write removes it (`docs/ux-contract.md` § 5.1).

**3. Lists larger than the memory: a distribution by ranges of map positions,** as the ingest
makes the in-lists. A record is an entry of the lists seen from one of its ends: two map
positions, 4 bytes each, with the direction and the amounts of the main measure. The lists of
an undirected graph have each pair from both its ends; a pair of a directed graph gives two
records, so its in-lists need not be in the graph file.

- The plan knows the length of every row before the pass, from the degrees. It cuts the map
  positions into ranges, whole rows each, whose records fit the memory that the fixed arrays
  leave. A row longer than that is the least budget.
- **One range:** the pass over the graph's lists puts each record in its place. No scratch.
- **More than one:** the same single pass appends each record to the run of its range,
  through one buffer a run. Then each run is read back once, sorted by row and by neighbour,
  and written to the map, in the order of the ranges. So the arrays are written forwards,
  the graph is read once, and each record is written once and read once.
- **The outer rows** are counted while the rows of a range are written: positions are in the
  depth-first order of the tree, so at most one region of each level is open, and a region
  that closes gives its amounts to its parent. They come out by position and the file has
  them by region id: the same distribution, by ranges of region ids, puts them in order.
- **The bytes do not depend on the ranges:** a row is sorted by its neighbours, which are
  different, and an amount is an exact sum, or that of one pair.
- **The plan declares** the ranges, the bytes of scratch and the passes, before anything is
  held, and is refused with the least budget that it runs in, as the layout's is (ADR 0017).
  By arithmetic, com-friendster has 3.6 G entries: 29 GB of scratch at 8 bytes, in 8 ranges
  when 4 GB are left for one. **None of this is measured**: the prototype of ADR 0040 held
  every list in memory.
- *Not taken:* a pass over the graph for each range, as the layout reads its leaves (ADR
  0017). It needs no scratch. The leaves of the layout hold a sixteenth of their pairs at
  the least budget and one pass is the rule, but here the records are all of the graph: on
  com-friendster the 8 ranges would decode 29 G entries. #1034 measures what the scratch
  costs.

**4. Who holds memory.** Every holder is counted in the plan and taken from its ledger:

| Holder | Bytes |
|---|---|
| `order.inverse` and the node's region, in the stage of the links | 8 a node |
| `order.map` and the degrees, in the stages of the main members and of the records | 8 a node |
| the region table and the discs | 40 a region |
| the amounts of a region, in the stage of the regions | one array at a time, in chunks |
| one range of records | what is left, at least the longest row |
| the buffers of the runs | one a range |
| the open regions of the outer rows | a row for each level of the tree |
| the runs of the sort of the tiles | a share of the budget; less of it means more runs |
| what waits between the compressing threads and the writer | bounded by the threads |

**5. The format has one number** (`docs/spec/egmap.md` § 8; `design/DECISIONS.md`,
2026-12-26). The major version is 0 until the freeze and the minor version is the number,
the same in the tiles, the section table and the metadata. A reader opens its own number and
refuses every other as a map of another version, never as a damaged one. A test holds the
digest of a few maps beside the number.

**6. A tile that shows nothing new is not in the file** (`docs/spec/egmap.md` § 3.5). A tile is
there when an entity or a line of a label begins in it, and tile 0 always. A reader that finds
none draws the nearest tile above that is there.

- *Why:* an outline is in every tile that it crosses, at every deeper zoom, and most deep tiles
  hold nothing else. On five graphs, with every tile written (exploratory, the real builder):

  | | web-google | roadNet-CA | com-youtube | com-livejournal | com-orkut |
  |---|---|---|---|---|---|
  | Tiles | 412,777 | 310,791 | 1,274,329 | 1,319,585 | 2,912,699 |
  | That show nothing new | 75 % | 80 % | 86 % | 64 % | 86 % |
  | Their part of the bytes of the tiles | 40 % | 46 % | 62 % | 28 % | 54 % |

- *Why it is exact:* the record of an entity is the same at every zoom, so the tile above has all
  that the missing one would hold; the specification has the proof. A label that ends or goes to
  the top needs no tile, since the record of its region says both.
- *The number of tiles has a bound,* whatever the depth of the map: an entity begins in at most 4
  tiles, and a line in at most 21. So the builder's plan has the bytes of the directory. With
  every tile written nothing bounded them but the 4^16 tiles of a zoom.
- *It replaces a rule:* a tile inside one region was left out already, with a rule of its own for
  the reader. The region that covers a missing tile is found in the tile above, from the discs.
- *It is the practice of the makers of map tiles.* tippecanoe's `--generate-variable-depth-tile-pyramid`
  leaves out the "child tiles for any tile that should be sufficient to be overzoomed to any
  higher zoom level", for servers "that will find the appropriate tile to overzoom from"
  ([its manual](https://github.com/felt/tippecanoe/blob/main/README.md), read 2026-12-27). The
  style specification of MapLibre has it for the reader: with `sparse`, a tile that is not found
  "is drawn from the nearest ancestor tile that exists"
  ([sources](https://maplibre.org/maplibre-style-spec/sources/), read 2026-12-27, experimental).
  There a whole branch ends where its tile has all the detail; here a tile in the middle of a
  branch can be missing too, since the directory says at once which tiles there are.
- *What it costs:* a view can need tiles of more than one zoom, and a reader must draw an entity
  once that it finds in two of them.

**What is built:** the format, its two readers and the fixtures. The builder comes next (#69).

## Closed by

#77 (the viewer on an integrated GPU and Firefox; WebGL 2 is the minimum, `design/DECISIONS.md`),
#69 (the builder), #1034 (the tile pyramid of a 1.8 B-edge graph under a budget, its lists in
map order through scratch), #726 (WebKit and Safari, after 0.1).
