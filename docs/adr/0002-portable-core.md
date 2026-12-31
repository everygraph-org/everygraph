# ADR 0002: a core that is portable by construction

- **Status:** accepted
- **Open:** #1226, one allocation for each per-node array on every target

## Context

One core runs as a native library, out of core on a laptop, and in a browser tab. Each target
removes something that the others take for granted. The browser has no file system, no memory
map and no ordinary threads. A run out of core must read its input again. A wasm32 module has
4 GiB of memory in all.

## Decision

`everygraph-core` assumes no file system, no memory map and no operating system thread.

- **Input** goes through `ByteSource`: positional reads, in pieces, that can be repeated.
- **A builder works in two passes:** it counts, then it fills. It never grows one large
  allocation.
- **Every large allocation can fail** and is counted in the memory ledger before it is made.
- **Parallelism** sits behind one facade.

**The segment rule.** A large array is held in segments. Their size depends on the target,
never on the graph:

- on a 64-bit target, one segment as large as the array needs, limited only by the budget;
- on wasm32, segments of at most 1 GiB.

`everygraph_core::MAX_SEGMENT_BYTES` states the rule. `NodeArray` (ADR 0034), the growing
`SegVec`, the parts of the raw copy, the tables of the identifier dictionary and the buffers
that a build reads back all apply it. On a 64-bit target no hot loop goes through a table of
segments.

**Windows follows the 64-bit rule.** Windows commits memory when it is allocated, not when a
page is first touched, so an allocation above what it can commit fails at once. Two things keep
that failure out of a run: the ledger counts an array whole before the array exists, and the
budget stays below the commit charge that is left and below the limits of the innermost job
object. The limit of a job is shared with the other processes in it: what it leaves is the
limit less the peak of the job, so it is never read too high. A limit
set only on an outer job is not read.

## Why

- **Segments cost time where the kernel follows pointers.** At 2^29 nodes and 16 threads
  (exploratory, two synthetic graphs), 1 GiB segments take 1.00 times one segment for PageRank
  and 1.47 to 1.56 times for union–find, where each hop waits for the look-up. Segments of 2^16
  elements take 1.71 to 1.84 times on com-livejournal and orkut (official). Records:
  `3ee50142d:docs/research/review-2026-12/r8-scale/experiments/e1.md`,
  `3ee50142d:bench/results/segvec/20261125T210132Z-14b90a211e8d.jsonl`.
- **wasm32 needs them.** It refuses one allocation above 2 GiB.
- **Two passes halve the peak.** com-livejournal in Chromium: 850 MB of memory with one pass
  over the text, 438 to 505 MB with two.
- **Tried and lost:** 1 GiB segments on every target, which also stopped every operation at
  2^27 nodes; and 64-bit WebAssembly as a way out of the 4 GiB, which was 3.1 times slower on
  PageRank (com-livejournal, 1 thread, Node) and which Safari does not have.

## Consequences

- An array that grows in one segment holds the old and the new range at once, and reserves
  both. Per-node state has a fixed length, so it does not grow.
- On wasm32 the planner refuses, with the reason, an operation whose per-node state, pair
  weights, raw copy or in-lists built in memory need more than one segment.
- `crates/everygraph-io/tests/commit_limit.rs` and `job_memory_limit.rs` hold the Windows rule.

## What would change it

- A 64-bit platform of the validation matrix (ADR 0030) refuses one large allocation that the
  budget allows. That platform then gets the rule of wasm32.
- The browser leaves the product. The 1 GiB segments then have no reason.
