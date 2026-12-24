---
title: Components and strong components close their gaps to GAP Afforest, FastCC and GBBS
milestone: F2 · Engine on every machine
labels: type:experiment, area:algorithms, P1, risk:medium, size:M, lab-evidence, later
---
**Goal.** For components and strong components, find the cause of each gap to the best known implementation and close it with a design that keeps the same bits, or record why it stays. Split out of {{#f2-05-kernel-gaps}} on 2026-12-08, which keeps the scan kernels' arms: each issue is one lane.

**Context.** Official, orkut, 16 threads (`bench/results/references/20261127T023349Z-2510b9c16c0a.jsonl`): components 1.43× GAP Afforest. The arms come from `docs/research/review-2026-12/r2-kernels/synthesis.md` § 3 and § 5; FastCC's numbers are leads, not targets (REPORT § 11 item 9).

**Arms.** Each is a lab copy of the product kernel, an interleaved A/B against the product kernel and the best known code on the same graphs and threads, with result hashes compared. An arm whose gain does not hold across the graphs is dropped and the result recorded.
- [ ] **Components, after FastCC** (r2 T18, P9): max-degree root from stored degrees, one edge-split push, per-worker pull with early exit, union–find on the rest, canonical labels. orkut, twitter-sym, Friendster; against `components.rs` and GAP Afforest.
- [ ] **Components on community orders**: WCC was 1.2–2.0× slower on community orders than on input ids (`9f0476a5d069:lab/m1-09-hierarchy-order/results/README.md`); find the cause, and compare first-neighbour against hybrid k-out sampling on a web graph in crawl order (uk-2005, once in the registry).
- [ ] **Strong components** (PR #277): BGSS without vertical granularity control and hash bags; against GBBS and PASGAL SCC on web-google, roadNet-CA, twitter-2010.

**Acceptance criteria**
- [ ] Each arm above has a lab README with the interleaved A/B (ratio with interval, graphs, threads, precision, storage) and a decision: landed, or dropped with the cause.
- [ ] Each landed arm keeps result hashes identical on the determinism grid ({{#m3-11-determinism-ci}}).

**Depends on** nothing.
