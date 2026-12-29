# Community hierarchies and map trees: layout

A **hierarchy** is a sequence of `L ≥ 1` nested partitions of the nodes of a graph, as
community detection makes them: each level's communities are unions of the communities of
the level below. Level 1 is the coarsest: it is the partition that a user reads. Level `L` is
the finest. Every level holds exact counts and its **quotient graph**. A **map tree** (§ 6) cuts
the partition into the regions that a map shows; §§ 7 and 8 store what a map says of them.

Each of these is a result kept in the graph file, with parts (`eg-container.md` § 6, "Results"
and "Parts of a result"). What the numbers mean is in `graph-semantics.md` § 5.5, whose rules S5
and S6 are cited here. `crates/everygraph-community/src/hierarchy/` writes and reads
the hierarchy, and `src/map/` there the rest.

Contents: 1 Names · 2 Numbering · 3 What a writer and a checker guarantee · 4 Versions ·
5 Decided here · 6 The map tree · 7 Measures of a map tree · 8 Summaries of a map tree.

---

## 1. Names

The result is `results/communities/<key>` (operation `communities`, version 2). Its key
holds every option of the run that can change the partition: `method` (`leiden`),
`objective`, `use_direction`, `iterations`, `resolution`, `seed`, `refinement`, `prolong` and
`split`, with the reserved `graph`, `version` and `deterministic`. A run where each pair weighs 1
has no other parameter. Any other has `weight`: `edges` or `column NAME` (`eg-container.md` § 6,
"Other parameters"). So two columns are two results, and so are a run that reads directions and
one that does not (`use_direction`). The sections of the result, all referring to its record:

| Section | Kind, type | Values |
|---|---|---|
| `<result>` | 10, `u64` | `L`, then `n`, the nodes of the graph |
| `<result>/membership` | 10, `u32` | `n` values: the level-`L` community of each node |
| `<result>/<ℓ>/nodes` | 10, `u32` | one per community of level `ℓ`: its nodes |
| `<result>/<ℓ>/internal` | 10, `u64` | `L(c)`: the weight of the pairs inside, a kept loop once |
| `<result>/<ℓ>/volume` | 10, `u64` | `S(c)`: the sum of its nodes' strengths, a kept loop's `2w` included |
| `<result>/<ℓ>/skew` | 10, `u64` | `S⁺(c) − S⁻(c)`: what the arcs out of its nodes weigh more than those into them, a signed integer in two's complement; only in a run that read directions, with `weight` |
| `<result>/<ℓ>/parent` | 10, `u32` | for `ℓ ≥ 2`: the level-`ℓ − 1` community holding it |
| `<result>/<ℓ>/quotient.index`, `.data`, `.events` | 11, 12, 13 | the quotient graph of level `ℓ` |

`ℓ` is written in decimal, from 1. The number of communities of level `ℓ` is the length of
its `nodes`. The weight of the pairs between a community and the rest of the graph is
`S(c) − 2·L(c)` and is not stored. Where each pair weighs 1, every weight is a count of pairs.

**The weights are the integers of the run** (`graph-semantics.md` § 5.5). In a result with
`weight`, `internal`, `volume`, `skew` and the weights of the quotient graphs are in units of
`2^-s`: a reader multiplies them by `2^-s`. The scale `s` is the fact `run.weight_scale` of the
record, an integer in decimal. It is no parameter of the key: it follows from the weights, and a
look-up would have to add them all up to name it. With `use_direction` each arc was rounded alone,
and otherwise each pair, its two arcs together.

A run with prolongation (`prolong`) stores one level, its partition. Its finer levels are the
coarsening that the run went through before it moved nodes again, so they do not nest in the
partition that it returns.

**The quotient graph** of level `ℓ` is an undirected adjacency (`eg-adjacency.md`) over
the communities of the level: an entry between `a ≠ b` in both lists when some pair joins
them, and a loop at `a` when some pair lies inside it, kept loops of the input included
(S6). The weight of an entry is that of the pairs between the two communities, or `L(a)` for
the loop. Its number of events is its weight, or with `weight` **its weight plus 1**: a pair may
weigh 0, and an entry has one event or more. When every entry has one event there is no `.events`
section (`eg-adjacency.md` § 3.1). So the quotient's total weight is the graph's `W`, and
its modularity under singletons equals that of the level (S5).

