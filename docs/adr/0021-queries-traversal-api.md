# ADR 0021: questions on nodes are a traversal API with limits, and there is no query language

- **Status:** accepted
- **Open:** #840, the queries on nodes from the command line and Python
- **Open:** #1043, one shortest path between two nodes
- **Open:** #91, all shortest paths, the `k` shortest, and paths with limits
- **Open:** #110, a query language through an engine that exists

## Context

Users ask about one node (neighbours, what is near, a path) as well as about the whole graph. A
query language is a large thing to build, and the strength of this engine is a kernel in the
process of the user.

## Decision

- **A traversal API:** neighbours, degrees, common neighbours, edges between two sets, the nodes
  within `k` hops, paths. Each call has a `limit` on its rows and a `timeout`. "Budget" is a
  word for memory only.
- **We do not build a query engine.** A language, GQL or Cypher, comes by one embedded engine
  that reads our graphs. Results through it are outside the promise of the same answer, and the
  documents say so.
- **A bridge that copies the graph counts the copy in the budget.** LadybugDB takes only 64-bit
  ids, so a copy of com-friendster is about 29 GB by arithmetic.

## Why

- **A direct call is fast enough to need no plan.** On one thread, warm, a path between two
  nodes takes 0.16 ms (com-livejournal) and 0.56 ms (twitter-2010) at the median on the default
  storage, 1.13 to 1.41 times the time on raw arrays.
- **The engines exist.** LadybugDB mounts tables from Arrow arrays, and Grafeo has an interface
  that a reader of `.eg` can implement. Neither was run on our files.
- Through their query interfaces a path on com-livejournal took 6.4 ms in Neo4j and 2,550 ms in
  LadybugDB. This is not a like-for-like comparison: it shows where the cost lies.

Exploratory.

## Consequences

- A query holds its memory through the budget, and is refused before it reads a list when its
  answer could not fit.
- A cut by `limit` gives the same rows on every run. A cut by `timeout` does not.

## What would change it

- Most users cannot ask their questions with this API.
- Queries on the default storage need a raw copy in memory to be fast enough.
