# ADR 0003 — Dense u32 node ids by default

- **Status:** accepted
- **Decision:** D3 in [DESIGN.md](../DESIGN.md#4-decisions)
- **Date:** 2026-11-25
- **Amended:** 2026-11-30, by the review of 2026-12 (`docs/research/review-2026-12/REPORT.md`
  § 6.5, § 6.10; r8 L10; r9 R4): u32 inside, u64-capable outside; ids are never reused;
  the id is not a type parameter.

## Context

Graph kernels are dominated by memory traffic over adjacency targets and O(n) state. The
width of a node id sets both. Most target graphs have fewer than 2^32 nodes; the largest
public ones (web crawls) do not.

## Decision

Node ids are dense u32 inside the engine: in kernels, in per-node state and in the stored
adjacency. Offsets on disk are u64 (or Elias–Fano coded). Everything a user or another
program sees is **u64-capable**: public ids in the Rust, Python and CLI interfaces, result
columns (ADR 0033) and the index of the per-node array type (ADR 0034). A stored result
column of node ids is u32 while the graph has fewer than 2^32 nodes, and u64 otherwise
(`docs/spec/eg-container.md` § 6). A build with u64 ids inside, for graphs of 2^32 nodes
or more, comes later (#114).

**Ids are never reused.** A node or edge id, once given, names the same node or edge for
the life of the file: through appends, merges and compaction. A node whose events were
all retracted keeps its id. Every stored result and map is an array indexed by node id, so
a reused id would silently change what an old result describes (r9 R4).

## Evidence

- **Cost of u64 targets** (FINDINGS "Idle-machine re-runs", B1 table; idle; orkut;
  PageRank 20 iterations, 32 threads, heap-loaded, uncompressed;
  `79446ebc88b2:lab/b1-core/results/bench/kernels.jsonl`, label `probe`): f32 state 0.70 s with u64
  targets vs 0.375 s with u32 (+87%); f64 state
  0.80 vs 0.47 s (+71%). One kernel, one graph.
- **The compressed form does not care** (FINDINGS § C; shared): gap codes give identical
  bits/edge with ids shifted by 2^33 (`9f0476a5d069:lab/c-compression/results/idwidth.json`); offsets
  must be u64 or Elias–Fano, which cost 0.13–0.16 bits/edge (FINDINGS § C).
- wasm32 addresses 4 GiB in total (ADR 0002), which u64 ids would fill twice as fast.

## Consequences

- The id is not a type parameter: the code has `NodeId(u32)`
  (`crates/everygraph-core/src/ids.rs`). The first text of this ADR said it would be one;
  it never was. The u64 build of #114 is therefore a change of the core's id type, not a
  second instantiation. What keeps it small: the per-node array's index is u64-capable
  from its first version (ADR 0034), and public ids are u64-capable from 0.1.
- Until #114, graphs with 2^32 nodes or more are unsupported. The ingest refuses such an
  input with a clear error instead of overflowing (#34).

## What would change our mind

- #114 shows a u64-id build that the paired-round gate (#55) cannot tell from the u32
  build on the validation matrix (ADR 0030), for the scan and pointer-chasing kernels.
  One id width inside would then be simpler than two.
- Graphs with 2^32 nodes or more become a v0.1 target.