## 2. Numbering

The communities of every level are numbered from 0 by decreasing `nodes`; of two with the
same count, the one holding the smaller node comes first. The numbering is a function of
the partition alone. So a run that gives the same partition, as every deterministic run of the
same input and seed does, gives every community at every level the same id, and a community can be
cited by its level and id.

## 3. What a writer and a checker guarantee

A writer checks each level as it writes it, and `everygraph verify --deep` checks every
stored hierarchy of the file's graph again:

1. The `nodes` of each level add up to `n`, and each community's to the sum of its
   children's (or of its members' in `membership`); no community is empty; the numbering is
   that of § 2.
2. The `internal` and `volume` of each level equal those of its quotient graph under
   singletons: the loop's weight, and the sum of the row with the loop counted twice.
3. They also equal those of the partition that `parent` makes of the level below's
   quotient graph, and at level `L` those of `membership` on the graph: `adjacency.out`, and
   `adjacency.in` of a directed graph, with the weights that the record names, rounded again.
   The scale of the record is the one that they give, and the `skew` of a community is the
   sum of its children's, or of its nodes'. So at every level the volumes add up to `2W`, internal and cut
   weights to `W`, and the modularity of the level equals that of the level below under
   the partition it represents, bit for bit (every sum is an integer).
4. The entries of each quotient graph are those its partition makes of the level below
   (`verify` only): with a random 64-bit weight `h(c)` for each community of the level,
   the sums `Σ_b A[a][b]·h(b)` over the stored row of `a` equal the sums over the rows of
   `a`'s children in the level below (or its nodes in the graph), each neighbour mapped
   to its community, modulo the prime `2^64 − 59` (`h(c)` is the draw modulo it). For an
   error that does not depend on the weights (a bug, damaged bytes), a wrong entry passes
   with probability about 2^-64 for one draw, whatever the size of the error: modulo 2^64
   an error by a multiple of 2^k would pass with probability 2^(k−64). The weights come
   from `everygraph_core::rng` with the purpose `HCHK`, counter `[community, level, 0, 0]`
   and seed 0, so the check is the same on every run, and a file crafted with the weights
   in hand can pass it. A quotient graph of `2^62` events or more is refused.

A result whose column has changed is stale, and is not checked.

## 4. Versions

This is version 2 of the operation `communities`; a change of the layout or of the rule that
fills it is a new version, and so a new key (`eg-container.md` § 6). A result of an older version
is not served.

## 5. Decided here

- **One result with parts**, not a section per array with keys of their own: a hierarchy
  is found, replaced and listed as one thing.
- **Weights as events of a compressed adjacency**, not a column with a weight per entry: they
  are integers, and the sequence of event offsets takes about `2 + log2(events / entries)` bits
  per entry, against 64. Every kernel that reads an adjacency can then read the quotient graph.
- **Levels numbered from the top**, so that level 1 is the partition whatever the depth.
- **The cut is derived, not stored**: `S(c) − 2·L(c)` is exact, and a stored copy could
  only disagree.
- **The skew is stored, not computed again from the graph.** The directed modularity needs it,
  and nothing else in the result gives it. It takes 8 bytes a community, and only a run that read
  directions has it. To compute it again takes a pass over the lists, and over the column of the
  weights, for any level. On three directed graphs, every arc weighing 1 (one run each; the pass
  is the best of five, over lists in the page cache, on a machine at work):

  | Graph | Nodes | Arcs | Skews of every level | Of the hierarchy without them | Of level 1 | The lists that a pass reads | The pass, 1 thread | 8 threads |
  |---|---|---|---|---|---|---|---|---|
  | web-google | 875,713 | 5,105,039 | 2.4 MB | 12.0% | 25 KB | 14.6 MB | 29 ms | 7 ms |
  | cit-patents | 3,774,768 | 16,518,947 | 13.4 MB | 7.6% | 29 KB | 47.4 MB | 124 ms | 28 ms |
  | sx-stackoverflow | 2,601,977 | 34,875,684 | 6.4 MB | 3.4% | 201 KB | 78.2 MB | 168 ms | 24 ms |

  The pass is short when the graph is in memory. But the reader of a table reads one level, and
  the pass costs the same for a level of 3,000 communities, needs the graph and the column where
  the reader has only the result, and reads them from the disk when they are not in memory.
