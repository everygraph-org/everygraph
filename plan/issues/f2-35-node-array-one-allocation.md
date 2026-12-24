---
title: NodeArray is one allocation on every target
milestone: F2 · Engine on every machine
labels: type:feature, area:engine, P1, risk:medium, size:M
---
**Goal.** `NodeArray` has one shape: one allocation. Its construction refuses a length above the target's limit, and every caller gets a slice without a check that can fail.

**Context**
- {{#f0-02-one-node-array}} made one per-node type with two shapes: one segment, or several. About 119 sites ask for `as_slice()` or `one_segment` and fail otherwise (F0 retrospective, finding 8). No kernel accepts more than one segment (`kernels/src/edge_map/mod.rs`, the `Segmented` trait), the planner refuses first, and only wasm32 above 1 GiB can make one: a tier planned at {{#m9-01-browser-tier}}.
- ADR 0002 records the measurements of segmented arrays (`SegVec` 0.97–1.02× of `Vec` with 1 GiB segments on PageRank; union–find 1.47–1.56× with segments).
- One-variant `Placement` (ADR 0034) stays: 15 lines, kept on purpose.
- An input of {{#f2-26-architecture-review}}: the per-node array is part of what that review checks before the formats freeze.

**Design.** Construction takes the target's largest allocation (the address space of wasm32, `isize::MAX` elsewhere) and refuses above it with a typed error, before any allocation. The fields `rest` and `bits` (`core/src/node_array.rs`), the `Segmented` trait, `one_segment`/`one_segment_mut` and the fallible `as_slice` go; `as_slice` returns `&[T]`. ADR 0002 is amended by this issue (CLAUDE.md § 5), with `docs/DESIGN.md` in the same pull request.

**Acceptance criteria**
- [ ] `NodeArray` has no `rest` or `bits` field; `rg 'Segmented|one_segment' crates/` finds nothing in product code; `NodeArray::as_slice` cannot fail.
- [ ] A test asks for a length above the target's limit (on wasm32 in the wasm job, and on 64-bit through a stated limit) and gets the refusal, not a panic.
- [ ] The determinism grid gives the same hashes before and after.
- [ ] ADR 0002 and `docs/DESIGN.md` amended.
- The box on `SegVec`'s segment table and the scratch pool of `edge_map` moved to {{#m3-32-kernel-memory-bounds}} (2026-12-06): memory outside the ledger is a no-OOM finding.

**Depends on** {{#f1-03-node-array}}
