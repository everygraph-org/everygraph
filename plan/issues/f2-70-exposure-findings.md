---
title: The Engine lane's crates hold no open finding that F2's exit needs
milestone: F2 · Engine on every machine
labels: type:feature, area:engine, P1, risk:low, size:M
---
**Goal.** One place for the findings on the crates of the Engine lane (`docs/ROADMAP.md`, "F2's lanes") that F2's exit needs (`CLAUDE.md` § 2): a lane on these crates takes the ready boxes here into its next block. A bug goes to the issue it concerns first; when it lands here, this issue carries the label `correctness` while it holds it.

**Crates.** The engine's `engine-run` lock, `everygraph-kernels`, `everygraph-memtest`, `everygraph-oracle`, `everygraph-determinism` and `everygraph-bench`; later `everygraph-cli` (`cli-run`, `cli-output`) and `everygraph-py`.

**Acceptance criteria**
None open: each box is a finding that a lane or a review files here.

**Depends on** nothing.