- **The events of a weighted result are the weight plus 1**, not a second kind of section for the
  weights and no entry left out: a pair of weight 0 is a pair (`graph-semantics.md` § 4.4), and
  who counts pairs on the tree (§ 7) needs its entry.

## 6. The map tree

The **map tree** of a partition (ADR 0016) is a tree of regions: the root is
the graph, and the regions without children, the leaves, partition its nodes. It is
the result `results/map/<key>` (operation `map`, version 4). Its key holds the options
of the Leiden run that found the partition (as in § 1, `weight` and the scale of the record
included), and `fan_out` (the most children
of a region), `leaf` (a region of more nodes is split where Leiden finds more than one
community in it), `region_objective`
(`modularity` or `cpm`: what Leiden maximizes when it splits a region) and `super`
(`auto`, `always` or `never`). A rebuild with the same options replaces the map; whether the
map it replaces had a super level is an input of the rebuild, not part of the key.

**Numbering.** Region 0 is the root. The regions are numbered breadth first: every
region after its parent, and the children of a region together, by decreasing node
count, then by smallest node. So the numbering is a function of the tree.

| Section | Kind, type | Values |
|---|---|---|
| `<result>` | 10, `u64` | the regions `R`, the nodes `n`, and 1 when the map has a super level, else 0 |
| `<result>/parent` | 10, `u32` | `R` values: the parent of each region; 0 for the root |
| `<result>/kind` | 10, `u32` | the kind of each region (below) |
| `<result>/nodes` | 10, `u32` | the nodes inside each region |
| `<result>/internal` | 10, `u64` | `L(r)`: the weight of the pairs inside each region, a kept loop once |
| `<result>/volume` | 10, `u64` | `S(r)`: the sum of the strengths of its nodes, a kept loop's `2w` included |
| `<result>/membership` | 10, `u32` | `n` values: the leaf holding each node |
| `<result>/siblings.index`, `.data`, `.events` | 11, 12, 13 | the sibling graph |

| Code | Kind | Drawn as (`design/system/SPEC.md`, "The map") |
|---|---|---|
| 0 | root: the graph | — |
| 1 | super: a group of communities of the partition, found by Leiden on the whole graph at a lower resolution | solid outline |
| 2 | community: a community of the partition | solid outline |
| 3 | subcommunity: a part of a community, split again for the map | dashed outline |
| 4 | aggregate: the smaller children of one parent, "+N smaller communities"; or the communities without an edge, under the root | hatched; not drawn when its parent is an aggregate |

The communities without an edge (their nodes have no neighbour other than themselves)
are one aggregate under the root, and that aggregate takes one of the root's `fan_out`
places: when the root would have more children, it keeps `fan_out − 2` of the others
and puts the rest in its tail aggregate.

**The sibling graph** is an undirected adjacency (`eg-adjacency.md`) over the `R`
regions. It has an entry between two children `a ≠ b` of one region when some pair of
nodes joins them, one of weight 0 too, in both lists. Its number of events gives the weight of the
pairs between them, as in a quotient graph (§ 1). A pair of nodes counts once: between the two children of its leaves'
lowest common ancestor that hold its two nodes. A pair inside a leaf counts in that
leaf's `internal` only. The
graph between the children of any region, which the layout places, is that region's
part of it.

The community of the partition that holds a node is the region of kind 2 on its path
from the root; there is exactly one.

