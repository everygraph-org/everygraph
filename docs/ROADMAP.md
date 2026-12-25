# Roadmap

The order of work. The work itself is in the issues on GitHub;
`tools/status.py --ready` lists the issues whose dependencies are closed. The reasons for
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
- **Every milestone ends with** its close issue, done as the steps of `docs/close.md`,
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
               #439 product ingest, #65 CDLP)
   Research tracks start when their inputs exist
```

- F2 runs in the lanes below. Its pre-release (#450) goes out before F2
  ends, when the kernels are exposed and no issue labelled `correctness` is open; the
  `.eg` freeze (#273) waits for it and is an act of F5.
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
the reviewers that stays within the six agents that compile (`CLAUDE.md` § 6, which also
says who does the work: the tables give only the effort). `tools/start.sh` gives each
crate and each lock of `tools/locks.txt` to its lane. A name in a block is the issue;
"with" joins the issues of one block; what is in brackets is taken for that block alone,
by path where another lane holds the crate in review. A finished block leaves its table,
and the others keep their numbers.

| Lane | Effort | Crates and locks | Blocks, in order |
|---|---|---|---|
| Engine, the critical path | high | `everygraph-engine` (`planner`, `engine-run`), `everygraph-kernels` (`edge-map` from block 2) | 2. #440 (kernels exposed) with #719 (progress and stop checks) and the boxes of #641 (one declaration per operation) but its driver [`everygraph-cli` with `cli-run` and `cli-output`, `everygraph-py`, `everygraph-host`, `everygraph-community`, `everygraph-determinism`, `everygraph-oracle`, `bench/matrix.toml`]; the preview of the names of SSSP and multi-source BFS comes first. 3. #444 (pass counts) with #448 (frontier out of core), #298 (kernel memory bounds) and the driver of #641 (`risk:high`: the lab arm of #448 runs in the queue during block 2). 4. #435 (directed streams) with #65 (label propagation) [the format's `adjacency/`]. 5. #430 (ledger reclaim) with #434 (read mode and residency) [`everygraph-core`, `pages`]. 6. #447 (planner adaptation) with #585 (read advice) (its words need a preview first). 7. #840 (queries and views exposed) [`everygraph-query`, `everygraph-cli`, `everygraph-py`], after the view rule of #834 (representation measurements) |
| Ingest | high | `everygraph-ingest`, `ingest-dict` | 1. #702 (dictionary) with the ingest boxes of #836 (ingest buffers). 2. #33 (Parquet reader) with the rest of #836, #632 (signed ids) and the build's box of #851 (what the reserve counts) [by path `crates/everygraph-cli/src/ingest.rs`, `crates/everygraph-py/src/read.rs`, `crates/everygraph-host/src/build.rs`, `everygraph-determinism` and `crates/everygraph-engine/src/planner/build/`]. 3. #984 (two types of node) [`eg-format`, `everygraph-cli`, `everygraph-py` and `everygraph-query` by path]. 4. #439 (product ingest) with #752 (identifier sketch per bin), its builds in the queue. 5. #839 (property columns round trip) [`eg-format`]; its edge-type option needs a preview first |
| Storage | high | `everygraph-io`, `everygraph-core` (`pages`), `everygraph-format` (`eg-format`), `everygraph-memtest`, `everygraph-bench` | 1. #916 (freed small blocks) (io, memtest, bench). 2. #566 (cgroup monitor) with #442 (`unsafe` review) and the three load-sensitive tests of #866 (test suite time) [by path `crates/everygraph-cli/src/ingest.rs` and `run.rs`]. 3. #446 (small untracked slopes) with #41 (`verify`) and the graph's identity of #936 (format and core: separate code from block 2, so the two may run side by side). 4. #296 (thrashing refusal), after #719; then #53 (no-OOM CI) [`memtest-ops`, `ci-yml`], after #434 |
| Command line | high | `everygraph-cli` (`cli-run`, `cli-output`), `everygraph-host` | 1. #837 (dogfood friction) with #833 (refusal words) but its forms R5 and R6. 2. #874 (opening planned) with #617 (written pages) and R5 and R6 of #833 [by path: io's `storage.rs` and `table.rs`, core's `Storage`, ingest's `graph.rs` and the dictionary's header, the planner's document]. The Engine lane's block 2 has these crates first when it is ready: a block here starts only if it ends before that, else after it |
| Packages, light on the host | medium | the packaging of `everygraph-py`, `ci-yml` | 1. #82 (wheels). 2. #450 (pre-release), when its dependencies close; it needs the owner's logins (`CLAUDE.md` § 8) |
| Tools and evidence | medium; a small fix is the coordinator's | `tools/`, the workflows but `ci.yml`, `everygraph-determinism`, `everygraph-oracle`, `everygraph-bench` when Storage does not hold it | 1. The oracle's nightly suite, a box of #866 (test suite time). 2. #525 (matrix extensions). 3. #54 (determinism CI) |
| Documents | high | none | #569 (architecture review), beside the Engine lane's block 2 |

- **First** the Engine lane's block 2 and the first blocks of Ingest and Packages. The
  Command line's block 1 takes the first slot that a finished block frees.
- **The pre-release comes before F2's end.** #450 waits for the Engine lane's block 2,
  the Ingest lane's blocks 1 to 3, #82 and the issues labelled `correctness`
  (#916, #836, #632, #446, #874, and #936 for the graph's identity). The Engine lane's
  blocks 3 to 7 and #439 are F2's work after it.
- **Findings.** A bug is a box of the issue it concerns. A finding that F2's exit needs
  and that no issue holds goes to the lane's findings issue: #933 (Engine),
  #934 (its planner), #936 (Storage), #937 (Packages); Ingest's go to #836, the Command line's to #837.
- **Experiments** run in the long-run queue (an `experimenter`, at high effort) and change
  code only through the lane that owns it: #834 (its view rule before #840; its two
  format questions before #569 ends), #852 (default budget holds) and
  #713 (planner evidence).
- **At the close.** #613 (node array one allocation) goes first and alone, as a lane a
  of `docs/close.md` (it changes core's public items); #621 (mutation audit of ids)
  with the ingest boxes of #866; then #451 (F2's close).
- **Frozen until the close** (the label `later`): the arms that close a gap to the best
  known implementation, #438 (kernel gaps), #670 (frontier per level cost) and
  #838 (connectivity gaps; the close records each gap with these as its issue);
  #436 (streamed k-core), whose case #448 covers; #714 (rest of Parquet and Arrow),
  #720 (BVGraph import) and #879 (build cells for every validation graph);
  #520 (relations at scale), #835 (bounds audited), #880 (32-bit systems),
  #337 (query performance) and #341 (stream list part).

## F3's and F4's lanes

F3 and F4 run beside F2 on the crates that F2's lanes do not hold. A milestone whose
issues are not yet refined to F2's level starts with a planning lane (documents and
issues only, no crate), beside the other milestones' lanes: it refines the milestone's
issues (decisions, acceptance criteria, crates, lanes, previews for the owner), writes
its lanes' findings issues, removes the `later` label from the issues it makes ready,
and writes their lanes here. Its implementation lanes start after it. F3's and F4's are
written in full below.

| Lane | Effort | Crates and locks | Blocks, in order |
|---|---|---|---|
| Map (F4) | high, xhigh for the freeze; tier 2 review | `everygraph-map`, `tools/egmap.py`, `tools/check_egmap_readers.py`, `docs/spec/egmap.md`; `eg-format` by the path `docs/spec/eg-layout.md` in block 2; `oracle/` by path in block 4 | 1. #461 (`.egmap` code to spec, with the five decisions of ADR 0037). 2. #67 (layout), after #63 (map hierarchy), its lab arms in the queue first. 3. #69 (tile builder) with #70 (search index), the lab variant (r4 X1) in the queue first. 4. #196 (summary export), on the names the spec reserves (it comes before the freeze, as its decision of 2026-11-25 says). 5. #459 (`.egmap` freeze), after #569 (architecture review), #456 (level strength), #308 (coordinate precision), the Viewer's block 1 and the Entry points' block 1, with the export of #75 (static export) after it |
| Viewer (F4) | high; tier 2 review of the reader, the coordinator's read of the rest | `viewer/`, a TypeScript package and no crate; `design/system/` by path | 1. #71 (viewer core), after #461 (its fixtures). 2. #73 (edge strategy) with the structure layer of #197 (non-visual navigation) and the probes of #77 (performance and accessibility). 3. #72 (viewer UX), after #70. 4. #78 (honest map) with the rest of #197, after #459. 5. The page, the embed and the recipes of #75 with the rest of #77 |
| Community (F3; F4 needs its first and third blocks) | high, xhigh for block 4; tier 2 review | `everygraph-community`, when F2's Engine lane does not hold it; `eg-format` by the path `docs/spec/eg-communities.md` in blocks 1 and 3 | 1. #63 with #279 (community summary stats), the lj layout comparison in the queue first. 2. The open boxes of #453 (Leiden registry) with #316 (Leiden thread budget) and the pinned-result gate of #61 (quality gates). 3. #456 with #302 (weighted hierarchy), r3 E5 in the queue first. 4. #60 (out-of-core Leiden), after F2's #434 (read mode and residency). 5. #259 (performance pass) with what #455 (quality mode) and #260 (relative tolerance) chose |
| Quality (F3) | high | `oracle/` (Python), `bench/specs/` and a workflow of its own; no crate | #61 (the registry entry it measures exists) |
| Communities in Python (F3) | medium | `everygraph-py`, when F2's Engine and Packages lanes do not hold it | #281 (communities in Python), after #440 (kernels exposed) |
| Entry points (F4) | high | `everygraph-cli` with `cli-run` and `cli-output`, `everygraph-py`, `everygraph-host`, the registry line under `engine-run`; when F2's Engine and Command line lanes do not hold them | 1. #722 (map entry points), after #69 (tile builder) and #71 (viewer core). 2. The option and the method of #75 (static export), after its export |

- **What F4 shares with F2.** Nothing but the wait of #459 for #569 and the Entry points
  lane's crates. The Map and Viewer lanes read the engine's crates and change none: the
  layout and the tile builder are registry entries in `everygraph-map`, wired to the
  engine only by #722. The Viewer lane compiles no Rust, so it runs beside F2's
  builders; the Map lane takes a builder slot when one is free, before F2's later lanes,
  since the map is the longest chain.
- **The map opens before its format freezes.** #722 comes before #459, because real maps
  opened by users show what is wrong in the bytes before they cannot change. A file for
  sharing (#75) comes after it: once it is on other people's hosts, we cannot rewrite it.
- **The viewer does not wait for the tiles.** It is built on the fixture maps that #461
  writes; only its sessions and measurements on built maps (#72, #77) wait for #69.
- **Experiments** run in the long-run queue and change code only through the lane that
  owns it. F4: #308 (after #280 (Friendster hierarchy)), the layout's arms and the tile
  builder's lab variant. F3: r3 E5 of #456, #280 (its last box after the Community
  lane's block 2 or 4), #455 (after #61), #260, and the phase profile of #259.
- **F3 is one crate.** Its feature work is the Community lane's queue, one block at a
  time; the order puts first what others wait for: the map tree (F4's layout), the tight
  plan and the thread-independent peak (#60, #280), the strength of each level (#459,
  #78). #60 waits for the Engine lane's block 5 (#430 (ledger reclaim) ─► #434).
- **Previews.** What a user sees or types and no approved page draws is in
  `design/preview/map.md` and `design/preview/style/map-states.html`; a box that waits
  for one of their choices is not built before its row of `design/DECISIONS.md`.
- **Findings** of each lane go to its findings issue (#941 (community), #942 (quality),
  #943 (communities in Python); #944 (map), #945 (viewer), #946 (entry points)) and into
  the lane's next block. F3 ends with #457, F4 with #462.

## Critical path to 0.1

The longest chain of open issues that each wait for the one before. It starts with the
map:

```
#63 (map hierarchy), #461 (`.egmap` code to spec) ─► #67 (layout)
  ─► #69 (tile builder) ─► #722 (map entry points), #70 (search index)
  ─► #459 (`.egmap` freeze) ─► #75 (static export)
  ─► #462 (F4's close) ─► #467 (0.1 acceptance)
  ─► #468 (F5's close) ─► #105 (release)
