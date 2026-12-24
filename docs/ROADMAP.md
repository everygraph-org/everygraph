# Roadmap

The order of work. The work itself is in `plan/issues/` and on GitHub;
`python3 plan/next.py` lists the issues whose dependencies are closed. The reasons for
this order are in `docs/research/review-2026-12/REPORT.md` (§ 6 the target architecture,
§ 8 validation, § 9 releases).

## Goals

1. **Version 0.1, when the product is really usable,** the first release with frozen
   formats and names. Before it, unfrozen pre-releases of the engine, the command line
   and Python come out after F2, so that users try the engine early. In 0.1 a file becomes a graph; the kernels
   and community detection run inside a memory budget; the map opens in a browser; the
   command line and the Python package install on Linux, macOS and Windows. The user
   configures nothing: `eg.read(...)`, `g.pagerank()`, `g.communities()`,
   `g.map().show()`; a budget only if they want another one.
2. **The full LDBC Graphalytics suite on one machine,** beside 0.1: all six algorithms on
   every official dataset up to graph500-30 (447 M nodes, 17 B edges), which does not fit
   in this machine's memory.
3. **The target scale:** graphs of billions of nodes and hundreds of billions of edges on
   one workstation with 64–128 GB of RAM and 1–2 TB of disk (REPORT § 6.12).

## How work is accepted

- **No numeric targets.** A milestone is accepted on guarantees and recorded comparisons
  (REPORT § 8.2):
  - no OOM: every refusal names a smallest budget, and that budget then runs;
  - the same bits for deterministic operations on every machine, budget and thread count;
  - memory estimates monotone in the budget; a view never needs more than its parent;
  - recorded in every cell of the validation matrix: regret against the best measured
    plan, steps across budgets, and the gap to the best known implementation, like for
    like. A large regret, a step or a gap is a finding with an issue, not a failed bar.
- **Every graph, every machine.** No default rests on a few graphs or on this host. The
  validation matrix (graph families × sizes × budgets × machine shapes, REPORT § 8.1, § 8.3)
  gates every default.
- **Production systems first, papers second,** as the source of design ideas.
- **Existing code meets the design first,** before new features build on it. When the
  design changes, old code is reworked, merged or deleted.
- **Every milestone ends with** its close issue, done as the steps of `CLAUDE.md` § 10,
  and a report in `docs/reports/`.

## Milestones

| Milestone | What it delivers | Accepted when |
|---|---|---|
| **F1 · Foundations** | Engine crate and operation registry; result model; one per-node array type with the segment lift; sealed Source with read modes; graph statistics in the file; planner v2 (declared memory, the obvious choice, the default budget); one memory ledger per process, the reserve and the allocators; the CLI and Python derived from the registry; the audit's defects; every `.eg` byte decision (a logical identity, how results are stored); the validation-matrix harness | the guarantees hold on the matrix subset, with the operating system's peaks recorded on Linux, macOS and Windows |
| **F2 · Engine on every machine** | Adaptation at pass boundaries and the resident share; the ledger's reclaimable kind; pass-count fixes; frontier kernels out of core by active-list reads; BFS parents in the traversal; in-list and projection streams; streamed k-core; thrash refusal; no-OOM and determinism on the product sources; oracle certificates; triangles, LCC, label propagation; every existing kernel exposed; product ingest on Friendster; the wheels; **an unfrozen pre-release** of the engine, the CLI and Python (no map, no out-of-core Leiden) | every 0.1 kernel on the matrix with recorded comparisons; the pre-release published |
| **F3 · Communities and hierarchy** | Leiden through the registry; its schedule chosen by experiment; out-of-core Leiden; the hierarchy and map hierarchy; quality checks on six graph families; communities in Python | deterministic communities on Friendster under a budget smaller than in RAM, quality compared with the best references |
| **F4 · The map** | `.egmap` freeze, selection model, layout, tile builder, viewer, edges, honest captions, static and summary export, accessibility | the map of a 10^9-edge graph built under a budget opens from a static URL |
| **F5 · Packages and v0.1 launch** | Python 0.1 core, Arrow interop, CLI `map`/`open`, the `.eg` freeze, docs, benchmark report, showcase 1, the release: the first frozen one | the exit criteria of 0.1 below |
| **G · Graphalytics** | the six algorithms on every official dataset, by the official rules, fully disclosed | every algorithm validated on every dataset; SLA failures reported |
| **0.2 · Queries and the live map** | shortest paths, the out-of-core query path, live mode, overlays, the widget, temporal windows, DuckDB/SQL, the subgraph bridge, notes and session history, tutorials for all ten stories, showcases 2 and 3 | each story runs from a notebook; ADR 0004's query-level test recorded on the matrix |
| **0.x · Scale** | in this order: ingest at 10^11 edges with scratch within about 1–2× the output, ids beyond 2^32, node state on disk; also many cores, NUMA and huge pages, resume inside long phases, the WDC 2012 map. PageRank and WCC first | a graph above 2^32 nodes and one of 10^11 edges run PageRank and WCC under a budget |
| **0.x · Dynamic** | appends, merges that never change a result or the identity, carried-forward and maintained results | any merge order gives the same bits |
| **0.x · Interfaces** | browser tier, Pyodide, MCP server, GQL bridge, NetworkX backend, local view, desktop | each interface derived from the registry |
| **0.x · Analytics** | generators, spanning forest and biconnectivity, centrality, colouring, matching, DAG and cliques, diameter and neighbourhood function, similarity, max-flow, statistical rigor (REPORT § 9.6) | each family with counted work, an oracle relation and a certificate |
| **0.x · Project** | funding and governance, domain integrations, the paper | a second maintainer with release rights |
| **Research** | tracks that may end with "not worth it" (REPORT § 9.5) | each track has a written go/no-go |

