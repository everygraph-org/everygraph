# ADR 0034: one per-node array type, with its placement

- **Status:** accepted
- **Open:** #500, u64 ids inside
- **Open:** #500, interleaved and replicated placement, and huge pages
- **Open:** #1226, one allocation on every target

## Context

Almost every operation holds state for each node. If each kernel brings its own container, each
one repeats the reservation of memory, the capture of errors and the index, and each one gets a
limit of its own. Placement on machines with several memory nodes and the width of the index
are hard to add once many kernels depend on many types.

## Decision

**`NodeArray` is the one type for an array of fixed length, with one element per node or per
entry, plain or atomic.** It has:

- **the segment rule of ADR 0002;**
- **a length that is set once,** from the work that the operation declares (ADR 0032), so it
  never grows by doubling;
- **a reservation in the memory ledger** before the allocation, which can fail;
- **a u64-capable index,** while node ids inside kernels stay u32 (ADR 0003);
- **a placement.** Today there is one, first touch: a page belongs to the memory node of the
  thread that writes it first.

On a 64-bit target a kernel indexes it directly. An element owns no memory of its own.

`SegVec` is only for an array that grows. A branded view such as `NodeCells` adds unchecked
indexing by the nodes of one plan; it owns no other container.

**Pages.** One rule, `Pages::rounding`, says from which size a block holds whole pages. The
ledger counts each block so rounded. The planner adds the most that the rule can add to the
arrays it counts, a page less one byte for each. So a plan that fits at its smallest budget is
not refused during its run because of rounding.

On Windows the stated rule is no rounding. The process heap commits a large block in whole
pages beside a header of its own, and neither its threshold nor its header is documented. The
gap is less than one page for each array, and the reserve (ADR 0035) carries it.

Placement is chosen from what the operating system states (memory nodes, page sizes), never
from a measured speed (ADR 0031).

## Why

- **One type removes a class of failures.** With five containers, a weighted PageRank failed on
  a graph of 8.4 million nodes after a plan that said it fits: one container had a limit that
  the plan did not know.
- **One large segment is right on 64-bit targets.** ADR 0002 has the measurement. PageRank on
  2^29 nodes stays within 0.3 % of the plan's estimate (exploratory).
- Production engines keep one array type with the allocation policy in one place (the
  sequences of GBBS, the arrays of Ligra).

## Consequences

- A new operation asks for a `NodeArray` and gets its limit, its accounting and its placement
  with it.
- Huge pages and other placements are not used, and their gain is not known: it needs a
  machine with several memory nodes.

## What would change it

- A 64-bit platform refuses one large allocation that the budget allows: ADR 0002 says what
  happens then.
- Huge pages that save more time than their rounding costs, on the graphs of the validation
  matrix. They would then be asked for by default.
