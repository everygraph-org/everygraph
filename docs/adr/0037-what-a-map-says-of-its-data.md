# ADR 0037 — What a map says of its data

- **Status:** accepted, partly validated
- **Decision:** § 4 in [DESIGN.md](../DESIGN.md#4-decisions), row D32; it amends
  [ADR 0018](0018-data-tiles.md)
- **Date:** 2026-12-25

## Context

The map is a diagnostic tool for any graph (the owner, 2026-12-24), and shows exact
numbers (promise 3). Until this record, the text of `docs/spec/egmap.md` fitted one case:
a tree of Leiden communities of an undirected graph with one weight. Five things were
missing or wrong:

- `regions.internal`, `regions.volume` and `matrix.weights` held one undirected weight
  without saying what it counts. `adjacency.weight` could be a binary32 value.
- A reader refuses a region kind it does not know, and every kind was a kind of community.
- The whole-file check asked nested discs of every map.
- Nothing said that a map shows a part of its graph.
- A layer had to be a stored result of the graph file.

Files of 1.0 did not exist when this was decided. A name costs nothing before the freeze
(#459) and a major version after it.

**How production formats stay general.** They keep a small fixed set of physical types,
and put the meaning in a description that a reader can check, show, or skip:

| Format | What it does | What we take |
|---|---|---|
| Parquet, Arrow | few physical types; a logical type beside them. A decimal is an unscaled two's-complement integer and a scale (`LogicalTypes.md`, "DECIMAL") | the elements `i128` and `i256`, the type and the scale in the metadata |
| PMTiles, TileJSON 3.0 | the layers of a tileset are described in the metadata (`vector_layers`); a reader ignores a key it does not know but must expose it to the user (TileJSON § 3) | a reader shows what it does not know, it never drops it in silence |
| GeoParquet 1.1 | `edges` says `planar` or `spherical`, because the geometry means another thing; `crs` null means "unknown", but `crs` absent means a default | the layout's kind; and the opposite of its default: `view` is required, so a missing one is an error, not "the whole graph" |
| OME-Zarr 0.4 | an axis has a `type`, one of a few names or a custom one, and a `unit` | open lists of names, with a rule for one that the reader does not know |

## Decision

The names, the elements, the checks and the reader's rules are in `docs/spec/egmap.md`;
this record says what was chosen and why.

1. **Measures are named, directed and exact** (§ 5.3). `measures` in the metadata lists
   what the map counts: `pairs`, `events`, or the `sum` of an edge column. Each has, per
   region, what is inside it and what crosses its edge, and the same per pair of siblings;
   on a directed graph, out and in apart. An amount has the type of a reported sum
   (`graph-semantics.md` § 4.3): an unsigned integer, a decimal of 128 or 256 bits, or,
   for a floating-point column, the exact sum rounded once to binary64 and shown as
   rounded. `regions.internal`, `regions.volume`, `matrix.weights` and `adjacency.weight`
   are gone: a second way to say the same number could only disagree.
   - Leiden's own weights are not a measure. They are fixed-point integers
     (`graph-semantics.md` § 5.5), so for a column of amounts the counts that the map tree
     stores are not amounts.
   - What crosses a region's edge is stored and its volume is derived. A small cut taken
     as the difference of two large rounded volumes has wrong digits; the sum that gives
     the volume loses none of them as long as no amount is negative.
   - *0.1 writes* `pairs` in every map, `events` when some pair repeats, and the `sum` of
     the graph's weight column and of the column the communities were weighted by, when
     there is one. The main measure, which comes first, is the communities' weight, or
     `pairs` when that is not in the file. No amounts per link: they come from the live
     engine.
2. **A region can come from any grouping** (§ 2.2, § 3.2). `source.hierarchy` is an
   **origin**: a result of the engine, a node column, or data from outside. A column and
   data from outside have a digest. A result has none: a result of a view or of a graph
   in memory is stored nowhere (`docs/api-sketch.md` § 2.8), and what a map shows of a
   result is in the map. It has the key of the stored result when there is one. The
   kinds `group` and `ungrouped` (the nodes without a value) have codes. The codes from
   8 are for later kinds, which a reader of 1.0 draws as a group and says so.
   `regions.name.*` holds the names, of at most 1,024 bytes each, since a group is known
   by its value and not by its rank. `regions.communities` is `regions.merged`: an
   aggregate can hold groups.
   - *0.1 writes* the communities only (origin `result`, operation `map`), and
     `regions.name.*` with the automatic names (#69) and the names of a column (#1031).
3. **The file states the kind of its layout** (§ 3.5). `source.layout.kind` is
   `nested-discs`; the checks of containment and of the covering region belong to it.
   `coordinates` is reserved for positions that the user gives. In a map of any other
   kind a reader takes a node's region from its record, never from its place.
   - *0.1 writes* `nested-discs` only.
4. **The file says which view it shows** (§ 2.2). `source.view` is required: `null` for
   the whole graph, or the steps that made the view, in order: windows, edge filters,
   node filters, chosen sets of nodes. An order is needed because a filter on degrees
   reads the view before it. A window names its column and unit, and its ends are
   integers of that unit in decimal strings, so that no parser rounds them. `source`
   describes the graph the view was taken from; every count in the file is the view's. A
   map of a view numbers its own nodes, and `nodes.graph` gives the graph's id of each:
   without it, the per-node arrays would need one value for every node of the graph, or
   could not be read at all. The ids of a view stay inside the file (ADR 0033).
   - *0.1 writes* `null`: views come in 0.2 (#93, #94).
5. **A layer can come from outside** (§ 5.6). A layer's `origin` is the same object as
   the grouping's. The digest of data from outside is the column digest of
   `eg-container.md` § 6 over one value per node, as a column of the `type` that the
   origin names: who holds the values in another type or file converts them to it and
   compares. A layer has a `title` of any text beside its short `<name>`, because an
   array's name has at most 32 bytes of a few characters. `layers.<name>.valid` marks
   the nodes without a value: outside data seldom cover every node, and 0 is a value.
   - A layer of text, or of a boolean, has the type `category`: one byte a node, the place
     of its kind in `legend`, a list of at most 256 texts. A column of more kinds is no
     legend that a person can read, and the writer leaves it out and says so.
   - The bins of a layer of numbers are an array of the layer's type, `layers.<name>.bins`,
     not a part of the JSON: a JSON parser rounds a 64-bit integer or a decimal. `.hist`
     holds the counts bin after bin within a region, for the bins and for the kinds, so
     that the counts of one region, or of the children of one, are one read, and those of
     any union of regions add up exactly.
   - *0.1 writes* layers from results and node columns, and `valid` when a value is
     missing.

**One rule for what a reader does not know** (§ 2.2): it opens the map, leaves the unknown
thing out or shows it by its name, and says so. It refuses only what breaks a rule that it
knows. Every reader checks the metadata when it opens the map, not only the whole-file
check: a wrong scale shows a wrong amount.

**A summary map** leaves out every key and digest, not only the graph's identity: the key
of a result is a hash that the identity enters, so it confirms a candidate graph as well.

## Evidence

Nothing here was measured. The costs are arithmetic, in bytes before gzip, from these
counts:

| | n, nodes | m, pairs | R, regions |
|---|---|---|---|
| LiveJournal | 3,997,962 | 34,681,189 | 238,480 (the product's map tree, FINDINGS, "Bins for the regions Leiden cannot split") |
| Friendster | 65,608,366 | 1,806,067,135 | 4,059,869 (the lab's `rec` tree) |

Sources: `9f0476a5d069:lab/m1-06-edge-rendering/results/overview_lj.json`,
`9f0476a5d069:lab/m1-05-hierarchy-shaping/results/dev/friendster.layout.rec.json` (its
entries are 2m) and `9f0476a5d069:lab/m1-05-hierarchy-shaping/results/dev/friendster.rec.json`.

`S`, the pairs of siblings that some pair joins, was counted on one tree only, the lab's
of LiveJournal: 2,389,484 for 1,637,273 regions, 1.459 a region (`overview_lj.json`). At
that ratio, an extrapolation, S is 348,045 on LiveJournal and 5,925,091 on Friendster. The
bound with at most 64 children is `63/2 · (R − 1)`: 7,512,088 and 127,885,842.

**1. Measures.** One measure of `w` bytes takes `2wR + wS` on an undirected graph and
`3wR + 2wS` on a directed one. Both graphs are undirected, without repeated pairs and
without a weight, so 0.1 writes `pairs` alone: `16R + 8S`, which is what the text took
before for its one weight. The first row is that cost; the others are what the same graphs
would take per measure if they had directions or amounts.

| One measure | LiveJournal: regions + siblings (most) | Friendster: regions + siblings (most) |
|---|---|---|
| `uint64`, undirected: **0.1 writes this one** | 3.8 + 2.8 MB (60.1) | 65.0 + 47.4 MB (1,023) |
| `uint64`, directed | 5.7 + 5.6 MB (120.2) | 97.4 + 94.8 MB (2,046) |
| `decimal128`, directed | 11.4 + 11.1 MB (240.4) | 194.9 + 189.6 MB (4,092) |
| `decimal256`, directed | 22.9 + 22.3 MB (480.8) | 389.7 + 379.2 MB (8,185) |

"Most" is the siblings' part at the bound of S. The amounts per link, which 0.1 does not
write, would take `w · 2m` undirected and `2w · 2m` directed: 0.55 GB (LiveJournal) and
28.9 GB (Friendster) for `uint64` undirected, 2.2 GB and 115.6 GB for `decimal128`
directed. The lab's whole map files were 851 MB and 6.84 GB (ADR 0018).

**2 to 5.** What each adds to the map of the whole graph that 0.1 writes, and what the
reserved part takes when it is used:

| Decision | In a map of 0.1, on both graphs | When used: formula | LiveJournal | Friendster |
|---|---|---|---|---|
| 2. Any grouping | the origin, about 90 bytes of JSON; a kind is one byte as before | names: `8(R + 1)` and their text | 1.9 MB and the text | 32.5 MB and the text |
| 3. Layout's kind | about 20 bytes of JSON | the same | — | — |
| 4. View | about 10 bytes of JSON (`"view":null`) | `nodes.graph`: `4n'` for the n' nodes of the view, at most `4n` | ≤ 16.0 MB | ≤ 262.4 MB |
| 5. Outside layer | none; about 130 bytes of JSON a layer for its origin when used | `valid`: `⌈n / 8⌉` | 0.50 MB | 8.2 MB |

A layer from outside takes what one of a stored result takes: with `float64` values,
`8n + 5 · 8R` (32.0 + 9.5 MB on LiveJournal, 524.9 + 162.4 MB on Friendster).

**Requests.** The arrays of the measures are listed in a second-level table, not in the
first 16 KiB, where the amounts of the regions were before. So a viewer needs one more
range request, for that table (a chunk and its index, under 2 KB for the three measures of
a directed graph: 15 entries of 64 bytes), before its first amount, once for each map it
opens.

Not measured: the size after gzip of any new array, S on the product's trees, the time to
compute the measures of a directed or weighted graph.

## Consequences

- Both readers and the writer are built from the text; the code of the earlier one
  (`regions.internal`, `regions.volume`, `regions.communities`, `matrix.weights`) is gone.
  The second reader, written from the text alone, asked for the rules that it lacked: how a
  number of the metadata is read, how deep it nests, the order of the nodes inside a
  region, and which bytes the second level of leaves fills.
- The map tree (#63) must give the measures of its regions and siblings, not only the
  weights Leiden read. The tile builder (#69) copies them.
- A reader needs the metadata before it can show a number, since the scale is there. It
  needed it before for the thresholds and the "About" text.
- The freeze (#459) decides `adjacency.dir` with the encoding of the adjacency, not the
  amounts of links.
- What a viewer's words for a view, an origin or a group look like is a visible choice
  with a preview of its own; the format only makes them possible.

**Not taken.**

- *A digest of a stored result* (the hash of its sections). It could not be written for a
  view or a graph in memory, and repeats what the file already holds.
- *A free text for the view.* A reader could show it, but nobody could check it or open
  the same view from it.
- *Every amount a `float64`.* Token amounts of 18 decimals do not fit (`graph-semantics.md`
  § 2.6).
- *Every amount a `decimal256`.* One type less, but a count would take four times the
  bytes and a JavaScript reader would need 256-bit integers for each number.
- *A list of the kinds of grouping* (country, type, k-core). The origin says it, and the
  list would never be complete.

## What would change our mind

- A grouping or a layout that a user needs and that these names cannot state without a
  major version.
- The measures of a real directed map with amounts take more bytes than its tiles, after
  gzip: then the siblings' part is cut to the main measure.

## Closed by

#1031 (the bytes on built maps). Two readers built from the text agree on its fixtures
(`tools/check_egmap_readers.py`).
