---
title: Every graph of the validation subset is built as a cell of the matrix
milestone: F2 · Engine on every machine
labels: type:infra, area:bench, P1, risk:low, size:M, later
---
**Goal.** The build guarantee is checked on every graph of `validation`, not on the 13 whose input ingest reads today.

**Context**
- PR #876 ({{#f2-48-reports-say-what-ran}}) made a build a cell: `everygraph ingest` under `MemoryMax` = its budget, cold, at the smallest budget a bisection finds. Five graphs write a skipped row with the reason: twitter-2010 and sk-2005 (BVGraph input), ldbc-graph500-22 and ldbc-dota-league (`tar.zst`), sx-stackoverflow (no header line).

**Acceptance criteria**
- [ ] twitter-2010 and sk-2005 built as cells from their BVGraph files, once {{#f2-45-bvgraph-import}} reads them
- [ ] ldbc-graph500-22 and ldbc-dota-league built as cells (a recipe that reads `tar.zst`, through a reader of the product or a documented unpack step whose memory the cell counts)
- [ ] sx-stackoverflow built as a cell (its recipe names its columns)

**Depends on** {{#f2-45-bvgraph-import}}
