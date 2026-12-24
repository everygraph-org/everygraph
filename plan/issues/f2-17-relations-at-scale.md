---
title: Metamorphic relations at scale, on the adjacency the engine builds
milestone: F2 · Engine on every machine
labels: type:infra, area:algorithms, P2, risk:low, size:M, later
---
**Goal.** The oracle's metamorphic relations (relabel, union, cut, reverse, scale, zero-arc, reroot, diagonal) run on tier-2 graphs in the nightly job, so a wrong answer that appears only at scale is caught.

**Context.** {{#m3-16-metamorphic-oracle}} runs the relations on the CI corpus; `oracle/run-nightly.sh --relations` runs them on two tier-1 graphs (com-youtube, roadnet-ca), but by hand: no workflow schedules it (`oracle/README.md`; the scheduling is a box of {{#m3-11-determinism-ci}}). On com-livejournal the oracle's own projection alone needs about 13.9 GB (estimate: 34.7 M rows × 400 B, `golden::estimate`), and union doubles it, above the 8 GB limit. The engine's compressed adjacency holds the same graph in a small fraction of that.

**Design.** Build each transformed graph with the engine (`.eg` through ingest, or a view), run the kernels on it under the planner, and compare with the relation's expected answer on the untransformed result. No second in-memory projection.

**Acceptance criteria**
- [ ] The reference validator's Leiden floor (best − 0.10) checks something on every graph: on rmat-20-a570 it is below 0 (PR #529).
- [ ] The nightly job runs every relation on at least one tier-2 graph of two families (social and road or web), under an 8 GB limit, with 0 findings or a filed issue per finding.
- [ ] A seeded bug that appears only above the CI corpus size is caught (test).

**Depends on** {{#m3-16-metamorphic-oracle}}, {{#m3-11-determinism-ci}}
