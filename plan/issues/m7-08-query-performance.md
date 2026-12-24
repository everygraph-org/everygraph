---
title: Point-query speed on the compressed store: flat index tier and a lean single-list decode
milestone: F2 · Engine on every machine
labels: type:feature, area:query, P2, risk:medium, size:M, lab-evidence, later
---
**Goal.** Point queries on the compressed store come close to raw arrays at the query level, measured at a stated level, and the planner chooses the index tier for queries from counts.

**Context**
- Review r5 E1 (`docs/research/review-2026-12/r5-storage/experiments/e1.md`, exploratory): a flat index (16 B per node, built in 0.23 s on orkut) locates 4–6× faster than Elias–Fano and removes 76–83% of the locate cost. Locating is 3% of the compressed-against-raw gap on orkut (the EF index fits L3) and 41% on twitter-sym. The rest is decode: 1,583–1,805 instructions per list against 167–210 raw.
- At the query level the gap is small: `neighbors()` throughput passes ADR 0004's test with EF on orkut; p50 at 16 concurrent queries passes on twitter-sym only with the flat index. At the source level (`Source::list`), both fail.
- On other graph families (r11 G1, `docs/research/review-2026-12/r11-architecture/experiments/g1-generality.md` § 5, exploratory): on the sk-2005 web graph (71 entries per node) neighbour p50 is 1.39× of raw with Elias–Fano and 1.14× with the flat index (+16% memory). On the europe-osm road graph (2.1 entries per node) it is 2.41× and 1.64×: the gap is a fixed per-call decode cost, not locating, and the flat index (16 B per node) costs 815 MB, about 4× the 199 MB store. The predictor is entries per node.
- #307's first throughput figure did not reproduce and is dropped. ADR 0004's trigger is amended to state its measurement level (REPORT § 3.3, § 5.1).
- The flat index as one array meets 1 GiB at 67 M nodes at 16 B per node (REPORT § 6.11): it is built on the per-node array type ({{#f1-03-node-array}}).
- From #90's first implementation (exploratory, `pq_bench`, PR of #90): 3-hop with a 10k limit and common neighbours slower on compressed lists than raw on orkut; twitter-2010 and Friendster not run (raw arrays above the 8 GiB limit).

**Design.** A tiered index as databases keep hot index pages resident: the flat index is a derived representation built under the budget only when the graph has many entries per node, its index does not fit the last-level cache, and the operation is query-shaped. On low-degree graphs (road graphs) it is never built: it costs more memory than the store and leaves the decode cost. The choice is by counts (entries per node from the graph statistics of {{#f1-05-graph-stats}}, index bytes, cache size from the OS), never timers (REPORT § 6.10); the cut on entries per node is one named constant set from the matrix with its evidence. Then a lean decode path for one list (one select, no batch set-up), with the range check fused into the decode.

**Acceptance criteria**
- [ ] The flat index as a derived representation on the per-node array, reserved in the ledger, chosen by the planner from counts; `explain` shows it.
- [ ] On a road graph (roadNet-CA in a test) the planner builds no flat index, and `explain` says why (few entries per node).
- [ ] A lean single-list decode; results identical to the batch decode (property test on the corpus).
- [ ] An interleaved comparison at the source level and at the query level (Python call), stated in each row, compressed with each tier against raw arrays, on orkut, twitter-sym, twitter-2010, Friendster, a web graph and a road graph of the matrix, 1 and 16 threads: neighbours, common neighbours, 3-hop with a limit; recorded in a result file.
- [ ] ADR 0004's trigger evaluated at its stated level in the official window of {{#f2-99-close}}; if it fires, a new ADR (CLAUDE.md § 5).

**Depends on** {{#f1-03-node-array}}, {{#f1-05-graph-stats}}, {{#f2-56-queries-and-views-exposed}}, {{#f2-30-representations-by-declaration}}
