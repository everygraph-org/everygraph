# ADR 0038: one graph model, and what stays outside it

- **Status:** accepted
- **Open:** #984, a table where a column gives the type of each row
- **Open:** #459, the type of a node in the map file

## Context

"Every graph" is the first aim of the product. Many kinds of graph (layers, types, hypergraphs,
graphs that change) could each ask for a form of their own. This record says how each is
expressed, and which are outside.

## Decision

**A name or a rule is reserved in a format when a later change would cost a major version. The
general form is built when a second real use exists.**

1. **One model.** A graph is nodes, pairs that are all directed or all undirected, the events of
   each pair, and columns over nodes, pairs and events.

   | Kind | How it is expressed |
   |---|---|
   | types of nodes that number themselves apart | a set of identifiers for each type, named when the file is read; the type is part of the name of a node, `film:1` |
   | any other type of node or edge; layers over the same nodes | a column, and a view of one value |
   | links between layers | one node for each thing and layer |
   | a relation of three or more nodes | a node of its own |
   | a sign, a probability | a number on an edge: a weight, a cost or a filter |
   | a graph that grows | states that never change, one identity for each batch ([ADR 0028](0028-pairs-and-events.md)) |

   An operation gives no meaning to a type, a layer or a sign that its parameters do not name.
   It refuses a value that its definition excludes.
2. **Three ways to derive a graph.** A view filters. The engine builds a representation and
   never shows it. An operation writes a new graph, whose record names its parent. Joins and
   groups of rows are done before the file is read. There is no algebra of graphs.
3. **A layout is a result, and a map is a plane.** Two layouts of one graph are two results.
4. **The product extends by data first.** Structure, columns and results enter and leave as
   Arrow, and a program can hold the engine in Rust. The registry
   ([ADR 0032](0032-operation-registry.md)) has no interface for plugins.

**A mixed graph,** with some edges directed and some not, has no form of its own. An undirected
edge is written as two opposite arcs, with a column that marks them. What follows arcs, or asks
only if two nodes are joined, answers as on the mixed graph: PageRank, searches, paths,
components, cores, triangles. What counts edges counts such an edge twice: `num_edges`, and
weighted degrees and communities with the default weight. For those two, `weight=False` or a
column with half the weight on each arc is right. **That column is wrong for PageRank,** so the
weight is chosen for each call.

**Outside the model:** edges of three nodes as a form of the adjacency, graphs whose neighbours
are computed, changes in place, a schema with constraints, eigensolvers, the training of
embeddings, maps in three dimensions.

**Put off, not refused:** a language that describes a picture, plugins, algorithms over time, and
layers that act on each other. Each comes back by one of the events under "What would change it".

## Why

- Each form of its own would need a kernel, a format and a reader for itself. A column and a
  view need none.
- One kind did not fit a convention: a table of two types that both count from 1 was read as one
  set of nodes, a wrong graph with no warning. So types have a place in the dictionary.

Nothing was measured: this is a decision on scope.

## Consequences

- A request for one of these kinds is answered with its expression here, or with this record.
- A key of two columns is joined into one before the file is read.

## What would change it

- A kind that is expressed by a convention gives a wrong answer that a user cannot see.
- Two operations that users ask for need the same meaning of a type, a layer or a time, and
  cannot take it as a parameter.
- A program outside this repository needs an operation of its own, and Arrow in and out costs it
  more than the operation.
