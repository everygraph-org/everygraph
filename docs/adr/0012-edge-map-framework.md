# ADR 0012: one edge-map framework, and each kernel written once

- **Status:** accepted
- **Open:** #435, the resident share as a part of the compressed source

## Context

A kernel must run over lists in memory, in a memory map, in a stream and in a view, compressed or
raw, on many threads and in WebAssembly. To write it once for each of these multiplies the code
and the chance that two forms give two results (ADR 0014).

## Decision

**A kernel is one body, over one node and its list.** The framework
(`crates/everygraph-kernels/src/edge_map/`) calls it over every source, in many short calls.

- **The drivers** are a scan of every node that passes a filter, a scan that may stop early in a
  list, a pass over the nodes without their lists, and a frontier in lists taken here and there.
- **The layers above them** hold the loops that kernels share: `Frontier` (the nodes of a round
  and of the next), `Traversal` (push or pull, for a kernel whose answer is the same either
  way), `Buckets` (nodes ordered by an integer that goes down) and `NodeCells::unite`
  (union–find).
- **A shared primitive is added when its second user needs it,** not before.

**A source is sealed.** The trait `Source` cannot be implemented outside the framework, and every
method beyond the core ones has a default. There are three sources:

1. **compressed:** the lists of a file, from memory, a map or a stream (ADR 0011);
2. **raw:** a decoded copy (ADR 0004);
3. **view:** a mask over one of the others (ADR 0010).

In-lists that are built, the undirected projection and any other representation is data that one
of these sources reads, built under the budget with counted work (ADR 0032).

**An operation is wired once,** by its registry entry beside the kernel (ADR 0032). No operation
adds an arm to a central `match`.

A kernel that needs another algorithm in another regime declares both. The planner may choose
between them only when they give the identical result.

## Why

- **The framework costs little.** Against kernels written by hand on orkut, raw lists, 16
  threads, PageRank takes 1.09 to 1.10 times, components 1.05 and BFS 0.93 (official,
  `3ee50142d:bench/results/edge-map/20261127T062155Z-3b3befb5cf63.jsonl`).
- **Short calls matter in a browser.** One long call stays in the quick compiler of Chromium:
  PageRank on com-livejournal took 4.6 times as long as with the optimising one forced (1 thread,
  exploratory).
- **Shared loops make a kernel short.** GBBS writes BFS in about 40 lines because its `edgeMap`
  holds these loops. A registry shortens the wiring; only primitives shorten the kernels.
- **Tried and lost:** an open trait with a source for each case. One new method changed six
  implementations.

## Consequences

- A new kernel runs in memory, mapped, streamed and on views on the day it is written.
- Every list is checked to be in range when it is read, so the state for each node is then used
  without a check at each access.
- A gap to the best known implementation is looked for in the kernel first.

## What would change it

- A kernel stays slower than the best known one, like for like, and the framework is the cause.
  That kernel then gets a body of its own behind the same registry entry.
- More than half of the core kernels need one algorithm for each regime.
