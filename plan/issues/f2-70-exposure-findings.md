---
title: The Engine lane's crates hold no open finding that F2's exit needs
milestone: F2 · Engine on every machine
labels: type:feature, area:engine, P1, risk:low, size:M
---
**Goal.** One place for the findings on the crates of the Engine lane (`docs/ROADMAP.md`, "F2's lanes") that F2's exit needs (`CLAUDE.md` § 2): a lane on these crates takes the ready boxes here into its next block. A bug goes to the issue it concerns first; when it lands here, this issue carries the label `correctness` while it holds it.

**Crates.** The engine's `engine-run` lock, `everygraph-kernels`, `everygraph-memtest`, `everygraph-oracle`, `everygraph-determinism` and `everygraph-bench`; later `everygraph-cli` (`cli-run`, `cli-output`) and `everygraph-py`.

**Acceptance criteria**
- [x] `cgroup::a_file_read_cold_holds_kernel_memory_within_the_reserve_of_its_read_mode` (everygraph-memtest) failed once on the hosted `gate (tests)` at e092a0569 (#926, run 48393302471): `part.cached_bytes()` after the buffered read was not the whole file (`cgroup.rs:456`), so the runner dropped cached pages under its own pressure; the test asserts what it measures, not that every page stays cached, and passes 1,000 runs on this host under a small `MemoryMax` — PR #938 (808b9f1d5): 50 of 50 runs in the queue at 6a0fdfe8c, 16 at once (2026-12-10 00:54; 48 of 50 failed on dev at 17819fa4e); 50 runs, not 1,000: each writes a file of 2 GiB
- [x] The missed mutants of `everygraph-engine/src/represent.rs` in the queue's `mutants diff` at 4b2d094a1 (2026-12-09): `+`→`*` in `in_lists_work` (135) and `projection_work` (177), and the four of `transpose` (348): a test pins each work figure against a count of its own, or the term goes — done: PR #938: `represent::tests::the_in_lists_build_reserves_its_counted_peak` and `represent::tests::the_projection_build_reserves_its_counted_peak` assert the counted peak equals the budget's peak of the build. Each of the six mutants, seeded by hand, fails one of them, as do `n + 1`→`n * 1` in the in-lists' arrays and `8 * SLACK`→`8 + SLACK`. In-lists: the block term goes from the encoding phase, because the build frees it there.

**Depends on** nothing.
