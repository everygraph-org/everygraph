# The generalization handoff: decision register

The verdict on each proposal of [handoff.md](handoff.md) § 24 (#569), after the
[capability matrix](matrix.md). The boundaries it draws are in force through [ADR
0038](../../adr/0038-one-graph-model.md).

**The rule.** A name or a rule is reserved before a freeze when a later change would cost
a major version. The general form is built when a second concrete use exists. What an item
costs is given in work, not time; no cost here was measured.

**The count.** 18 proposals: 3 adopted (D, E, J), 5 adapted (A, B, C, G, I), 6 deferred
(F, H, K, L, M, N), 1 delegated (P), 3 rejected (O, Q, R).

| | Proposal | Verdict | Carried by |
|---|---|---|---|
| A | Graph transformation algebra | adapt | #840, #93, #495 |
| B | Generic layout infrastructure | adapt | #67, #459, a new issue |
| C | Generic multiscale cartography | adapt | #459, #69, a new issue |
| D | Coordinated multi-view | adopt | #72, #76, #486, #504 |
| E | Artifact identity and provenance | adopt | #936, #273, #93, #495, #111 |
| F | Declarative visualization specifications | defer | — |
| G | Heterogeneous graph semantics | adapt | a new issue, #273, #459, #70, #839, #714, #85 |
| H | Advanced temporal analytics | defer | #94 prepares it |
| I | Fully dynamic evolution | adapt | #111, #198, #497 |
| J | Analytical primitives | adopt | #641, #487 |
| K | Additional layout families | defer | — |
| L | Advanced visualization families | defer | #481 for two of them |
| M | Public extension interfaces | defer | #723 is the way in |
| N | Multilayer graphs | defer | — |
| O | Hypergraphs | reject | — |
| P | Spectral and embedding analytics | delegate | #83, #85 |
| Q | Signed, probabilistic, higher-order models | reject | — |
| R | Three-dimensional cartography | reject | — |

## Adopted

**D. Coordinated multi-view.** One selection model of named clauses, resolved the same way
by the map, the panels, the notebook and the engine, is decided (`docs/api-sketch.md`
§ 3.8) and every planned view names it. Vega-Lite does the same with its parameters [1].
The matrix (#504) and the histogram (#486) are its second and third uses.
*Cost:* none beyond the issues that hold it. *Boundary:* clauses on nodes carry across
maps of one graph; a clause on a region belongs to one map, because its number does.

**E. Artifact identity and provenance.** Mostly built: a logical identity of the graph, a
digest per column, results that name their inputs, staleness checked through them
(`eg-container.md` § 6). Missing: a graph made from a graph does not name its parent.
*Decided:* its record names the parent among its inputs by the parent's graph identity,
and each column that the filter read by its digest, as a result does: two graphs that
differ only in a weight have one identity, and a filter on that weight gives two graphs.
Its nodes keep the parent's identifiers or a column that maps them. An input of a kind
that a reader does not know is already allowed, so this needs no change before the freeze.
*Cost:* an input in the record for each, one column. A box on #93, another on #495.
*Found:* the identity leaves out how many rows a pair has when `duplicates="sum"` adds
them, so different graphs share one; #936 fixes it before the freeze. And the digest
reserved for an appended batch did not tell a batch that removes an event from one that
adds it; the specification now asks for it (no byte of today's files).

**J. Analytical primitives.** The rule that a primitive enters when a second kernel uses
it is already in force (ADR 0012, 0034), and the registry carries stages, representations
and checkpoints. *Cost:* none; each family of #487 names what it reuses.
*Boundary:* no primitive without a kernel of the product that needs it.

## Adapted

**A. Transformation algebra → three forms, no algebra.** A *view* filters, and views
chain; the engine derives a *representation* and never shows it; an *operation writes a
new graph*. The products do the same: GDS projects a named in-memory graph and filters it
into another [2]; graph-tool chains `GraphView`s [3]. Neither composes a lazy plan over
graphs, and what needs one (joins, grouping rows into edges) is a table problem that
DuckDB and Polars solve before the ingest.
*Decided:* the operation that returns a graph gets one form in the registry, since it has
two uses: a saved view (#93) and the projection (#495).
*Cost:* one new kind of result in the registry, built by the first of the two.
*Boundary:* no optimizer over graph expressions, no pattern rewriting.

**B. Generic layout infrastructure → a layout is a result; positions may come from
outside.** A layout is stored under its own key (#67), so two layouts of one graph live
side by side. Taking positions from the user is what other tools call a basic case:
Graphistry binds `x` and `y` columns and turns its layout off [4], graph-tool draws any
position map [5], deck.gl makes each layer say its coordinate system [6]. The uses are
concrete: road networks, a family of our own validation matrix, where nested discs hide
the geography; and embeddings.
*Decided:* the format is made ready before it freezes (#459); an experiment (new issue)
says what a flat map of many points needs from the builder.
*Cost:* the rules of `seams.md` § 2 in the three readers; one experiment.
*Boundary:* no layout trait or interface until a second layout is in the tree.

**C. Generic multiscale cartography → general in the file, one builder.** ADR 0037 made
the format independent of communities: any grouping, any kind of layout, any view,
measures by name, omissions counted. The builder stays specialized: nested discs over the
map tree, the only strategy the lab has measured on a billion edges.
*Decided:* the same experiment covers the second builder. A map of a user's grouping needs
only a tree from a column, and no user story asks for it yet.
*Cost:* none beyond B. *Boundary:* no choice of level-of-detail strategy without two
strategies measured on the same graph.

**G. Heterogeneous graphs → types are columns; a type named at the ingest is part of a
node's name.** Everygraph reads the identifiers of two types of node as one set, and that
is a wrong graph (matrix). The products that hold two types keep them apart: Neo4j's
importer has *ID spaces*, "when your CSV files contain data extracted from a relational
database" [7]; a node table of LadybugDB has its own primary key [8]. The uses are three:
any table with the columns user and film, KONECT's bipartite files, which number each side
from 1 [9], and the `neo4j-admin` layout that #85 reads. The way around is a prefix on
every identifier, which turns integers into text; our own converter does it by hand for
DBLP's authors and papers (`datasets/to_edge_list.py`).
*Decided:* build it now (the first new issue), before the pre-release (#450), because the
graph is wrong and the bytes of the dictionary change. `--node-types user,film` names a
type for each column; a node is `film:1`. The dictionary holds any number of sets, since
Neo4j's files have more than two. A table where a column gives the type of each row is a
later option on the same bytes (#85). A name has one identifier: a key of two columns
(chain, address) is joined into one before the ingest.
*Cost:* one lane on the ingest, and one item before each freeze.
*Boundary:* no schema, no constraint, no operation whose definition depends on a type.

**I. Dynamic evolution → immutable states, appended batches.** A result is worth storing
because its graph cannot change under it. Growth is a new batch with a new identity
(#111), results are carried or computed again (#497), and the live map will refuse a file
of another graph (#74). KONECT marks a removed edge with −1 [9], so retractions have data;
they stay a reserved flag until appends exist.
*Cost:* the sentence under E now, a box on #111 later.
*Boundary:* no update in place, no transactions: Everygraph is not a graph database
(`docs/DESIGN.md` § 2).

## Deferred

Each waits for the event named; none loses anything by waiting, because nothing it needs
is closed by a freeze.

| | Why not now | What brings it back |
|---|---|---|
| **F. Declarative specifications** | Vega-Lite's language [1] and kepler.gl's saved configuration [10] describe a finished set of views; ours has none yet. The view's state is already data: address, selection, colour (#72, `m.view` of #76) | two of the views #486, #504 and #481 are built and a user saves or scripts their arrangement |
| **H. Advanced temporal analytics** | windows, buckets and the time-sorted events (#94) come first, and every temporal algorithm reads them | #94 is closed and a user story needs an order-respecting path |
| **K. More layout families** | layered, spectral and force-directed layouts work on the graphs that Gephi, igraph and graph-tool already draw; we export to them (#466) and will take positions back (B) | the experiment of B, or #312, needs a layout that no other tool can compute at that size |
| **L. More visualization families** | the matrix, the icicle, the histogram and the ranking are planned; flows, geography and figures are tables for deck.gl, kepler.gl or Vega-Lite | #481 for the ego and alluvial views; a story that Arrow export cannot serve |
| **M. Public extension interfaces** | a stable interface is a promise with a cost. Polars loads compiled Rust functions as expressions [11]; DuckDB grades its core extensions from unstable to stable by their version numbers [12]. Ours has one party writing operations | the Rust interface (#723) has a user outside this repository who needs an operation we would not take |
| **N. Multilayer graphs** | layers over the same nodes are an edge column, with a view of one value; links between layers need a node per entity and layer | an operation with coupling between layers (multiplex communities) has a user |

## Delegated

**P. Spectral analytics and embeddings.** The structure leaves as Arrow CSR without a copy
(#83) or as a SciPy matrix (#85); what comes back is a node column, or positions (B).
Eigenvector centrality stays, being a ranking. *Cost:* none beyond #83 and #85.
*Boundary:* no eigensolver, no training: Everygraph is not a GNN framework
(`docs/DESIGN.md` § 2).

## Rejected, and the boundary each one draws

**O. Hypergraphs.** *Boundary: a relation joins two nodes.* A relation of more is a node
of its own in an incidence graph. KONECT has no hypergraph format for the same reason:
such data "can also be represented without loss as bipartite networks" [9]. A second kind
of adjacency would double the format, the planner's formulas and every kernel's oracle.
Node types (G) are what makes the incidence graph comfortable: relation 1 is not node 1.
The same holds for a simplicial complex; that a face belongs to a simplex is not known.

**Q. Signed, probabilistic and higher-order models.** *Boundary: a number on an edge is a
weight, a cost or a filter; Everygraph gives it no other meaning.* A sign or a probability
is a column like any other: a view will filter by it (#840) and an export will write it
(#839). An operation whose definition needs non-negative weights refuses the others by
name and never bends its definition. An operation defined for signed weights may enter
through the registry like any other; that needs no new model.

**R. Three-dimensional cartography.** *Boundary: a map is a plane.* Tiles, the zoom rule,
labels, selection by region and the promise of exact numbers on what is seen all rest on
one square at each zoom; a third axis hides what is behind. No story needs it, and an
outside tool can draw it from three columns.

## What changes in the plan

- **#936:** the identity covers the multiplicity (found by the review of these documents).
- **#273:** that rule is in force; the dictionary gets a specification; a reader names a
  later version of the dictionary and of the provenance record; files "from the future"
  are in the compatibility corpus.
- **#459, #70:** "not computed" for a level and a region; the type in a node's name; a
  node without a position; a reader shows what it does not know of a layout.
- **#440, #839:** wrong or missing values of today: opposite arcs, summed rows, weights
  above 2^53, what an export leaves out.
- **#93, #495:** a derived graph names its parent, in one form of the registry.
- **#111:** a digest tells apart what a batch adds and what it retracts.
- **Two new issues:** node types (in F2, before the pre-release); the experiment on a map
  from the user's positions (after 0.1), which takes that half of its line in #966.

## The rest of § 27

- **Gap analysis (§ 27.2):** a gap is a row *missing* of the matrix; its use, cost, place
  and reason are under its proposal here, its tests in the issue that carries it.
- **Dependency graph (§ 27.5):** the `Depends on` lines of the issues, in the order of
  `docs/ROADMAP.md`; the two freezes are its joints.
- **Workloads (§ 27.6):** the ten user stories of `docs/api-sketch.md` § 1 and the graph
  families of the validation matrix (ADR 0030), a bipartite and a road graph among them.
  No workload is added beside them: the new issues bring a table of two types and a map of
  roads.

## Sources

Products' own pages, read on 2026-12-25.

1. Vega-Lite, [Parameters](https://vega.github.io/vega-lite/docs/parameter.html) and
   [specification](https://vega.github.io/vega-lite/docs/spec.html).
2. Neo4j Graph Data Science,
   [projection](https://neo4j.com/docs/graph-data-science/current/management-ops/graph-creation/graph-project/)
   and [filtering](https://neo4j.com/docs/graph-data-science/current/management-ops/graph-creation/graph-filter/).
3. graph-tool, [Quick start](https://graph-tool.skewed.de/static/docs/stable/quickstart.html),
   graph filtering.
4. Graphistry, [Layout](https://pygraphistry.readthedocs.io/en/latest/visualization/layout/intro.html),
   precomputed layouts.
5. graph-tool, [`graph_draw`](https://graph-tool.skewed.de/static/docs/stable/autosummary/graph_tool.draw.graph_draw.html),
   parameter `pos`.
6. deck.gl, [Coordinate systems](https://deck.gl/docs/developer-guide/coordinate-systems).
7. Neo4j, [CSV header format](https://neo4j.com/docs/operations-manual/current/import/header-format/),
   "ID spaces".
8. LadybugDB, the product that continues Kuzu,
   [Create table](https://docs.ladybugdb.com/cypher/data-definition/create-table/).
9. KONECT, [handbook source](https://github.com/kunegis/konect-handbook/blob/master/konect-handbook.tex),
   sections "Format" and "TSV Format".
10. kepler.gl, [Schema manager](https://docs.kepler.gl/docs/api-reference/advanced-usages/saving-loading-w-schema).
11. Polars, [Expression plugins](https://docs.polars.io/user-guide/plugins/expr_plugins/).
12. DuckDB, [Versioning of extensions](https://duckdb.org/docs/2.0/extensions/versioning_of_extensions.html).