`everygraph verify --deep` checks every stored map of the file's graph:

1. The parents and the numbering are those above; no region has more than `fan_out`
   children (from the record); kind 0 is the root's only.
2. On every path from the root, a super region and a community follow no community, a
   subcommunity follows one, an aggregate follows anything; every leaf has a community
   on its path. `membership` names leaves only.
3. The `nodes` of each leaf are its members in `membership`, and those of every other
   region the sum of its children's; no region is empty.
4. Every entry of the sibling graph joins two children of one region. For every region
   `p` with children: `volume(p)` is the sum of its children's, and `internal(p)` the
   sum of its children's plus half the weight of the entries between them. So the
   root's are `W` and `2W`, with integer sums that hold bit for bit.
5. Against the graph, as in § 3: the scale is that of its weights; the `internal`
   and `volume` of every leaf equal those of `membership`; and for every region `a`,
   the sum `Σ_b S[a][b]·h(b)` over its row equals that over the pairs
   of nodes that the tree gives to `a`, with a random 64-bit `h` per region, modulo
   `2^64 − 59`, as in § 3, from the purpose `HCHK`, counter `[region, 0, 0, 1]` and seed
   0.

**Decided here.**

- **A tree with parent pointers and one sibling graph**, not a hierarchy by levels:
  the map's levels are not partitions of the nodes, and the sibling graph is what the
  layout reads. Every pair of nodes counts once, so its entries are at most the
  graph's.
- **A leaf has no bound on its nodes.** A region where Leiden finds one community, or that has
  no edge between two of its nodes, is one leaf at any size: a star is one. A reader cannot take
  `leaf` for a bound, and `verify` does not check it.
- **The kind is stored, the aggregate's count is not**: the communities under an
  aggregate are its descendants of another kind through aggregates, and a stored copy
  could only disagree.

## 7. Measures of a map tree

`L(r)`, `S(r)` and the sibling graph of § 6 hold the weight that Leiden read, which is
rounded to a fixed point (`graph-semantics.md` § 5.5), and they do not know directions. A
**measure** holds what a map shows of the same tree (ADR 0037, `egmap.md` § 5.3): one
exact amount for every region and for every pair of siblings. It is read from the graph's
own lists and columns, whatever weight Leiden read. It is the result
`results/measure/<key>` (operation `measure`). Its key holds these parameters and no other;
the first three are the reserved ones (`eg-container.md` § 6):

| Parameter | Value |
|---|---|
| `graph` | the identity of the file's graph |
| `version` | `1` |
| `deterministic` | `true`, in whatever mode the tree was made: the measure of a tree has one value |
| `tree` | the name of the map tree's result, `results/map/<key>` |
| `counted` | `pairs`: each pair counts 1; `events`: its multiplicity; `sum`: its sum of an edge column |
| `column` | the edge column, for `sum` only |

Its inputs are the parts of the tree that it reads (`parent`, `membership`,
`siblings.index` and `siblings.data`) and the column that it reads: for `sum`,
`adjacency.out.pair/arrow/<column>`; for `events`, `adjacency.out.pair/arrow/edges` when
the build added up repeated pairs. A pair is one of the
analytic graph (`graph-semantics.md` § 1), an ordered pair on a directed graph; the
amounts of the pairs are those of `adjacency.out`:

- the multiplicity is that of the `.events` section, or of the column
  `adjacency.out.pair/arrow/edges` when the build added up repeated pairs, else 1;
- the sum is the value of `adjacency.out.pair/arrow/<column>`; a null counts 0.

| Section | Kind, type | Values |
|---|---|---|
| `<result>` | 10, `u64` | the regions `R`; the pairs of siblings `M`; 1 when the graph is directed, else 0; the code of the type; its scale, a signed integer |
| `<result>/internal` | 10, `u64` | `R` amounts: of the pairs with both ends in the region, a kept loop once |
| `<result>/external` | 10, `u64` | undirected: `R` amounts, of the pairs with one end in the region |
| `<result>/out`, `<result>/in` | 10, `u64` | directed: `R` amounts each, of the pairs that leave the region, and of those that enter it |
| `<result>/matrix` | 10, `u64` | undirected: `M` amounts, of the pairs between the siblings |
| `<result>/matrix.out`, `<result>/matrix.in` | 10, `u64` | directed: `M` amounts each, of the pairs from `a` to `b`, and from `b` to `a` |

