# ADR 0034 — One per-node array type, with placement

- **Status:** accepted, partly validated
- **Decision:** D2 in [DESIGN.md](../DESIGN.md#4-decisions) (the array type that applies ADR 0002's segment rule)
- **Date:** 2026-11-30

## Context

At 8c2e8cdd per-node state lives in five container types: `SegVec`, `Vec<Atomic…>` with
its own ledger reservation (four copies), `NodeCells`, SCC's `Pieces`, and the community
crate's `Column` (`docs/research/review-2026-12/r11-architecture/synthesis.md` § 3.1, A4;
code read). Each repeats the reservation, the error capture and the indexing. `SegVec`
caps a segment at 1 GiB, so every operation is refused above 2^27 nodes (audit C1), and
pair weights, sibling and raw copies hit the same cap (C2, C21, C22). Audit D-01: the
default weighted `pagerank()` failed on a graph of 8.4 M nodes after a plan that said it
fits.

Production engines keep one array abstraction for this (GBBS's sequences, Ligra's
arrays), with allocation policy in one place. Placement on NUMA machines and the index
width are hard to add after many kernels use five types (r8 L1–L3, L10).

## Decision

**One per-node array type, plain and atomic, reserved in the memory ledger, replaces the
five.** It has, from its first version:

- **the segment rule of ADR 0002:** one segment as large as needed on 64-bit native
  targets; segments of at most 1 GiB on wasm32;
- **placement:** first touch, which is right on one memory node. A place for a
  placement setting exists in the type; interleaved or replicated read-only placement
  and huge pages are added by #309 (server cartography) on many-core and NUMA
  machines, where they can be measured (r8 § 4, from papers; not
  testable on this host). The ledger counts the rounding to the page size of whatever
  pages the array gets;
- **a u64-capable index**, while node ids stay u32 inside kernels until #114 (ADR 0003);
- **fallible allocation**, sized once from the registry's counted work (ADR 0032), so a
  per-node array never grows by doubling.

Kernels index it directly on 64-bit targets; no hot loop goes through a segment table
there.

## Evidence

- r8 E1 (ADR 0002; exploratory; `docs/research/review-2026-12/r8-scale/experiments/e1.md`):
  1 GiB segments cost 1.00× for the PageRank pull and 1.47–1.56× for union–find at 2^29
  nodes; one large segment runs WCC and PageRank at 2^29 nodes in the product with peaks
  within 0.3% of the plan for PageRank, and removes D-01.
- Code read (r11 § 3.1): the five types and their four copies of the reservation code.
- `coherence.md` § 3.10: the flat index (16 B per node; ADR 0004 condition 6) is one
  per-node array; under the 1 GiB rule it would stop at 67 M nodes. With this type it
  does not.

Not measured: huge pages and their rounding on graphs of this size; interleaved or
replicated placement (one socket here; rented machines need the owner, REPORT § 10);
wasm32 with the new type. Eager commit on Windows is tested pass/fail (ADR 0002).

## Consequences

- `NodeArray` is the type, with first-touch placement; every fixed-length per-node and
  per-entry array is one, and `SegVec` is only a vector that grows. `NodeCells` stays as
  a branded view over a `NodeArray<AtomicU32>`: it owns no other container, and it adds
  only the unchecked indexing by a node of its plan (`edge_map/node.rs`), as the other
  branded views do. #309 adds interleaved and replicated
  placement and huge pages.
- Page rounding has one rule, `Rounding` (`Pages::rounding`): a block of `from` bytes or
  more holds whole pages. The ledger counts each array's blocks so rounded. The planner
  adds the most the rule can add to the arrays it counts: a page less one byte per
  array, the arrays of a holder bounded by its bytes (`Bytes::blocks`). So a plan that
  fits at its smallest budget is not refused during its run by the rounding.
- On Windows the arrays come from the process heap, which commits a large block in
  whole pages beside a header of its own. The rule there is no rounding: the heap's
  threshold and header are not a documented interface, so a stated rule could be
  wrong in either direction. The gap is less than one page per array, and the reserve
  inside the budget carries it.
- Placement is chosen from what the operating system states (memory nodes, page sizes),
  never from a probe of rates (ADR 0031).

## What would change our mind

- A 64-bit platform of the validation matrix refuses one large allocation while the
  budget allows it: that platform uses 1 GiB segments, and its kernels pay the segment
  lookup, by an amendment of ADR 0002.
- Huge pages cost more in rounding than they save on the matrix's graphs: they are not
  asked for by default.

## Closed by

#114 (u64 ids inside); #309 (placement and huge pages, on rented machines when the owner
pays); #22 (memory bandwidth).
