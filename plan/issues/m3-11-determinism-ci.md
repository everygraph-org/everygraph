---
title: Determinism in CI: one grid over every registry operation, source, budget, thread count and platform
milestone: F2 · Engine on every machine
labels: type:infra, area:engine, P1, risk:medium, size:M, lab-evidence
---
**Goal.** Every deterministic operation gives the same bits on every source, read mode, resident share, budget, thread count and supported platform, and CI fails when a change breaks it.

**Context**
- **Built** (first pull request, Part of #54): `crates/everygraph-determinism`. The build, every kernel of `everygraph run`, weighted PageRank, eigenvector, SSSP and Leiden at 1, 2, 3, 8 and 32 threads, two chunkings, four sources and repeated runs (sampled on every pull request, all nightly in `.github/workflows/determinism.yml`); weighted planted graphs (R15a); order probes of `par::map_ranges` and the edge-map reduction (R15b); Miri over `par` nightly. The rule list R1–R15 is in `docs/research/sota-numerics.md` § 4.
- The grid lists every deterministic registry entry (`calls()`, from `everygraph_engine::operations()`); strong components are left out because the grid runs on undirected lists: a directed source is the gap (`crates/everygraph-determinism/src/lib.rs`). The grid's "streamed" is the product's compressed stream since {{#f0-01-sources}}.
- The runner probe found one hash per case on five machines (this host, ubuntu x86-64 AMD and Intel, arm64 Linux, macOS arm64 with 16 KiB pages, Windows) for PageRank and WCC on web-google and roadNet-CA (`docs/research/review-2026-12/r11-architecture/experiments/runner-probe.md`). That is two kernels on two small graphs.

**Design.** The grid is driven by the registry ({{#f1-01-engine-registry}}): every operation whose capability sheet says "deterministic" enters it with no per-operation code. Platforms run on free GitHub-hosted runners (Linux x86-64 and arm64, macOS arm64, Windows) and wasm32 in Node.

**Acceptance criteria**
- [x] The grid enumerates registry operations; strong components, triangles and LCC are in it when their entries exist. — PRs #924 and #938: `everygraph-determinism` takes its calls from `everygraph_engine::operations()` (`the_grid_runs_every_deterministic_operation`); strong components and triangles with its clustering coefficients are in it
- [ ] Sources in the grid: compressed mapped, streamed buffered, streamed direct, with a resident share, raw, view (mask and materialized); two budgets that force different regimes. — through `run::execute` at two budgets once the resident share exists ({{#f2-14-planner-adaptation}}); the grid calls kernels below the planner today (PR #924's lane)
- [ ] A streamed hub case: a list larger than a window, at two budgets. — with the box above, through the planner (PR #924's lane)
- [ ] Full-output hashes equal across x86-64, arm64 Linux, macOS arm64, Windows and wasm32 (Node) for every deterministic operation on tier-1 graphs, in a scheduled workflow within the free quota. — PR #924 hashes every deterministic operation's whole output, undirected and directed, on every 24th corpus graph in `ci.yml`'s platforms job; left: the tier-1 datasets and wasm32 in Node
- [ ] The FTZ/DAZ probe (R12) at Python entry; a test loads a library linked with `-ffast-math`.
- [ ] Graphalytics reference outputs (BFS, WCC, PageRank f64, CDLP, LCC, SSSP) checked nightly in RAM and under a budget below the graph's size.
- [x] The nightly `oracle/run-nightly.sh` workflow opens an issue on failure. — `oracle.yml`'s reporter opened #952 ("Oracle: Nightly suite failed") on 2026-12-12
- [ ] A pull request that makes a reduction order depend on the thread count fails CI, shown on a weighted graph and by an order probe; adding a std transcendental, an entropy-seeded RNG or a randomly seeded `HashMap` to a result crate fails the lint. — the review of PR #924: a per-worker plain `f64` dangling sum in PageRank is caught only at `release` on the 2^21-node graph; a ≤ 2^16-node graph with dangling or isolated nodes and many tasks at chunk 64 makes it fail at `pr`
- [ ] Bytes read per (graph, operation, read mode) are equal across x86-64, arm64 Linux, macOS and Windows on the free runners, beside the hashes (the engine's recorded `BYTES_READ` left `tests/measured.rs` in PR #732)
- [ ] A download of the oracle's reference side that a host refuses for a moment (a 5xx answer, a time-out) is tried again with a growing wait, as `everygraph-bench`'s `download.rs` does, and one that still fails names its host, so that the nightly suite is not red for a host outside the project (`oracle/src/everygraph_oracle_ref/golden.py`, one `urlopen` with no second try: the suite on PR #958's branch stopped at a 503 of web.archive.org for `usa-road-d-ny` on 2026-12-24)

**Depends on** {{#f1-01-engine-registry}}, {{#f1-04-source-seal}}, {{#m2-26-core-math}}, {{#m2-27-counter-rng}}
