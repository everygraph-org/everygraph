# The generalization handoff: the four seams

Which decisions of the `.eg` file, the `.egmap` file, the operation registry and the
identity contract are ready for a more general Everygraph ([handoff.md](handoff.md)
§ 27.3, #569). The reasons are in the [register](register.md).

A **seam** is a place where a later version can add something without breaking what
exists. Each decision is in one of four classes: *general already*; *later without
disruption* (a 1.0 reader opens the file, or refuses only the new part and says why); *to
prepare before the freeze*; *specialized on purpose*.

## 1. The `.eg` file (frozen by #273)

| Decision | Class | Why |
|---|---|---|
| Sections found by name and kind; unknown kinds listed and skipped; bits a reader must know | general already | `eg-container.md` § 4, § 5, § 10: node types, tables per type, indexes are new sections |
| Pairs in the adjacency, events and columns beside it | general already | a type, a layer, a sign, a probability is one more column (ADR 0028) |
| Results: columns over a named domain | later without disruption | a result per event or per layer is a new domain; an older reader lists it and does not serve it (§ 6) |
| Column types | later without disruption | long text and vectors are a new version of the column's layout; an older reader refuses that column only (`eg-columns.md` § 8) |
| 64-bit node ids | later without disruption | reserved where they show: the identity rule, the results' columns (#114) |
| Appends | later without disruption | reserved with a required bit: an older reader refuses the file rather than read an old graph |
| **The identifier dictionary** | **to prepare** | its layout is only in the crate's documentation (`crates/everygraph-ingest/src/ids/mod.rs`), not in `docs/spec/`. A version, a key kind or a column type that a reader does not know is `DictionaryError::Corrupt`: a later file would be called damaged. And it holds one set of identifiers, where a graph can have a set for each type of node. Added later, the sets cost older readers every look-up in such a file |
| **The provenance record** | **to prepare** | a later version of it is `InvalidProvenance`, "unknown record version" (`Provenance::decode`, `crates/everygraph-format/src/container/provenance.rs`): damage too, and § 6 has no rule for it. The record holds the graph identity and the key of every result, so the rule comes before the first file that must last |
| The other records | general already | the index, the events and the columns have an "unsupported" error; statistics of a later version count as absent |
| The digest of an appended batch | later without disruption | `eg-container.md` § 6 says what a digest must tell apart: events added, events retracted, and which. No file of 1.0 has a batch |
| One graph per file; pairs all directed or all undirected; no hyperedges | specialized on purpose | ADR 0007, ADR 0038 |

**What the planner reads and records** (`docs/research/planner-review-2026-12/review.md`
§ 2.8) is ready:

| Record | State | Where |
|---|---|---|
| `.stats` holds the longest in-list and the bytes of the in-lists' data | there | `eg-adjacency.md` § 3.3, version 2; written by the build (`crates/everygraph-ingest/src/build/mod.rs`), read by the planner as `GraphFacts::in_size` (`in_lists_bound`, `crates/everygraph-engine/src/represent.rs`) |
| A kept result can carry the bytes per holder, declared and measured | can carry both; the measured are written | `run.reserved.<purpose>` is the measured peak. The declared total is `run.memory.estimate`; the declared bytes per holder are not written and nothing reads them. A name under `run.memory.` is free for them: the prefix is the executor's (`RUN_FACTS`), and a reader ignores a fact it does not know (`eg-container.md` § 6) |
| … and the measured counts | there | levels, communities and entries of the quotient per level are the stored hierarchy itself (`eg-communities.md` § 1), so a copy as facts could only disagree |
| A holder is `{least, most, elastic}`, with no closed list of kinds | there | `docs/ux-contract.md` § 3.6, `$defs/holder`; `crates/everygraph-engine/src/planner/document.rs` |
| A refusal says when | there | `when`: `before` or `checkpoint`, `docs/ux-contract.md` § 6.1; same file |

## 2. The `.egmap` file (frozen by #459)

| Decision | Class | Why |
|---|---|---|
| Any grouping, named measures, the view shown, layers from outside (ADR 0037) | general already | `egmap.md` § 2.2, § 5 |
| Names a reader does not know are said, not hidden | general already | § 2.2 |
| Several maps of one graph | general already | each names the graph's identity, and its nodes by the graph's ids |
| A map with no grouping at all | later without disruption | the root and one `ungrouped` region, with a new name in `from` |
| Edges drawn in a tile, density | later without disruption | an optional block, which an older reader skips (§ 4.2) |
| **`levels[].weak`** | **to prepare** | a required `true` or `false`, while `modularity` and `baseline` beside it may be `null`. A grouping by a column has no such test, and `false` would claim that its split is strong. The same holds for the flag and the two description lengths that #459 puts on each region with children |
| **The type in a node's name** | **to prepare** | a node record has one text, "its original identifier" (§ 3.3), and `search.*` leads from an identifier to one node. User 1 and film 1 would both be `1`: in a label, in a search, in a selection carried to another map. A known block takes no new column (§ 8), and a new array is skipped without a word (§ 5.1) |
| **A node without a position** | **to prepare** | `positions` has two finite numbers for every node (§ 5.3), and a user's positions seldom cover them all. An array of validity added later would be skipped, and a 1.0 reader would fly to a place that nobody gave. Layers have such an array already (`layers.<name>.valid`) |
| **The keys of a layout** | **to prepare** | an unknown kind is drawn and named, but its other keys fall under "a reader ignores them". A map from coordinates must say what `x` and `y` are (axes, unit, reference system, the scale that brought them into the unit square), and a 1.0 reader would drop it in silence |
| A plane, the unit square, 32-bit ids, 16 zooms | specialized on purpose | the tile scheme is PMTiles'; larger graphs are 2.0 (§ 1) |
| Nested discs in the builder | specialized on purpose | ADR 0017 |

Nothing here changes what #461 builds: these are boxes of #459 and #70, after it.

## 3. The operation registry (ADR 0032)

It is internal: no file and no public interface holds an entry's Rust form, so no freeze
closes it. What becomes public at 0.1 is the names, the parameters and the documents.

| Decision | Class | Why |
|---|---|---|
| Parameters, stages, checkpoints, representations an entry declares for itself | general already | triangles bring their own oriented lists (`Representation::Own`) without a change to the engine |
| Results of any columns, chosen by the call | general already | `Returns::Of` in `crates/everygraph-kernels/src/operation/entry.rs` |
| An operation that returns a graph | later without disruption | no form today; built by the first of #93 and #495, used by both |
| An operation that reads a column of nodes, several columns, or single events | later without disruption | a new `Representation`; today there is one weight per pair |
| Registration from outside the repository | specialized on purpose | register, M |

## 4. The identity contract (`eg-container.md` § 6, ADR 0033)

| Decision | Class | Why |
|---|---|---|
| The identity names the logical graph, not its bytes | general already | an encoding, a compaction, a new column keep every result and every map |
| **What the identity covers** | **to prepare** | the count of the events of a pair, but not under `duplicates="sum"`, where the count is the column `edges`: three rows `a,b` and one row `a,b` have one identity, and it is also that of `collapse`. Across files nothing tells them apart, and a map of one passes for a map of the other. The identity will cover the multiplicity under every option (#936) |
| Columns have their own digests, results name what they read, staleness follows the names | general already | a layout, a map, an outside column are inputs like any other |
| Node and edge ids are never reused | general already | what lets a selection, a note or a map outlive an append |
| A graph derived from a graph | later without disruption | the kind of an input is an open string; a reader does not check one it does not know. Its name and its rule are written by #93: the parent's identity, and the digest of each column that the filter read, since columns are outside the identity |
| The same node in two graphs | general already | the user's identifier is the only name that crosses files; in a graph with node types, the type is part of it (`film:1`) |
| An identity of an equal graph with its nodes in another order | specialized on purpose | it would need graph isomorphism; the rule hashes the lists by node number |

## What must be true before each freeze

- **`.eg`, #273:**
  - the identity covers the multiplicity under every option (#936);
  - the dictionary has a specification, holds a set of identifiers for each type of node,
    and a reader names a later version of it and of the provenance record;
  - every part that a later version may add is met by a test, with a file "from the
    future" that the 1.0 reader opens or refuses with the words the specification gives.
- **`.egmap`, #459:**
  - what is not computed can be said, for a level and for a region;
  - a map names the type of a node, and says that a node has no position;
  - a reader shows the keys of a layout whose kind it does not know.

DuckDB is the precedent for the first: it promises that a newer version reads older files
and offers the other direction by best effort, with an error that says the storage formats
differ ([Storage versions](https://duckdb.org/docs/2.0/internals/storage.html), read on
2026-12-25). graph-tool writes the lowest version that holds the content, so that older
readers keep what they can
([The gt file format](https://graph-tool.skewed.de/static/docs/stable/gt_format.html)).
