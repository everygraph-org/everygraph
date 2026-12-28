# ADR 0033: a result is a set of named, typed columns over a declared domain

- **Status:** accepted
- **Open:** #1059, one stored form for the results with parts, such as a hierarchy
- **Open:** #114, ids inside the engine for more than 2^32 nodes

## Context

Results have many shapes: one value for each node, a table of pairs, a hierarchy, the ten first
rows, one number. Python, the command line and the graph file must handle each of them without
code for each operation.

## Decision

**A result is a set of named, typed columns over one of five domains:**

| Domain | Its rows |
|---|---|
| nodes | one for each node, in graph order |
| pairs | one for each pair |
| levels | the levels of a hierarchy, with its parts |
| rows | keyed by a node, alone or within a group: the nodes that a search reached, the members of a path, a table for each community |
| one | a single row: a count, a modularity |

- **The columns are known before the run,** from the parameters alone. The entry of the
  operation declares them ([ADR 0032](0032-operation-registry.md)).
- **The facts of the run** (iterations, regime, memory, passes) come with the result, and are
  never in its key.
- **Each operation has its own version,** which is in the key. A change of one algorithm keeps
  every stored result of the others.
- **Ids in a result** are those of the graph or of the user, never those of a view or a copy.
  Public ids can hold 64 bits. A stored column of ids is `u32` below 2^32 nodes and `u64` from
  there, and every reader accepts both.
- **A null means "no value for this row",** never a special number.
- **A stored result is stored as property columns are** (`docs/spec/eg-container.md` § 6,
  `docs/spec/eg-columns.md`). Its key is the identity of the graph, the operation, its version
  and its parameters. It names the columns and the results that it read by their digests, so a
  changed column makes stale only what read it.
- Ranking, the first rows and the largest value are written once, on the shared type.

## Why

- Polars and DuckDB also fix the columns of a result from the parameters, before the run. A
  user, a plan and a stored key can then name them.
- One stored form for properties and results is one reader, one set of checks, and files that
  Arrow tools read. Reading all values cost 0.78 to 0.93 times what a form of its own cost, and
  a look-up 1.6 to 3 microseconds more (exploratory).

## Consequences

- The identity of a graph is a digest of its content, so a file that is written again in another
  encoding keeps its results.
- Results with parts keep a form of their own (`docs/spec/eg-communities.md`) until #1059.

## What would change it

- A result whose shape depends on the data in a way that the parameters cannot say: the model
  gains a domain.
