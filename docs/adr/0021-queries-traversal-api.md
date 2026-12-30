# ADR 0021: questions on nodes are a traversal API with limits, and a language only after a trial

- **Status:** accepted
- **Open:** #840, the queries on nodes from the command line and Python
- **Open:** #1043, one shortest path between two nodes
- **Open:** #91, all shortest paths, the `k` shortest, and paths with limits
- **Open:** #110, the trial of a small language for shapes, and the language

## Context

Users ask about one node (neighbours, what is near, a path) as well as about the whole graph. Some
questions are a shape: three accounts that pay in a ring, two with the same third. A call for each
shape does not exist, and SQL needs a join for each step. A query language is a large thing to
build, and the strength of this engine is a kernel in the process of the user.

## Decision

- **A traversal API:** neighbours, degrees, common neighbours, edges between two sets, the nodes
  within `k` hops, paths. Each call has a `limit` on its rows and a `timeout`. "Budget" is a
  word for memory only.
- **No engine of others goes inside.**
- **A small language of our own for shapes, after a trial.** It is a read-only part of the standard
  one (ISO GQL, the part that openCypher shares), parsed by our code. It runs on the neighbours,
  the filters and the columns that exist, under the budget, with rows in graph order. It is a crate
  of its own above `everygraph-query`, with one entry in the registry, and changes no kernel.
- **The trial decides if it is built** (#110): ten questions of real use, each in SQL on DuckDB, in
  calls of the API, and in the language, with the lines, the time and the memory. If SQL is enough,
  the recipes of #95 are the answer, and this record says so.

## Why

- **A direct call is fast enough to need no plan.** On one thread, warm, a path between two
  nodes takes 0.16 ms (com-livejournal) and 0.56 ms (twitter-2010) at the median on the default
  storage, 1.13 to 1.41 times the time on raw arrays.
- **Through an engine of others neither guarantee holds:** its memory is not in our ledger, and its
  rows have an order only when asked. It also doubles the package: LadybugDB is a wheel of about
  10 MB, as large as ours. It takes only 64-bit ids, so a copy of com-friendster is about 29 GB by
  arithmetic.
- **SQL is a real rival.** DuckDB finds the 47 rings of three within three days among 400,000
  payments in 0.6 s, with a join of three tables that few people write (8 threads, a loaded host).
- Through their query interfaces a path on com-livejournal took 6.4 ms in Neo4j and 2,550 ms in
  LadybugDB. This is not a like-for-like comparison: it shows where the cost lies.

Exploratory.

## Consequences

- A query holds its memory through the budget, and is refused before it reads a list when its
  answer could not fit. The language, if it is built, has the same rule and both guarantees.
- A cut by `limit` gives the same rows on every run. A cut by `timeout` does not.
- The whole of the standard is not an aim: what is left out is refused, in words that say it.

## What would change it

- The trial shows that SQL, or the calls, answer the ten questions in as few lines and as fast.
- Queries on the default storage need a raw copy in memory to be fast enough.
