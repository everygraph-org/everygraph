---
title: Label propagation with LDBC Graphalytics CDLP semantics
milestone: F2 · Engine on every machine
labels: type:feature, area:algorithms, P1, risk:low, size:S
---
**Goal.** A deterministic label propagation in the 0.1 catalog (REPORT § 9.6) that gives exactly the LDBC Graphalytics CDLP outputs, so the Graphalytics track ({{#m8-11-graphalytics-eligibility}}) can also run all six algorithms. It is a kernel of its own, not a map preview and not a substitute for Leiden.

**Context.**
- Label propagation is in the 0.1 catalog (REPORT § 9.6) and is one of the six Graphalytics algorithms (REPORT § 9.2). The decided semantics (`design/DECISIONS.md` 2026-11-25, "Label propagation follows LDBC CDLP"): the initial label of a node is its position in the original key order, the most frequent label among the neighbours wins, ties go to the smallest label, a fixed number of iterations, synchronous rounds. On a directed graph both in- and out-neighbours count (Graphalytics specification).
- Not a preview: plain label propagation puts 65% of LiveJournal in one cluster (traag-2023-flpa, read in full; r3 T20). Sketch-based low-memory LPA loses most quality on road and k-mer graphs (sahu-2026-lowmemlpa § 5.2).
- Graphalytics' risk: CDLP reads every edge in every iteration (REPORT § 9.2 "Risks").
- Production practice: Graphalytics reference implementations (GraphX, PowerGraph drivers) and the LDBC reference outputs, checked exactly.

**Design.**
- One synchronous pass per iteration over the product source: each node reads its neighbours' labels from the previous round and writes its new label to a second array (two per-node arrays, {{#f1-03-node-array}}). Synchronous rounds make the result independent of threads, budget and source by construction (D14).
- Directed graphs read in- and out-lists; when streamed, through the in-list stream of {{#f2-02-directed-streams}}.
- Label counting per node: sort the neighbour labels of the list, or a small per-thread table; pick by an interleaved A/B on lj and twitter-2010.
- A registry entry ({{#f1-01-engine-registry}}) with counted work: two label arrays of n entries, one pass over the store per iteration.
- If stored ids differ from the original key order (a relabelled working copy), labels and ties are still decided on the original key order.

**Acceptance criteria**
- [ ] Matches the LDBC Graphalytics CDLP reference outputs exactly on the LDBC test graphs and on the datasets the track runs (reference outputs from {{#m1-20-ldbc-graphalytics}}).
- [ ] One hash at 1, 4 and 16 threads, in memory and streamed, at two budgets (determinism grid).
- [ ] Refusal below the smallest feasible budget names it; that budget runs (no-OOM suite).
- [ ] Time compared like for like with the best published Graphalytics CDLP driver we can run on this host (same dataset, threads and iterations), the gap recorded.
- [ ] The oracle holds a certificate or metamorphic relation for CDLP (each node's label is the most frequent label of its neighbours in the previous round, ties to the smallest; checked in one pass over the result of the last two rounds), as the quality gates of ADR 0032 require of a `stable` entry
- [ ] The label count per node uses one deterministic group-by primitive of the kernels crate (sorted run counts, or a per-thread table whose result does not depend on its iteration order), shared with any later kernel that counts labels, not a copy inside CDLP

**Depends on** {{#f1-01-engine-registry}}, {{#f1-03-node-array}}, {{#f2-02-directed-streams}}, {{#m1-20-ldbc-graphalytics}}
