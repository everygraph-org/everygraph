# ADR 0003: node ids are dense u32 inside, and u64-capable outside

- **Status:** accepted
- **Open:** #114, a build for graphs with 2^32 nodes or more

## Context

A graph kernel spends its time moving neighbour ids and per-node state through memory. The
width of a node id sets both. Most graphs have fewer than 2^32 nodes; the largest web crawls
do not.

## Decision

- **Inside the engine a node id is a dense u32:** in kernels, in per-node state and in the
  stored lists. It is the type `NodeId(u32)`, not a type parameter.
- **What a user or another program sees is u64-capable:** the ids in the Rust, Python and
  command-line interfaces, the stored result columns (ADR 0033) and the index of the per-node
  array (ADR 0034). Offsets are u64. A stored column of node ids is u32 while the graph has
  fewer than 2^32 nodes, and u64 otherwise (`docs/spec/eg-container.md` § 6).
- **An id is never reused.** Once given, a node id or an edge id names the same node or edge
  for the life of the file, through appends, merges and compaction. A node whose events were
  all taken back keeps its id.
- An input with 2^32 distinct keys or more is refused with a clear error.

## Why

- **u64 neighbour ids are slow.** PageRank with uncompressed u64 ids takes 87 % longer with
  f32 state and 71 % longer with f64 (orkut, 32 threads, idle host, exploratory).
- **The file does not depend on it.** Gap codes of the lists have the same size when every id
  is shifted by 2^33.
- **An id that is reused changes old answers in silence:** every stored result and every map
  is an array indexed by node id.

## Consequences

- A build for larger graphs changes the id type of the core; it is not a second instance of
  the same code. The u64-capable index and the u64-capable public ids keep that change small.

## What would change it

- A build with u64 ids that the paired benchmark gate cannot tell from the u32 build, on the
  scans and the pointer-chasing kernels of the validation matrix (ADR 0030). One width would
  then be simpler than two.
