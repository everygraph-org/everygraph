# The `.egmap` map file: version 1.0

Status: specification, not frozen: no release freezes it, and only the owner's word does
(#273). Until then the code reads and writes the last state alone, and the version number
becomes 0.N with the tile builder (#69). Written by #68 (tile format). Implemented by
`crates/everygraph-map/src/egmap/`. An independent reader written from this text alone
is `tools/egmap.py`; `tools/check_egmap_readers.py` compares it with the Rust reader and
opens the file with the official PMTiles readers for Python and JavaScript. The
decisions it implements are DESIGN D18 with ADR 0018 (data tiles in PMTiles v3), ADR
0037 (what a map says of its data), ADR 0017 (nested discs), ADR 0016 with the map tree
of #63 (its region kinds), and the rows of `design/DECISIONS.md` on the viewer, the
super level, the connections panel (#20) and WebGL 2 (#26).

The decisions on the format of the review of 2026-12
(`docs/research/review-2026-12/r4-maps/synthesis.md` § 2, items F1–F14) are written into
this text: element codes and skipping (§ 5.1), second-level tables (§ 5.4), map order (§
5.5), source and levels in the metadata (§ 2.2), layers and time (§ 5.6), reserved
adjacency arrays (§ 5.3), u32 ids (§ 1), two levels of leaves (§ 2.3), radius as
geometry (§ 3.3), an optional layer block (§ 4.2), the validator's memory (§ 9) and the
writer's parallelism (§ 10). So are the five decisions of ADR 0037: measures (§ 5.3),
regions from any grouping (§ 3.2), the layout's kind (§ 3.5), the view (§ 2.2) and data
from outside the graph file (§ 2.2, § 5.6). The code implements this text. What is
still open: § 11.

A map file is a **PMTiles v3 archive** of data tiles. A tile holds what is drawn at its
zoom: regions and nodes as discs, and the labels chosen for it at build time. Besides the
tiles, the file holds **arrays**: the region tree with its measures, node positions,
per-node adjacency and the sibling matrices of the connections panel. A **section
table** that standard PMTiles readers do not see lists the arrays. A viewer opens the
file with one request for its first 16 KiB and one for its metadata, then fetches one
tile, or one chunk of an array, per request.

Contents: 1 Conventions · 2 The container · 3 What the map holds · 4 The tile payload ·
5 Arrays · 6 Zoom consistency · 7 Summary maps · 8 Versions · 9 Hostile input ·
10 Decided here · 11 Still open.

```
offset 0       PMTiles v3 header          127 bytes
       127     root directory             gzip
               section table              48 + 64 × n bytes; ends at or before 16384
               unused bytes up to 16384 (zeros)
       16384   tile data                  each tile once, in tile-id order, gzip
               arrays                     chunks (gzip), then a chunk index
               leaf directories           gzip
               metadata                   JSON, gzip
```

The order after byte 16384 is the writer's; a reader goes by the offsets.

---

## 1. Conventions

- Integers are little-endian. Offsets and lengths are `u64` bytes.
- Floating-point values are IEEE 754 binary32, or binary64 in an `f64` array,
  little-endian, finite, and never −0.0 (written as +0.0). The same content is then the
  same bytes on every platform.
- **Decimals** are integers in two's complement, little-endian, of 16 bytes (`i128`) or
  32 (`i256`), with a scale `s` in the metadata: the amount is the integer times 10^−s.
  The integer has at most 38 digits in 16 bytes and 76 in 32; readers refuse one with
  more.
- **Coordinates** are in units of the map's width: the map is the square `[0, 1]²`, `x`
  to the right, `y` down, as PMTiles tiles are numbered. Tile `(z, x, y)` is the closed
  square `[x / 2^z, (x + 1) / 2^z] × [y / 2^z, (y + 1) / 2^z]`. A tile is 256 pixels
  wide, so at zoom `z` a length `d` is `d · 256 · 2^z` pixels.
- **Precision.** The deepest zoom is 16. Between 0.5 and 1 two neighbouring binary32
  values differ by 2^-24 of the map's width, which is one pixel at zoom 16; below 0.5
  they are closer. So at every zoom of a file two positions that differ by one pixel
  have different stored values, and a WebGL 2 shader, also binary32, draws them apart.
- **Gzip** is RFC 1952: one member, nothing after it. It is the only compression in the
  file.
- **The cap** is 1 MiB (1,048,576 bytes): no tile payload, directory, metadata or chunk
  decodes to more. A reader stops inflating at the cap and refuses the item.
- `pad8(n)` is `n` rounded up to a multiple of 8. Padding and reserved bytes are zero;
  readers check that they are.
- "Refuse" means the reader returns an error for the item and does not use any of it.
- **Arithmetic** on offsets, lengths and counts read from a file is checked: a sum or
  product that does not fit in 64 bits is a refusal, never a wrap.
- **Ids are u32** in every 1.x file: node ids, region ids, map positions. A graph with
  2^32 nodes or more, or a map tree with 2^32 regions or more, needs `.egmap` 2.0. A 1.x
  writer refuses such an input with that reason, before it writes anything, and a reader
  refuses a section table that counts so many.

## 2. The container

### 2.1 Header

The first 127 bytes are a PMTiles v3 header (PMTiles specification, version 3). A map
file sets these fields as follows; a reader refuses a file where one differs, except
where the table says "any".

| Field | Value |
|---|---|
| magic, version | `PMTiles`, 3 |
| root directory offset | 127 |
| root directory length | ≥ 1; the root ends at or before byte 16384 |
| metadata offset, length | any, length ≥ 1 |
| leaf directories offset, length | any (length 0 when there are no leaves) |
| tile data offset, length | any |
| addressed tiles, tile entries, tile contents | the same number: the number of tiles |
| clustered | 1 |
| internal compression, tile compression | 2 (gzip) |
| tile type | 0 (other) |
| min zoom, max zoom | the shallowest and the deepest zoom of a tile (both 0 when there is none); max zoom ≤ 16 |
| bounds, center | any; writers put the whole Web Mercator square, center zoom 0 |

Every region the header names lies inside the file. The header, the root directory and
the section table (from byte 0 to the end of the table), the metadata, the leaf
directories, the tile data and every array do not overlap. Bytes outside all of them
are not read; writers write zeros there.

### 2.2 Metadata

The PMTiles metadata is a JSON object, gzip, at most the cap decoded. Its keys:

| Key | Value |
|---|---|
| `format` | `"everygraph-egmap"` |
| `version` | `"1.0"`: the version of this specification the writer followed; a reader accepts `"1.<n>"` |
| `name` | the graph's name, a string |
| `description` | one line on what the map shows, a string |
| `attribution` | where the graph comes from, a string; in a summary map, a label only (§ 7) |
| `zoom` | an object with four finite numbers, the thresholds of § 3.1: `region_px`, `open_px`, `node_px`, `label_off_px` |
| `source` | an object: what the map was made from (below) |
| `measures` | an array of objects: what the map counts, the main measure first (§ 5.3) |
| `levels` | an array with one object per level of the map tree from the top: `modularity` (of the level's partition, a number, or `null` when not computed), `baseline` (the same measure on a shuffled graph, a number or `null` when not computed), `weak` (`true` when the level's partition is weak, ADR 0016) |

All nine keys are required. `layers` and `time` (§ 5.6), each an object, are there when
the map has such arrays. Other keys are allowed, in every object of the metadata but a
step of a view: a reader ignores them, so nothing that changes what the map claims goes
there. `source` has these keys, all required:

| Key | Value |
|---|---|
| `graph` | the graph identity of `eg-container.md` § 6, 64 hexadecimal digits: a digest of the logical graph, which a re-encoding of the graph keeps |
| `nodes`, `edges` | the counts of that graph: its nodes, and its stored edges (`num_edges`, `graph-semantics.md` § 1) |
| `directed` | `true` or `false`: whether that graph is directed |
| `view` | `null` when the map shows the whole graph; else an array, the steps that chose the part it shows |
| `hierarchy` | the origin of the grouping that its regions come from (§ 3.2) |
| `layout` | an object: `kind`, a string (§ 3.5) |
| `engine` | the engine's version string |
| `seed` | the map's seed, a decimal string |

**The view.** A map of one month must not look like a map of everything, so `view` is
never left out. When it is not `null`, it holds one or more steps in order. Each takes the
result of the step before, the first one the whole graph, and is an object with one key:

| Step | Value | Keeps |
|---|---|---|
| `window` | an object: `column`, the time column's name; `unit`, `"s"`, `"ms"`, `"us"` or `"ns"` since 1970-01-01T00:00:00 UTC, or `null` when the column holds integers of its own, such as block numbers; `from` and `to`, each a decimal string in that unit, or `null` for an open end | the edges whose time is from `from` to `to`, both included, and the nodes that still have an edge |
| `edges` | a string: a filter expression (`docs/api-sketch.md` § 3.3) | the edges for which it is true, and the nodes that still have an edge |
| `nodes` | a string: a filter expression; a degree in it is that of the step before | the nodes for which it is true, and the edges with both ends among them |
| `node_set` | an object: `nodes`, how many were chosen; `digest`, BLAKE3 of their ids in `source.graph`, increasing, each a u32, little-endian | the chosen nodes, and the edges with both ends among them |

A window has an end that is not `null`, and `from` is not above `to`. The `nodes` of a
`node_set` are at least the map's and at most `source.nodes`: the steps after it only take
nodes away. A writer refuses to map a view that no such chain of steps states.
`source.graph`, `nodes`, `edges` and `directed` describe the graph the view was taken
from. Everything else in the file is of the view alone: the counts of the section table,
the arrays, the measures and the tiles.

**Origins.** The grouping and the layers (§ 5.6) each name the data they show by an
**origin**, an object:

| `from` | Other keys | The data are |
|---|---|---|
| `"result"` | `operation`; `column`, when they are one column of the result; `key` (32 digits), when the result is stored in the graph file (`eg-container.md` § 6, "Results") | computed by the engine on what the map shows, never on another view (a writer refuses that); the map tree of the communities is operation `map` |
| `"column"` | `name`, `digest` | a node column of the graph; `digest` is its column digest (`eg-container.md` § 6, "Column digests") |
| `"outside"` | `name`, `type`, `digest` | one value per node that the user gave and the graph does not hold; `name` is a label the user gives, never a path |

All are required but the two that say when. A result of a view, or of a graph in memory,
is not stored, so it has no `key`. No result has a digest: what the map shows of it is in
the file.

The `digest` of data from outside is the column digest, by the same rule, of the values as
a column of `type`, a type of `eg-columns.md` § 2 written as there (`int32`,
`decimal128(20, 2)`; `dictionary` for text), with one row per node of `source.graph` in
node id order, null where no value was given. Someone who holds the values in another file
or another type converts them to `type` and compares.

**Numbers and digits.** A count or a scale is a JSON integer: digits, with a `-` before a
negative one, and no fraction or exponent; `-0` is none. Any other number of the metadata
is read as a binary64 value. An identity or a `digest` is 64 lowercase hexadecimal digits,
a `key` 32. A decimal string is an integer from −2^63 to 2^64 − 1: an optional `-`, then
digits with no leading zero; zero is `"0"`.

**A summary map** (§ 7) leaves out `source.graph`, and every `key` and `digest` of
`source`, `measures` and `layers`, at any depth, that of a `node_set` included (a layer's
own `<name>` is not such a key): each is a fingerprint
that lets anyone holding a candidate graph confirm the match (r10 § 8.1, P5; the identity
enters the hash that makes a result's key). It keeps the rest.

For example, a map of March 2024 of a directed graph with an amount of 18 decimals on each
row (the digests shortened here):

```json
"source": {
  "graph": "5f0c…", "nodes": 212418907, "edges": 1830397917, "directed": true,
  "view": [{"window": {"column": "at", "unit": "us",
                       "from": "1709251200000000", "to": "1711929599999999"}}],
  "hierarchy": {"from": "result", "operation": "map"},
  "layout": {"kind": "nested-discs"}, "engine": "everygraph 0.1.0", "seed": "0"
},
"measures": [
  {"name": "m1", "kind": "sum", "type": "decimal256", "scale": 18, "column": "value",
   "digest": "08d4…"},
  {"name": "m2", "kind": "pairs", "type": "uint64"},
  {"name": "m3", "kind": "events", "type": "uint64"}
]
```

**The check.** Every reader checks the metadata when it opens a map (§ 2.4), before it
shows anything, and refuses the map when:

- the JSON is not such an object, an object in it has the same key twice, its objects and
  arrays nest more than 64 deep, a number in it is above the largest binary64 value, a
  string in it has half of a surrogate pair, or a key in it starts with `$serde_json::`,
  which is reserved: a JSON library gives such a key a meaning of its own;
- a required key is missing, or a key of this section, § 5.3 or § 5.6 has a value that is
  not of its type or breaks a rule given there;
- `source.nodes` or `source.edges` is below the section table's `nodes` or `edges`, or
  `view` is `null` and the two `nodes` differ;
- a summary map has one of the keys that it leaves out.

**Names that a reader does not know** are not a fault: a later 1.x writer may add a kind
or a type of measure, a type of layer, a step or a unit of a view, a `from` or a `type` of
an origin, a kind of layout, a region kind. The reader opens the map and says what it does
not know. It shows a step, a unit, an origin or a layout by its keys and values, leaves
out a measure (§ 5.3) or a layer (§ 5.6), and draws the map of a layout (§ 3.5) or a
region (§ 3.2) as those sections say. Of a measure or a layer that it does not know it
shows the name, and the `kind` or `type`. The check asks nothing of the other keys of such
an object (a window of an unknown unit included), but the `name`, the `kind` and the
`type` of a measure, and the `type` of a layer, are strings in every object, and a summary
map has none of the keys that it leaves out. In the same way a reader says which measures
and layers have arrays and are not in the metadata: what it does not use, it names. A name
skipped in silence would let the map claim more than it holds.

**What a reader shows.** The view beside the map's name and counts; where the grouping and
each layer come from; and of data from outside, that the graph does not hold them.

No metadata key holds a path or a modification time. The metadata describes; it does not
locate anything: everything a reader needs to find tiles and arrays is in the header and
the section table, and the amounts are in the arrays, not in the JSON.

### 2.3 Directories

Directories are PMTiles v3 directories: a varint count (unsigned LEB128), then the
tile-id deltas (the first one is the first id), the run lengths, the lengths and the
offsets, each as varints. An offset is stored as `offset + 1`, or as 0 for an entry
that starts where the previous one ends; the first entry's is never 0. A varint takes
at most 10 bytes and fits in 64 bits, and the directory ends with its last offset.

The **tile id** of `(z, x, y)` is the number of tiles of zooms `0 … z − 1`,
`(4^z − 1) / 3`, plus the position of `(x, y)` on the Hilbert curve of order `z`
(PMTiles specification, "Tile IDs"). A map file narrows the rules:

- Ids increase strictly within a directory, and each entry has length ≥ 1.
- The root holds tile entries (run length 1) or leaf entries (run length 0). There are at
  most **two levels of leaves**: a leaf of the first level holds tile entries, or leaf
  entries of the second level; a leaf of the second level holds tile entries only. No
  runs of repeated tiles. A 1.0 writer writes one level; readers accept two, so that a
  1.x writer may use them for maps of more than about 10^8 tiles (the official
  JavaScript reader follows up to four).
- A leaf entry's id is the first id of its leaf, and a leaf holds only ids from its own
  id up to, not including, the id of the next entry in the directory that points to it.
- Leaves fill the leaf directories in id order, each byte once: the first starts at
  offset 0 of the leaf directories, each next one where the one before ended, and the
  last ends at their end. With two levels, each first-level leaf is followed by its
  second-level leaves, in id order: they fill the bytes from its own end to the start of
  the next first-level leaf.
- Tiles fill the tile data in the same way, in tile-id order. No two entries share
  bytes.
- A tile's payload names its own `(z, x, y)` (§ 4.1); it must be the tile its id stands
  for.

A writer puts all entries in the root when they fit; otherwise it cuts them into leaves
of 4,096 entries, doubling the leaf size until the root fits, up to 65,536 entries a
leaf (at most 15 bytes an entry, so a leaf decodes within the cap).

### 2.4 Reading

**Open.** Read the first `min(16384, file length)` bytes. Check the header (§ 2.1).
Inflate and parse the root directory (§ 2.3); check that each tile entry lies inside the
tile data, and that the leaf entries lie inside the leaf directories, the first at their
start and none before the end of the one before it. The section table starts
at `127 + root length` (§ 5.1); check it and the types and lengths of its arrays (a
chunk index is read with its chunks, not on open). Check that no two regions overlap (§
2.1). Fetch the metadata and check it (§ 2.2). A second-level table (§ 5.4) is read and
checked in the same way, at the latest before the first of its arrays: its arrays overlap
no other region either.

**A tile.** Find the last root entry whose id is at most the tile's id. A tile entry with
that id is the tile; a leaf entry: fetch, inflate and check the leaf, then search it in
the same way (a leaf of the second level ends the search). Fetch the tile's bytes, inflate
within the cap, decode and check the payload (§ 4), and check that it names the tile asked
for, that its zoom is within the header's zooms, that no label is drawn past `max zoom +
1`, that its region ids, its nodes' region ids and its covering region are below the
table's `regions` and its node ids below `nodes`, that only a summary map has regions of
kind other, and, in a summary map, that it holds no node. A tile the directory does not
have is not there (the lookup finds none); it holds no entity, and its covering region is
that of its nearest ancestor tile the directory has (§ 3.5), or 0.

**The whole file** (`MapReader::verify`, and `tools/egmap.py dump`), after the open: every
tile in tile-id order, checking that tiles and leaves fill their regions
(§ 2.3), that the number of tiles is the header's, and that the shallowest and deepest
zoom of a tile are the header's; every chunk of every array (§ 5.2) and the rules of
§ 5.3 to § 5.6; the rules of § 3 that tie tiles to the arrays and to each other (§ 3.6);
and the census of § 6.

**What the whole-file check does not see.** A map that passes is whole and agrees with
itself in all that these sections say. It need not be true, and these may still be wrong:

- What nothing in the file can confirm: the metadata (identity, digests, counts of the
  source, view, origins, `levels`), the names of the regions, the texts and the order of a
  `legend`, and amounts and values that agree with one another and are not the graph's.
- What only the builder's tests check (§ 3): the values of `zmin` and `z_off`, the choice
  of labels, that every tile a disc meets holds it, and what a tile says that it left out.
- Arrays that nothing ties to another: `positions` and the discs of the tiles; the degree
  of a node and `adjacency.*`; the amounts of links and those of regions; below the first
  level, how its children share what crosses the edge of a region.
- Rounded values: `region.m2`; for a float, `region.sum` below the root; the sums of a
  `float64` measure.
- In a layer, the `min`, the `max`, the `sum` and the bins of a region without children
  against the values of its nodes, but for its count: they are checked against its parent.
- `regions.partner` when the main measure is `float64`, or without `matrix.*`, or in a
  summary map; and in a summary map, a parent's `internal` against its matrix.
- `attributes.*`, `time.*` and `search.*`, beyond the bytes of their chunks.
- A link that a file crafted against the hash of § 5.3 gives from one end only.

## 3. What the map holds

The map draws a hierarchy of groups of the graph's nodes, a tree of regions: its
communities (the **map tree** of #63), or any other grouping (§ 3.2). It draws them as
**nested discs**: each region a disc inside its parent's disc, each node a small disc
inside its region's (ADR 0017); § 3.5 says what holds for another kind of layout. The
**entities** of the map are its regions and its nodes. Facts about a region — its
parent, kind and measures — are in the region table (§ 5.3), once. A tile holds the
entities drawn at its zoom that meet it, with what drawing them needs.

The rules of this section are the builder's (#69). Readers check those that one tile
shows (§ 4.3) and those of § 3.6; the census of § 6 and the builder's tests check the
others (the values of `zmin` and `z_off`, and that every tile a disc meets holds it).

### 3.1 Zoom and `zmin`

Each entity has a **minimum zoom** `zmin`. It is drawn at every zoom from `zmin` to the
map's deepest zoom, and at no zoom before. `zmin` depends on the geometry and the
hierarchy only — never on which tile, which other entities, or which budget — so an
entity drawn at one zoom is drawn at every deeper zoom (Been, Daiches, Yap, TVCG 2006;
Been, Nöllenburg, Poon, Wolff, CGTA 2010; MSAGL.js § 3.1).

With `size(r, p)` the least `z ≥ 0` with `r · 256 · 2^z ≥ p` (exact: each side is a
binary32 value times a power of two, computed in binary64), and the four thresholds of
the metadata (`zoom` in § 2.2):

- a region `R` of radius `r` under the root: `zmin(R) = min(size(r, region_px), zmax)`;
- a region `R` of radius `r` with parent `P` of radius `r_P` other than the root:
  `zmin(R) = min(max(size(r, region_px), zmin(P), size(r_P, open_px)), zmax)` —
  it is large enough, and its parent is drawn and **open**;
- a node of radius `r` in region `R` of radius `r_R`:
  `zmin = min(max(size(r, node_px), zmin(R), size(r_R, open_px)), zmax)`.

`zmax` is the map's deepest zoom: at `zmax` every entity is drawn. The builder chooses
the thresholds; the file records them, and readers do not recompute `zmin`.

### 3.2 Regions

A region is a node of the map tree. Its **kind** is one of:

| Code | Kind | What |
|---|---|---|
| 0 | community | a community of the partition the map draws (#63's `Community`) |
| 1 | subcommunity | a part of a community or of a group, split again for the map, drawn dashed |
| 2 | aggregate | the smaller children of one parent drawn as one region ("+N smaller communities", in a map of communities) |
| 3 | other | in a summary map only: the regions and pairs below its `k` (§ 7) |
| 4 | super | a region of the super level above the partition (`design/DECISIONS.md`, "The map's super level") |
| 5 | root | region 0, all the nodes of the map, never drawn |
| 6 | group | a group of a grouping that is not communities: the nodes with one value of a column, or one part of a partition computed elsewhere |
| 7 | ungrouped | the nodes to which that grouping gives no group (a null or a NaN), as one region |
| 8–255 | — | for later 1.x writers: a reader draws one as it draws a group, and says that it does not know the kind |

`source.hierarchy` (§ 2.2) names where the grouping comes from. A map has communities or
groups, not both, and communities come from a result: the whole-file check refuses a map
with a region of kind community and one of kind group or ungrouped, or with a community
and an origin `column` or `outside`. A reader never calls a group a community. A group's
name is in `regions.name.*` (§ 5.3), which a map with groups must have.

Regions are numbered from 0, breadth first: region 0 is the root; the children of a
parent have consecutive ids, larger regions first (by node count; of two with the same
count, the one the map tree numbers first), and a parent's id is below its children's.
So the parent ids, read in id order, never decrease, and a region's **rank** among its
siblings — the key `#3` of the approved design — is its id minus the first id with the
same parent, plus 1. The tree is at most 255 regions deep below the root. A super
region's parent is the root or a super region.

The **colour** of a region is the index (0–4) of its top region's colour in the
five-colour assignment, computed once at build time: a child of the root has its own,
every other region its parent's.

### 3.3 Nodes

A node record holds its node id (the graph's, never renumbered: § 5.5; in a map of a
view, the place of the node among those of the view: `nodes.graph`, § 5.3), the deepest
region that holds it, its disc, its original identifier as text (`name`), its degree in
the undirected projection with a kept loop counted twice (`degree`,
`graph-semantics.md`), the colour of its region, and its `zmin`. Its tree path is its
region and that region's ancestors, from `regions.parent` (§ 5.3).

A disc's radius `r` is **geometry, not a style**: containment and packing (§ 3.5) depend
on it. A viewer that sizes nodes by a result draws a glyph inside the disc; it never
changes `r`. The thresholds that turn radii into zooms are in the metadata (§ 2.2).

### 3.4 Labels

Labels are chosen at build time, so that what a tile shows does not depend on the
frame, and each label has a **zoom interval** `[z_on, z_off)`: it is drawn at every
zoom from `z_on` up to, not including, `z_off`.

- A label is anchored to its entity: `centre` (the text centred on the disc's centre) or
  `below` (centred under the disc, its top on the disc's lowest point). Its box is the
  text's box in the viewer's font metrics (#121), in pixels.
- The builder visits zooms from 0 to `zmax`. At zoom `z` the candidates are the entities
  drawn at `z` that have a text, in a fixed order: depth (regions before nodes, shallow
  before deep), then node count or degree (larger first), then id. A candidate already
  on stays on. A new candidate is accepted if its box overlaps no box accepted at `z`;
  it then has `z_on = z`.
- Anchors are points of the map that do not move with the zoom, and boxes keep their
  size in pixels, so the distance in pixels between two anchors doubles at each deeper
  zoom: two boxes that do not overlap at `z` do not overlap deeper. A label once on
  therefore never collides again.
- `z_off` is `zmax + 1` for a node, and for a region the first zoom at which its radius
  reaches `label_off_px` pixels (`size(r, label_off_px)`, at most `zmax + 1`): its
  children carry the labels from then on.

A tile at zoom `z` holds a label exactly when its entity is in the tile, or is the
tile's covering region, and `z_on ≤ z < z_off`, with the same text, interval and anchor
in every tile.

### 3.5 Placement and the budget

Let `w = 1 / 2^z`, `x0 = x·w`, `x1 = (x + 1)·w` and `y0`, `y1` the same in `y`, for tile
`(z, x, y)`, and `(cx, cy, r)` a disc. In binary64, from the stored binary32 values, each
operation one IEEE 754 operation rounded to nearest:

- the disc **meets** the tile when `dx·dx + dy·dy ≤ r·r`, with
  `dx = max(x0 − cx, cx − x1, 0)` and `dy` the same in `y`;
- the disc **covers** the tile when `ex·ex + ey·ey ≤ r·r`, with
  `ex = max(cx − x0, x1 − cx)` and `ey` the same in `y`: every corner is inside.

An entity is in tile `(z, x, y)` when `zmin ≤ z`, its disc meets the tile, and its disc
does not cover the tile. A region that covers a tile has no outline in it, and the
approved viewer draws no tint for a region that covers the view; the outline of a region
is in some tile at every zoom from its `zmin`.

**The layout's kind** is `source.layout.kind`:

| Kind | How the discs are placed |
|---|---|
| `nested-discs` | as this section says (ADR 0017); the only kind that 1.0 writes |
| `coordinates` | reserved: each node at coordinates that the user gave (an embedding, a geography) |

Containment and the covering region, below, are rules of `nested-discs`, and so are the
checks of § 3.6 that say so. In a map of another kind, which the reader may know or not,
every tile's covering region is 0 (the whole-file check refuses another), and the other
rules hold. A reader draws such a map, says its kind, and does not tell from a position
which region a node is in: `region` (§ 4.2) says it.

**Containment.** A disc `(cx, cy, r)` is **inside** a disc `(px, py, pr)` when
`r ≤ pr` and `(cx − px)² + (cy − py)² ≤ (pr − r)²`, computed in the same way. The
builder makes each region's disc inside its parent's, and each node's disc inside its
region's, in the stored values; the root has no disc. The discs of two siblings do not
overlap (disc packing, ADR 0017), and neither do those of two nodes of one region.

**The covering region.** Each tile names the deepest region drawn at its zoom
(`zmin ≤ z`) whose disc covers it, or 0 when none does. It is the "where you are" of the
approved viewer (`design/preview/style/viewer.html`) when nothing in the view is drawn,
and the tile's entities lie under it. The builder writes a tile that holds no entity
only where its covering region differs from that of the tile one zoom up (for zoom 0,
from 0), so a viewer that finds no tile takes the covering region of the nearest
ancestor tile it has, and that tile's label of it while the label's interval is on.
While the covering region's label is on (`z_on ≤ z < z_off`), a tile holds that label
too, as the entity after its nodes (§ 4.2), so a region's label reaches every tile of the
view, also where its disc covers them. The covering region is never the root: 0 means
that no region covers the tile.

The builder keeps a **budget** per tile as a guard. When a tile would pass it, the
builder leaves entities out, last in this order first: regions before nodes, then
`zmin` (smaller first), then depth, then node count or degree (larger first), then id.
What it leaves out is counted in the tile's `omitted` figures, never dropped silently:
`regions` and `nodes` left out, and `region_nodes`, the nodes inside the regions left
out, each node once. A budget that leaves an entity out of a tile at `z` and keeps it at
`z − 1` makes it pop (§ 6); if the deepest tiles pass 32 KB under the rule above, the
budget becomes nested: an entity kept in a tile is kept in every tile below it that it
is placed in.

### 3.6 What ties tiles to the arrays

The whole-file check (§ 2.4) refuses a map where:

- a region of a tile has a node count or a kind other than the region table's;
- a region's colour is not its parent's (below the top), or a node's colour is not its
  region's;
- the layout is `nested-discs`, and a region's disc is not inside its parent's, or a
  node's is not inside its region's;
- a region's `zmin` is below its parent's, or a node's below its region's;
- the layout is `nested-discs`, and one of these holds: a tile's covering region does not
  cover the tile or is not drawn at its zoom; an entity of the tile does not lie under it
  (a node lies under its own region); a region on the way up from such an entity to the
  covering region, the two ends left out, covers the tile too;
- the layout is of another kind, and a tile's covering region is not 0;
- the same entity has two different records in two tiles, or the same label two
  different texts, intervals or anchors; the label a tile holds for its covering region
  is that region's label.

Each check needs the discs and records it compares: a region's are known when the
region is in some tile. A summary map and the budget can leave some out, and those are
not checked. "Deepest" is checked only on the ways up from a tile's entities: a deeper
covering region off those ways, or the covering region of a tile without entities, is
not checked. Which tiles without entities the builder writes (§ 3.5) is not checked
either.

### 3.7 Edges

A tile holds no edges, at any zoom. A viewer draws the links between regions and between
nodes from the arrays of § 5.3, by a rule of its own (ADR 0040), and no zoom of a line is
stored. The figures the caption shows are the file's measures (§ 5.3), inside, out of and
between regions, and the links of a selected node are its whole adjacency list.

## 4. The tile payload

A tile is stored gzip. Its payload — what the gzip decodes to — is at most the cap.

### 4.1 Header

```
offset  size  field
0       4     magic                 "EGMT"
4       2     major version         1
6       2     minor version         0
8       1     z                     0 … 16
9       3     reserved
12      4     x                     below 2^z
16      4     y                     below 2^z
20      4     cover                 the covering region (§ 3.5), or 0
24      8     omitted regions
32      8     omitted region nodes
40      8     omitted nodes
48            blocks, to the end of the payload
```

### 4.2 Blocks

A block is a 16-byte header and a body:

```
offset  size  field
0       4     tag      bit 31: required; bits 0–30: the block number, from 1
4       4     rows     ≥ 1
8       8     length   of the body, a multiple of 8
16            body
```

Block numbers start at 1 and increase strictly through the payload; a block number 0 is
refused. Block number 5 without bit 31 (tag `0x00000005`) is reserved for **layer
values**: per-tile values of a layer (§ 5.6), so that colouring by a category needs no
extra request. Readers of 1.0 skip it. A reader that does not know a block's number skips
the block if bit 31 is clear and refuses the tile if it is set. The blocks of this version
carry bit 31; one of their numbers without it is refused. A block of zero rows is not
written; a missing block holds zero rows.

A body is a sequence of **columns**, one value per row each, every column padded with
zero bytes to `pad8` of its length. The length of a known block is exactly the sum of
its padded columns.

| Tag | Block | Columns, in order |
|---|---|---|
| `0x80000001` | regions | `id` u32, `x` f32, `y` f32, `r` f32, `nodes` u64, `kind` u8, `colour` u8, `zmin` u8 |
| `0x80000002` | nodes | `id` u32, `region` u32, `x` f32, `y` f32, `r` f32, `name` u32, `degree` u64, `colour` u8, `zmin` u8 |
| `0x80000003` | labels | `entity` u32, `text` u32, `z_on` u8, `z_off` u8, `anchor` u8 |
| `0x80000004` | strings | `end` u32 (one per string: the end of its bytes), then the UTF-8 bytes of all strings, one after the other |

`name` and `text` are indexes into the strings. A label's `entity` is an index into the
tile's entities: `i` below the number of regions is region `i` of the tile, `regions + j`
is node `j`, and `regions + nodes` is the tile's covering region. `anchor` is 0 for
centre, 1 for below.

Columns are aligned to 8 bytes within the body, and the header and block headers are
multiples of 8, so a JavaScript reader can view each column of the inflated payload as a
typed array without a copy.

### 4.3 Rules

A reader refuses a tile that breaks any of these; a writer refuses to write one.

1. The header: magic, major version 1 (another major version is a later format:
   refused as such), zero reserved bytes, `z ≤ 16`, `x` and `y` below `2^z`; `cover`
   is not the id of a region of the tile.
2. The framing of § 4.2: block numbers from 1 and increasing, known lengths exact,
   padding zero, rows ≥ 1, string ends not decreasing and the last equal to the bytes'
   length, every string UTF-8.
3. Regions: ids increasing strictly and ≥ 1; `kind` is not 5, the
   root's; `colour` ≤ 4; `zmin ≤ z`; `nodes ≥ 1`.
4. Nodes: ids increasing strictly; `region ≥ 1`; `colour` ≤ 4; `zmin ≤ z`; `name` a
   string of the tile.
5. Labels: entities increasing strictly, each an entity of the tile or, when `cover` is
   not 0, its covering region; `text` a string of the tile; `z_on ≤ z < z_off ≤ 17`, and
   `zmin ≤ z_on` for an entity of the tile; `anchor` ≤ 1.
6. Strings: increasing strictly in byte order, so each string once.
7. Geometry: `x` and `y` in `[0, 1]`, `0 < r ≤ 1`, and the disc meets the tile and does
   not cover it (§ 3.5).

The bytes of a tile are a function of its content: the only freedom is the minor
version, and the optional blocks a later writer may add after the known ones.

## 5. Arrays

### 5.1 The section table

The section table starts right after the root directory, at `127 + root length`, and
ends at or before byte 16384, so the first request of a viewer holds it.

```
offset  size  field
0       8     magic            "EGMAPTBL"
8       2     major version    1
10      2     minor version    0
12      4     entries          n
16      8     nodes            of the graph, or of the view the map shows (§ 2.2)
24      8     regions          of the map tree, the root included (≥ 1)
32      8     edges            its pairs, a kept loop once
40      4     summary k        0 for a full map; k ≥ 1 for a summary map (§ 7)
44      4     reserved
48      64·n  entries
```

An entry:

```
offset  size  field
0       32    name            1–32 bytes of a–z, 0–9, ".", "_", "-", then zero bytes
32      1     element         1 u8, 2 u16, 3 u32, 4 u64, 5 f32, 6 i32, 7 i64, 8 f64,
                              9 table (§ 5.4), 10 i128, 11 i256
33      3     reserved
36      4     chunk           values per chunk; chunk × width from 1,024 bytes to the cap
40      8     count           values in all
48      8     offset          of the array in the file
56      8     length          of the array in bytes
```

The last chunk of an array may hold fewer values than `chunk`, and so fewer bytes. The
least size keeps a small file from asking for millions of reads: below 1 KiB, the request
for a chunk costs more than its bytes.

Names increase strictly in byte order. A file whose table has another magic is not a
map; another major version is a later format. A reader ignores arrays whose names it
does not know, **whatever their element code**: an entry gives its offset and length, so
it can be skipped without knowing its type. An element code the reader does not know is
refused only on a name it knows. The four families of § 5.4 are names that every reader
knows. An entry whose name and code the reader does not know
is still checked to lie inside the file and not to overlap another region (§ 2.1).

### 5.2 Chunked arrays

An array of `count` values is cut into `k = ceil(count / chunk)` chunks of `chunk`
values, the last one shorter. The array's bytes are the chunks, each the gzip of its
values' little-endian bytes, then the **chunk index**: `k + 1` u64 offsets, relative to
the start of the array, of the start of each chunk and of the end of the last. So the
index starts at `length − 8 (k + 1)`; its first offset is 0, its offsets increase
strictly, and its last is where the index starts. A chunk decodes to exactly
`(values in it) × width` bytes; f32 and f64 values are finite and not −0.0. The width of
an `i128` value is 16 bytes, of an `i256` 32, of a `table` 64.

To read values `i … j`, fetch index entries `i / chunk` to `j / chunk + 1` (16 bytes
for one chunk), then the chunks between them.

### 5.3 The arrays of version 1.0

**The region table**, required in every map, one value per region by id (`regions`
values each):

| Name | Element | Values |
|---|---|---|
| `regions.parent` | u32 | the parent's id; 0 for the root |
| `regions.kind` | u8 | the kind code of § 3.2 |
| `regions.nodes` | u64 | its nodes, exactly; the root's is `nodes` |
| `regions.merged` | u32 | for an aggregate or other, how many regions were merged into it, those merged into an aggregate inside it counted one by one; 0 otherwise |
| `regions.partner` | u32 | the sibling with the largest amount of the main measure between the two, both directions added exactly, the lowest id of equals (the glyph's tick); 0 when no pair joins it to a sibling |

The rules:

- `parent[0] = 0` and `kind[0]` is root; for every other id, `parent < id`, the parents
  never decrease along the ids, the kind is not root, and a region has at most the node
  count of the sibling before it;
- the tree is at most 255 deep below the root; a super region's parent is the root or a
  super region; kind other only in a summary map; the kinds are those that § 3.2 allows
  together;
- `nodes ≥ 1` below the root, `merged ≥ 1` exactly for aggregate and other, and
  `partner` 0 or a sibling (another region with the same parent); the root's `partner`
  is 0;
- the children's `nodes` add up to at most their parent's.

**Region names**, optional, the two together, required when a region is a group:

| Name | Element | Count | Values |
|---|---|---|---|
| `regions.name.offsets` | u64 | `regions + 1` | where each region's name starts in `regions.name.bytes`; from 0, not decreasing, by at most 1,024 at a time, ending at its count |
| `regions.name.bytes` | u8 | any | the names, UTF-8 each, one after the other. The empty name of a group is its value, the empty text; the empty name of a region of another kind says that it has none |

A name has at most 1,024 bytes. A writer cuts a longer one after its last whole character
within 1,021 bytes and adds `…`; a reader checks the offsets before it reads the bytes. A
group's name is its value as text: text as it is; an integer in decimal; a decimal with
exactly its scale's digits after the point (none for a scale of 0 or less); a float as the
shortest decimal that reads back to the same bits, in the notation of ECMAScript's
`Number::toString` (`1e+300`); `true` or `false`; an instant as `YYYY-MM-DDThh:mm:ss`, a
point and the 3, 6 or 9 digits of its unit if it has any, and `Z`; bytes in lowercase
hexadecimal. A label (§ 3.4) may be shorter than the name.

**Measures** are what the map counts. A measure gives each pair of the graph
(`graph-semantics.md` § 1; an ordered pair on a directed graph) one amount, and a region,
or two regions, the sum of the amounts of their pairs. The metadata key `measures` has one
object for each, the **main measure** first: the one that a reader shows unless it is
asked for another.

| Key | Value |
|---|---|
| `name` | the `<name>` of its arrays: 1 to 12 characters of a–z, 0–9, `_` and `-`, once in the list; a writer uses `m1`, `m2`, … in the order of the list |
| `kind` | `"pairs"`: each pair counts 1. `"events"`: its multiplicity, the rows behind it (`graph-semantics.md` § 1, § 2.5). `"sum"`: its sum of one edge column (§ 4.3 there) |
| `type` | the type of the amounts, below |
| `scale` | for a decimal type only: its scale, an integer from −76 to 76 |
| `column`, `digest` | for `sum` only: the edge column's name, and the column digest (`eg-container.md` § 6) of the first of these that the graph has: `adjacency.out.event/arrow/<column>`, `adjacency.out.pair/arrow/<column>`, `edges/arrow/<column>` |

| `type` | Element | For |
|---|---|---|
| `"uint64"` | u64 | `pairs` and `events` |
| `"decimal128"` | i128 | a `sum` where a pair's sum is `decimal128(38, s)`: of integers (scale 0), or of `decimal128(p, s)` with p ≤ 26 |
| `"decimal256"` | i256 | a `sum` where a pair's sum is `decimal256(76, s)`: of any other decimal |
| `"float64"` | f64 | a `sum` where a pair's sum is `float64`: the exact sum of the pairs' sums, rounded once |

The type is that of a pair's sum in `graph-semantics.md` § 4.3, widened once: a pair
column that already holds sums (`eg-columns.md` § 6) has it. `scale`, `column` or
`digest` where the table does not put it is refused. So an amount is an exact integer or
decimal, or a binary64 value that a reader shows as rounded; it is never a binary32
value, nor the fixed-point weight that community detection reads (`graph-semantics.md` §
5.5). A sum that overflows its type, or is not finite, is no measure: a writer leaves it
out and says so, naming the column. A `sum` may be negative.

Every map has one measure of kind `pairs`, and no two of the same kind and column. The
arrays of a measure are listed in the second-level table `measures` (§ 5.4), those of an
undirected graph or of a directed one, by `source.directed`:

| Name | Graph | Count | Values |
|---|---|---|---|
| `measures.<name>.internal` | both | `regions` | of the pairs with both ends in the region, a kept loop once |
| `measures.<name>.external` | undirected | `regions` | of the pairs with one end in it |
| `measures.<name>.out`, `measures.<name>.in` | directed | `regions` | of the pairs that leave it; of those that enter it |
| `measures.<name>.matrix` | undirected | that of `matrix.pairs` | of the pairs between children `i` and `j` |
| `measures.<name>.matrix.out`, `measures.<name>.matrix.in` | directed | that of `matrix.pairs` | of the pairs from child `i` to child `j`; from `j` to `i` |
| `measures.<name>.links` | undirected | that of `adjacency.targets` | reserved: of the pair of the node and its neighbour |
| `measures.<name>.links.out`, `measures.<name>.links.in` | directed | that of `adjacency.targets` | reserved: of the pair from the node to its neighbour; from the neighbour to the node |

What is inside a region is never part of its `external`, `out` or `in`. The region arrays
are required for every measure, the matrix arrays exactly when the map has `matrix.pairs`.
The arrays of links are optional, `links.out` and `links.in` together, and never in a
summary map; `pairs` has none, since `adjacency.dir` says the same. The whole-file check
refuses a map where, adding integers and decimals exactly:

- an array of a measure is missing, is of the other direction, or has another count or
  element than its type's; `pairs` has an array of links; or an amount has too many
  digits (§ 1);
- the root's `external`, `out` or `in` is not 0, or its `internal` of `pairs` is not the
  section table's `edges`;
- an amount of `events` is below that of `pairs` in the same place, or an entry of
  `matrix.pairs` has no pair (`pairs` 0, both directions added);
- the children of a region hold all its nodes (their `nodes` add up to its own), and for
  a type other than `float64` one of these does not hold, with `c` its children:
  - undirected: `2·internal + external = Σ_c (2·internal + external)`;
  - directed: `internal + out = Σ_c (internal + out)`, and the same with `in`;
  - in a full map with `matrix.pairs`:
    `internal = Σ_c internal` plus the amounts of its matrix, both directions;
- the children hold fewer nodes, and in `pairs` or `events` a sum on the right is larger
  than the left side;
- in a full map with `matrix.pairs`, for `pairs` or `events`, the matrix has more between a
  child and its siblings than the child's `external`, or in one direction than its `out` or
  `in`; or for a child of a root whose children hold all nodes, and any type other than
  `float64`, not exactly as much: nothing else crosses its edge;
- in such a map whose main measure is not `float64`, `regions.partner` is not the sibling
  that the matrix gives;
- a link has other amounts from its two ends, in any type: `links` of (`u`, `v`) is that
  of (`v`, `u`), and `links.out` of the one is `links.in` of the other;
- a link has an amount for a pair that is not there, or no event for one that is: a pair of
  `links.out` is there when `adjacency.dir` is 1 or 3, of `links.in` when it is 2 or 3, and
  every pair of `links`. Without `adjacency.dir`, a directed map says only that one of the
  two is there, and this is not checked.

A measure whose `kind` or `type` a reader does not know, it leaves out and says so. If it
is the main one, the reader shows the first that it knows, and does not use
`regions.partner`. When it knows none, it shows the map with its counts of nodes only.

**Nodes and links**, each optional (a map without `adjacency.*` draws no links), and
never in a summary map:

| Name | Element | Count | Values |
|---|---|---|---|
| `nodes.graph` | u32 | `nodes` | in a map of a view: the id in `source.graph` of each node id of the map; increasing strictly, below `source.nodes` |
| `positions` | f32 | `2 · nodes` | `x` then `y` of each node, by node id, in `[0, 1]` |
| `adjacency.offsets` | u64 | `nodes + 1` | where each node's neighbours start in `adjacency.targets`; from 0, not decreasing, ending at its count |
| `adjacency.targets` | u32 | any | each node's neighbours in the undirected projection, increasing strictly, below `nodes`, never the node itself |

A full map has `nodes.graph` exactly when `source.view` is not `null`. A view can leave
nodes out, so a map of one numbers its nodes from 0, in the graph's order: every per-node
array then has one value per node of the map. A node id that leaves the map (a selection,
a question to the graph) is always the graph's: a reader translates it first.

The two adjacency arrays come together. The adjacency is symmetric: `v` is a neighbour of
`u` exactly when `u` is one of `v`. `MapReader::verify` checks this, and that a link says
the same from both its ends (its direction and its amounts), in one pass an array with a
hash of the pairs, which a file crafted against its fixed mixes can pass; the harm of such
a file is a link that shows from one end only, or shows differently. `tools/egmap.py`
checks it exactly.

**The connections panel**, optional, the two together (#20), with the matrix arrays of
every measure:

| Name | Element | Count | Values |
|---|---|---|---|
| `matrix.offsets` | u64 | `regions + 1` | where each region's pairs start in `matrix.pairs`; from 0, not decreasing, ending at its count |
| `matrix.pairs` | u32 | any | the pairs of a parent's children that a pair of the graph joins: `(i << 16) | j`, the children's ranks, `1 ≤ i < j ≤` its number of children, increasing strictly within a parent |

A child of rank `i` of parent `p` is region `first(p) + i − 1`, where `first(p)` is the
first id above 0 whose parent is `p` (the root's own `parent` is 0 too); its rank, name,
measures and kind are in the arrays above, so the panel names every row, also of children
that no loaded tile holds. Ranks fit 16 bits: #63 bounds a parent to 64 children, and a
parent of more than 65,535 children has no pairs in the matrix (refused); the rules above
that need its matrix do not hold for it. The lab measured the matrices at 11.2 MB of gzip
on lj (1.3% of its map; 8.5 MB on orkut), with the largest parent's block at 11.9 KB
(`9f0476a5d069:lab/m1-06-edge-rendering/results/overview_lj.json`).

Search arrays (`search.*`) are #70's; attribute summaries (`attributes.*`) are optional
and come with #79.

**Reserved for the direction of links**, optional, only in a full map of a directed graph:
`adjacency.dir` (u8, one per entry of `adjacency.targets`: 1 out, 2 in, 3 both). The
whole-file check refuses another value, and a link that is not 2 from one end where it is
1 from the other, or 3 from both. The adjacency arrays above are the undirected
projection; that is the 1.0 contract. The amounts of a link are the `links` arrays of a
measure. Other edge attributes, such as dates, come from the live engine, not from the
file.

### 5.4 Second-level tables

The section table of § 5.1 lives in the first 16 KiB, and each entry costs 64 bytes of it.
Families of arrays that can grow — `measures.*`, `layers.*`, `attributes.*` and `time.*` —
are listed in a **second-level table** instead: an entry named after the family
(`measures`, `layers`, `attributes`, `time`) with element `table` (code 9), whose values
are entries in the layout of § 5.1, one per array of the family, with the array's full
name, in increasing name order. A second-level table is one chunk, so it holds 1 to 16,384
entries, and a reader that opens one inflates at most the cap. An array of a family is
only in its table: the section table refuses one, a second-level table refuses an array of
another family, and the entry of a family is refused with another element. An array of
`measures.*` or `layers.*` is of a name that the reader does not know (§ 5.1) when the
metadata does not describe its `<name>`, or describes it with a kind or type that the
reader does not know. A second-level table holds no table, and one of another name is an
array that the reader does not know. Its arrays obey every rule of § 5.1 and § 5.2.

### 5.5 Map order

A full map orders its nodes in **map order**: the depth-first order of the map tree,
regions in id order, so that the nodes of every region are contiguous: first those of its
children, child after child, then those that no child holds, in increasing id. Node ids
are the graph's ids, or in a map of a view keep their order (`nodes.graph`): the map never
renumbers the graph, because every stored result and map is indexed by node id and ids are
never reused (ADR 0003). Three arrays, required in every full map with nodes and in no
other map:

| Name | Element | Count | Values |
|---|---|---|---|
| `order.map` | u32 | `nodes` | the node id at each map position |
| `order.inverse` | u32 | `nodes` | the map position of each node id |
| `regions.first` | u64 | `regions` | the first map position of the region's nodes; with `regions.nodes`, its interval |

`order.map` and `order.inverse` are inverse permutations. So `regions.first` and
`order.map` follow from the map tree and each node's region, and the whole-file check
refuses a map where: the two are not inverse; a region's first position is not where the
children before it end, or for a first child, where its parent starts; the nodes that no
child holds do not increase; or a node drawn in a tile is not among those that its region
holds outside its children. Node-level layers, selections
as intervals and member tables use map positions.

### 5.6 Layers and time

**Layers** show one value per node on the map: a result, a node column, or values from
outside the graph. A layer is a set of arrays in the `layers` second-level table (§ 5.4),
and a description in the metadata key `layers`, an object by `<name>` (of the characters
of a measure's, § 5.3; a writer uses `l1`, `l2`, … in the order the layers were asked
for):

| Key | Value |
|---|---|
| `title` | the name that a reader shows, any string |
| `origin` | where the values come from (§ 2.2) |
| `type` | for numbers `uint8`, `uint16`, `uint32`, `uint64`, `int32`, `int64`, `float32`, `float64`, `decimal128` or `decimal256`: the element of `.node`, with `i128` and `i256` for the last two. A narrower integer is widened. `category` for a column of a few kinds: text, or a boolean |
| `scale` | for a decimal type only, as a measure's |
| `unit` | optional, a string |
| `approximate` | optional, `true` or `false` (as without it): whether a statistic of it is not exact |
| `legend` | for a `category` only: its kinds, an array of 0 to 256 strings, each once and of at most 1,024 bytes. A writer puts the kind of the most nodes first, and of equals the first in byte order; a boolean's kinds are `true` and `false` |

| Name | Element | Count | Values |
|---|---|---|---|
| `layers.<name>.node` | that of `type`; u8 for a `category` | `nodes` | the value, or the place in `legend` of the kind (from 0), of the node at each map position (§ 5.5); never in a summary map, required in a full one |
| `layers.<name>.valid` | u8 | `⌈nodes / 8⌉` | bit `p mod 8` of byte `⌊p / 8⌋` is set when the node at map position `p` has a value; there exactly when a node of a full map has none (a null or a NaN) |
| `layers.<name>.region.count` | u64 | `regions` | how many of the region's nodes have a value |
| `layers.<name>.region.sum` | numbers only: i128 for an integer type, i256 for a decimal one (with its scale), f64 for a float | `regions` | their sum, exact, or for a float exact and rounded once |
| `layers.<name>.region.min`, `.max` | numbers only: that of `type` | `regions` | the smallest, the largest |
| `layers.<name>.region.m2` | numbers only: f64 | `regions` | the sum of the squares of their distances from their mean; for a decimal, of the integers as stored, without the scale |
| `layers.<name>.bins` | numbers only: that of `type` | `B`, 1 to 256 | the lowest value of each bin, increasing strictly, the first at most the smallest value of the layer: bin `b` holds the values from `bins[b]` up to, not including, `bins[b + 1]`, and the last bin all from its lowest value on |
| `layers.<name>.hist` | u64 | `regions · B` | entry `r · B + b`: how many nodes of region `r` are in bin `b`, or of the kind `legend[b]` (`B` is then the number of kinds) |

The `.region` arrays are the **sufficient statistics** of a region, required in every map:
any union of regions has an exact count, and its mean and variance follow from them. For a
decimal of scale `s`, `sum` is an integer with that scale and `m2` is of the same
integers: the amount is `sum · 10^−s`, and `m2 · 10^−2s`. Where a region's count is 0, the
other four are 0. `.hist` is required for a `category`; for numbers it is optional, and
`.bins` comes with it. The bins of a region add up to its count, so a union of regions has
an exact histogram. The bins are in an array and not in the JSON, so that a 64-bit integer
or a decimal keeps its digits. Where a bit of `valid` is clear, the value is 0 and a
reader shows "no value", not 0.

A layer changes no count and no measure of the map. A writer leaves out a layer with an
infinite value, with a statistic that does not fit its element or is not finite, with more
than 256 kinds or a kind of more than 1,024 bytes, or of a type that the table does not
have (a time, bytes), and says so. A reader leaves out one whose `type` it does not know,
and says so. The whole-file check refuses a map where, for any other layer:

- an array is missing, or is there against the table, or has another element or count;
- a bit of `valid` past the last node is set, every node's bit is set, or the value under
  a clear bit is not 0;
- in a full map, a region's `count` is not the number of its nodes with a value, over its
  interval of map positions (§ 5.5), or a place in `legend` is not below its number of
  kinds;
- a region's `count` is above its `nodes`, or is 0 where another statistic is not; or its
  `min` is above its `max`;
- in a full map, the root's `min`, `max`, `sum` or bins are not those of the values in
  `.node`, the `sum` of a float rounded once (past the largest binary64 value it is none
  that a map can hold);
- the `count` or a bin of a region is less than its children's together, its `min` above or
  its `max` below one of theirs; or, where the children hold all its nodes, one of these is
  not exactly what the children give, or the `sum` of a type other than a float is not
  theirs together;
- the bins of a region in `.hist` do not add up to its `count`, `bins` does not increase
  strictly, or its first value is above the root's `.min` when the root's `count` is not
  0.

A statistic that cannot be merged exactly (a quantile, a distinct count) is stored only
with `"approximate": true` in the layer's description, and a reader says so.

**Time** is reserved: `time.*` arrays in the `time` second-level table hold per-region
counts of events in time buckets, chunked by region, with the bucket definition in the
metadata key `time`, whose keys are not defined yet: a reader of 1.0 leaves both out of
what it shows. Buckets are half-open.

## 6. Zoom consistency

`Census` counts, over a set of tiles — a whole pyramid, or the tiles a scripted dive
fetches — what breaks § 3:

| Count | What |
|---|---|
| `popping` | entities seen at a zoom, not at a deeper one, then seen again |
| `vanished` | entities not seen at the deepest zoom |
| `late` | entities first seen after their `zmin` |
| `inconsistent` | entities or labels whose record differs between two tiles |
| `label_popping` | labels seen, not seen deeper, then seen again |
| `label_cut` | labels not seen at every zoom of their interval |

The target for a built map is zero on each count, over the whole pyramid (#69 checks
lj and orkut). For scale: the lab's per-tile top-k selection makes 36,293 lj nodes pop
(0.91%) and 20,544 orkut nodes (0.67%), almost all from zoom 7 to 8
(`9f0476a5d069:lab/m1-06-edge-rendering/results/popping_lj.json`, `popping_orkut.json`).

## 7. Summary maps

A map built with `reveal="summary"` (#196) has `summary k ≥ 1`
in its section table, and:

- no node entities in any tile, and no array of nodes or links: `nodes.graph`,
  `positions`, `order.*`, `regions.first`, `adjacency.*`, `measures.<name>.links` with
  every name under it, `layers.<name>.node`, `layers.<name>.valid`, `search.*` (readers
  check both);
- regions under `k` nodes merged into an aggregate; pairs below `k` in the matrices
  merged into a region of kind **other**, with totals that still add up;
- no identity, key or digest in the metadata (§ 2.2), `attribution` a label only, and
  `k` shown in the caption.

The rules that make these merges, and the test that the summary cannot be undone, are
#196's.

## 8. Versions

The tile payload, the section table and the metadata each carry a version. A minor
version adds what an older reader can do without — an optional block, an array, a
metadata key — and readers accept any minor version of their major. A major version
changes what is there; readers refuse it as a later format.

So a minor version may add names to the open lists of the metadata and region kinds (§
2.2, "Names that a reader does not know"). The columns of a known block, the values they
may hold and the elements of a known array do not change within a major version: what is
new goes into a new block, a new array or a new name.

## 9. Hostile input

A map file comes from anywhere: a URL, a mail. What bounds a reader's work and memory:

- **No declared size becomes memory before the bytes are there.** A directory's entry
  count is checked against its length (each entry takes at least 4 bytes) before the
  entries are allocated; every region, tile, leaf and array is checked to lie inside the
  file before it is read; a compressed item larger than the cap plus 4 KiB is refused
  unread (deflate stores incompressible data at 5 bytes per 65,535). The whole-file check
  reads each array forwards, so it inflates each chunk a bounded number of times whatever
  the values point at. It keeps dense arrays indexed by region and node id: 80 bytes per
  region, 36 bytes and a bit per node, and in a map with `matrix.pairs` 128 bytes for each
  child that one parent may have there, at most 65,535; and ten times the largest chunk, for
  the arrays that it reads side by side. The validator reserves this through the memory
  budget before it reads a tile, so its memory is known from the tables of arrays alone; a
  smaller budget is refused with that size. Beside it, it holds at most 32 MiB: one tile or
  chunk as it decodes, and a leaf directory of each level.
- **Nothing decodes past the cap.** The 32 KB budget of #69 bounds a tile's gzip size, not
  what it decodes to. One DEFLATE stream cannot exceed a ratio of 1,032; the danger is
  pointers that let entries share bytes: overlapping entries in a zip container turned 42
  kB into 5.5 GB (Fifield, WOOT'19). Hence at most two levels of leaves, run length 1, and
  tiles and leaves that fill their regions each byte once (§ 2.3): reading every tile
  inflates each byte of the file once, at most 1,032 times its size.
- **An open is bounded too:** it holds at most 32 MiB beside the bytes of the file,
  whatever the file. A tree of the parsed JSON would take more than 100 MiB, so a reader
  checks the text in place and builds only what it knows; of what it does not know, it keeps
  what it shows (§ 2.2): a name, or the text of a step, a unit, an origin or a layout. The
  figure is that of the sizes the reader of this repository asks for, on a 64-bit machine;
  an allocator rounds each block up, the most for the two short strings of an unknown step.
  It is above this sum, which `src/egmap/bound.rs` computes from the sizes of the types, so
  that a build which passes it fails:

  | Part | The most of it | Bytes each | MiB |
  |---|---|---|---|
  | the head, and the root directory at 4 bytes or more an entry | 262,144 entries | 32 | 8.0 |
  | the metadata, 1 MiB of what holds the most for a byte of its text: unknown steps, `{"":0}` and a comma, 7 bytes | 149,797 steps | 56, and 11 of text | 9.6 |
  | the arrays, 255 of the section table and 16,384 of each of four tables | 65,791 arrays | 56, and a name of 32 | 5.5 |
  | the list of the arrays as the last table joins it, in its old and its new place, and that table's own lists | 82,175 and 16,384 | 56 and 40 | 5.0 |
  | together | | | 28.1 |

  For a byte of its text, a layer, a measure, a level, a kind of a legend or any other step
  holds less than an unknown step does. A list has its places before its values are read, so
  one whose places would take more than all the metadata may hold is refused first; with
  what was read before it, that point is at 28.2 MiB. At every other an open holds less.
- **A reader by ranges trusts no value.** A viewer reads one tile or chunk at a time and
  does not make the whole-file check. The open and § 5.2 bound the size of what it reads,
  not what the values say. Each of these needs its test before it is an index, a length or a
  step of a loop:

  | Value | The test |
  |---|---|
  | `regions.parent`, on the way up | below the region's own id, so the way ends at the root |
  | `regions.partner`, and `first(p) + i − 1` for a rank `i` of the matrix | a rank of at least 1; below `regions`, and of the same parent |
  | `regions.first` and `regions.nodes`, as an interval | `first + nodes` checked, at most the map's `nodes` |
  | `regions.name.offsets`, `matrix.offsets`, `adjacency.offsets`, two in a row | not decreasing, and at most the count of the array that they point into; a name of at most 1,024 bytes, UTF-8 |
  | `adjacency.targets`, `order.map` | below `nodes` |
  | `order.inverse` | below `nodes`, and `order.map` there gives the node back, before it stands for that node |
  | `nodes.graph` | below `source.nodes`; the graph has the last word on whether the node is there |
  | `.node` of a `category` | below the number of its kinds, where the bit of `valid` is set |
  | `.hist` and `region.count`, as a height | the largest is the caller's to find: they are not sorted, and may be 0 |
  | A `kind`, or an `element` code | a code to come is no index into a table of names or colours (§ 3.2, § 5.1) |

  A row of the adjacency or the matrix can be as long as the array: a reader reads it by
  chunks and stops where its own limit says. One that finds a broken value refuses the item
  as § 1 says, and need not refuse the map.
- **Text is bounded, and is only text.** The strings of a tile and of the metadata are
  within the cap, a region's name within 1,024 bytes, checked from its offsets before the
  bytes are read (§ 5.3). Names, titles, labels, and the keys and values of what a reader
  does not know come from the file's writer: a reader shows them as text, never as
  markup, and may cut them.
- **The fuzz target** `egmap` (`crates/everygraph-format/fuzz`) decodes tile payloads,
  whole files raw and damaged, and files it lays out itself from uncompressed root,
  leaf, tile and array bytes, metadata and second-level tables, so that their rules are
  reached behind gzip's check. A
  payload that decodes must encode back to the same bytes up to its minor version and
  the optional blocks it skipped.

## 10. Decided here

- **PMTiles v3, no MVT.** The container is what PMTiles readers, CDNs and range servers
  already serve. MVT has no columns and no exact-integer guarantee for the counts
  (decided 2026-11-26, `docs/research/sota-review-2026-11.md` S12).
- **The custom payload, not MapLibre Tile (MLT) or Arrow IPC.** The three payloads were
  compared on the content of every lab tile of lj (203,941 tiles) and orkut (142,710),
  each converted to the records of § 4 (`9f0476a5d069:lab/m5-02-tile-format/README.md`).
  Exploratory, load-independent byte counts, gzip level 6:

  | Graph | Payload | Gzip total | Median tile | Largest tile |
  |---|---|---|---|---|
  | lj | this payload | 378.8 MB | 1,139 B | 14,477 B |
  | lj | MLT (`mlt-core` 0.24, profile Web 4G) | 379.2 MB (+0.1%) | 1,220 B (+7.1%) | 14,011 B |
  | lj | Arrow IPC (arrow-rs 58.4, two streams) | 454.1 MB (+20%) | 1,562 B (+37%) | 14,040 B |
  | orkut | this payload | 273.9 MB | 1,188 B | 14,563 B |
  | orkut | MLT (profile Web 4G) | 273.5 MB (−0.1%) | 1,264 B (+6.4%) | 14,057 B |
  | orkut | Arrow IPC | 324.9 MB (+19%) | 1,610 B (+36%) | 14,133 B |

  Over HTTP the two are within 2% of each other in total (MLT's `MinSize` profile is
  0.2% smaller on lj and 2.0% on orkut), and MLT is lossless only with `x`, `y` and `r`
  kept as f32 property columns: its geometry is integer coordinates within the tile's
  extent. So the payload stays ours: it needs no decoder library in a viewer with a
  150 KB budget (#77), and its columns are typed-array views of the inflated bytes. The
  question is closed for this major version; the decode time in JavaScript was not
  measured.
- **The region table in arrays, not in tiles.** A region's parent, kind and counts are
  written once, not in every tile and at every zoom it is drawn; the panel names the rows
  of children no tile holds; tiles need not carry ancestors. The table is 8.25 MB of
  gzip on lj (1,637,273 regions) and 4.95 MB on orkut (872,753), with two u64 amounts a
  region, as one undirected measure has; with it, the tiles and
  the table together are 15% (lj) and 14% (orkut) smaller than tiles that carry the
  facts and the ancestors themselves (`9f0476a5d069:lab/m5-02-tile-format/README.md`).
- **No edges in tiles** (§ 3.7): they were most of the lab's bytes (830.6 MB of gzip tiles
  on lj with edges and 721.1 MB on orkut, `9f0476a5d069:lab/m5-02-tile-format/README.md`).
- **A region that covers a tile is not in it** (§ 3.5): at deep zooms the large regions
  would otherwise be repeated in every tile inside them. On the lab's tiles this drops
  567,871 region records on lj and 496,654 on orkut.
- **Arrays in a table after the root directory**, not in the JSON metadata: offsets and
  counts stay exact integers, a reader needs no JSON parser to find anything, and the
  first 16 KiB a PMTiles client fetches already holds the table. Standard readers never
  look between the root directory and the regions the header names.
- **Chunked arrays with the index at the end**, so that a writer streams an array
  without knowing its length first, and a viewer reads one chunk with two small reads.
- **Zoom 16 at most, binary32 coordinates** (§ 1), rather than quantized tile-local
  coordinates: one coordinate system for tiles, arrays and shaders.
- **What crosses a region's edge is stored, its volume derived**, the reverse of
  `eg-communities.md`: there every sum is an integer, here one may be a rounded binary64
  value, and a small cut taken as the difference of two large rounded volumes would be
  wrong in its first digits.
- **Readers skip unknown arrays whatever their type** (§ 5.1), and the element set is
  defined wide now (u16, i32, i64, f64): a 1.x writer that adds an array of a new type
  must not make 1.0 readers refuse the file.
- **Map order through `order.map`, never by renumbering** (§ 5.5). Renumbering the graph
  into map order would make the map's contract a reordered copy of the graph; after an
  append and a new hierarchy the order changes, and every stored result would be lost
  (`docs/research/review-2026-12/coherence.md` § 3.7).
- **What a map says of its data** (ADR 0037): measures by name in place of one weight,
  regions from any grouping, the layout's kind, the view, the origins. Each is
  a name that a reader checks or shows; the arrays change only where a map counts more
  than one thing.
- **The bins of a layer are an array, the kinds of a `category` are JSON** (§ 5.6). Bins
  are numbers of the layer's type, which a JSON parser rounds; kinds are a few short
  texts, which a legend shows with the layer's title. Bin after bin within a region, so
  that one region, or the children of one, are one read. At most 256 kinds, one byte a
  node: a column of more is no legend a person can read.
- **Layers hold sufficient statistics** (§ 5.6), not means: a minor version cannot make
  old files exact later.
- **Second-level tables** (§ 5.4): the first 16 KiB holds about 230 entries; layers would
  use them up and lower the room for the root directory.
- **The writer may compress tiles and chunks in parallel**; the bytes are those of a
  writer that compresses them one by one.
- **`source.graph` is the logical graph identity** (§ 2.2) of `eg-container.md` § 6, a
  digest computed at build: a map still matches its graph after the graph file is
  re-encoded or compacted, or gains a column.

## 11. Still open

- **The arrays of the edges** (ADR 0040), which #69 writes here in § 5.3, § 5.5 and § 7, and
  in both readers, before the builder's code: `positions` and `adjacency.*` in map order,
  plain u32 targets; `matrix.*` and, of a directed graph, `adjacency.dir` in every full map;
  the `links` arrays of the main measure when it is not `pairs`; the new `outer.offsets`,
  `outer.regions`, `measures.<name>.outer`, `.outer.out` and `.outer.in` (the amount of each
  region to each sibling of the regions around it) and `regions.disc`; the least and the
  largest amount of each measure in the metadata. Until then § 5.3 is what the readers check.
- **Region colour** (`colour` 0–4, § 3.2): the viewer draws a hue family per top-level
  region, derived from `regions.parent` (`design/DECISIONS.md`, "Region colours: a hue
  family per top-level region"; no format change). What the baked `colour` field means
  under that rule is decided by #459.
- **How `layers.<name>.region.m2` is rounded**, so that its bits follow from the values
  whatever the order and the threads: by #1031.
