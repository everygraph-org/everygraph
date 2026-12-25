# The generalization handoff: capability matrix

The first of three documents that answer [handoff.md](handoff.md) (#569): this matrix (its
§ 27.1), the [register](register.md) of decisions (§ 27.4) and the [assessment of the
seams](seams.md) (§ 27.3). It says what Everygraph holds and does for each kind of
generality the handoff asks about, checked in the code and the text of 2026-12-25
(`795f131d3`) and against the open issues.

**The states.** *Implemented*: in the command line or Python today. *Partly*: some of it
is in the tree; the row says what is not. *Planned*: an open issue holds it. *Research
only*: an open issue may end with "no". *By convention*: the user can express it with what
exists, and Everygraph does not know what it means. *External*: another tool does it,
through a format we read or write. *Missing*: nobody holds it. *Excluded*: decided against
([ADR 0038](../../adr/0038-one-graph-model.md)).

## What today's model leaves out

The model is one graph per file: nodes with one identifier each, pairs that are all
directed or all undirected, the events of each pair, and columns over the three.

- **Types, layers, signs, probabilities** are columns that no operation reads.
- **Two types of node that both count from 1** become one set of nodes: a wrong graph, not a
  missing feature. KONECT's
  [`brunson_southern-women`](http://konect.cc/networks/brunson_southern-women/) has 5 women,
  5 events and 14 edges; `everygraph ingest` gives 5 nodes and 10 edges, drops the other 4 as
  self-loops, and ends with exit status 0.
- **Events** are stored one by one and read as a count or a sum per pair (ADR 0028).
- **Changes**: a `.eg` graph never changes; the format reserves appended batches (#111).
- **Pairs of both kinds** in one graph, and **relations of three or more nodes**.
- **A map that is not communities on nested discs**: the format has room for one (ADR 0037),
  and no issue builds it.

Every row marked *implemented* or *partly* was run on 2026-12-25 with a build of
`ffffd0436`, or, for the library, read in its code; a row changed later, by the tests of its
pull request. Where the tree gives a wrong result, the row says so and names the issue.

## Graph families

| Capability | State | Where, or what is missing |
|---|---|---|
| Directed, undirected | implemented | one flag per file; `graph-semantics.md` § 2 |
| Weighted | partly | a weight from a file becomes a 64-bit float: 9007199254740993 is stored as 9007199254740992. The format holds integers and decimals to 256 bits; the input is #839. An operation refuses a weight column until #440 |
| Parallel edges, kept one by one | implemented | `duplicates="events"`; `.events`, ADR 0028 |
| Parallel edges, summed | partly | `duplicates="sum"` stores the count, and PageRank and communities weigh a pair by it. Two graphs that differ only in the counts have one identity: #936 |
| Self-loops | implemented | `self_loops="keep"`, § 6 |
| Mixed (some edges directed) | by convention | two opposite arcs that a column marks (#839 brings the column in); `num_edges` counts them twice, and so do weighted degrees and communities with the default weight (ADR 0038) |
| Bipartite, no identifier on both sides | implemented | a plain graph; the validation matrix has one (`bench/matrix.toml`) |
| Bipartite or multipartite, a set of identifiers for each type | planned | read as one set today, a wrong graph: #984 (register, G) |
| Edge types | planned | the format has the column (§ 2.6); no input fills it: #839, #183 |
| Node properties, a type among them | planned | node tables: #714, #183 |
| Directed acyclic, tree, forest | implemented | plain graphs; an order or a proof of a cycle: #491 |
| Spatial | by convention | coordinates are two node columns (#714); a map from them: #985 |
| Knowledge graph | by convention | the predicate is the edge type; patterns by GQL are #110, reasoning is external |
| Property graph with a schema | external | Neo4j, LadybugDB; a schema is not a promise of ours |
| Signed | by convention | a negative weight is stored; no command filters by it or exports it yet (#840, #839), and a ranking must refuse it (`graph-semantics.md` § 2.7, #440) |
| Probabilistic | by convention | a probability is a column; no operation reads it as one |
| Multiplex: layers over the same nodes | by convention | the layer is an edge column, one layer a view (#840) |
| Multilayer: links between layers | by convention | a node per entity and layer; a layer column and its views would drop those links |
| Hypergraph, simplicial complex | by convention | an incidence graph: a node per relation. That a face belongs to a simplex is not known |
| Implicit (computed neighbours) | excluded | every promise counts the bytes of a stored graph |
| Above 2^32 nodes | planned | #114; `.egmap` 2.0 (`egmap.md` § 1) |

## Storage

| Capability | State | Where, or what is missing |
|---|---|---|
| Compressed adjacency, out and in, mapped or streamed | implemented | `eg-adjacency.md`; ADR 0004, 0006, 0011 |
| Edge columns | partly | one weight as a 64-bit float, one time in microseconds; other types and columns: #839 |
| Node columns | partly | the format holds them (`eg-columns.md`); no input fills them: #714 |
| Large text columns (over 2 GiB of distinct strings) | missing | a 0.1 file refuses one; `LargeUtf8` adds it later (`eg-columns.md` § 9) |
| Vectors per node | by convention | one column per dimension, or `fixed_size_binary` |
| Many results in one file, found by key, with the inputs they read | implemented | `eg-container.md` § 6; ADR 0033 |
| Several graphs in one file | excluded | one `.eg` per graph, ADR 0007; a derived graph is another file |
| Appends | planned | #111, #198; reserved in `eg-container.md` § 13 |

## Computation

| Capability | State | Where, or what is missing |
|---|---|---|
| Ranking, components, k-core, triangles, breadth-first search, degrees, communities | implemented | nine registry entries, seven names of `everygraph run` |
| Weighted shortest paths, neighbours, k-hop, pair queries | partly | library (`sssp.rs`, `everygraph-query`); command line and Python: #840, #440 |
| Catalog of further families | planned | #487: #488–#494, #52 |
| Weight chosen per call | partly | a pair counts its edges, or 1 with `--no-weight`; the engine weighs by a column too, the command line and Python refuse one: #440 |
| Direction chosen per call | partly | `--direction` of `bfs`, `--use-direction` of `triangles`; the others fix it. `communities` adds the weights of two opposite arcs (§ 3) |
| An operation that reads events, types or layers | missing | none asked for; the register says when (H, N) |
| Eigenvector centrality | planned | #440 |
| Spectral decomposition, embeddings, learning | external | SciPy and others through Arrow CSR (#83) and `to_scipy()` (#85) |
| Statistical models of communities | research only | #117 |
| Budget, refusal before work, same bits | implemented | for every registry entry; ADR 0031, 0014. The defects known are the open issues labelled `correctness` |

## Transformations

| Capability | State | Where, or what is missing |
|---|---|---|
| Filter by node, pair or event column, by node set; filters combined | partly | `ViewSpec`, library only; #840 |
| Undirected projection | partly | inside the engine, not a graph the user gets |
| Window of time | planned | #94 |
| A view saved as a graph, with its node map | planned | #93 |
| One-mode projection of a bipartite graph; a column promoted to nodes | planned | #495 |
| Contraction by a partition | partly | library: each level's quotient is stored with the hierarchy (`eg-communities.md`); not a graph the user can open |
| Line graph, joins, pattern rewriting | external | DuckDB or Polars before the ingest; GQL: #110 |
| A derived graph names its parent | missing | boxes on #93 and #495 |

## Time

| Capability | State | Where, or what is missing |
|---|---|---|
| A time per event, sorted inside each pair | partly | `--time` stores it (`graph-semantics.md` § 2.5); nothing reads it back: #94, #839 |
| Windows, buckets, activity series, two named clocks | planned | #94 |
| Edges with a start and an end | planned | the end role: a box of #94 |
| Time-respecting paths, temporal motifs | missing | #94 decides the time-sorted events they need |
| Append; results carried or maintained after it | planned | #111, #198, #497 |
| Retraction | planned | the flag is reserved in #111; what it means is not decided |
| Incremental communities, stable maps | research only | #478 |

## Layout

| Capability | State | Where, or what is missing |
|---|---|---|
| Nested discs over a hierarchy | planned | #67; the lab has a prototype |
| Several layouts of one graph | planned | a layout is a result with its own key (#67), so a second one replaces nothing |
| Positions from outside (geography, embeddings, another tool) | research only | the name `coordinates` is reserved (`egmap.md` § 3.5); #985 |
| Power-diagram cells | research only | #311 |
| A selection laid out by its own links | planned | #312 |
| Force-directed, layered, spectral, for a whole graph | external | export a part to Gephi, igraph, graph-tool (#466) |

## Cartography

| Capability | State | Where, or what is missing |
|---|---|---|
| Zoomable tiles over a tree of regions | planned | format: `egmap.md`; builder #69, viewer #71 |
| Regions from communities | planned | #63, #69 |
| Regions from a column or an outside partition | partly | only the text of the format (ADR 0037); no issue builds it |
| Exact, named measures in and between regions | planned | `egmap.md` § 5.3; #461, #69 |
| What a tile leaves out is counted | planned | `omitted`, § 3.5 |
| A map of a view | planned | `source.view`; written from 0.2 on (#93, #94) |
| Several maps of one graph, compared by node | missing | the format allows it: both name the graph's identity and its node ids (§ 2.2, § 3.3); no tool compares them |
| Density of edges as a layer | research only | #966; `egmap.md` § 4.2 lets a tile carry an optional block |
| Three dimensions | excluded | register, R |

## Views beside the map

| Capability | State | Where, or what is missing |
|---|---|---|
| Matrix of a region's children, icicle | planned | #504 |
| Histogram and ranking of a measure | planned | #486 |
| Ego view, alluvial comparison | research only | #481 |
| Colour by category, overlays, time slider | planned | #79 |
| Flows, geography, small-multiple figures | external | tables through Arrow to Vega-Lite, kepler.gl, deck.gl (#83) |
| A figure described in a language of its own | missing | register, F |

## Interaction

| Capability | State | Where, or what is missing |
|---|---|---|
| One selection for every view, by clauses | planned | the model is decided (`api-sketch.md` § 3.8); viewer #72, notebook #76 |
| A selection becomes a view of the graph | planned | #76, #74 |
| The state of a view in its address | planned | #72 |
| Selection carried to another map of the same graph | planned | by node (`api-sketch.md` § 3.8); a region clause belongs to one map |
| Notes and history | planned | #484 |

## Interoperability

| Capability | State | Where, or what is missing |
|---|---|---|
| Text in (CSV, TSV, spaces; gzip, zstd) | implemented | `everygraph ingest`, `eg.read` |
| Parquet in | planned | the reader is in the library; `ingest` refuses the file: #33 |
| Results out as Parquet, Arrow, CSV, JSON | implemented | `run --out` |
| Edges out as Parquet, Arrow, CSV, JSON | partly | `export` leaves out every edge column, and says so; it writes a repeated edge once, and does not say so: #839 |
| Results as Arrow without a copy | implemented | `crates/everygraph-py/src/table.rs` |
| Arrow tables and arrays in; the structure out as Arrow CSR | planned | #83, #84, #714 |
| NetworkX, igraph, SciPy, GraphML, GEXF, Matrix Market, KONECT | planned | #85, #466 |
| DuckDB, SQL, GQL, agents, browser | planned | #95, #110, #109, #108 |
| A map read by other tools | planned | PMTiles v3 container; published specifications #99 |

## Extension

| Capability | State | Where, or what is missing |
|---|---|---|
| One declaration adds an operation to every surface | partly | ADR 0032; what is left: #641 |
| A program embeds the engine | planned | Rust: #723 |
| A caller stores a computed column in the file | missing | write a node table and read it again (#714) |
| What a later version adds is kept or named, not called damage | partly | unknown sections and results are listed; the provenance record and the dictionary are not so ([seams.md](seams.md) § 1); for the map: #461 |
| Operations or layouts loaded as plugins | missing | register, M |
