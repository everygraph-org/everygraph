---
title: Core numbers in the streamed regime with SemiCore*
milestone: F2 · Engine on every machine
labels: type:feature, area:algorithms, P1, risk:medium, size:M, lab-evidence, later
---
**Goal.** k-core runs when the graph does not fit the budget, with core numbers identical to the in-memory peel. Today the planner refuses k-core when the edges do not fit.

**Context**
- SemiCore* (Wen et al., ICDE 2016): the h-index iteration, exact, O(n) memory (about 8 B per node), re-reads only the nodes whose estimate may change. Review r2 T7 (`docs/research/review-2026-12/r2-kernels/synthesis.md` § 3): 62–63 passes on Twitter in the paper. The sources are dated; no current system streams k-core (coherence § 5), so the pass counts on our graphs come first.
- Experiment r2 P8 (proposed, not run): pass counts of SemiCore* on orkut and twitter-sym, Jacobi against fixed blocks, core numbers identical to peeling.
- Streamed k-core today reads the data part once per peeling round: 12.5 parts on sk-2005, 62–64 on europe-osm, 195 on roadNet-CA (r11 G1, `docs/research/review-2026-12/r11-architecture/experiments/g1-generality.md` § 3, exploratory). The count follows the rounds, which are many on road graphs.
- The answer is the unique fixpoint of a monotone update, so the order of work and the skipping of inactive lists cannot change it.
- The in-memory kernel: `crates/everygraph-kernels/src/kcore.rs`. On-demand reads of active lists exist in the compressed stream (`Compressed::streamed`, PR #254).

**Design.** Follow the paper's algorithm on the streamed source. First count, then build:
1. A lab arm counts passes and bytes read on orkut, twitter-sym and one graph of another family from the matrix ({{#m1-10-graph-families}}): full scans against on-demand reads of active lists; Jacobi against in-place updates within fixed node blocks (in-place is allowed: the fixpoint is unique). Load-independent counts only.
2. The product kernel takes the variant with fewer bytes. Its registry entry declares 8 B per node and a pass bound from the counts.
3. **Reads.** Each round reads the active lists, sparse by offsets or dense by a scan, whichever reads fewer bytes ({{#f2-15-frontier-out-of-core}}); the peeling uses the bucketing primitive ({{#f0-05-frontier-primitive}}). The pass bound stays as a safety net (from a stored level hint, {{#f2-16-result-hints}}, else the entry's bound): past it the run continues in memory if it fits, else refuses with the smallest in-memory budget ({{#f1-07-planner-v2}}).
4. On a directed graph it reads the undirected projection stream ({{#f2-02-directed-streams}}).

**Acceptance criteria**
- [ ] Pass and byte counts of the lab arm recorded in its README, with the variant chosen and why.
- [ ] Core numbers identical to the in-memory peel on the oracle corpus and on orkut and twitter-sym (hash), at 1 and 16 threads and two budgets.
- [ ] The planner chooses the streamed kernel when the edges do not fit, and the refusal names the smallest budget below its O(n) state.
- [ ] Road-graph case: on roadNet-CA (a test) and europe-osm (the matrix) with a budget below the data part and no level hint, the streamed run completes with active-list reads and gives the in-memory core numbers; bytes read recorded against full scans. With a forced low pass bound it continues in memory or refuses with the smallest in-memory budget.
- [ ] A recorded comparison with the in-memory peel and with the best known in-memory k-core (Parallel-KCore, from {{#m3-12-perf-tracking}}) on the same graph and threads, labelled as out of core against in RAM.

**Depends on** {{#f2-15-frontier-out-of-core}}, {{#f2-02-directed-streams}}