### Exit criteria of 0.1

- The guarantees hold in every cell of the validation subset, on this host restricted and
  on the GitHub runners (Linux, macOS, Windows).
- The owner's 0.1 works end to end: a file becomes a graph; every 0.1 operation runs
  inside a budget, also on a graph of more than 2^27 nodes; communities run on Friendster
  under a budget smaller than in RAM; the map of a 10^9-edge graph is built under a
  budget and opens from a static URL.
- `pip install` works on Linux, macOS and Windows; the CLI and Python list the same
  operations from one registry.
- The oracle's certificates catch known wrong outputs; the paired-round gate runs on
  benchmark changes.
- Every kernel has an official like-for-like comparison with the best known
  implementation, and every gap is recorded with its cause and an issue.
- The last simplification pass found no unused or duplicated code.

## Order between milestones

```
F1 ─► F2 ─┬─► F3 ─┐
          │       ├─► F5 ─► 0.1 ─► 0.2 ─► 0.x threads
          └─► F4 ─┘
         F2 ─► pre-release (unfrozen: engine, CLI, Python; no map)
   F1, F2 ─► G (beside F3–F5, not a gate; starts when its dependencies close:
               f2-06 ingest, CDLP)
   Research tracks start when their inputs exist
```

- F2 runs in the lanes below. Its pre-release (`f2-98-pre-release`) goes out before F2
  ends, when the kernels are exposed and no issue labelled `correctness` is open; the
  `.eg` freeze (`m2-36-format-freeze`) waits for it and is an act of F5.
- F3 and F4 run side by side, and beside F2 where their crates are disjoint (below): the
  map hierarchy and the layout do not wait for out-of-core Leiden; the showcase and the
  0.1 acceptance do.
- The 0.x threads are independent of each other, except that Scale's node state on disk
  waits for its research track (the fully external form).

## F2's lanes

A lane is a set of crates with a queue of blocks (`docs/WORKER.md` § 7). A block is a
whole theme: the issues that share files and concepts, one implementer, one pull request,
finished with its edge cases, its tests and its review before the next block on the same
files starts. Three or four themes run at once, on separate code; with F4's Map lane and
the reviewers that stays within the six agents that compile (`CLAUDE.md` § 6). Every lane
and every review is Opus's, at the effort its block needs (medium, high or xhigh); Fable
takes only a piece that Opus has already failed. `tools/start.sh` gives each crate and
each lock of `tools/locks.txt` to its lane. A name in a block is the issue; "with" joins
the issues of one block; what is in brackets is taken for that block alone, by path where
another lane holds the crate in review (`CLAUDE.md` § 6).

