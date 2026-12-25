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
   events of each pair, and columns over nodes, pairs and events. Every other kind is
   expressed in it:

   | Kind | How |
   |---|---|
   | typed nodes or edges, layers | a column, and a view of one value |
   | nodes of two tables with their own identifiers | one identifier space per table; the space is part of a node's name |
   | a relation of three or more nodes | a node of its own, in an incidence graph |
   | a sign, a probability | a number on an edge: a weight, a cost or a filter |
   | a graph that grows | immutable states, one identity per appended batch (ADR 0028) |

   An operation never gives a type, a layer, a sign or a probability a meaning that its
   parameters do not name. It refuses a value that its definition excludes.
2. **Three ways to derive.** A view filters, and views chain; the engine builds a
   representation and never shows it; an operation writes a new graph, whose record names
   the parent by its graph identity. There is no algebra over graphs and no optimizer for
   one: joins and groupings of rows are done before the ingest.
3. **A layout is a result, and a map is a plane.** Two layouts of one graph are two results.
   Positions may come from the user: the format reserves the kind `coordinates` (ADR 0037).
4. **Extension is by data first.** The structure, the columns and the results leave and
   enter as Arrow; a program embeds the engine in Rust. The registry (ADR 0032) stays
   internal, with no interface for plugins.

Outside the model: hyperedges as an adjacency of their own, graphs whose neighbours are
computed, change in place, a schema with constraints, eigensolvers and the training of
embeddings, maps in three dimensions. Deferred, with the event that brings each back: the
register's table (a language for visualizations, plugins, temporal algorithms, layers that
interact).

## Evidence

Nothing was measured: this is a decision on scope. The verdict on each proposal, with the
practice of nine products and its sources, is in the register
(`docs/research/handoff-2026-12/register.md`); what exists today, in the matrix beside it.
One thing was observed: a bipartite file whose two sides both count from 1 is read as one
set of nodes, and gives a wrong graph without a warning.

## Consequences

- The dictionary of identifiers gets spaces before the `.eg` freeze.
- The two formats need no other change of principle; what must be true before each freeze is
  in `docs/research/handoff-2026-12/seams.md`.
- A request for one of the kinds above is answered with its expression in the model, or
  with this record.

## What would change our mind

- A kind expressed by convention gives a wrong answer that a user cannot see, as the
  identifiers of two tables did.
- Two operations that users ask for need the same meaning of a type, a layer or a time,
  and cannot take it as a parameter.
- A program outside this repository needs an operation that the registry would refuse, and
  Arrow in and out costs it more than the operation itself (measured).
