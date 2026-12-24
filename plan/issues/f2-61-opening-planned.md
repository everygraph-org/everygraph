---
title: Opening a graph is planned as a whole and refused once, with the sum of what it needs
milestone: F2 · Engine on every machine
labels: type:feature, area:engine, P0, risk:medium, size:M, correctness
---
**Goal.** A user refused for memory while a graph opens is told, once, the budget that opens it.

**Context**
- Today the opening reserves its pieces one at a time and is refused at the first that does not fit, with that piece's figure: in the dogfood pass of the F1 close, friendster components took three tries to find a budget. The review of PR #870 ({{#f2-49-refusal-words}}) measured why a near rounding of the opening's figure does not help: on web-Google `run kcore` from `--memory 20MB` each refusal's way gives 20 → 21 → 22 → 76 MB, because the opening's bound grows with the budget (0.3 MB less is left for each 1 MB more). Until this issue, the opening's refusal keeps its 100 MB floor.
- The opening's pieces (the index, the dictionary, the statistics, the views) are known before the first is read; the planner counts them as the other holders of a run (ADR 0031).

**Acceptance criteria**
- [ ] The opening's reservations are planned together, and a refusal while opening names their sum as its smallest budget, rounded as P-14 says
- [ ] Following the ways forward from `--memory 20MB` on web-Google `run kcore` takes at most two tries
- [ ] A test opens a graph at one byte below that sum (refused, with the sum) and at the sum (opened), on a graph whose opening has at least three pieces
- [ ] A refusal names a budget that its step does not refuse again: following the ways forward on star.csv, star.arrow and star.parquet, `adjacency index` goes 19,361,326 → 19,362,261 → 19,362,262, `a table's file` 20,505,582 → 20,506,983 → 20,506,986, Arrow's `export batch` 30,685,910 → 30,705,791 → 30,705,830; a test follows the ways forward and asserts the first named budget completes its step (the review of PR #917). A correctness finding (from {{#f2-49-refusal-words}}, 2026-12-24)

**Depends on** nothing.
