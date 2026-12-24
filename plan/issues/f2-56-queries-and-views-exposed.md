---
title: Point queries, views and node sets reach the command line and Python through the registry
milestone: F2 · Engine on every machine
labels: type:feature, area:query, P0, risk:low, size:M
---
**Goal.** The point queries and views of `everygraph-query` are operations of the registry, callable from the command line and Python with plans, budgets and refusals, and every parameter that takes nodes accepts the node sets of `docs/api-sketch.md` § 2.2. Split out of {{#f2-07-expose-kernels}} on 2026-12-08, which keeps the kernels' entries and weights: one lane each.

**Context**
- Point queries (`crates/everygraph-query`, PR #307) and views (`ViewSpec`, `edge_map::View`, PR #315) are library only (audit rows of m7-01 and m7-04). The command-line and Python view syntax is in `docs/api-sketch.md` § 3.3 (`g.filter`, `g.window`, `g.subgraph`, `&`, `--edges`, `--nodes`, `InvalidExpression`).
- `everygraph-query` depends on `everygraph-engine` today, for one function: `Filtered::hold` asks the planner for the form of a view (`planner::view_form`). Registry entries for point queries and views need the engine above the query crate, so the planner chooses the form and passes it to `Filtered` (ADR 0010), and the query crate stops depending on the engine. The rule that chooses the form is {{#f2-50-representation-measurements}}'s.

**Acceptance criteria**
- [ ] Point queries as operations: `degrees`, `neighbors`, `has_edge`, `common_neighbors`, `edges_between`, `khop`, and their batch forms, with `limit` and `timeout`.
- [ ] Views from the command line and Python, with counts on first access; every kernel and point query accepts a view; event offsets and columns read from a graph file.
- [ ] Point queries on a view tested (no test runs them on one today).
- [ ] Results cut short (`docs/api-sketch.md` § 2.5, `docs/ux-contract.md` § 6.2, M-10 to M-12): a traversal or point query stopped at its `limit` or `timeout` sets `.truncated` and `meta["truncated"]`, puts `"truncated"` in its `--json` document and in the Arrow schema metadata, prints the `! cut short:` warning and the footer, and in Python raises `eg.TruncatedWarning` attributed to the calling line; exit status 0.
- [ ] Node sets and identifiers (`docs/api-sketch.md` § 2.2): every parameter that takes `Nodes` accepts one identifier, a sequence, a NumPy or Arrow array, any table with a `node` column, a `Community` or a `Selection`; a call about many nodes returns a row of nulls for each unknown identifier and counts them in `meta["unknown"]`, and a call about one node raises `UnknownNode`.
- [ ] `--personalize FILE` on the command line (a set of nodes from a file, `docs/api-sketch.md` § 5.2), the same set as Python's `personalize=` (moved from {{#f1-08-cli-planner}}, 2026-12-06).
- [ ] `g.subgraph(nodes)` → a `View`, for any node set: ids, a community `c[i]`, a k-hop ball `g.khop(…)`, a map selection (`docs/api-sketch.md` § 3.3). The planner materializes it when it is small; it keeps properties and original ids (`docs/api-sketch.md` § 7: a `View`, not a small `Graph`) (moved from {{#m7-09-subgraph-bridge}}, 2026-12-06: the sketch puts it in 0.1)
- [ ] Point queries admit through `Plan::admit`: `admit` in `crates/everygraph-query/src/graph.rs` is a second claim arithmetic beside the engine's, and goes (found in the plan sweep of 2026-12-06, from {{#f1-08-cli-planner}}).
- [ ] A deterministic operation on a view gives the same bits as a mask and materialized, from the command line and Python.
- [ ] A view's run counts its mask's bitsets, parent map and offsets; today only the planner's estimate of a view is checked against its parent's (the review of PR #829) (from {{#f2-13-small-untracked-slopes}}, 2026-12-24)

**Depends on** {{#f2-07-expose-kernels}}, {{#f2-50-representation-measurements}}
