# ADR 0038 — One graph model, and what stays outside it

- **Status:** accepted
- **Decision:** § 4 in [DESIGN.md](../DESIGN.md#4-decisions), row D33
- **Date:** 2026-12-25

## Context

"Every graph" is the product's first aim. A strategic handoff
(`docs/research/handoff-2026-12/handoff.md`) proposed 18 generalizations, from a
transformation algebra to hypergraphs and three-dimensional maps. The two formats freeze
at 0.1 (#273, #459): a name that is missing then can cost a major version. Until this record
no text said which kinds of graph are outside the model, so each could be proposed again.

## Decision

**A name or a rule is reserved before a freeze when a later change would cost a major
version. The general form is built when a second concrete use exists.** By that rule:

1. **One model.** A graph is nodes, pairs that are all directed or all undirected, the
   events of each pair, and columns over nodes, pairs and events. These kinds are
   expressed in it:

   | Kind | How |
   |---|---|
   | types of nodes that number themselves apart | a set of identifiers for each type named at the ingest; the type is part of a node's name, `film:1` |
   | any other type of node or edge; layers over the same nodes | a column, and a view of one value |
   | links between layers | a node per entity and layer |
   | a relation of three or more nodes | a node of its own, in an incidence graph |
   | a sign, a probability | a number on an edge: a weight, a cost or a filter |
   | a graph that grows | immutable states, one identity per appended batch (ADR 0028) |

   An operation never gives a type, a layer, a sign or a probability a meaning that its
   parameters do not name. It refuses a value that its definition excludes. A node's name
   has one identifier: a key of two columns is joined into one before the ingest.
2. **Three ways to derive.** A view filters, and views chain; the engine builds a
   representation and never shows it; an operation writes a new graph, whose record names
   the parent by its graph identity, and the columns that it read by their digests. There is
   no algebra over graphs and no optimizer for one: joins and groupings of rows are done
   before the ingest.
3. **A layout is a result, and a map is a plane.** Two layouts of one graph are two results.
   Positions may come from the user: the format reserves the kind `coordinates` (ADR 0037).
4. **Extension is by data first.** The structure, the columns and the results leave and
   enter as Arrow; a program embeds the engine in Rust. The registry (ADR 0032) stays
   internal, with no interface for plugins.

**A mixed graph** (some edges directed, some not) has no form of its own. Each undirected
edge is written as two opposite arcs, with a column that marks them. What follows arcs, or
asks only whether two nodes are joined, answers as on the mixed graph: PageRank,
breadth-first search, paths, components, core numbers, triangles, distinct neighbours. What
counts edges, or adds both directions, counts such an edge twice: `num_edges`, and weighted
degrees and communities with the default weight. For those two, `weight=False` or a column
with half of the weight on each arc gives the right answer (`docs/spec/graph-semantics.md`
§ 3, § 6); that column is wrong for PageRank, so the weight is chosen for each call.

Outside the model: hyperedges as an adjacency of their own, graphs whose neighbours are
computed, change in place, a schema with constraints, eigensolvers and the training of
embeddings, maps in three dimensions. Deferred, with the event that brings each back: the
register's table (a language for visualizations, plugins, temporal algorithms, layers that
interact).

## Evidence

Nothing was measured: this is a decision on scope. The verdict on each proposal, with the
practice of nine products and its sources, is in the register
(`docs/research/handoff-2026-12/register.md`); what exists today, in the matrix beside it.
One thing was observed: a table of two types of node that both count from 1 is read as
one set of nodes, a wrong graph without a warning.

## Consequences

- The dictionary holds a set of identifiers for each type before the `.eg` freeze, and a map
  names the type of a node before the `.egmap` freeze.
- The two formats need no other change of principle; what must be true before each freeze is
  in `docs/research/handoff-2026-12/seams.md`.
- A request for one of the kinds above is answered with its expression in the model, or
  with this record.

## What would change our mind

- A kind expressed by convention gives a wrong answer that a user cannot see, as the
  identifiers of two types of node did.
- Two operations that users ask for need the same meaning of a type, a layer or a time,
  and cannot take it as a parameter.
- A program outside this repository needs an operation that the registry would refuse, and
  Arrow in and out costs it more than the operation itself (measured).
