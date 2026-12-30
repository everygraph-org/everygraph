# ADR 0037: a map says what its numbers count and where its parts come from

- **Status:** accepted
- **Open:** #1037, a map of a part of a graph
- **Open:** #1126, a map of the user's own groups

## Context

One format serves any graph and any grouping. A viewer sees only the file, so the file must say
what each number counts, where the regions and the colours come from, how the places were made,
and which part of the graph is shown. The names and the checks are in `docs/spec/egmap.md`
(§ 2.2, § 3.2, § 3.5, § 5.3, § 5.6). A name costs little before the formats freeze (#273), and a
major version after it.

## Decision

1. **Measures are named, directed and exact.** The metadata lists what the map counts: `pairs`,
   `events`, or the `sum` of an edge column. Each measure says, for a region, what is inside it
   and what crosses its edge, and the amount between siblings; on a directed graph, out and in
   apart. An amount has the type of a reported sum (`docs/spec/graph-semantics.md` § 4.3).
   - The builder writes `pairs` always, `events` when some pair repeats, and the sum of the
     weight column. The main measure is the weight of the communities, or `pairs`.
   - What crosses the edge of a region is stored, and its volume is derived. The difference of
     two large rounded volumes would have wrong digits.
   - The integer weights inside Leiden are not a measure: they are not amounts.
2. **A region can come from any grouping:** a result of the engine, a column of the nodes, or
   data from outside. The nodes without a value have a region kind of their own. A region has
   its name in the file, since a group is known by its value. Data from a column or from outside
   have a digest. The builder writes the regions of the communities, and gives them the names of a
   column of text where the user asks for it: the most common value of each.
3. **The file states the kind of its layout.** The builder writes `nested-discs`, and the checks
   that a disc is inside another belong to that kind. `coordinates` is reserved for places that
   the user gives. In any other kind a reader takes the region of a node from its record, never
   from its place.
4. **The file says which view it shows.** `source.view` is required: `null` for the whole graph,
   or the steps that made the view, in order. An order is needed, because a filter on degrees
   reads the view before it. A map of a view numbers its own nodes, and `nodes.graph` gives the
   id of each in the graph. The builder writes `null`.
5. **A layer can come from outside.** It has an origin as a grouping has, a title of any text,
   and one bit for each node that says if it has a value: 0 is a value. A layer of text has at
   most 256 kinds; a column with more is no legend that a person can read, so the writer leaves
   it out and says so. The bins of a layer of numbers are an array of its type, because a JSON
   parser rounds a 64-bit integer. The metadata has 1 MiB for all layers: the builder takes them in
   the order of the request, and leaves out, and names, each one that has no room there.
6. **A reader never drops in silence what it does not know.** It opens the map, leaves the thing
   out or shows it by its name, and says so. It refuses only what breaks a rule that it knows.
   Every reader checks the metadata when it opens the map, since a wrong scale shows a wrong
   amount.
7. **A summary map (#196) leaves out every key and digest.** The key of a result confirms a
   guess of the graph as well as the identity of the graph does.

## Why

- **The practice of general formats** is a small set of physical types, and a description beside
  them that a reader checks, shows or skips. Parquet stores a decimal as an integer and a scale.
  TileJSON asks a reader to show a key that it does not know. GeoParquet says if edges are
  planar or spherical. OME-Zarr has open lists of names. The one difference: in GeoParquet a
  missing `crs` means a default, and here a missing `view` is an error, not "the whole graph".
- **The cost is small.** One measure of com-livejournal is 7.1 MB of a map of 372 MB, and one of
  com-orkut 10.2 MB of 683 MB (`docs/FINDINGS.md`, "The bytes of a map"). By arithmetic,
  before compression and without the amounts to the regions around, one is 6.6 MB on
  com-livejournal, where the built map has 8.1, and 112 MB on com-friendster.

Weighed, and not taken:

- a digest of a stored result: a view or a graph in memory has none, and the file already holds
  what it shows;
- a free text for the view: nobody could check it, or open the same view from it;
- every amount a `float64`: token amounts of 18 decimals do not fit;
- every amount a `decimal256`: four times the bytes for a count;
- the texts of a legend in an array: a second place where every reader looks for a kind, for maps
  with about a thousand kinds of the longest names there may be;
- a list of the kinds of grouping (country, type): it would never be complete, and the origin
  says it.

## Consequences

- The map tree gives the measures of its regions and siblings, and the builder copies them.
- A reader needs the metadata before it can show a number.
- Two readers are written from the text, and must agree on its fixtures
  (`tools/check_egmap_readers.py`).
- What a viewer calls a view, an origin or a group is a choice of `docs/api-sketch.md`.

## What would change it

- A grouping or a layout that a user needs and that these names cannot state.
- The measures of a real directed map with amounts take more bytes than its tiles, compressed:
  then the amounts between siblings are kept for the main measure alone.