```

Beside it, and needed before the release:

- the pre-release: #440 (kernels exposed) with
  #719 (progress and stop checks) ─► #450 (pre-release) ─► #273 (`.eg` freeze),
  with the Ingest lane's #702 (dictionary) ─► #33 (Parquet reader), with #82 (wheels)
  and with the issues labelled `correctness`;
- the engine after the pre-release, for F2's exit: #444 (pass counts) with
  #448 (frontier out of core) ─► #435 (directed streams) ─► #430 (ledger reclaim) with
  #434 (read mode and residency) ─► #447 (planner adaptation) ─►
  #840 (queries and views exposed), and #439 (product ingest);
- the map: #569 (architecture review), which #459 also waits for, and the viewer on
  #461's fixtures: #71 (viewer core), which #722 also waits for, ─► #72 (viewer UX) ─►
  #78 (honest map);
- communities: #430 ─► #434 ─► #60 (out-of-core Leiden), and #440 ─►
  #281 (communities in Python) ─► #457 (F3's close);
- the command line and the docs: #722 ─► #247 (rest of the command line) ─►
  #99 (docs site);
- the milestone closes: #451 (F2's close), #457, #462 ─► #467;
- the packages: #82 (in F2), #464 (Python core), #100 (public benchmarks).

To Graphalytics (#209, Graphalytics eligibility): #226 (large sections), #435, #448,
#65 (CDLP), and the track's own #470 (datasets ingest) to
#472 (lcc past ram).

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
   #476 (cost model) asks what would remove it.
3. **Frontier kernels out of core.** Active-list reads chosen per level by bytes come
   from papers (FlashGraph, Graphene, GridGraph), not from a production engine. Without
   them, BFS, SSSP and k-core are refused on high-diameter graphs that do not fit.
4. **The map is the longest chain.** Its format work and its viewer run beside F2; the
   layout starts as soon as the map hierarchy has its hard child bound.
5. **Generality.** Almost every ratio so far comes from four social graphs and one host.
   The validation matrix, with web, road, bipartite, citation and synthetic graphs and
   the GitHub runners, is the answer.
6. **One maintainer.** Answered by scope discipline and by the funding and governance
   work of #115 (sustainability).
