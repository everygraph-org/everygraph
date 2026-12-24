---
title: Freed small blocks are not kept beyond the ledger: a process's anonymous memory stays within its ledger and the reserve's fixed part at every thread count
milestone: F2 · Engine on every machine
labels: type:feature, area:foundations, P0, risk:high, size:M, correctness
---
**Goal.** Promise 2 holds on every thread count: memory that the ledger has given back is also given back by the allocator.

**Context**
- The build cells of the validation matrix (queue run of 2026-12-09, b8f21ad01) killed dblp-author-paper at 282,198,496 B and osm-italy-2026-01 at 1,030,184,560 B. PR #915's lane found the cause: glibc keeps freed small blocks (below 128 KiB) in its per-thread arenas. dblp at its peak: 75.0 MB of arenas with 27.6 MB in use on 8 threads (`malloc_stats`, an LD_PRELOAD probe); anonymous peak above the ledger peak 0.3 / 29.5 / 34.8 / 42–46 MB at 1 / 2 / 4 / 8 threads; with `malloc_trim(0)` every 20 ms the cell was not killed. osm-italy: arenas 126.6 and 134.0 MB with 11.2 MB in use (exploratory, loaded host).
- Leiden fast mode on the random graph at 2^22 nodes (PR #918's lane, exploratory, loaded host): anonymous peak above the ledger 11.3–18.4 MB (deterministic mode 2.3–2.8 MB) with the same untracked heap in both modes; `MALLOC_ARENA_MAX=1` leaves 14.1–14.8 MB, `trim_threshold=0` 15.8 MB, `mmap_threshold=4096` 4.2 MB, `glibc.malloc.tcache_count=0` 1.35 MB: the per-thread cache holds it, not the arenas' count.
- `everygraph_io::Heap` (the product's allocator) serves large blocks itself; small blocks go to the system allocator.

**Acceptance criteria**
- [ ] The cause is removed, not counted: small blocks of the bulk holders come from large blocks, or `Heap` pools or trims small blocks, so freed memory is not kept per thread (production practice: jemalloc's and mimalloc's decay, glibc's `M_ARENA_MAX`/`malloc_trim`; choose by measurement)
- [ ] A test checks a build's anonymous peak against its ledger peak plus the reserve's fixed part at 1, 2, 4, 8 and 16 threads, and fails on today's code
- [ ] dblp-author-paper and osm-italy-2026-01 build as cells at their smallest budgets without a kill, and one byte below is refused (a queue run)
- [ ] Blocks below a page and the process heap on Windows are not kept beyond the ledger either: measure the Leiden fast-mode probe and the build cells at PR #930's head, then bulk holders in ingest and community or sub-page size classes in `Heap`; `ci.yml`'s `UNSAFE_PATHS` names `crates/everygraph-io/src/heap/`; `tools/matrix.py` rounds a cell's `MemoryMax` up to a page (PR #930's lane)
- [ ] The nightly sizes pass (#914; `the_process_stays_within_its_budget_nightly`, here at 99b8fab99 on 2026-12-10 03:54 and on GitHub every night to 2026-12-24): six cases hold 33 to 95 MB of anonymous memory beyond their ledger at every budget that runs them, while the process stays within its budget: `kcore on directed without in-lists/mapped` (random, 2^22 nodes: 94.9 MB beyond a ledger of 259.4 MB), `triangles on undirected/streamed` (random: 48.5 MB), `communities objective=cpm deterministic=false on undirected/mapped` (random: 37.3 MB), `communities on undirected/streamed` (random: 33.7 MB), `components strong on directed/mapped` and `… without in-lists/mapped` (hubs, 2^21 nodes: 42.9 and 40.7 MB). The cases are new in PR #938's suite; the page backend's kept blocks are the suspect (the kept-blocks box of {{#f2-13-small-untracked-slopes}}, an A/B of PR #948). The cause is shown by a run that records the kept blocks' peak, then removed, or the test's bound states what the closed memory model promises (ADR 0035). A correctness finding

**Depends on** nothing.
