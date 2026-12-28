# The `.egmap` map file: format 0.2

Status: specification, not frozen: no release freezes it, and only the owner's word does
(#273). Until then the code reads and writes the last state alone, and the major version is
0, with one number of the format after it (§ 8). Written by #68 (tile format) and #69 (what
a tile shows, and the arrays of the edges). Implemented by
`crates/everygraph-map/src/egmap/`. An independent reader written from this text alone is
`tools/egmap.py`; `tools/check_egmap_readers.py` compares it with the Rust reader and opens
the file with the official PMTiles readers for Python and JavaScript. The decisions it
implements are DESIGN D18 with ADR 0018 (data tiles in PMTiles v3), ADR 0037 (what a map
says of its data), ADR 0040 (every link has one mark), ADR 0043 (what a tile shows), ADR
0017 (nested discs), ADR 0016 with the map tree of #63 (its region kinds), and the rows of
`design/DECISIONS.md` on the viewer, the super level, the connections panel (#20), WebGL 2
(#26) and the number of the format.

The decisions on the format of the review of 2026-12
(`docs/research/review-2026-12/r4-maps/synthesis.md` § 2, items F1–F14) are written into
this text: element codes and skipping (§ 5.1), second-level tables (§ 5.4), map order (§
5.5), source and levels in the metadata (§ 2.2), layers and time (§ 5.6), the direction of
a link (§ 5.3), u32 ids (§ 1), two levels of leaves (§ 2.3), radius as
geometry (§ 3.3), an optional layer block (§ 4.2), the validator's memory (§ 9) and the
writer's parallelism (§ 10). So are the five decisions of ADR 0037: measures (§ 5.3),
regions from any grouping (§ 3.2), the layout's kind (§ 3.5), the view (§ 2.2) and data
from outside the graph file (§ 2.2, § 5.6). The code implements this text. What is
still open: § 11.

A map file is a **PMTiles v3 archive** of data tiles. A tile holds what is drawn at its zoom:
regions and nodes as discs, and the labels chosen for it at build time; a tile that would show
nothing new is not in the file (§ 3.5). Besides the tiles, the file holds **arrays**: the region
tree with its measures, its discs and its main members, the position and the neighbours of every
node, and the amounts between regions. A **section table** that standard PMTiles readers do not
see lists the arrays. A viewer opens the file with one request for its first 16 KiB and one for
its metadata, then fetches one tile, or one chunk of an array, per request.

Contents: 1 Conventions · 2 The container · 3 What the map holds · 4 The tile payload ·
5 Arrays · 6 What a view shows · 7 Summary maps · 8 Versions · 9 Hostile input ·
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
- **Ids are u32**: node ids, region ids, map positions. A graph with 2^32 nodes or more, or
  a map tree with 2^32 regions or more, has no map: a writer refuses such an input with that
  reason, before it writes anything, and a reader refuses a section table that counts so
  many.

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
| addressed tiles, tile entries, tile contents | the same number: the number of tiles, at least 1 (§ 3.5) |
| clustered | 1 |
| internal compression, tile compression | 2 (gzip) |
| tile type | 0 (other) |
| min zoom, max zoom | 0, and the deepest zoom of the map (§ 3.1), at most 16, which is that of its deepest tile |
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
| `version` | `"0.2"`: the number of the format that the writer followed (§ 8) |
| `name` | the graph's name, a string |
| `description` | one line on what the map shows, a string |
| `attribution` | where the graph comes from, a string; in a summary map, a label only (§ 7) |
| `zoom` | an object with four finite numbers, the thresholds of § 3.1: `region_px`, `open_px`, `node_px`, `label_off_px` |
| `undrawn_nodes` | how many nodes are in no tile, a count: 0 but for a very deep tree (§ 3.1), and in a summary map all of them |
| `source` | an object: what the map was made from (below) |
| `measures` | an array of objects: what the map counts, the main measure first (§ 5.3) |
| `levels` | an array with one object per level of the map tree from the top: `modularity` (of the level's partition, a number, or `null` when not computed), `baseline` (the same measure on a shuffled graph, a number or `null` when not computed), `weak` (`true` when the level's partition is weak, ADR 0016) |

All ten keys are required. `layers` and `time` (§ 5.6), each an object, are there when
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
is read as the nearest binary64 value. An identity or a `digest` is 64 lowercase hexadecimal
digits, a `key` 32. A decimal string is an integer: an optional `-`, then digits with no
leading zero; zero is `"0"`. It is from −2^63 to 2^64 − 1, and in an amount of a measure (§
5.3) from −2^255 to 2^255 − 1.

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
   "digest": "08d4…",
   "between_regions": {"least": "1", "most": "73110000000000000000000000"},
   "between_nodes": {"least": "1", "most": "2140000000000000000000000"}},
  {"name": "m2", "kind": "pairs", "type": "uint64",
   "between_regions": {"least": "1", "most": "40118822"},
   "between_nodes": {"least": "1", "most": "2"}},
  {"name": "m3", "kind": "events", "type": "uint64",
   "between_regions": {"least": "1", "most": "91207345"},
   "between_nodes": {"least": "1", "most": "1204711"}}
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
- `undrawn_nodes` is above the section table's `nodes`, or in a summary map is another
  number;
- a summary map has one of the keys that it leaves out.

**Names that a reader does not know** are not a fault: from the freeze on, a later writer
may add (§ 8) a kind or a type of measure, a type of layer, a step or a unit of a view, a
`from` or a `type` of an origin, a kind of layout, a region kind. The reader opens the map
and says what it does not know. It shows a step, a unit, an origin or a layout by its keys
and values, leaves out a measure (§ 5.3) or a layer (§ 5.6), and draws the map of a layout
(§ 3.5) or a region (§ 3.2) as those sections say. Of a measure or a layer that it does not
know it shows the name, and the `kind` or `type`. The check asks nothing of the other keys
of such an object (a window of an unknown unit included), but the `name`, the `kind` and the
`type` of a measure, and the `type` of a layer, are strings in every object, and a summary
map has none of the keys that it leaves out. In the same way a reader says which measures
and layers have arrays and are not in the metadata: what it does not use, it names. A name
skipped in silence would let the map claim more than it holds.

**What a reader shows.** The view beside the map's name and counts; where the grouping and
each layer come from; and of data from outside, that the graph does not hold them.

No metadata key holds a path or a modification time. The metadata describes; it does not
locate anything: everything a reader needs to find tiles and arrays is in the header and
the section table. The amounts are in the arrays: of them the JSON has the least and the
largest, which give one scale of widths to the whole map (§ 5.3).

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
  runs of repeated tiles. Writers write one level; readers accept two, which a map of more
  than about 10^8 tiles needs (the official JavaScript reader follows up to four).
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

**Open.** Read the first `min(16384, file length)` bytes. The section table starts at
`127 + root length` (§ 5.1): compare its version first, so that a map of another version is
refused as one before any other rule is applied to it (§ 8). Check the header (§ 2.1).
Inflate and parse the root directory (§ 2.3); check that each tile entry lies inside the
tile data, that the leaf entries lie inside the leaf directories, the first at their
start and none before the end of the one before it, and that the first entry is of tile 0,
the one of zoom 0, which every map has (§ 3.5). Check the section table and the types and
lengths of its arrays (a chunk index is read with its chunks, not on open). Check that no two
regions overlap (§ 2.1). Fetch the metadata and check it (§ 2.2). A second-level table (§ 5.4) is
read and checked in the same way, at the latest before the first of its arrays: its arrays overlap
no other region either.

**A tile.** Find the last root entry whose id is at most the tile's id. A tile entry with
that id is the tile; a leaf entry: fetch, inflate and check the leaf, then search it in
the same way (a leaf of the second level ends the search). Fetch the tile's bytes, inflate
within the cap, decode and check the payload (§ 4), and check that it names the tile asked
for, that its zoom is at most the header's deepest, that its region ids and its nodes' region ids are below the table's
`regions` and its node ids below `nodes`, that only a summary map has regions of kind other,
and, in a summary map, that it holds no node. A tile that the directory does not have
shows nothing that the nearest tile above it does not: § 3.5 says how a reader draws it.

**The whole file** (`MapReader::verify`, and `tools/egmap.py dump`), after the open: every
directory and every tile, checking that tiles and leaves fill their regions (§ 2.3), and that
the number of tiles and the deepest zoom of a tile are the header's; every chunk of every array
(§ 5.2) and the rules of § 5.3 to § 5.6; and the rules of § 3 that tie tiles to the arrays and to
each other (§ 3.6). It says of how many regions the rows of § 5.3 hold all that crosses their
edge, and of how many only a part.

**What the whole-file check does not see.** A map that passes is whole and agrees with
itself in all that these sections say. It need not be true, and these may still be wrong:

- What nothing in the file can confirm: the metadata (identity, digests, counts of the
  source, view, origins, `levels`), the names of the regions, the texts and the order of a
  `legend`, and amounts and values that agree with one another and are not the graph's.
- What only the builder's tests check: the choice of the labels and their texts (§ 3.4).
- Discs that overlap where § 3.5 says that they do not, and that are not both drawn: the check
  looks for them in the tiles (§ 3.6).
- Arrays that nothing ties to another: the amounts of links and those of regions; the place
  of a node that no tile draws; the kind and the disc of a region that no tile draws, beyond
  the rules of § 5.3; `regions.merged`, but that it is above 0 for an aggregate or other and 0
  for the rest; other ids in `nodes.graph` that still increase.
- The names of the nodes in the tiles: no array has them.
- Where a region has nodes that no child holds: the amounts that go to those nodes, and how
  its children share its own.
- `between_nodes` of a measure other than `pairs` and the main one, whose links the file does
  not hold.
- Rounded values: `region.m2`; for a float, `region.sum` below the root; the sums of a
  `float64` measure.
- In a layer, the `min`, the `max`, the `sum` and the bins of a region without children
  against the values of its nodes, but for its count: they are checked against its parent.
- `regions.partner` when the main measure is `float64`, in a summary map, or under a parent of
  more than 65,535 children, whose pairs the matrix leaves out; and in a summary map, the
  matrix and the outer rows against the amounts of the regions.
- `attributes.*`, `time.*` and `search.*`, beyond the bytes of their chunks.
- What a file crafted against the hashes of § 5.3 hides behind them.

## 3. What the map holds

The map draws a hierarchy of groups of the graph's nodes, a tree of regions: its
communities (the **map tree** of #63), or any other grouping (§ 3.2). It draws them as
**nested discs**: each region a disc inside its parent's disc, each node a small disc
inside its region's (ADR 0017); § 3.5 says what holds for another kind of layout. The
**entities** of the map are its regions and its nodes. Facts about a region — its
parent, kind and measures — are in the region table (§ 5.3), once. A tile holds the
entities drawn at its zoom that meet it, with what drawing them needs.

What a tile shows, and why, is ADR 0043; this section has its rules. They are the
builder's (#69). Readers check those that one tile shows (§ 4.3); the whole-file check has
those of § 3.6; and the builder's tests check the choice of the labels.

### 3.1 What is drawn, and from which zoom

**The least size of what is drawn is the limit of a tile.** A node shows from a radius of 2
pixels and a region from 3, and a tile holds all that shows in it: nothing is left out for
its size in bytes (§ 3.5 bounds that).

**Two kinds of region are never drawn,** beside region 0, and what they hold is drawn in the
region around them:

- a region that **fills** the region around it: its radius is above 9/10 of that of the
  nearest drawn region that holds it (`10·r > 9·r_D`, in binary64). Its outline would lie
  along that of the region around it. Such are an only child with almost all the nodes of its
  parent, and a region whose siblings are small; the siblings are drawn. Without this rule a
  chain of 255 regions, each almost all of the one before, would lie in every tile that it
  meets;
- an aggregate whose parent is an aggregate (`eg-communities.md` § 6).

Their rows in the arrays are as any other's, and a viewer that selects one draws its disc
from `regions.disc`.

Each region and each node that is drawn has a **minimum zoom** `zmin`. It is drawn at every
zoom from `zmin` to the map's deepest zoom, and at no zoom before. `zmin` depends on the
geometry and the hierarchy only — never on which tile or which other entities — so an entity
drawn at one zoom is drawn at every deeper zoom (Been, Daiches, Yap, TVCG 2006; Been,
Nöllenburg, Poon, Wolff, CGTA 2010; MSAGL.js § 3.1).

With `size(r, p)` the least `z ≥ 0` with `r · 256 · 2^z ≥ p` (exact: each side is a
binary32 value times a power of two, computed in binary64), the thresholds of the metadata
(`zoom` in § 2.2), and `D` the nearest drawn region that holds the entity (for a node, the
region of its record or one around it):

- what `D` holds shows from `open(D) = max(zmin(D), size(r_D, open_px))`: `D` is drawn, and
  large enough to be open. Where no drawn region holds the entity, `open` is 0;
- a region of radius `r`: `zmin = max(size(r, region_px), open(D))`;
- a node of radius `r`: `zmin = max(size(r, node_px), open(D))`.

A writer writes `node_px` 2, `region_px` 3, `open_px` 12 and `label_off_px` 330 (§ 3.4). The
file records them; a viewer does not compute a `zmin`, and the whole-file check does (§ 3.6).

The deepest zoom of a map is the largest `zmin` in it, so that the smallest node has 2 to 4
pixels there. It is 16 at most: an entity whose `zmin` would be above 16 is in no tile. The
metadata's `undrawn_nodes` counts the nodes that no tile holds. It is 0 but for a map in which a
node has less than 2 pixels at 2^24 pixels of width, as in a very deep tree.

**The closest view** of a map is **4** zooms past its deepest zoom. There are no tiles for
those zooms, and nothing new is drawn there but names: the discs move apart, and more names
have room (§ 3.4). The number is part of the format, so that the writer, the checks and the
viewers have the same one.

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
| 8–255 | — | for later writers: a reader draws one as it draws a group, and says that it does not know the kind |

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
region's parent is the root, a super region, or an aggregate, which holds the smaller of
many super regions. The **depth** of a region is 1 for a child of the root, and one more
than its parent's for every other. A tile has it, since a viewer draws by depth: discs,
links, the next depth (ADR 0041).

The **colour** of a region is an index from 0 to 5. **5 is grey:** a region of kind aggregate,
other or ungrouped, and every region that lies in one, at any depth. They stand for what is
left over, and no hue says that they belong together. Any other region has one of the five
hues, 0 to 4: that of the child of the root that holds it, or that it is, whose hue is its id
modulo 5. A node has the colour of its region. A tile says the colour of each entity, because
it holds only the deepest of the regions that cover it: a reader inside an aggregate could not
know it.

### 3.3 Nodes

A node record holds its node id (the graph's, never renumbered: § 5.5; in a map of a
view, the place of the node among those of the view: `nodes.graph`, § 5.3), the deepest
region that holds it, its disc, its original identifier as text (`name`), its degree in
the undirected projection with a kept loop counted twice (`degree`,
`graph-semantics.md`), the colour of its region, its `zmin`, the quarter from which its name
is on the map, and that from which the name stands below its disc (§ 3.4). A name has at most 128
bytes: a longer one is cut after its last whole character within 125 bytes, and `…` follows.
Its tree path is its region and that region's ancestors, from `regions.parent` (§ 5.3).

**The children of the root hold every node:** the nodes that a grouping gives no group are a
region of kind ungrouped (§ 3.2), and a tree of one region is the root and a child with the
whole graph. So a node is never in the root itself, which nothing draws. Further down a region
may hold nodes that none of its children has.

A disc's radius `r` is **geometry, not a style**: containment and packing (§ 3.5) depend
on it. A viewer that sizes nodes by a result draws a glyph inside the disc; it never
changes `r`. The thresholds that turn radii into zooms are in the metadata (§ 2.2).

### 3.4 Labels

Labels are chosen at build time, so that what a tile shows does not depend on the frame. The
important nodes of a region show from far as the names of the region, not as points (ADR
0043).

**What a label says.**

- A node's label is its name.
- A region's label is one to three **lines**, and under them its **count**, the number of its
  nodes, which the viewer writes from the region's record: digits, with a comma before each
  group of three. The lines are the first of these that the region has: the name that a user
  gave it (`regions.name.*`, one line; the empty name is none); the names of its **main
  members** (`regions.main`, § 5.3), one a line, in their order; its **key**, `#` and its
  rank among its siblings, or for an aggregate or other `+` and its `merged`.
- **The short form.** On the map a name has at most 24 characters (Unicode scalar values). A
  longer one that has a space (U+0020) is its first 23 characters, without the spaces that
  end them, and `…`. One without a space, such as an address, is its first 6 characters, `…`
  and its last 4, since such names often begin alike. Of a node the tile has the name (§ 3.3),
  and the viewer writes that in its short form. A line of a region is stored in its short form,
  that of a main member from the name as a tile has it, cut where it is long. So the text does not
  change where the name of the node takes over from the label.

The **main node** of a region is the first of its main members, where the region is of two nodes
or more and holds that node outside its children. A region without a main member has none.

**Labels change at the quarters of a zoom.** A label that came at a whole zoom would fade
over the zoom before it, so a view at rest between two would show it half there, and twice
where it moves. A **quarter** `q`, from 0 to 80, stands for the zoom `q / 4`. A view at zoom
`z` has the labels of the last quarter that it passed, `⌊4z⌋`. Zoom 0 is the first, and the
closest view (§ 3.1) the last: quarter `4 · (the deepest zoom + 4)`.

At quarter `q` a length `d` of the map is `(d · s) · 256 · 2^⌊q/4⌋` pixels, where `s` is
`2^((q mod 4) / 4)` rounded to binary64: 1, 1.189207115002721, 1.4142135623730951 or
1.681792830507429 (`0x3FF306FE0A31B715`, `0x3FF6A09E667F3BCD` and `0x3FFAE89F995AD3AD`). The
product with `s` is rounded once, and the power of two is exact. With `quarter(r, p)` the least
`q ≥ 0` at which a radius `r` has `p` pixels or more:

- **an entity may have its label** from quarter `4 · zmin` on. Its disc comes in over the half
  zoom before that, and a name does not stand on a disc that is not there yet;
- **a node's name** is on from its first quarter `z_on` to the closest view, and stands below its
  disc from quarter `z_below` on. The two are the same but for a main node: its name may first
  stand **on a box**, on the middle of its disc, and moves once;
- **a region's label** is on until its **end** `z_off`, the first quarter at which it is off. That
  is the least of `quarter(r, label_off_px)`, where its contents carry the labels; the end of the
  region's outline (below); and the `z_on` of its main node, whose name says from there what the
  label said;
- **each line of it** has its own first quarter `z_on`, and is on from there to the end. The
  count is on with the first line.

**A region's label lasts no longer than its outline,** so that a reader ends the two at the same
zoom. An outline that says nothing ends when what is in it
shows (`design/DECISIONS.md`, "When a region has an outline" and "The size of a node, and rings
that say nothing"). Such an outline is that

- of a region of kind **subcommunity**, which is there to keep a large region readable;
- of a region of **one node**;
- of a region that holds **every node of the map** (its `nodes` are those of the section table).

It ends at zoom `z_nodes`, the least `zmin` of the nodes that the region holds, at any depth, and
the label at quarter `4 · z_nodes`. Before that zoom the region is all that shows of them. So
where no node is ever drawn (`z_nodes` is 255), as in a summary map, no outline ends. Nor does
that of any other region, whose label `label_off_px` alone ends. The outline of a subcommunity
says one thing more where lines are drawn: where its bands end. So it stays, without the label, as
long as a band is there of which both ends are in the view (§ 3.8).

**What a label takes.** Each line, and the count, is 14 pixels high, and the text of a label is as
wide as the widest of them. Around the text the viewer draws at most **2 pixels** on each side: the
box, or else the edge of the letters. Between what two labels draw, 2 pixels are free. So a label
**takes** its text and 3 pixels on each side, and no two labels overlap in what they take. A name
below its disc has these pixels to the left and to the right only: a line of 14 pixels has room for
the edge of its letters above and below. The text stands

- for a node, from quarter `z_below` on: **below** its disc, centred, its top `min(r, 14)` pixels
  below the centre, where `r` is the radius in pixels at the zoom of the view. A disc is no
  larger on the screen;
- for the main node of a region before that, **on a box**: centred both ways on the disc. The box
  is filled, since nodes can be under it;
- for a region, at the **centre** of its disc: centred both ways;
- or from quarter `z_top` on, when its contents show, at the **top** of its disc: centred, its top
  6 pixels below the disc's highest point.

**Between two quarters** a label keeps its size in pixels, and the distance in pixels between two
points of the map grows. The name below a node also moves: from the zoom at which its disc has 14
pixels it goes up on the map. In the pixels of a quarter, the top of its text is up to the next one
never less than `min(r, 11.75)` below the centre, since 11.75 is less than 14 / 2^¼. So at quarter
`q` it takes what is from there to `min(r, 14) + 14` below the centre.

Two labels that do not overlap at a quarter in what they take do not overlap later, but for a name
below its node and a box: the name can go up under the box. So can it over a disc that it was
apart from. Such a pair is held against each other at every later quarter up to the closest view,
as if both stayed where they are.

**What a name covers.** On the screen the disc of a node has a radius of `min(r, 14)` pixels. What
a name takes comes nearer to the centre of a disc than `p` when `dx·dx + dy·dy < p·p`, where `dx`
is the distance in `x` from the centre to it, 0 inside it, and `dy` the same in `y`. It covers the
disc when it comes nearer than the radius.

- **A name below its node covers the disc of no other node,** neither where it comes there nor
  deeper, where more nodes are drawn.
- **No box comes nearer than half the radius to the centre of a disc of another region.** So the
  centre of every node of other regions is always seen, also where two or three names touch its disc.
- **A box may cover nodes of its own region.** These have no name while it does. A main node is
  often in the middle of the others: if its name could cover none of them, the most important node of
  the region would be the one without a name.
- **No node of a region has its name before the main node of the region.** While the region was
  closed, its label had that name in the first line, unless a user named the region: the name goes
  on at the node.
- **A name goes below its node as soon as it may,** and at once where it may from the start. A
  region of one node has no main node, and its name waits until it covers no other.

**The width of a line** is the sum of the advance widths of its characters at 12 pixels in
Inter, of each the wider of the weights 400 (the names of nodes) and 600 (those of regions), or in
JetBrains Mono when the text has a digit and no space and is wider so, rounded up to 1/16 of a
pixel. A character that the font does not have counts 1 em. A line is
at least one pixel wide for each byte of it, so that no text without a width gets through. The
widths are those of the fonts that the viewer ships, without kerning:
`crates/everygraph-map/src/builder/text/table.rs` has them, made from the fonts (#121). A
browser gives the same with `textRendering = "geometricPrecision"`.

**Which labels.** A region's text **fits** at the centre when it and 2 pixels on each side are
inside the disc (`(w/2 + 2)² + (h/2 + 2)² ≤ r²`, in pixels), and at the top when `w ≤ 5/4 · r`. A
node's always does. The builder visits the quarters from 0 to that of the closest view. The order
of the entities is: regions, then main nodes, then the other nodes; of each, the smaller depth first;
more nodes, or the higher degree, first; the lower id first. At each quarter, no label overlaps
another:

1. A label that is on stays on, with its lines and in its place, unless it ends here.
2. In the order, each name on a box goes below its node, where it may. Then, in the order, each
   region that has a label: from quarter `4 · open` of the region on (§ 3.1), when its radius is 60
   pixels or more, and the label fits at the top and overlaps none there, it goes to the top, for
   good. Then it gets its next main member, and the next, while the larger label fits and overlaps
   none.
3. In the order, each entity that may have a label and has none. A region gets as many of its
   lines as fit and overlap none, one at least, at the top where rule 2 allows it and else at the
   centre. A main node gets its name below its disc where it may stand there, and else on a box
   where it may. The label of its region is not in its way: it ends here. Any other node gets its
   name below its disc, where it may.

What goes at a quarter, the box that a name leaves or the label that ends for one, keeps its place in
these rules until the next. The lines of a label, and its move to the top, that would come where it is
off, do not come.

A line of a region is in the tiles, and those of the deepest zoom hold no line that comes on
after quarter `4 · zoom + 1` (§ 3.5). So past that quarter a region gets no line. Its label can
still go to the top, and nodes still get their names: the record of the entity says both.

### 3.5 Placement, the tiles of a map, and the bound of a tile

Let `w = 1 / 2^z`, `x0 = x·w`, `x1 = (x + 1)·w` and `y0`, `y1` the same in `y`, for tile
`(z, x, y)`, and `(cx, cy, r)` a disc. In binary64, from the stored binary32 values, each
operation one IEEE 754 operation rounded to nearest:

- the disc **meets** the tile when `dx·dx + dy·dy < r·r`, with
  `dx = max(x0 − cx, cx − x1, 0)` and `dy` the same in `y`. A disc that has only a point in
  common with the tile, at its edge or its corner, has nothing to draw there;
- the disc **covers** the tile when `ex·ex + ey·ey ≤ r·r`, with
  `ex = max(cx − x0, x1 − cx)` and `ey` the same in `y`: every corner is inside.

**A tile holds** the entities with `zmin ≤ z` whose disc meets it and does not cover it. A
region that covers a tile has no outline in it, and the approved viewer draws no tint for a
region that covers the view. Of the regions that cover a tile, the deepest is in it too: its
covering region, below.

It also holds lines of the labels of its regions. Tile `(z, x, y)` serves the views from zoom
`z − ½` up to, not including, `z + ½` (§ 6): the quarters `4z − 2` to `4z + 1`. So it holds each
line that is on at one of them (§ 3.4): its `z_on` is at most `4z + 1`, and the `z_off` of its
region is after `4z − 2`.

**Which tiles are in the file.** An entity **begins** at zoom `zmin`, and a line at the first
zoom whose tiles hold it, `⌊(z_on + 2) / 4⌋`. Tile `(z, x, y)` is in the file when `z` is 0, or
when something that it holds begins at `z`; no other tile is. So a tile is there exactly when
it shows what no tile above it does. A label that goes to the top, one that ends, and a name that
goes below its node need no tile: `z_top`, `z_off` and `z_below` are in the record of the entity,
and that is the same in every tile. So is a node's `z_on`.

**A tile that is not in the file** is drawn from the nearest tile above it that is. There
always is one, tile `(0, 0, 0)`. With `T` the tile that is not there, and `A` that one:

- **its entities** are those of `A` whose disc meets `T` and does not cover it;
- **its covering region** is the deepest of the regions of `A` whose disc covers `T`, by the
  arithmetic above, or 0. It can be deeper than that of `A`: a region that crosses `A` can
  cover a quarter of it;
- **its lines** are those of `A`, up to the end of each region.

Nothing is lost: an entity or a line that `T` would hold and `A` does not have begins at a zoom
after that of `A`, in the tile of that zoom around `T`. That tile would be in the file, and
nearer than `A`.

The same entity can reach a view from a tile above and from a deeper one beside it. A reader
draws it **once, by its id**, with the lines of the deepest of these tiles. The records are the
same.

At the thresholds of § 3.1 a map has few tiles however deep it is. An entity that does not begin
at zoom 0 has a radius of less than 24 pixels where it begins: 2 or 3 pixels are reached there,
or the region around it opens there, at 12. So it begins in at most 4 tiles. A line begins in at
most 21, those that a disc of 330 · √2 pixels can meet.

**The layout's kind** is `source.layout.kind`:

| Kind | How the discs are placed |
|---|---|
| `nested-discs` | as this section says (ADR 0017); the only kind that a writer writes |
| `coordinates` | reserved: each node at coordinates that the user gave (an embedding, a geography) |

What is drawn and from which zoom (§ 3.1), containment and the covering region, below, are
rules of `nested-discs`, and so are the checks of § 3.6 that say so. In a map of another
kind, which the reader may know or not, every tile's covering region is 0 (the whole-file
check refuses another), and the other rules hold. A reader draws such a map, says its kind,
and does not tell from a position which region a node is in: `region` (§ 4.2) says it.

**Containment.** A disc `(cx, cy, r)` is **inside** a disc `(px, py, pr)` when
`r ≤ pr` and `(cx − px)² + (cy − py)² ≤ (pr − r)²`, computed in the same way. The
builder makes each region's disc inside its parent's, and each node's disc inside its
region's, in the stored values. In these too, the discs of two siblings do not **overlap** (disc
packing, ADR 0017): `(x − x')² + (y − y')² ≥ (r + r')²`, computed in the same way. So it is for
two nodes of one region, and for a node and a child of its region.

**No room.** A centre moves by up to `√2 · 2^-25` when it is rounded to binary32, which is 0.7
pixels at zoom 16, and the builder makes the radius as much smaller. A region or a node of which
nothing is left then has no disc of its own, and no zoom draws it. In `regions.disc` such a region
has the centre of its parent's disc and the radius `2^-149`, the least above 0 in binary32. So have
the regions in it, and no zoom draws the nodes that it holds. Its disc may lie in that of a sibling.

**The covering region.** Each tile names the deepest drawn region (`zmin ≤ z`) whose disc
covers it, or 0 when none does, and holds it, with the lines of its label. It is the "where
you are" of the approved viewer (`design/preview/style/viewer.html`) when nothing in the view
is drawn, and the tile's entities lie under it.

**The bound.** No tile that keeps these rules, with the thresholds of § 3.1, passes the cap.
Discs of radius ρ pixels or more that do not overlap and that meet one tile are at most

`N(ρ) = ⌊ (2/√3) · A / (2ρ)² + P / (4ρ) + 1 ⌋`, with `A = 256² + 1024ρ + πρ²` and
`P = 1024 + 2πρ`:

shrink each to a disc of radius ρ inside it that still meets the tile; the centres are then
2ρ or more apart, in the tile grown by ρ on every side, whose area is `A` and perimeter `P`,
and so many points fit there at most (Groemer, Math. Z. 73, 1960). A region that holds
another entity of the tile is open, so its radius is 12 pixels or more; and of two drawn
regions, one in the other, the inner has at most 9/10 of the radius. So of the regions with a
radius from `a` up to, not including, `a · 10/9`, none holds another, and there are at most
`N(a)`: the depth of the tree does not count, only how often 12 pixels grow by a ninth up to
the 2^24 of the map at zoom 16.

| In a tile | At most | Bytes of each | Bytes |
|---|---|---|---|
| entities that hold no other one of the tile: nodes, at the worst, of 2 pixels each | `N(2)` = 5,008 | 36, and a name of 4 + 128 | 841,344 |
| regions that hold one, and the covering region | the sum of `N(12 · (10/9)^i)` over 135 steps, 1,551, and 1 | 31 | 48,112 |
| lines of regions, whose radius is from 16 (one line and the count with 2 pixels on each side, in the disc) up to 330 at one of the quarters of the tile, so from 16 / 2^¼ up to 330 · √2 at its zoom | the sum of `N(16 / 2^¼ · (10/9)^i)` over 34 steps, 1,049 regions | 13 a line, and its text: at most 96, and as many bytes as it has pixels across | 143,718 |
| the header, those of the blocks, the padding | | | 277 |
| together | | | 1,033,451 |

The cap is 1,048,576. (A test computes the table from the widths of the columns.) The room under
it is 15,125 bytes: two bytes more a node and three a region. The largest
tiles of real graphs are far below: 1,827 entities and 42 KB of gzip for a leaf of 118,264
nodes, 599 to 1,374 entities on four other graphs (a prototype of the layout, ADR 0043).

### 3.6 What ties tiles to the arrays

The whole-file check (§ 2.4) refuses a map where:

- a region of a tile has another disc, node count, kind or depth than the arrays give;
- a region is grey (§ 3.2) and none of kind aggregate, other or ungrouped holds it or is it, or
  the reverse; two regions in one child of the root, neither of them grey, have two colours; or a
  node has another colour than its region;
- the `z_nodes` of a region is not the least `zmin` of the nodes of the tiles that lie in it, at
  any depth, or 255 where there is none;
- a tile's node has another place or degree than the arrays give (§ 5.3), or is not among
  those that its region holds outside its children (§ 5.5); or its `z_below` is not its `z_on`, and
  it is not the main node of its region by `regions.main` (§ 3.4);
- the `z_off` of a region is not the least of the three quarters of § 3.4, or 255 where that is
  past 80;
- the layout is `nested-discs`, and one of these holds: a region's disc is not inside its
  parent's, or a node's not inside its region's; a tile draws a region that is never drawn
  (§ 3.1), or an entity whose `zmin` is not what § 3.1 gives; a region that is drawn, with a
  `zmin` of at most 16, is in no tile; the discs of two entities of a tile overlap (§ 3.5), and
  neither entity is in the other; or an entity of a tile is not in the covering region of that,
  whose disc its own then overlaps;
- the layout is `nested-discs`, and `region_px` or `node_px` is less than 1. So few discs have
  room beside each other in a tile, and the check compares each with few others;
- the layout is of another kind, and a tile's covering region is not 0;
- **a tile is missing, or too many**: a tile that would hold an entity or a line that begins at
  its zoom is not in the file or does not hold it, or nothing begins in a tile of a zoom above 0;
- **a tile is not what the nearest one above it says** (§ 3.5): of the entities of that one, it
  lacks one whose disc meets it and does not cover it, or it has one more that does not begin in
  it; its covering region is not the deepest region of the two tiles that covers it; or its
  lines of a region of that one are not those of that one that have not ended, and after them
  those that begin in it;
- a `z_on`, a `z_below` or a `z_top` is a quarter after that of the closest view (§ 3.1);
- an entity, or a line of its label, begins at a zoom above 0 at which the entity has a radius of
  1,024 pixels or more. At the thresholds of § 3.1 none has half of that, and the check then
  looks for each thing in at most 81 tiles;
- the nodes that no tile holds are not `undrawn_nodes`;
- the same entity has two different records in two tiles, or the same line of a region two
  different texts or first quarters.

So a map that passes holds each drawn thing in every tile where it belongs, and shows nothing
too early, too late or too small. What it cannot tell is whether other labels should have been
chosen (§ 2.4). At the thresholds of § 3.1 it finds every overlap of two drawn discs: where the
later of the two begins, it covers no tile. So a tile holds it, and the other is in that tile too
or covers it.

### 3.7 Edges

A tile holds no edges, at any zoom. A viewer draws the links between regions and between
nodes from the arrays of § 5.3, by the rule of § 3.8, and no zoom of a line is stored. The
figures the caption shows are the file's measures (§ 5.3), inside, out of and between regions,
and the links of a selected node are its whole adjacency list.

A click on a name of a region's label leads to that member: `regions.main` has its place in
the map (§ 5.3).

### 3.8 The lines of a view

Which links a view shows, and as what, follows from the arrays and the zoom alone (ADR 0040): two
programs that draw one map draw the same lines. This section has the rule step by step, with its
arithmetic. The file holds no result of it.

**Arithmetic.** Discs are the binary32 values of `regions.disc`, and a node is the point that
`positions` gives. All else is in binary64, each operation one IEEE 754 operation rounded to
nearest, in the order written here, a sum from its first term to its last. There are the four
operations and square roots only. The **scale** `k` of a view at zoom `z` is `256 · 2^z`, the
pixels of one unit of the map. The rule gives each line the scale from which it is there, never a
zoom, so that no logarithm decides anything. `π` is 3.141592653589793.

**The measure that counts.** The order, the coupling and the width go by one measure: the main
one, or `pairs` when a `least` of the main one is below 0, or when its kind or type is one that
the reader does not know. The **amount** of a pair of things is that of this measure between them,
both directions added, for a `float64` rounded once more. Of a link in `pairs` it is 1, and 2
where `adjacency.dir` is 3.

**The members of a region** are what is drawn in it: each region but the two kinds that are never
drawn (§ 3.1), and each node, of which it is the nearest drawn region that holds it. For the root it is the
regions that no drawn region holds. They are its children, and in the place of a child that is
never drawn what that holds. A region of which every member is a node is a **leaf**. The members
are numbered: the regions by id, then the nodes by map position.

**The pairs of a region** are its members, two by two, that a pair of the graph joins, each
written `(a, b)` with `a` before `b`. Their amounts are

- between two children of one region, in the matrix of that;
- between two other regions, in the outer row of the one that lies deeper in the tree;
- of a node, in its row of the adjacency: with another node, or added up over the nodes of the
  region that is the other member.

What joins two members in two children of one region that are both never drawn has no row in the
file. It is no pair, and counts as left out. A region has **no pairs at all**

- where a matrix that they need is empty, since a region has more than 65,535 children;
- where it has more than **262,145** members, a node with 262,144 others that it is joined to:
  `regions.nodes` says it, before anything of these members is read;
- where more than **262,144** entries of `matrix.pairs`, of the outer rows and of the adjacency
  would have to be read for them.

What is in such a region can have lines.

**A region is open** from the scale `open` on, when its members are large enough to carry lines.
With `m` its members and `r` its radius, that is

`own = (c · √(2 · m)) / r`, with `c = 6` for a leaf and 14 for any other region,

and `open` is the larger of `own` and the `open` of the nearest drawn region around it. Members
that fill half of the area have then a mean radius of `c` pixels. A region that is not open is
closed. The root is open from its own scale on, as any other.

**The length of a pair.** `d² = dx · dx + dy · dy`, where `dx` and `dy` are the differences of the
two centres. The length `l` is `√d²`, less the radius of `a` where that is a region, less that of
`b` where that is one, and at least 0. The radius of a node is not in the arrays, and on the
screen it is at most 14 pixels.

**The order of a region.**

1. The *coupling* of a pair is its amount over the amount that the same volumes would have at
   random. The volume of a region is `2 · internal + external`, or `2 · internal + out + in`; that
   of a node among regions is the sum of the amounts of its links. A volume that is less than the
   amount of the pair is taken as that amount. The coupling of an amount of 0 is 0; else that of
   `(a, b)` with amount `w` is above that of `(a', b')` with `w'` when
   `w · v'_a · v'_b > w' · v_a · v_b`. The products are exact, those of binary64 values too: no
   quotient is made.
2. Take the pairs by coupling, the largest first; in a leaf by amount. Of equals the one with the
   smaller `d²` comes first, then the one with the lower `a`, then the lower `b`. Each pair that
   joins two members which the pairs before it have not joined, directly or by others, is in the
   **forest**.
3. The order is: the pairs of the forest, then the others; in each of the two the larger amount
   first, and of equals as in step 2.
4. In a leaf, go through the pairs in this order: a pair of which one member has **105** lines
   already is *over*, and any other is a line of both. A pair that is over has no line at any
   zoom.

**From which scale a line is there.** For the pairs in this order, but for those that are over,
let `L_i` be the sum of the lengths of the first `i`. The line of pair `i` has room from

`room_i = (g · L_i) / (π · (r · r))`, with `g = 12` for a leaf and 24 for any other region:

from there on the lines up to it are together at most as long as the area of the region divided by
`g` pixels. It is there **from** the largest of `room_i`, the `open` of the region, and the scales
at which its two members are drawn. For a region that is `256 · 2^zmin` (§ 3.1); a node says its
`zmin` in its tile. A program can raise `g`, the 24 and the 12 together, by one factor for the
whole map.

**From a band to its links.** The line of a pair of a region that is no leaf is a **band**. It
gives way to the links that it stands for, all at once, where these have room at 12 pixels. With
`n_i` the amount of band `i` in `pairs`, `L` the last `L_i`, that of all pairs of the region, and

`F_i = L + Σ_{j ≤ i} (n_j · √d²_j − l_j)`, the terms added to `L` one by one, from `j = 1` on,

band `i` is there **until** the largest of its own first scale, `(12 · F_i) / (π · (r · r))`, and
the `open` of its members and of every drawn region in them. So each link is counted as long as
the way between the two centres. From that scale on each of its links is a line, as soon as its
two nodes are drawn; the 105 and the room do not count for it. Two kinds of band never give way:

- one of which the two members hold more than **16,384** nodes together: where all in them is
  open, the two are at least 2,100 pixels wide side by side;
- one of which a member is, or holds, a region that has no pairs because of the bounds above: not
  every link of it could be read.

So each link of the graph has **one mark** at every scale: a line of its own, a band, or none, and
then it is inside a closed region or left out. In a view, the marks are the lines with both ends
in it: a disc, or for a node its point, that meets the view; a region of one node counts here as
that node. Nothing else depends on the view. So a pan changes no line, and going closer takes none
away but a band, for its links.

**Each end of a line is on something that is drawn**: a node, or the outline of a region. A
subcommunity keeps its outline for that (§ 3.4). A region of one node has none from the zoom of
its node on, and the line goes on to the node.

**The links of one thing** (a region or a node under a pointer, or selected) are all of them, also
those with no line at rest, each added to one of its **ends**:

- of a region: the other members of its pairs in the region around it, and each region of its outer
  row that is not one of these members;
- of a node: for each neighbour, going down from the root, the first region that holds the neighbour
  and not the node, and that is closed or does not meet the view; where there is none, the
  neighbour itself.

The amounts of the ends add up to what crosses the edge of the region, or to all links of the
node. Some can be missing, and a program says how much that is:

- of a region, the links to a node that lies beside a region around it, in no child; the pairs that
  no row says, or that are too many (above); and an outer row of more than 262,144 entries, whole;
- of a node, where some of its neighbours are ends themselves and members of a region with more
  than 262,145: only the 105 strongest links to such neighbours are listed, of equals the ones
  first in the row.

An end that meets the view and is drawn has a line, whatever the room. Its bow is that of the
pair, 0.12 for a link between two nodes, and 0.04 for any other end. Around a node the first 105
by amount are whole, of equals the nearer ones, and each other end has a dash, from its own side.
An end that is outside the view, or not drawn yet, has no line.

The links of a node are read when it has at most **262,144**. A node past this bound has no line
of its own: its region has none either, no band over it gives way, and what the program says is
its degree, which the tile has.

A pair of two nodes in a region that is no leaf is its own link: it has a line from its first scale
on, and no scale until which it is there.

**A dash.** Of a pair that is over, a member with no other link in the graph shows a dash of 6
pixels from its edge toward the other, from the `open` of the leaf on.

**A loop** that the graph kept (`adjacency.loops`) is a small ring beside its node, from the `open`
of the region around it on, as soon as the node is drawn. It joins no two things: it has no line.

**The form of a line** is that of a curve with one control point, from the centre of `a` to the
centre of `b`, of which one sees what is outside the discs of the two: that of a node, or of a
region of one node, has at most 14 pixels. With `(dx, dy)` the way
from `(ax, ay)` to `(bx, by)`, the control point `(cx, cy)` is `(ax + bx) / 2 − 2 · s · dy` and
`(ay + by) / 2 + 2 · s · dx`. So the curve goes as far as `s` times the way from the straight line,
to the right of it on the screen where `s` is above 0.

- A link between two nodes has `s = 0.12`.
- A band has that of 0.12, −0.12, 0.04, −0.04, 0.20 and −0.20 with the least
  `125 · h + 1400 · |s|`, the first of equals. That is the part of the band over discs that it only
  crosses, plus 0.35 times the bow, in whole numbers: `1400 · |s|` is 168, 56 or 280. `h` says how
  many of 32 points of the curve are in the disc of another region among the members, with the
  square of the distance to its centre below `r · r`. The points are those at `t = (2j + 1) / 64`
  for `j` from 0 to 31: `(1 − t) · (1 − t) · ax + 2 · t · (1 − t) · cx + t · t · bx`, and the same
  in `y`.

**The ends and the order.** In a graph with directions each line has an arrowhead at the end that
receives more, in the measure that counts, and at both ends when the smaller of the two amounts is
at least half of the larger. In one without, a line with a region at one of its ends has a dot at
both when it is 2.5 pixels wide or more. The lines are drawn by the depth of their region, those of
the root first, and the links whose band gave way after all others. Of one depth they go from the
least ink to the most, and of equals from the thin to the wide: so where two cross, one sees the
stronger.

**Width and ink** decide nothing of the above, so a program can compute them as it likes. With `w`
the amount, and `least` and `most` the smallest and the largest amount of the measure that counts,
of `between_regions` and `between_nodes` together:

- the width is `1.5 + top · ((w − least) / (most − least))^¼` pixels, where `top` is 0.8 for each
  power of ten from `least` to `most`, at most 4.5, and 4.5 where `least` is 0; and 1.5 where the
  two are equal;
- the strength is `(√w − √w₀) / (√w₁ − √w₀)`, with `w₀` and `w₁` the smallest and the largest
  amount of the pairs of the region, or for a link whose band gave way those of `between_nodes`.
  The ink is 25 % at a strength of 0 and 90 % at 1, and 55 % where all are equal.

**The three amounts.** A view says how much of the measure it shows, in the main measure. Take the
root, and the open regions that meet the view, and of each the members that meet it: a region by its disc, a
node by its centre, and so does a region of one node. A member that is not drawn yet is one of
them, and closed. Then

- **inside closed regions** is the `internal` of each such member that is a closed region, added
  up;
- **drawn** is the amount of each pair of such members, of one region, that has a line there;
  where a band gave way, of each of its links between two nodes that meet the view, with both of
  them drawn;
- **left out** is that of the other such pairs, and links. A region with two such members or more
  may have pairs that no row says (above), or no pairs at all: there all the rest of what is in it
  is left out too, wherever it is, its own `internal` less those of its members and less its pairs.
  A region with more than 262,145 members counts as one with two in the view. In a `float64` measure
  such a rest is 0 when it is at most 10⁻⁹ of that `internal`: it is the rounding of the sums.

The root counts also while it is closed, when the whole map is so small that no line has room. A
reader sees its members then, so what joins them is not inside something closed: none of these pairs
has a line, and all of them are left out. A program says that one has to zoom in to see them.

A link belongs to one of the three, or an end of it is outside the view. When the whole map is in
the view they add up to the `internal` of the root, less the loops of the nodes that no closed
region holds, but for those of a region of which the rest is left out.

**The most tightly coupled pairs** of a region are its pairs by coupling, as in step 2 of its
order, but only those with at least the amount of the middle one: of `p` pairs by amount, the
largest first, that is number `⌈p / 2⌉`. The coupling of a light pair says little.

## 4. The tile payload

A tile is stored gzip. Its payload — what the gzip decodes to — is at most the cap.

### 4.1 Header

```
offset  size  field
0       4     magic                 "EGMT"
4       2     major version         0
6       2     minor version         2, the number of the format (§ 8)
8       1     z                     0 … 16
9       3     reserved
12      4     x                     below 2^z
16      4     y                     below 2^z
20      4     cover                 the covering region (§ 3.5), or 0
24            blocks, to the end of the payload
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
extra request. Readers skip it. A reader that does not know a block's number skips
the block if bit 31 is clear and refuses the tile if it is set. The blocks of this version
carry bit 31; one of their numbers without it is refused. A block of zero rows is not
written; a missing block holds zero rows.

A body is a sequence of **columns**, one value per row each, every column padded with
zero bytes to `pad8` of its length. The length of a known block is exactly the sum of
its padded columns.

| Tag | Block | Columns, in order |
|---|---|---|
| `0x80000001` | regions | `id` u32, `x` f32, `y` f32, `r` f32, `nodes` u64, `kind` u8, `colour` u8, `depth` u8, `zmin` u8, `z_nodes` u8, `z_top` u8, `z_off` u8 |
| `0x80000002` | nodes | `id` u32, `region` u32, `x` f32, `y` f32, `r` f32, `name` u32, `degree` u64, `colour` u8, `zmin` u8, `z_on` u8, `z_below` u8 |
| `0x80000003` | lines | `region` u32, `text` u32, `z_on` u8 |
| `0x80000004` | strings | `end` u32 (one per string: the end of its bytes), then the UTF-8 bytes of all strings, one after the other |

`name` and `text` are indexes into the strings. A line is one of a region's label (§ 3.4):
`region` is the row of its region in this tile's regions, from 0, and the lines of one region
follow each other from the top down. § 3.5 says which lines a tile holds.

`zmin` and `z_nodes` are whole zooms, and the others quarters of one, from 0 to 80 (§ 3.4).
`z_nodes` is the zoom from which the first of the nodes that a region holds, at any depth, is
drawn; `z_top` the quarter from which its label stands at the top of its disc, and `z_off` that from
which the label is off. `z_on` is the quarter from which a name or a line is on, and `z_below` that
from which the name of a node stands below its disc: until then it is on a box. Of a region and a
node, 255 is for what never comes. All these are the same in every tile of the entity, also in one
of a lower zoom.

Columns are aligned to 8 bytes within the body, and the header and block headers are
multiples of 8, so a JavaScript reader can view each column of the inflated payload as a
typed array without a copy.

### 4.3 Rules

A reader refuses a tile that breaks any of these; a writer refuses to write one.

1. The header: magic, version 0.2 (another is a map of another version: refused as such, §
   8), zero reserved bytes, `z ≤ 16`, `x` and `y` below `2^z`; `cover` is 0 or the id of a
   region of the tile.
2. The framing of § 4.2: block numbers from 1 and increasing, known lengths exact,
   padding zero, rows ≥ 1, string ends not decreasing and the last equal to the bytes'
   length, every string UTF-8.
3. Regions: ids increasing strictly and ≥ 1; `kind` is not 5, the
   root's; `colour` ≤ 5; `depth ≥ 1`; `zmin ≤ z`; `nodes ≥ 1`; `z_nodes` at most 16, or 255;
   `z_top` from `4 · zmin` to 80, or 255; `z_off` at most 80, or 255, and more than `z_top` where
   that is not 255.
4. Nodes: ids increasing strictly; `region ≥ 1`; `colour` ≤ 5; `zmin ≤ z`; `name` a
   string of the tile, of at most 128 bytes; `z_on` from `4 · zmin` to 80, or 255; `z_below` from
   `z_on` to 80, or 255.
5. Lines: `region` a row of the tile's regions, not decreasing, at most three times the same;
   `text` a string of the tile, of at most 24 characters; `z_on` from `4 · zmin` of the region
   to `4z + 1`, and below its `z_off`, not decreasing within a region. A region whose `z_off` is
   `4z − 2` or less has none.
6. Strings: increasing strictly in byte order, so each string once.
7. Geometry: `x` and `y` in `[0, 1]`, `0 < r ≤ 1`, and the disc meets the tile; the disc of
   the covering region covers it, and no other does (§ 3.5).

The bytes of a tile are a function of its content: the only freedom is the optional blocks
that a later writer may add after the known ones.

## 5. Arrays

### 5.1 The section table

The section table starts right after the root directory, at `127 + root length`, and
ends at or before byte 16384, so the first request of a viewer holds it.

```
offset  size  field
0       8     magic            "EGMAPTBL"
8       2     major version    0
10      2     minor version    2, the number of the format (§ 8)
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
map; another version is a map of another version (§ 8). A reader ignores arrays whose names it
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

### 5.3 The arrays

**The region table**, one value per region by id (`regions` values each; three of
`regions.disc` and of `regions.main`), required in every map, but for `regions.main`: a full
map with nodes has it, and no other:

| Name | Element | Values |
|---|---|---|
| `regions.parent` | u32 | the parent's id; 0 for the root |
| `regions.kind` | u8 | the kind code of § 3.2 |
| `regions.nodes` | u64 | its nodes, exactly; the root's is `nodes` |
| `regions.merged` | u32 | for an aggregate or other, how many regions were merged into it, those merged into an aggregate inside it counted one by one; 0 otherwise |
| `regions.partner` | u32 | the sibling with the largest amount of the main measure between the two, both directions added exactly, the lowest id of equals (the glyph's tick); 0 when no pair joins it to a sibling. Also where the parent has too many children for the matrix |
| `regions.disc` | f32 | its disc: `x`, `y`, then the radius. So a line can end at a region that no loaded tile holds |
| `regions.main` | u32 | its main members, the first first: their map positions (§ 5.5), and 4294967295 in each place without one |

The rules:

- `parent[0] = 0` and `kind[0]` is root; for every other id, `parent < id`, the parents
  never decrease along the ids, the kind is not root, and a region has at most the node
  count of the sibling before it;
- the tree is at most 255 deep below the root; a super region's parent is the root, a super
  region or an aggregate; kind other only in a summary map; the kinds are those that § 3.2 allows
  together;
- `nodes ≥ 1` below the root, `merged ≥ 1` exactly for aggregate and other, and
  `partner` 0 or a sibling (another region with the same parent); the root's `partner`
  is 0;
- the children's `nodes` add up to at most their parent's, and those of the root to all of its
  own (§ 3.3);
- a disc has its centre in `[0, 1]²` and a radius above 0 and at most 1. The root's is
  `(0.5, 0.5, 0.5)`, the largest in the map's square: nothing draws it, and it gives the root an area
  as every other region has one. In a layout of `nested-discs` each disc is inside its
  parent's (§ 3.5, which also says the disc of a region that has no room for one), and in every
  layout a tile that draws a region has the same disc.

**Main members** name a region that has no name of its own (ADR 0043): its most connected
nodes, as far as chance does not explain their degree. A region of kind aggregate, other or
ungrouped has none. For any other, the root too, let `n` be its nodes and `S` the sum of
their degrees (`degree`, § 3.3). If as many links fell on the nodes at random, a degree would
follow Poisson's law with the mean `λ = S / n`. A node of degree `d` **stands out** when fewer
than one of the `n` nodes would then have that degree or more. With `t(i) = λ^i / i!`, that is
`(n − 1) · Σ_{i ≥ d} t(i) < Σ_{i < d} t(i)`; divided by `t(d)`, no power and no exponential is
left. The order of the steps is part of the format, so that every machine and every program
finds the same members. `S`, `n` and `d` are integers; the rest is in binary64, each operation
rounded to nearest:

1. If `d · n < S`, exactly, it does not stand out: its degree is below the mean.
2. `λ = S / n`, both first rounded to binary64.
3. `u = 1`, `t = 1`; for `i = d + 1, d + 2, …`: `t = (t · λ) / i`, and `u = u + t`, until that
   leaves `u` as it is.
4. `w = (n − 1) · u`.
5. `l = 0`, `t = 1`; for `i = d, d − 1, …, 1`: `t = (t · i) / λ`, and `l = l + t`. It stands
   out as soon as `l > w`. When an addition leaves `l` as it is, or after `i = 1`, it does
   not.

Nothing overflows. In step 3, `λ ≤ d`, so no `t` is above 1, and it ends after about
`9 · √d` additions, and 20 more, at the most: `u < 2^20` and `w < 2^52`. In step 5, a `t` is at most
`d / λ ≤ n` times the one before, which was at most `l ≤ w`: all stays below 2^85. So a value
that is not finite means a wrong input, and no rule needs one.

The main members are, of the region's nodes by degree, the highest first, and of equals the
lower node id first, those at the head that stand out and have at least a tenth of the degree
of the first (`10 · d ≥ d₁`), three at most.

**Region names**, optional, the two together, required when a region is a group. They are for
a name that a user gives: a column, a grouping. A map whose regions have none has no such
array; the names of its labels follow from the main members.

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
hexadecimal. A label (§ 3.4) has the short form of the name.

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
| `between_regions` | the least and the largest amount between two regions, over the entries of `matrix.pairs` and of `outer.regions`; `null` when there is no entry |
| `between_nodes` | the least and the largest amount between two nodes, over the links; `null` when there is no link, and in a summary map |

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
5.5). A sum that overflows its type, or is not finite, also with its two directions added, is
no measure: a writer leaves it out and says so, naming the column. A `sum` may be negative.

**The least and the largest amount** are in the metadata so that a reader has the scale of
its lines before it reads an array. Each of the two keys is `null` or an object with `least`
and `most`, `least` not above `most`: decimal strings of the integer, without the scale (§
2.2), or numbers for `float64`. On a directed graph an amount between two is that of both
directions added, for a `float64` rounded once more. A `least` below 0 says that the sizes
of the amounts are no order: a reader orders by `pairs` (ADR 0040).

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
| `measures.<name>.outer` | undirected | that of `outer.regions` | of the pairs between the region of the row and the region of the entry |
| `measures.<name>.outer.out`, `measures.<name>.outer.in` | directed | that of `outer.regions` | of the pairs from the region of the row to that of the entry; from that of the entry to that of the row |
| `measures.<name>.links` | undirected | that of `adjacency.targets` | of the pair of the node and its neighbour |
| `measures.<name>.links.out`, `measures.<name>.links.in` | directed | that of `adjacency.targets` | of the pair from the node to its neighbour; from the neighbour to the node |

What is inside a region is never part of its `external`, `out` or `in`. The region arrays
are required for every measure, the arrays of the matrix and of the outer rows exactly when
the map has `matrix.pairs` and `outer.regions`, and those of the links in a full map with
nodes for the main measure alone, unless it is `pairs`: `adjacency.dir` says the same of
those. The whole-file check refuses a map where, adding integers and decimals exactly:

- an array of a measure is missing, is of the other direction, or has another count or
  element than its type's; there are links of another measure than the main one, or of
  `pairs`; or an amount has too many digits (§ 1);
- the root's `external`, `out` or `in` is not 0, or its `internal` of `pairs` is not the
  section table's `edges`;
- an amount of `events` is below that of `pairs` in the same place, or an entry of
  `matrix.pairs` or of `outer.regions` has no pair (`pairs` 0, both directions added);
- the children of a region hold all its nodes (their `nodes` add up to its own), and for
  a type other than `float64` one of these does not hold, with `c` its children:
  - undirected: `2·internal + external = Σ_c (2·internal + external)`;
  - directed: `internal + out = Σ_c (internal + out)`, and the same with `in`;
  - in a full map: `internal = Σ_c internal` plus the amounts of its matrix, both
    directions;
- the children hold fewer nodes, and in `pairs` or `events` a sum on the right is larger
  than the left side;
- in a full map, for a type other than `float64`, **the rows of a region do not add up to
  what crosses its edge**: its amounts in the matrix of its parent and in its outer row
  together are its `external`, or in each direction its `out` and its `in`. This is exact
  for a region where the children of every region around it hold all its nodes, and whose
  parent has at most 65,535 children. For any other region some pairs go where no
  row says it: there the rows have at most as much, checked for `pairs` and `events`, and
  the check says of how many regions this holds;
- in a full map, for such a type, **the outer rows of the children of a region do not add up
  to its own amounts**: the amounts of its children to a region `g`, added, are its own
  amount to `g`, from its outer row or from the matrix of its parent. Checked for a region
  whose children hold all its nodes and whose parent has at most 65,535 children;
- in a full map whose main measure is not `float64`, `regions.partner` of a child of a parent
  of at most 65,535 children is not the sibling that the matrix gives;
- `between_regions` or `between_nodes` is not the least and the largest amount that the
  arrays give, in any type; for `between_nodes` of a measure without links, only that it is
  `null` exactly when no pair joins two nodes;
- a link has other amounts from its two ends, in any type: `links` of (`u`, `v`) is that
  of (`v`, `u`), and `links.out` of the one is `links.in` of the other;
- a link has an amount for a pair that is not there, or no event for one that is: a pair of
  `links.out` is there when `adjacency.dir` is 1 or 3, of `links.in` when it is 2 or 3, and
  every pair of `links`.

A measure whose `kind` or `type` a reader does not know, it leaves out and says so. If it
is the main one, the reader shows the first that it knows, and does not use
`regions.partner`. When it knows none, it shows the map with its counts of nodes only.

**Nodes and links**, required in every full map with nodes and in no other map, but for the
last two, which say when they are there. All but `nodes.graph` are in **map order** (§ 5.5):
row `p` is the node at map position `p`, and a neighbour is its map position, a plain u32.
So the region of a neighbour follows from `regions.first` and `regions.nodes` with no other
read, and the rows of a region are one run of bytes.

| Name | Element | Count | Values |
|---|---|---|---|
| `positions` | f32 | `2 · nodes` | `x` then `y` of each node, in `[0, 1]` |
| `adjacency.offsets` | u64 | `nodes + 1` | where each node's neighbours start in `adjacency.targets`; from 0, not decreasing, ending at its count |
| `adjacency.targets` | u32 | any | each node's neighbours in the undirected projection, increasing strictly, below `nodes`, never the node itself |
| `adjacency.dir` | u8 | that of `adjacency.targets` | in a map of a directed graph and in no other: 1 the pair leaves the node, 2 it enters it, 3 both |
| `adjacency.loops` | u32 | 1 or more | the nodes with a kept loop, increasing strictly; there exactly when a node has one, so that a map without it has none |
| `nodes.graph` | u32 | `nodes` | in a map of a view and in no other: the id in `source.graph` of each node id of the map; increasing strictly, below `source.nodes` |

An entry of `adjacency.targets` is a **link**: one for each two nodes that a pair of the
graph joins, from each of its two ends. `adjacency.dir` and the `links` arrays of the main
measure say of a link what it is in each direction. Other edge attributes, such as dates,
come from the live engine, not from the file.

A full map has `nodes.graph` exactly when `source.view` is not `null`. A view can leave
nodes out, so a map of one numbers its nodes from 0, in the graph's order: every per-node
array then has one value per node of the map. A node id that leaves the map (a selection,
a question to the graph) is always the graph's: a reader translates it first.

The whole-file check refuses a map where:

- a list breaks a rule of the table, or a value of `adjacency.dir` is none of the three;
- the two ends of a link disagree: `v` is a neighbour of `u` and `u` none of `v`, or a link
  is not 2 from one end where it is 1 from the other, or 3 from both;
- the pairs of the links and the loops together are not the section table's `edges`: a link
  is one pair, and two where its direction is 3;
- a tile draws a node at another place than its `positions`, or with another `degree` than
  its number of neighbours, and 2 more for a loop;
- `regions.main` is not what these degrees give, by the steps above.

`MapReader::verify` compares the two ends of the links, the nodes of the tiles with the
arrays, `regions.main` with the degrees, and the outer rows of a region with those of its
children by sums of hashes, one pass an array. A file crafted against its fixed mixes can
pass; the harm of such a file is a map whose parts say different things. `tools/egmap.py`
compares them exactly.

**The regions that pairs join**, required in every full map with nodes, with their arrays of
every measure. Two regions of one parent are **siblings**: what joins them is in the matrix,
once for the two (the connections panel, #20). A region is also joined to regions outside
its parent: its **outer row** has its amount to each sibling of each region around it, that
is of its parent, of the parent's parent and so on. The two together say where all that
crosses a region's edge goes, at the level where the two ways part (ADR 0040); without the
second, below the first levels of a social graph a selected region could name only 5 to 33 %
of its links (#69). A child of the root has an empty outer row.

| Name | Element | Count | Values |
|---|---|---|---|
| `matrix.offsets` | u64 | `regions + 1` | where each region's pairs start in `matrix.pairs`; from 0, not decreasing, ending at its count |
| `matrix.pairs` | u32 | any | the pairs of a parent's children that a pair of the graph joins: `(i << 16) | j`, the children's ranks, `1 ≤ i < j ≤` its number of children, increasing strictly within a parent |
| `outer.offsets` | u64 | `regions + 1` | where each region's row starts in `outer.regions`; from 0, not decreasing, ending at its count |
| `outer.regions` | u32 | any | the ids of the siblings of the regions around the region that a pair of the graph joins to it, increasing strictly: those of the regions nearest to the root come first |

A child of rank `i` of parent `p` is region `first(p) + i − 1`, where `first(p)` is the
first id above 0 whose parent is `p` (the root's own `parent` is 0 too); its rank, name,
measures and kind are in the arrays above, so the panel names every row, also of children
that no loaded tile holds. Ranks fit 16 bits: #63 bounds a parent to 64 children, and a
parent of more than 65,535 children has no pairs in the matrix (refused); the rules above
that need its matrix do not hold for it. An outer row names such children as it names any
other region.

The rows are from the inside outwards only: no row of a region lists the smaller regions
inside its siblings, and their own rows have the amounts. With gzip the outer rows take 0.4
to 12.8 MB on the six graphs of ADR 0040, and the matrices 11.2 MB on lj (1.3% of its map;
8.5 MB on orkut), with the largest parent's block at 11.9 KB
(`9f0476a5d069:lab/m1-06-edge-rendering/results/overview_lj.json`).

**No zoom of a line is stored.** From which zoom a link or a band shows is the viewer's to
compute, from the amounts and the discs, by § 3.8 (ADR 0043).

Search arrays (`search.*`) are #70's; attribute summaries (`attributes.*`) are optional
and come with #79.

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
holds outside its children.

`positions`, `adjacency.*` (§ 5.3) and the values of the layers (§ 5.6) are in map order, and
so are selections as intervals and member tables: what one region needs is one run of bytes.
A tile, `search.*` and the address of a view (its URL) give a node by the graph's id, the only
name of a node that leaves the map. `order.inverse` takes it to its position, one more chunk
to read, and `order.map` gives it back.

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
metadata key `time`, whose keys are not defined yet: a reader leaves both out of
what it shows. Buckets are half-open.

## 6. What a view shows

A **view** is at a zoom `z`, whole or not, from 0 to the closest view (§ 3.1). It shows:

1. the tiles of zoom `k = min(⌊z + ½⌋, the deepest zoom)` that it meets, each as it is in the
   file, or from the nearest tile above it (§ 3.5);
2. the entities of these tiles, each once, by its id. The disc of one with `zmin = k` comes in
   from `k − ½` to `k`;
3. the labels of quarter `q = ⌊4z⌋` (§ 3.4): the lines of a region with `z_on ≤ q`, and its count
   under them, while `q` is before its `z_off`, at the top of its disc from `z_top` on and at the
   centre before; the name of a node from its `z_on` on, below its disc from `z_below` on, and
   before that above the discs, on a filled box;
4. the lines of § 3.8 that are there at its zoom and have both ends in it.

So these hold in every view of a map that a writer made by § 3, and the builder's tests read
the maps back and check them at each quarter and between two:

- an entity drawn at one zoom is drawn at every deeper one (§ 3.1), and a line that is on stays
  on until the end of its region;
- between what two labels draw are 2 pixels or more, and none stands in two places;
- a name below its node covers the disc of no other, and no box comes nearer than half the radius to
  the centre of a disc of another region, or covers a node of its own that has its name; and a
  region of which one node has its name has that of its main node.

## 7. Summary maps

A map built with `reveal="summary"` (#196) has `summary k ≥ 1`
in its section table, and:

- no node entities in any tile, and no array of nodes or links: `nodes.graph`,
  `positions`, `order.*`, `regions.first`, `regions.main`, `adjacency.*`,
  `measures.<name>.links` with every name under it, `layers.<name>.node`,
  `layers.<name>.valid`, `search.*` (readers check both), and `between_nodes` is `null`;
- no name of a node: the line of a label is the name that a user gave the region, or its key
  (§ 3.4), never its main members. Every `z_nodes` is 255;
- regions under `k` nodes merged into an aggregate; pairs below `k` in the matrices
  merged into a region of kind **other**, with totals that still add up. The outer rows
  follow the same rule, or are left out: the matrix and the outer rows are each optional
  there, with their arrays of every measure;
- no identity, key or digest in the metadata (§ 2.2), `attribution` a label only, and
  `k` shown in the caption.

The rules that make these merges, and the test that the summary cannot be undone, are
#196's.

## 8. Versions

The tile payload, the section table and the metadata carry one version, the same in the
three: a major and a minor number.

**Until the freeze** (#273) the major version is 0 and the minor version is the number of the
format, 2 today. It goes up by one with each change after which a writer would not write the
same map: a new array, a field, another meaning. A reader opens its own number and refuses
every other, earlier or later, as **a map of another version**: it names both numbers and the
way, which is to build the map again or to open it with the viewer that came with it, and it
never calls such a file damaged. So that it can, the PMTiles header, the place of the section
table with its first 12 bytes, and the first 8 bytes of a tile keep their form in every
number, and the version is compared before any other rule. A test holds a digest of what a
few maps hold beside the number: a change of the one without the other fails.

**From the freeze on** a minor version adds what an older reader can do without — an optional
block, an array, a metadata key — and readers accept any minor version of their major. A
major version changes what is there; readers refuse it. So a minor version may then add
names to the open lists of the metadata and region kinds (§ 2.2, "Names that a reader does
not know"), for which every reader is made now. The columns of a known block, the values they
may hold and the elements of a known array do not change within a major version: what is new
goes into a new block, a new array or a new name.

## 9. Hostile input

A map file comes from anywhere: a URL, a mail. What bounds a reader's work and memory:

- **No declared size becomes memory before the bytes are there.** A directory's entry count is
  checked against its length (each entry takes at least 4 bytes) before the entries are
  allocated; every region, tile, leaf and array is checked to lie inside the file before it is
  read; a compressed item larger than the cap plus 4 KiB is refused unread (deflate stores
  incompressible data at 5 bytes per 65,535). The whole-file check reads each array forwards, so
  it inflates each chunk a bounded number of times whatever the values point at. It reads each
  tile once, a tile before those below it, and keeps of the at most 16 tiles around it the ids
  of their entities and the discs of their nodes, to compare it with the nearest one (§ 3.6). It
  keeps dense arrays by region, by node and by tile: 96 bytes per region, 12 bytes and a bit per
  node, 16 bytes per tile, and in a map with `matrix.pairs` 128 bytes for each child that one
  parent may have there, at most 65,535; and eleven times the largest chunk, for the arrays that
  it reads side by side. The validator reserves this through the memory budget before it reads a
  tile, so its memory is known from the header and the tables of arrays alone; a smaller budget
  is refused with that size. Beside it, it holds at most 32 MiB: one tile or chunk as it
  decodes, and a leaf directory of each level.
- **Nothing decodes past the cap.** What a writer puts into a tile stays below it by
  arithmetic (§ 3.5); a reader trusts only its own count. One DEFLATE stream cannot exceed a
  ratio of 1,032; the danger is pointers that let entries share bytes: overlapping entries
  in a zip container turned 42 kB into 5.5 GB (Fifield, WOOT'19). Hence at most two levels
  of leaves, run length 1, and tiles and leaves that fill their regions each byte once
  (§ 2.3): reading every tile inflates each byte of the file once, at most 1,032 times its
  size.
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
  | `regions.name.offsets`, `matrix.offsets`, `outer.offsets`, `adjacency.offsets`, two in a row | not decreasing, and at most the count of the array that they point into; a name of at most 1,024 bytes, UTF-8 |
  | `outer.regions` | below `regions`, and of a parent that is around the region of the row |
  | `adjacency.targets`, `adjacency.loops`, `order.map` | below `nodes` |
  | `regions.main` | below `nodes`, or 4294967295, which ends them |
  | `order.inverse` | below `nodes`, and `order.map` there gives the node back, before it stands for that node |
  | `nodes.graph` | below `source.nodes`; the graph has the last word on whether the node is there |
  | `.node` of a `category` | below the number of its kinds, where the bit of `valid` is set |
  | `.hist` and `region.count`, as a height | the largest is the caller's to find: they are not sorted, and may be 0 |
  | A `kind`, or an `element` code | a code to come is no index into a table of names or colours (§ 3.2, § 5.1) |

  A row of the adjacency, of the matrix or of the outer rows can be as long as the array: a
  reader reads it by chunks and stops where its own limit says. One that finds a broken
  value refuses the item as § 1 says, and need not refuse the map.
- **Text is bounded, and is only text.** The strings of a tile and of the metadata are
  within the cap, a region's name within 1,024 bytes, checked from its offsets before the
  bytes are read (§ 5.3). Names, titles, labels, and the keys and values of what a reader
  does not know come from the file's writer: a reader shows them as text, never as
  markup, and may cut them.
- **The fuzz target** `egmap` (`crates/everygraph-format/fuzz`) decodes tile payloads,
  whole files raw and damaged, and files it lays out itself from uncompressed root,
  leaf, tile and array bytes, metadata and second-level tables, so that their rules are
  reached behind gzip's check. A
  payload that decodes must encode back to the same bytes up to the optional blocks it
  skipped.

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
  The arrays of § 5.3 have them, once, in every full map (ADR 0040).
- **The links in map order, as plain u32** (§ 5.3): the neighbours of a region's nodes are one
  run of bytes, and most of them are near in it. By map position the lists take 11 to 72 %
  less than by node id on the six graphs of ADR 0040. A code of the gaps saves 4 to 20 %
  more on most of them and costs 2 % on roads, and a browser would need a decoder.
- **The outer rows name regions by id, not by rank:** an entry is any sibling of any region
  around, whose parent a rank would leave to be found, and a parent may have more children
  than 16 bits number.
- **The arrays of a full map are required, not optional.** What a map leaves out must be said
  somewhere, and a viewer that finds no links cannot tell a map without them from a graph
  without them.
- **The root has a disc** (§ 5.3): the room of the lines in a region is counted from its area,
  the root's too (ADR 0040), and one value for every map needs no rule in a viewer.
- **The least and the largest amounts are texts in the JSON**, the one place where it holds
  amounts: the first frame needs them, before any array, and a JSON parser would round an
  integer above 2^53.
- **Of the regions that cover a tile, only the deepest is in it** (§ 3.5): at deep zooms the
  large regions would otherwise be repeated in every tile inside them. On the lab's tiles
  that rule, without the deepest, dropped 567,871 region records on lj and 496,654 on orkut.
  The deepest is there because a tile must be drawn with no other read: its label, its place,
  its colour and its count.
- **A tile that shows nothing new is not in the file** (§ 3.5, ADR 0018), and the nearest tile
  above it is drawn in its place. That one rule also covers the tiles inside one region: the
  reader finds their covering region in the tile above, from the discs, so they need no rule
  of their own.
- **A tile has no budget and counts nothing that it leaves out** (§ 3.1, ADR 0043). A limit in
  bytes would let the length of the names decide what one sees; the least size of what is
  drawn bounds a tile by arithmetic, and an entity cannot pop.
- **A region that fills the one around it is not drawn** (§ 3.1, ADR 0043). Nine tenths is the largest
  simple share at which the count of § 3.5 stays below the cap: at 15/16 the regions and their
  labels alone could pass what the nodes leave.
- **The quarter at which a label ends is stored** (`z_off`, § 4.2). It depends on the name of the
  region's main node, and that node may be in a tile that a reader has not read, or not in the view.
  With one number for its three reasons a reader needs none of them.
- **A name has two quarters** (`z_on` and `z_below`), not a flag for the main nodes: that the name
  of one stands on a box is a matter of room, and ends. So a name moves once at most, no tile is there
  for the move, and a reader needs no rule to place a name.
- **A box may touch the edge of a node of another region, and never its centre** (§ 3.4). Many
  regions are narrower on the screen than the name of their main node, and must reach over their
  edge to show it. What the rule gives, to compare a later one with, on com-livejournal, web-google
  and roadNet-CA: of the regions at least as wide as that name with what it takes, 88 %, 98 % and
  82 % show it at zoom 8, 95 %, 99.9 % and 93 % at zoom 9, and 99.5 %, 100 % and 99 % at zoom 10.
  For a region that is narrower at the zoom from which its nodes are drawn, the name comes at most
  one quarter after that in half of them on each graph, and at most 4, 3 and 4 quarters after in
  nine of ten.
- **`z_nodes` is stored** (§ 4.2), one byte a region record. The first node of a region may be in
  a tile that a reader has not read, and no array has the radius of a node. Without it a
  reader would end the label and the outline of a region by the nodes that it happens to have.
- **Labels change at quarters of a zoom** (§ 3.4), and `zmin` stays a whole zoom: a disc can come
  in slowly, and a word that is half there cannot be read. Two labels that do not overlap at a
  quarter do not overlap before the next, so no more is stored than one byte.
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
  defined wide now (u16, i32, i64, f64): from the freeze on, a writer that adds an array of
  a new type must not make older readers refuse the file.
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

- **Region colour** (`colour` 0 to 4, § 3.2): the viewer draws a hue family per top-level
  region, derived from `regions.parent` (`design/DECISIONS.md`, "Region colours: a hue
  family per top-level region"; no format change). What the baked `colour` field means
  under that rule is decided by #1124.
- **How `layers.<name>.region.m2` is rounded**, so that its bits follow from the values
  whatever the order and the threads: by #1031.