The pairs of siblings are the entries `a < b` of the sibling graph, in increasing order of
`a`, then `b`. An amount has the type of a reported sum (`graph-semantics.md` § 4.3) and
takes 1, 2 or 4 consecutive values, the lowest first:

| Code | Type | Of | An amount |
|---|---|---|---|
| 0 | `uint64` | `pairs`, `events` | 1 value |
| 1 | `decimal128(38, s)` | a `sum` where a pair's sum has this type | 2 values: an integer in two's complement, times `10^−s` |
| 2 | `decimal256(76, s)` | a `sum` of any other decimal | 4 values, the same |
| 3 | `float64` | a `sum` of floats | 1 value: the bits of the exact sum, rounded once |

A column that has a value which is not finite, or a sum past its type, is no measure: it
is refused by name, and nothing is stored. `everygraph verify --deep` computes every
stored measure of the file's graph again and compares it, value for value.

**Decided here.**

- **Results of their own, one per thing counted**, not parts of the map tree: a tree does
  not depend on what is counted on it, and a new column needs no new tree.
- **Integers and exact sums until the end.** A sum of floats is an integer, a multiple of
  the lowest bit of any value of the column, and is rounded once when it is stored. So the
  amounts do not depend on the order of the additions.

## 8. Summaries of a map tree

A **summary** holds the most common categories of the nodes of every region, or its nodes
of highest score, from one node column. It is the result `results/summary/<key>`
(operation `summary`). Its key holds these parameters and no other:

| Parameter | Value |
|---|---|
| `graph` | the identity of the file's graph |
| `version` | `1` |
| `deterministic` | `true`, as in § 7 |
| `tree` | the name of the map tree's result, `results/map/<key>` |
| `by` | `category`, for a text column; `score`, for a column of integers or of floats, of at most 8 bytes (a time is no score) |
| `scope`, `column` | the column, `<scope>/arrow/<column>`, with a row per node |
| `k` | how many values are kept of each region, 1 or more, in decimal |

Its inputs are the tree's `parent` and `membership`, and the column: nothing else of the
tree is read, so a tree made in any other way has summaries too.

| Section | Kind, type | Values |
|---|---|---|
| `<result>` | 10, `u64` | the regions `R`, then `k` |
| `<result>/valued` | 10, `u32` | by category, `R` values: the nodes of the region that have a value |
| `<result>/category` | 10, `u32` | by category, `R · k` values: each category as the smallest node of the graph that has it |
| `<result>/count` | 10, `u32` | by category, `R · k` values: the region's nodes of that category |
| `<result>/ranked` | 10, `u32` | by score, `R` values: the nodes kept, at most `k` |
| `<result>/node` | 10, `u32` | by score, `R · k` values: those nodes |

The values of region `r` start at `r · k`; places that are not used hold 0.

- **By category.** The categories come by decreasing count; those of equal counts by their
  text, byte by byte. A category is a text, not a dictionary code. The nodes of all the
  others are `valued` minus the counts; the nodes without a value are the region's `nodes`
  minus `valued`, and are in no category. So the counts of a region and of its others add
  up to `valued`, that of the children of a region to its own, and that of the root is the
  number of values of the column.
- **By score.** The nodes come by decreasing score, those of equal scores by node id. A
  node without a value, or whose value is not a number, has no score.

`everygraph verify --deep` computes every stored summary of the file's graph again and
compares it, value for value.

**Decided here.**

- **A category is stored as a node that has it**, not as a dictionary code: the column
  digest does not cover the codes (`eg-container.md` § 6), so the same column written
  again could have others under a summary that is still valid.
- **What is left is derived, not stored**, as the cut is in § 5.
