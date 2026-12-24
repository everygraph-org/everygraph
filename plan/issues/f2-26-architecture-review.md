---
title: Architecture review against the generalization handoff, before the formats freeze
milestone: F2 · Engine on every machine
labels: type:decision, area:foundations, P0, risk:medium, size:M
---
**Goal.** Before `.eg` and `.egmap` freeze, decide which generalizations of the handoff of 2026-12 Everygraph adopts, adapts, defers, delegates or rejects, and change the plan, the ADRs and the specifications where the answer is "adopt" or "adapt".

**Context.** The owner supplied a strategic handoff (`docs/research/handoff-2026-12/handoff.md`). It asks, among other things, whether the graph model, transformations, layouts, cartography, visualization and extension points can become more general: a common source graph with derived projections and provenance; layouts as artifacts separate from the graph, external coordinates included; cartography independent of the community-disc layout; several maps of one graph with shared identities; event-level semantics; typed (heterogeneous) graphs; dynamic updates with retraction; completeness metadata on maps. It is a set of hypotheses to check against the repository, not a backlog. It asks for one review at a checkpoint chosen from the dependencies, not an interruption of the current work.

**Why here.** The review comes after F1's exit ({{#f1-12-close}}: the registry, the planner, the CLI and Python derived from the registry) and before the two decisions that become expensive to change: the `.eg` format freeze ({{#m2-36-format-freeze}}) and the `.egmap` freeze ({{#f4-01-egmap-freeze}}). Both depend on this issue. Work that is needed in every direction (memory, correctness, the planner, the kernels) continues meanwhile.

**Input.** ADR 0032, "One declaration per operation, point by point": what the first new operation (triangles) had to touch outside its kernel and its entry, and the decision for each point ({{#f2-39-one-declaration-per-operation}}, PR #938). The extension points built from it are {{#f2-30-representations-by-declaration}}'s: the review waits for that issue. {{#f2-35-node-array-one-allocation}}, whether `NodeArray` keeps one shape on every target, is an input when it has merged and not a wait: `NodeArray` is in no file format (2026-12-24).

**Design.** One research pass with an Opus high synthesis and an Opus high coherence check by a second agent, as `docs/research/review-2026-12/` was done. Production practice first: how DuckDB, Polars, Neo4j GDS, Kuzu, graph-tool, Graphistry, deck.gl, Vega-Lite and kepler.gl separate storage, views, layout and rendering. Each proposal is checked against the existing ADRs (0007 container, 0032 registry, the `.egmap` specification, the selection model) and the non-goals of `docs/DESIGN.md`.

**Acceptance criteria**
- [ ] A capability matrix (handoff § 27.1) against the repository and the whole plan, each cell one of: implemented, partly, planned, research only, by convention, external, missing, excluded.
- [ ] A decision register (§ 27.4) for each proposal of § 24, with its reason; rejected proposals name the boundary they draw.
- [ ] An assessment of the decisions in `.eg`, `.egmap`, the registry and the identity contract (§ 27.3): already general, can generalize later without disruption, needs preparation before the freeze, stays specialized.
- [ ] The changes the register adopts: ADRs, specifications, `docs/DESIGN.md`, new or changed issue files with dependencies, republished; `m2-36` and `f4-01` updated with what must be true before they freeze.
- [ ] The planner's records are ready to freeze (design review of the planner, `docs/research/planner-review-2026-12/review.md` § 2.8): ingest writes the longest in-list and the in-data bytes into `.stats`; a kept result's record can carry declared and measured bytes per holder and the measured counts (levels, communities, quotient entries per level); the plan and refusal schema has its final holder shape `{least, most, elastic}` with no closed `kind` enum, and a refusal's `when`. Each is checked, or the missing one is an issue that {{#m2-36-format-freeze}} depends on.
- [ ] A short report for the owner, in Italian, of what changes and what it costs.
- [ ] The register is written (read-only: no code, no format change) and committed beside the handoff; each "reserve now" item is a box on {{#m2-36-format-freeze}} or {{#f4-01-egmap-freeze}}, and {{#f2-26-architecture-review}} starts from it. (from {{#f2-46-process-register-and-status}}, 2026-12-24)

**Depends on** {{#f1-12-close}}, {{#f1-29-verifier-and-resume-checks-tested}}, {{#f2-30-representations-by-declaration}}
