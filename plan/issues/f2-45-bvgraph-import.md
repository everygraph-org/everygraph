---
title: The LAW graphs in BVGraph become .eg files through an optional webgraph reader
milestone: F2 · Engine on every machine
labels: type:feature, area:interop, P1, risk:low, size:S, lab-evidence, later
---
**Goal.** uk-2005 and the other LAW graphs of the dataset registry are ingested from their BVGraph files, so the validation matrix has a web graph in crawl order and REPORT § 8.1's web family. The default build has no webgraph code. Split out of {{#m2-15-webgraph-feature}} (its import slice) on 2026-12-06; m2-15 keeps BV export and the archival tier.

**Context**
- REPORT § 8.1 needs a web graph in crawl order in the matrix. uk-2005 is fetched and verified, never ingested; sk-2005 and twitter-2010 reached `.eg` in {{#m1-10-graph-families}} only through an arc list that a lab CSR wrote. The LAW collection ships only in BVGraph.
- webgraph-rs decodes at about 100 M arcs/s per core, had four breaking releases in a year and pulls native dependencies that block wasm32, so it is a feature flag, not the core (`docs/DESIGN.md` D5, ADR 0005). The lab needed a zero-copy `BitFieldVec` workaround to avoid a 19 GB copy.
- {{#f2-54-connectivity-gaps}} wants uk-2005 for components on community orders; the matrix wants it for the web family.

**Design.** A reader behind `--features webgraph` that streams the successor lists of a `.graph/.properties` pair into the product ingest as an arc source (offsets built when missing), with the dependency pinned and its generics behind a small adapter.

**Acceptance criteria**
- [ ] `--features webgraph`: read `.graph/.properties` (building offsets when missing: 8.3 s for twitter-2010) into the ingest; the dependency version pinned; its generics behind a small adapter (moved from {{#m2-15-webgraph-feature}})
- [ ] The default build has no webgraph code or dependencies (a check in CI: `cargo tree` of the default features)
- [ ] uk-2005, sk-2005 and twitter-2010 are ingested from their BVGraph files under a budget and pass `verify --deep`; for sk-2005 and twitter-2010 the graph identity equals the one built from the lab's arc list; the counts go into the table of `datasets/README.md`
- [ ] twitter-2010 BV → `.eg` timed against webgraph-rs's own conversion to its offsets and arcs on the same machine (exploratory, like for like)
- [ ] uk-2005 in crawl order is a graph of the validation matrix: registered with its licence, built under a budget, passing `verify --deep`, so REPORT § 8.1's web family is in the matrix ({{#m1-10-graph-families}} closed with "every family" not met; from {{#f2-18-matrix-extensions}})

**Depends on** {{#f2-06-ingest-product}}