| Lane | Model | Crates and locks | Blocks, in order |
|---|---|---|---|
| Engine, the critical path | Opus xhigh for block 1, then Opus high; its reviews Opus high | `everygraph-engine` (`planner`, `engine-run`), `everygraph-kernels` (`edge-map` from block 2) | 1. `f2-30-representations-by-declaration` [by path `crates/everygraph-community/src/entry.rs` and `crates/everygraph-host/tests/all/explain.rs`]. 2. `f2-07-expose-kernels` with `f2-44-progress-and-stop-checks` and the boxes of `f2-39-one-declaration-per-operation` but its driver [`everygraph-cli` with `cli-run` and `cli-output`, `everygraph-py`, `everygraph-host`, `everygraph-community`, `everygraph-determinism`, `everygraph-oracle`, `bench/matrix.toml`]; the preview of the names of SSSP and multi-source BFS comes first. 3. `f2-11-pass-counts` with `f2-15-frontier-out-of-core`, `m3-32-kernel-memory-bounds` and the driver of `f2-39` (`risk:high`: the lab arm of `f2-15` runs in the queue during block 2). 4. `f2-02-directed-streams` with `m4-09-label-propagation` [the format's `adjacency/`]. 5. `f1-13-ledger-reclaim` with `f2-01-read-mode-residency` [`everygraph-core`, `pages`]. 6. `f2-14-planner-adaptation` with `f2-31-read-advice` (its words need a preview first). 7. `f2-56-queries-and-views-exposed` [`everygraph-query`, `everygraph-cli`, `everygraph-py`], after the view rule of `f2-50` |
| Ingest | Opus high | `everygraph-ingest`, `ingest-dict` | 1. `f2-41-dictionary-leftovers` with the ingest boxes of `f2-52-ingest-buffers-reserved`, #953 first. 2. `m2-06-parquet-reader` with the rest of `f2-52`, `f2-37-signed-ids-leftovers` and the build's box of `f2-57-reserve-counts-what-the-plan-holds` [by path `crates/everygraph-cli/src/ingest.rs`, `crates/everygraph-py/src/read.rs`, `crates/everygraph-host/src/build.rs`, `everygraph-determinism` and `crates/everygraph-engine/src/planner/build/`]. 3. `f2-06-ingest-product` with `f2-47-identifier-sketch-per-bin`, its builds in the queue. 4. `f2-55-property-columns-round-trip` [`eg-format`]; its edge-type option needs a preview first |
| Storage | Opus high | `everygraph-io`, `everygraph-core` (`pages`), `everygraph-format` (`eg-format`), `everygraph-memtest`, `everygraph-bench` | 1. `f2-66-freed-small-blocks-held` (io, memtest, bench). 2. `f2-21-cgroup-monitor` with `f2-09-unsafe-review` and the three load-sensitive tests of `f2-59-test-suite-time` [by path `crates/everygraph-cli/src/ingest.rs` and `run.rs`]. 3. `f2-13-small-untracked-slopes` with `m2-14-verify` (format and core: separate code from block 2, so the two may run side by side). 4. `m3-30-thrashing-refusal`, after `f2-44`; then `m3-10-no-oom-ci` [`memtest-ops`, `ci-yml`], after `f2-01` |
| Command line | Opus high | `everygraph-cli` (`cli-run`, `cli-output`), `everygraph-host` | 1. `f2-53-dogfood-friction` with `f2-49-refusal-words` but its forms R5 and R6. 2. `f2-61-opening-planned` with `f2-36-written-pages-leftovers` and R5 and R6 of `f2-49` [by path: io's `storage.rs` and `table.rs`, core's `Storage`, ingest's `graph.rs` and the dictionary's header, the planner's document]. The Engine lane's block 2 has these crates first when it is ready: a block here starts only if it ends before that, else after it |
| Packages, light on the host | Opus medium | the packaging of `everygraph-py`, `ci-yml` | 1. `m6-02-wheels`. 2. `f2-98-pre-release`, when its dependencies close; it needs the owner's logins (`CLAUDE.md` § 8) |
| Tools and evidence | the coordinator for a small fix, else Opus medium | `tools/`, the workflows but `ci.yml`, `everygraph-determinism`, `everygraph-oracle`, `everygraph-bench` when Storage does not hold it | 1. One tools pull request: `f2-60-reporter-sees-timeouts`, the timeout of the determinism grid's large test (`f2-59`, #899) and the oracle's nightly suite (#952). 2. `f2-18-matrix-extensions`. 3. `m3-11-determinism-ci` |
| Documents | Opus high | none | `f2-26-architecture-review`, after `f2-30`, beside the Engine lane's block 2 |

- **First.** Storage's block 1 is building. Beside it start the first blocks of Engine,
  Ingest and Packages, and the tools pull request. The Command line's block 1 takes the
  first slot that a finished block frees; Storage's blocks 2 and 3 follow the merge of
  block 1; Documents follows the merge of `f2-30`.
- **The pre-release comes before F2's end.** `f2-98-pre-release` waits for the Engine
  lane's blocks 1 and 2, the Ingest lane's blocks 1 and 2, `m6-02-wheels` and the issues
  labelled `correctness` (`f2-66`, `f2-52`, `f2-13`, `f2-61`). The Engine lane's blocks 3
  to 7 and `f2-06-ingest-product` are F2's work after it.
- **Findings.** A bug is a box of the issue it concerns. A finding that F2's exit needs
  and that no issue holds goes to the lane's findings issue: `f2-70-exposure-findings`
  (Engine), `f2-71-planner-memory-findings` (its planner), `f2-73-io-findings` (Storage),
  `f2-74-packages-findings` (Packages); Ingest's go to `f2-52`, the Command line's to
  `f2-53`.
- **Experiments** run in the long-run queue (an `experimenter`, Opus high) and change code
  only through the lane that owns it: `f2-50-representation-measurements` (its view rule
  before `f2-56`; its two format questions before `f2-26` ends), `f2-58-default-budget-holds`
  and `f2-42-planner-evidence`.
- **At the close.** `f2-35-node-array-one-allocation` goes first and alone, as a lane a of
  `CLAUDE.md` § 10 (it changes core's public items); `f1-30-ids-mutation-audit` with the
  ingest boxes of `f2-59`; then `f2-99-close`.
- **Frozen until the close** (the label `later`): the arms that close a gap to the best
  known implementation, `f2-05-kernel-gaps`, `f2-40-frontier-per-level-cost` and
  `f2-54-connectivity-gaps` (the close records each gap with these as its issue);
  `f2-03-streamed-kcore`, whose case `f2-15` covers; `f2-43-parquet-arrow-rest`,
  `f2-45-bvgraph-import` and `f2-64-build-cells-for-every-validation-graph`;
  `f2-17-relations-at-scale`, `f2-51-bounds-audited`, `f2-65-planner-on-32-bit`,
  `m7-08-query-performance` and `m7-11-stream-list-part`.

## F3's and F4's lanes

F3 and F4 run beside F2 on the crates that F2's lanes do not hold. A milestone whose
issues are not yet refined to F2's level starts with a planning lane (Fable; documents
and plan only, no crate), beside the other milestones' lanes: it refines the milestone's
issues (decisions, acceptance criteria, crates, lanes, previews for the owner), writes
its lanes' findings issues, removes the `later` label from the issues it makes ready,
and writes their lanes here. Its implementation lanes start after it. F3's and F4's are
written in full below.

| Lane | Model | Crates and locks | Blocks, in order |
|---|---|---|---|
| Map (F4) | Opus high, tier 2 review; Fable reviews the freeze | `everygraph-map`, `tools/egmap.py`, `tools/check_egmap_readers.py`, `docs/spec/egmap.md`; `eg-format` by the path `docs/spec/eg-layout.md` in block 2; `oracle/` by path in block 5 | 1. `f4-03-egmap-code-to-spec`. 2. `m5-01-layout`, after `m4-07`, its lab arms in the queue first. 3. `m5-03-tile-builder` with `m5-04-search-index`, the lab variant (r4 X1) in the queue first. 4. `m5-15-summary-export`, on the names the spec reserves (it comes before the freeze, as its decision of 2026-11-25 says). 5. `f4-01-egmap-freeze`, after `f2-26`, `f3-04`, `m5-17` and the Viewer's block 1, with the export of `m5-09-static-export` after it |
| Viewer (F4) | Opus high; tier 2 review of the reader, the coordinator's read of the rest | `viewer/`, a TypeScript package and no crate; `design/system/` by path | 1. `m5-05-viewer-core`, after `f4-03` (its fixtures). 2. `m5-07-edge-strategy` with the structure layer of `m5-16-nonvisual-navigation` and the probes of `m5-11-perf-accessibility`. 3. `m5-06-viewer-ux`, after `m5-04`. 4. `m5-12-honest-map` with the rest of `m5-16`, after `f4-01`. 5. The page, the embed and the recipes of `m5-09` with the rest of `m5-11` |
| Community (F3; F4 needs its first and third blocks) | Opus high, tier 2 review; Fable reviews block 4 | `everygraph-community`, when F2's Engine lane does not hold it; `eg-format` by the path `docs/spec/eg-communities.md` in blocks 1 and 3 | 1. `m4-07-map-hierarchy` with `m4-16-community-summary-stats`, the lj layout comparison in the queue first. 2. The open boxes of `f3-01-leiden-registry` with `m4-19-leiden-thread-budget` and the pinned-result gate of `m4-05`. 3. `f3-04-level-strength` with `m4-18-weighted-hierarchy`, r3 E5 in the queue first. 4. `m4-04-ooc-leiden`, after F2's `f2-01`. 5. `m4-12-performance-pass` with what `f3-03` and `m4-13` chose |
| Quality (F3) | Opus high | `oracle/` (Python), `bench/specs/` and a workflow of its own; no crate | `m4-05-quality-gates` (the registry entry it measures exists) |
| Communities in Python (F3) | Opus medium | `everygraph-py`, when F2's Engine and Packages lanes do not hold it | `m6-10-communities-python`, after `f2-07` |
| Entry points (F4) | Opus high | `everygraph-cli` with `cli-run` and `cli-output`, `everygraph-py`, `everygraph-host`, the registry line under `engine-run`; when F2's Engine and Command line lanes do not hold them | `f4-04-map-entry-points`, after `m5-09` |

- **What F4 shares with F2.** Nothing but the wait of `f4-01` for `f2-26-architecture-review`
  and the Entry points lane's crates. The Map and Viewer lanes read the engine's crates
  and change none: the layout and the tile builder are registry entries in
  `everygraph-map`, wired to the engine only by `f4-04`. The Viewer lane compiles no
  Rust, so it runs beside F2's builders; the Map lane takes a builder slot when one
  is free, before F2's later lanes, since the map is the longest chain.
- **The viewer does not wait for the tiles.** It is built on the fixture maps that
  `f4-03` writes; only its sessions and measurements on built maps (`m5-06`, `m5-11`)
  wait for `m5-03`.
- **Experiments** run in the long-run queue and change code only through the lane that
  owns it. F4: `m5-17-coordinate-precision` (after `m4-17`), the layout's arms and the
  tile builder's lab variant. F3: r3 E5 of `f3-04`, `m4-17-friendster-hierarchy` (its last
  box after the Community lane's block 2 or 4), `f3-03-quality-mode` (after `m4-05`),
  `m4-13-relative-tolerance`, and the phase profile of `m4-12`.
- **F3 is one crate.** Its feature work is the Community lane's queue, one block at a
  time; the order puts first what others wait for: the map tree (F4's layout), the tight
  plan and the thread-independent peak (`m4-04`, `m4-17`), the strength of each level
  (`f4-01`, `m5-12`). `m4-04` waits for the Engine lane's block 5 (`f1-13` ─► `f2-01`).
- **Previews.** What a user sees or types and no approved page draws is in
  `design/preview/map.md` and `design/preview/style/map-states.html`; a box that waits
  for one of their choices is not built before its row of `design/DECISIONS.md`.
- **Findings** of each lane go to its findings issue (`f3-70-community-findings`,
  `f3-71-quality-findings`, `f3-72-communities-python-findings`; `f4-70-map-findings`,
  `f4-71-viewer-findings`, `f4-72-entry-points-findings`) and into the lane's next block.
  F3 ends with `f3-99-close`, F4 with `f4-99-close`.

## Critical path to 0.1

The longest chain of open issues that each wait for the one before. It starts in the
Engine lane:

```
f2-30-representations-by-declaration ─► f2-26-architecture-review
  ─► f4-01-egmap-freeze ─► m5-09-static-export
  ─► f4-04-map-entry-points ─► f4-99-close ─► f5-04-v01-acceptance
  ─► f5-05-close ─► m8-08-release
```

Beside it, and needed before the release:

- the pre-release: `f2-30-representations-by-declaration` ─► `f2-07-expose-kernels` with
  `f2-44-progress-and-stop-checks` ─► `f2-98-pre-release` ─► `m2-36-format-freeze` (`.eg`),
  with the Ingest lane's `f2-41-dictionary-leftovers` ─► `m2-06-parquet-reader`, with
  `m6-02-wheels` and with the issues labelled `correctness`;
- the engine after the pre-release, for F2's exit: `f2-11-pass-counts` with
  `f2-15-frontier-out-of-core` ─► `f2-02-directed-streams` ─► `f1-13-ledger-reclaim` with
  `f2-01-read-mode-residency` ─► `f2-14-planner-adaptation` ─► `f2-56-queries-and-views-exposed`,
  and `f2-06-ingest-product`;
- the map: `f4-03-egmap-code-to-spec` ─► `m5-01-layout` ─► `m5-03-tile-builder` ─►
  `m5-04-search-index`, and the viewer on `f4-03`'s fixtures: `m5-05-viewer-core` ─►
  `m5-06-viewer-ux` ─► `m5-12-honest-map`;
- communities: `f1-13-ledger-reclaim` ─► `f2-01-read-mode-residency` ─► `m4-04-ooc-leiden`,
  and `f2-07-expose-kernels` ─► `m6-10-communities-python` ─► `f3-99-close`;
- the command line and the docs: `f4-04-map-entry-points` ─► `m8-12-cli-rest` ─►
  `m8-02-docs-site`;
- the milestone closes: `f1-12-close`, `f2-99-close`, `f3-99-close`, `f4-99-close` ─►
  `f5-04-v01-acceptance`;
- the packages: `m6-02-wheels` (in F2), `f5-01-python-core`, `m8-03-public-benchmarks`.

To Graphalytics (`m8-11-graphalytics-eligibility`): `m2-32-large-sections`,
`f2-02-directed-streams`, `f2-15-frontier-out-of-core`, `m4-09-label-propagation` (CDLP),
and the track's own `g-01` to `g-03`.

No item on these paths waits for people or hardware this host does not have, except the
registry credentials of the pre-release and the release, which need the owner's logins
(CLAUDE.md § 8). Agent sessions are formative checks; studies with people and runs on
other hardware are advisable after 0.1, never a gate (`design/DECISIONS.md`, "Usability,
accessibility and hardware checks"). Machine shapes beyond this host come from free
GitHub runners; the owner's laptop and rented servers are optional (REPORT § 8.3, § 10).

## The risks that decide the plan

1. **Out-of-core deterministic Leiden.** About 70% of its level-0 bytes come from
   refinement draws, and the remedy has no run yet (r3 E1 decides the schedule). The
   escape hatch is a seeded relabelled working copy (lab: 1.28× and 1.43× of in RAM at 8
   and 4 GiB; FINDINGS § M1-02).
2. **The planner without a time model.** Planner v2 decides by declared memory and the
   obvious choice; the resident share fills the leftover budget unless rates measured in
   the run show it gains nothing. If the matrix shows regret, the research track
   `rs-03-cost-model` asks what would remove it.
3. **Frontier kernels out of core.** Active-list reads chosen per level by bytes come
   from papers (FlashGraph, Graphene, GridGraph), not from a production engine. Without
   them, BFS, SSSP and k-core are refused on high-diameter graphs that do not fit.
4. **The map is the longest chain.** Its format work and its viewer start now, beside
   F2; the layout starts as soon as the map hierarchy has its hard child bound.
5. **Generality.** Almost every ratio so far comes from four social graphs and one host.
   The validation matrix, with web, road, bipartite, citation and synthetic graphs and
   the GitHub runners, is the answer.
6. **One maintainer.** Answered by scope discipline and by the funding and governance
   work of `m9-08-sustainability`.
