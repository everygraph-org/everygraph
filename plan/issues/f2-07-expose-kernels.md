---
title: Every existing kernel reaches the command line and Python through the registry, with its weights
milestone: F2 · Engine on every machine
labels: type:feature, area:engine, P0, risk:low, size:M
---
**Goal.** Every algorithm that exists in the kernels crate is callable from the command line and Python, with plans, budgets and refusals, by one registry entry each, and reads the weight column its call names. Point queries, views and node sets are {{#f2-56-queries-and-views-exposed}}'s (split 2026-12-08); the A/B of the `.events` multiplicity is {{#f2-50-representation-measurements}}'s.

**Context**
- Registry entries exist for bfs, components (and `--strong`, `scc/entry.rs`), degrees, kcore, pagerank, triangles and leiden. Not wired: SSSP (`crates/everygraph-kernels/src/sssp.rs`), eigenvector centrality (`pagerank.rs`), multi-source BFS and k-hop (`traversal.rs`).
- After {{#f1-01-engine-registry}}, an operation is one registry entry; the command-line options, help, completions and JSON usage ({{#f1-08-cli-planner}}) and the Python method ({{#f1-14-python-from-registry}}) are derived from it (REPORT § 6.3, § 7). This issue writes the entries and adds only what the registry does not derive: the view syntax of the command line and Python, and point queries on a view.

**Design.** One registry entry per operation, beside its kernel, as DataFusion and DuckDB register functions. The entry gives parameters, result schema ({{#f1-02-result-model}}), capability sheet and counted work. No per-operation code in the command line or Python.

**Scope**
- The multiplicity A/B (`.events` against a per-pair column): moved to {{#f2-50-representation-measurements}} (2026-12-08)
- [ ] Registry entries: SSSP (distances; parents come with 0.2's shortest paths), eigenvector centrality, multi-source BFS, k-hop.
- [ ] Edge properties read from a graph file: the engine fills the lanes' weights of a call that reads `Rep::Property` with the edge column its parameter names; until then the planner refuses such a call ({{#f1-18-registry-shape}}). This covers every weighted operation of 0.1, not only SSSP: `pagerank` and `communities` with `weight`, and the `weighted` column of `degrees` (D-17, `docs/api-sketch.md` § 2.4).
- [ ] Before SSSP and multi-source BFS get public names: their names, parameters and printed forms are previewed (`design/preview/`) and recorded in `design/DECISIONS.md`. Until then they are not registered under public names (`docs/api-sketch.md` § 7: `bfs` (hops) only, until a name is previewed).

**Acceptance criteria**
- [ ] D-17: on a graph with a weight column, `run pagerank` uses it, `--no-weight` ignores it, and `run degrees` reports the `weighted` column (CLI tests) (moved from {{#f1-08-cli-planner}}, 2026-12-06)
- [ ] A weight column with negative, NaN or infinite values where an operation needs weights is refused before any work with `InvalidInput`, exit status 3, and the text of `docs/ux-contract.md` § 6.1: `Cannot use COLUMN as a weight: it has negative values.` (or `NaN values`, `infinite values`), decided from the column statistics (from {{#m3-04-pagerank}}, closed without it; moved from {{#f1-08-cli-planner}}, 2026-12-06)
- [ ] The `degrees` entry declares `weight` (with D-17), so, with the row selection of {{#f1-08-cli-planner}}, Python's `degrees` override in `_graph.py` goes (moved from {{#f1-08-cli-planner}}, 2026-12-06)
- [ ] `everygraph run --help` and Python `help()` list every operation above from the registry, with no per-operation code outside the kernel modules.
- [ ] Each operation's result equals the library call on the oracle corpus, through the command line and Python.
- [ ] Each runs under a budget with a plan, and below its smallest budget refuses with that budget (no-OOM suite, {{#m3-10-no-oom-ci}}).
- [ ] Every registry operation is a matrix operation: `bench/matrix.toml` runs only pagerank, wcc, kcore and degrees, while the exit of F2 and REPORT § 8.2 need every 0.1 operation in every cell. BFS, SSSP, strong components, triangles and LCC, CDLP and Leiden are added; from now on, each pull request that exposes an operation adds its matrix operation (plan coverage audit; moved from {{#f2-18-matrix-extensions}}, 2026-12-06).
- [ ] Operations read a weight column (Story 2: `weight="value"`, then `pagerank()`), the same on both surfaces (dogfood of the F1 close)
- [ ] `kernels::result::top` documents NaN (it ranks above +inf, as `total_cmp` orders), and `degrees([])` either refuses an empty node set as the other node-set parameters do or says that it gives no rows (review of PR #785)
- [ ] SSSP's entry, when {{#f2-07-expose-kernels}} adds it, declares the same bound, so a tight budget refuses before the work. (from {{#m3-32-kernel-memory-bounds}}, 2026-12-24)

**Design reference.** `docs/api-sketch.md` § 2 (results, § 2.12 tie rules), § 3.3 (views), § 7 (names); `docs/ux-contract.md` § 3 (plans and refusals); `design/preview/style/terminal.html` and `notebook.html` (the plan card); `design/DECISIONS.md`.

**Depends on** {{#f1-01-engine-registry}}, {{#f1-02-result-model}}, {{#f1-08-cli-planner}}, {{#f1-14-python-from-registry}}, {{#f1-18-registry-shape}}, {{#f2-30-representations-by-declaration}}
