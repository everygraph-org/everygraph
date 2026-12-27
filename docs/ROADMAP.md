# Roadmap

The order of work. The work itself is in the issues on GitHub;
`tools/status.py --ready` lists the issues whose dependencies are closed. The reasons for
this order are in `docs/research/review-2026-12/REPORT.md` (§ 6 the target architecture,
§ 8 validation, § 9 releases).

## Goals

1. **Version 0.1, when the product is really usable.** In 0.1 a file becomes a graph; the
   kernels and community detection run inside a memory budget; the map opens in a browser;
   the command line and the Python package install on Linux, macOS and Windows. The user
   configures nothing: `eg.read(...)`, `g.pagerank()`, `g.communities()`,
   `g.map().show()`; a budget only if they want another one. No release freezes a format
   or a name, 0.1 included ("A release and a freeze", below).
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
    like, with the form of the graph that each row ran on.
- **A piece is finished** when its issue says, with the proof, which of these it is: near
  the limit (the least that the hardware and the problem allow); limited by a promise
  (which one, and its price); not worth it (why). A piece that can still be improved is
  not finished, and its issue says by how much and how. Work on it also stops when the
  attempts give no gain that a user notices. A figure written as a goal is indicative: the
  measure is the distance from the limit.
- **A gain is protected.** The theme that brings it adds its case to the nightly gate
  (`bench/specs/gate.toml`), or a count that the load does not change (instructions,
  rounds, entries read). The gate runs small graphs on 4 cores, so a gain at 16 threads
  needs a count.
- **The common piece first.** An improvement that serves many operations goes before one
  that serves one. What a faster program does enters if it fits an engine that is general,
  exact, deterministic and inside its budget; else its issue says why not.
- **An idea that was not tried is not lost.** Who closes a theme writes each road that
  looked good and was not tried in the issue "Ideas not tried" of its area (milestone
  Research, label `later`; #473 lists them): the idea, why it may pay, the trial that
  decides it, and when to look at it again. Each milestone's close reads them
  (`docs/close.md`, step 10).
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
| **F2 · Engine on every machine** | Adaptation at pass boundaries and the resident share; the ledger's reclaimable kind; pass-count fixes; frontier kernels out of core by active-list reads; BFS parents in the traversal; in-list and projection streams; a slow run said before it starts, a run stopped before the system ends it; no-OOM and determinism on the product sources; oracle certificates; triangles, LCC, label propagation; every existing kernel exposed; product ingest on Friendster; the wheels; **the engine tried from its package** by a person with their own data (no map, no out-of-core Leiden) | every 0.1 kernel on the matrix with recorded comparisons; the trial by profiles done (#450) |
| **F3 · Communities and hierarchy** | Leiden through the registry; its schedule chosen by experiment; out-of-core Leiden; the hierarchy and map hierarchy; quality checks on six graph families; communities in Python | deterministic communities on Friendster under a budget smaller than in RAM, quality compared with the best references |
| **F4 · The map** | the last choices of `.egmap`, selection model, layout, tile builder, viewer, edges, honest captions, static and summary export, accessibility | the map of a 10^9-edge graph built under a budget opens from a static URL |
| **F5 · Packages and v0.1 launch** | Python 0.1 core, Arrow interop, the Rust interface, triangles and LCC on a graph that does not fit the budget, docs, benchmark report, showcase 1, the release | the exit criteria of 0.1 below |
| **G · Graphalytics** | the six algorithms on every official dataset, by the official rules, fully disclosed; the build's scratch within about 1–2× its output. The runs and their results are in `everygraph-bench` (ADR 0036) | every algorithm validated on every dataset; SLA failures reported |
| **0.2 · Queries and the live map** | the other questions on paths, the out-of-core query path, live mode, overlays, the widget, temporal windows, DuckDB/SQL, the profile of a graph, a subgraph with its map positions for small-graph tools, notes and session history, the benchmark kit, tutorials for all ten stories, showcases 2 and 3 | each story runs from a notebook; ADR 0004's query-level test recorded on the matrix |
| **0.x · Scale** | in this order: ingest at 10^11 edges, on the compressed runs of milestone G, ids beyond 2^32, node state on disk; also many cores, NUMA and huge pages, resume inside long phases, the WDC 2012 map. PageRank and WCC first | a graph above 2^32 nodes and one of 10^11 edges run PageRank and WCC under a budget |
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

### A release and a freeze

They are two acts (the owner, 2026-12-26; `design/DECISIONS.md`). A version that people
can install comes out when it is useful, and freezes nothing: any later version may change
a name, a result or a format, and its notes say what changed. **The freeze** is one act
that the owner asks for: the formats (#273) and the public names (#465). No issue and no
milestone waits for it.

Until then the repository has one state of each format, the last. A file of another version
is refused with "build it again" (#1023, #69), and no reader of an earlier form stays in the
code. So a change of the bytes needs no reason but its worth, and is never hurried by a
date.

## The order of the work

The engine comes first, then the official measurements, then the public. Nothing is
hurried for the public, and what is found is repaired soon, by priority, not at a close.

1. **Right, and inside the memory:** the list of #450 (ready for a person's own data),
   below.
2. **Fast, from the common pieces:** the speed themes (below), beside 1, 3 and 4. What
   serves every operation goes first: how a list is found and read (#1049), and how the
   rows of an input enter (#1050).
3. **The algorithms that people look for,** each after the common piece it builds on:
   what is written and not exposed (#440); one path between two nodes (#1043); label
   propagation (#65); closeness, harmonic and betweenness, then HITS and Katz (#52); the
   spanning forest, bridges and cut nodes (#489); then the rest of #487 (catalog epic).
   Those that no 0.1 list holds come out as `experimental` when they are ready, and 0.1
   does not wait for them. A new algorithm is also a test of the engine: what it touches
   beside its module and its entry is a box of #641 (one declaration per operation).
4. **The trial,** after each group of merged themes, by the owner and the session that
   speaks for them, from the package as it is installed and by the profiles of #450: a
   notebook with pandas or Polars; the command line alone with a CSV file; large Parquet
   files; a graph larger than the memory; a person who comes from NetworkX or igraph; a
   script that reads the JSON; a person who makes mistakes; Windows and macOS by the CI.
   Each defect is a box with its priority. The publication on PyPI (#1045) comes when the
   owner says so, and nothing waits for it.
5. **The first map that a person sees** (below), beside 2 and 3.
6. **The official measurements,** once, when the themes of 2 are finished, on this host
   (REPORT § 8.3): #451 (F2's close), then #100 (public benchmarks).
7. **The paper (#104), the announcement and the rest of the map,** one feature at a time.

## Order between milestones

```
F1 ─► F2 ─┬─► F3 ─┐
          │       ├─► F5 ─► 0.1 ─► 0.2 ─► 0.x threads
          └─► F4 ─┘
   F1, F2 ─► G (beside F3–F5, not a gate; starts when its dependencies close:
               #439 product ingest, #65 CDLP, #472 LCC past RAM, and #451, which
               makes `everygraph-bench`)
   Research tracks start when their inputs exist
```

- F2 runs in the lanes below, first the list of #450.
- F3 and F4 run side by side, and beside F2 where their crates are disjoint (below): the
  map hierarchy and the layout do not wait for out-of-core Leiden; the showcase and the
  0.1 acceptance do.
- The 0.x threads are independent of each other, except that Scale's node state on disk
  waits for its research track (the fully external form).

## F2's lanes

A lane is a set of crates with a queue of blocks (`docs/WORKER.md` § 7). A block is a
whole theme: the issues that share files and concepts, one implementer, one pull request,
finished with its edge cases, its tests and its review before the next block on the same
files starts. Three or four themes run at once, on separate code (`CLAUDE.md` § 6, which
also says who does the work: the tables give only the effort). `tools/start.sh` gives each
crate and each lock of `tools/locks.txt` to its lane. A name in a block is the issue;
"with" joins the issues of one block; what is in brackets is taken for that block alone,
by path where another lane holds the crate in review. A finished block leaves its table,
and the others keep their numbers.

**First, the list of #450:** what a person meets who tries the engine on their own data.
It is short, and does not wait for the rest of F2: a calculation stops and speaks, a
slow run says so, the memory asked is the memory taken, a file is read as it is written,
the data that is already in memory is accepted, and the words are right.

| Lane | Effort | Crates and locks | Blocks of the first list, in order |
|---|---|---|---|
| Engine | high | `everygraph-core`, `everygraph-engine` (`engine-run`, `planner` from block 2), `everygraph-kernels` (`edge-map`), `everygraph-py` | 1. #719 (Ctrl-C and the running line) [`everygraph-host`, and one arm of `everygraph-cli`]. 2. #1021 (a file read again is said; the threads and the two counts of a run that counts first; it waits for #316) with #1024 (the rows and refusals of the operations) [`everygraph-host`, `everygraph-cli`; `everygraph-community` by path, after #316]. 3. #874 (opening planned) [by path: io's `storage.rs` and `table.rs`, ingest's `graph.rs`] |
| Community | xhigh | `everygraph-community` | 1. #316 (the memory of communities) [`crates/everygraph-core/src/par.rs` by path, for its tasks handed out one at a time, when #719 has merged] |
| Ingest | high | `everygraph-ingest`, `ingest-dict` | 1. #632 (text as written) with #282 (columns and invalid rows) and #512 (files that are no table) [by path `crates/everygraph-cli/src/ingest.rs`, `crates/everygraph-py/src/read.rs`, `crates/everygraph-engine/src/planner/build/document.rs`, and the words in `everygraph-host`]. 2. #1050 (the input as columns), the door that the next two use. 3. #33 (Parquet) with #1022 (disk checks and true figures) and #1023 (input name, major version 0) [`everygraph-format` with `eg-format`; `crates/everygraph-engine/src/planner/build/` by path]. 4. #1025 (data in memory in Python) [`everygraph-py`] |
| Command line | high | `everygraph-cli` (`cli-run`, `cli-output`), `everygraph-host` | 1. #833 (right words) with #837 (faithful export) [by path the planner's `mod.rs` and `document.rs`, the help of `everygraph-kernels` and the words of `everygraph-py`] |
| Evidence and release | medium | the workflows, `bench/`, `docs/` | 1. #852 (the default budget on three systems). 2. #450 (the package and its trial by profiles), when its list is closed |

The first themes are #719, #316 and #632 with its two: their crates are disjoint, and they
start together. #833 with #837 is the fourth. It needs the command line and
`everygraph-host`, which #719 also changes, so it starts when #719 has merged. #632 builds
the reader first; its options, words and Python arguments come last, when the lanes of
#719 and #833 have merged or are in review.

**The speed themes** go on beside that list, in the same lanes: a crate has one owner,
and this table gives the place of each theme in the queue of its crates. The widest gap
of the engine is the ingest, so #1050 and #439 do not slip to the end.

| Lane | Effort | Crates and locks | Speed themes, in order |
|---|---|---|---|
| Reading | xhigh for #1049, then high | `everygraph-kernels` (`edge-map`), `everygraph-format` (`eg-format`) | 1. #1049 (short lists, ADR 0042), when #719 has merged: the format, its writer and its second reader first, then the edge map, when #1038 has given back `buckets.rs`, then the builders by path. 2. #438 (scans) with #670 (rounds) and the three boxes of #838 that read the form of the lists |
| Kernels, file by file | high | `everygraph-kernels` by path | 1. #1038 (SSSP and k-core) with the two boxes of #838 that do not read the form of the lists (triangles in blocks, strong components with Tarjan), after #719 and beside #1049 [`edge-map` for `buckets.rs`]. 2. #1054 (threads and places), after #1049 [`planner`]. 3. #1051 (identifiers walked), when the ingest's lane is in review [`ingest-dict`, and by path `everygraph-cli` and `everygraph-py`] |
| Ingest | high | as above | 1. #1050 (the input as columns), between #632 and #33. 2. #439 (no step on one thread, and Friendster), after #1049. 3. #1026 (Parquet's speed) |
| Community | xhigh | as above | 1. #316, which holds the quotient in one pass and the tasks one at a time. 2. After #302: #1052 (the cost of the map tree) [`crates/everygraph-core/src/memory/` by path] |
| Map | high | `everygraph-map` | 1. #1047 (small graphs), after #69. 2. #1053 (the layout's lanes) |

- **#1049 is chosen:** new bytes for the index and the short lists (ADR 0042), by one
  measurement against a better reader of version 1. It is P0 because every operation
  reads through it. No cursor and no decoded copy for scans are built.
- **Each theme brings** the count that protects its gain, the same results on the
  determinism grid, and the class of its piece at the end ("How work is accepted").

**Then, F2's exit.**

| Lane | Effort | Crates and locks | Blocks after the first list, in order |
|---|---|---|---|
| Engine | high | as above | 1. #444 (pass counts) with #448 (frontier out of core), #298 (kernel memory bounds) and the driver of #641 (one declaration per operation); the lab arm of #448 runs in the queue before. 2. #1028 (a stop's cause and bound) with the rest of #440 (kernels exposed). 3. #435 (directed streams) with #65 (label propagation) [the format's `adjacency/`]. 4. #434 (memory given back, read mode and residency) [`everygraph-core`, `pages`]. 5. #447 (adaptation) with #585 (read advice) (its words need a preview first). 6. #840 (queries on nodes), then #1037 (views) after the view rule of #834 (representation measurements) [`everygraph-query`, `everygraph-cli`] |
| Ingest | high | as above | 1. #984 (two types of node) [`eg-format`, `everygraph-cli`, `everygraph-py` and `everygraph-query` by path]. 2. #439 (product ingest) with #752 (identifier sketch per bin), its builds in the queue, after #1049. 3. #839 (property columns round trip) [`eg-format`]; its edge-type option needs a preview first. 4. #1026 (Parquet's speed) |
| Storage | high | `everygraph-io`, `everygraph-core` (`pages`), `everygraph-format` (`eg-format`), `everygraph-memtest`, `everygraph-bench` | 1. #566 (cgroup monitor) with #442 (`unsafe` review), the reserve of #851 and the load-sensitive tests of #866 (test suite time) [by path `crates/everygraph-cli/src/ingest.rs` and `run.rs`]. 2. #296 (a stop before the system kills), after #1028. 3. #41 (`verify`) with what is left of #936. 4. #53 (no-OOM CI) [`memtest-ops`, `ci-yml`], after #434 |
| Command line | high | as above | 1. #1027 (the last words of plans and refusals) with #617 (written pages) |
| Tools and evidence | medium; a small fix is the coordinator's | `tools/`, the workflows, `everygraph-determinism`, `everygraph-oracle`, `everygraph-bench` when Storage does not hold it | 1. The oracle's nightly suite, a box of #866. 2. #525 (matrix extensions). 3. #54 (determinism CI) |

- **Findings.** A bug is a box of the issue it concerns. A finding that F2's exit needs
  and that no issue holds goes to the lane's findings issue: #933 (Engine), #934 (its
  planner), #936 (Storage), #621 (Ingest), #1027 (Command line).
- **P0 is for the list of #450 and the critical path.** The rest of F2 is P1.
- **Experiments** run in the long-run queue (an `experimenter`, at high effort) and change
  code only through the lane that owns it: #834 (its view rule before #1037) and
  #713 (planner evidence).
- **At the close.** #613 (node array one allocation) goes first and alone, as a lane a
  of `docs/close.md` (it changes core's public items); #621 (mutation audit of ids)
  with the ingest boxes of #866; then #451 (F2's close), whose official window waits for
  the speed themes.
- **Frozen until the close** (the label `later`): #714 (rest of Parquet), #879 (build
  cells for every validation graph), #520 (relations at scale) and #835 (bounds audited).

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
| Map (F4) | high, xhigh for the format; tier 2 review | `everygraph-map`, `tools/egmap.py`, `tools/check_egmap_readers.py`, `docs/spec/egmap.md` | 1. #69 (tile builder), then #1047 (the places of a small graph) [`everygraph-community` by path, `map/split.rs`, after #316], then #1031 (layers, names, exact statistics) with #70 (search index). 2. #459 (the last choices of `.egmap`), after #1031 and the Viewer's block 1. 3. #196 (summary export), on the names that the spec reserves, and the export of #75 (static export). 4. #1062 (a figure without a browser), after #722 and #73. 5. #1034 (the whole map planned as one, Friendster). 6. #1053 (the layout's lanes) |
| Viewer (F4) | high; tier 2 review of the reader, the coordinator's read of the rest | `viewer/`, a TypeScript package and no crate; `design/system/` by path | 1. #71 (viewer core), on the fixture maps of `everygraph-map`, with the layers of the links. 2. #73 (the links): the rule and what is drawn with nothing selected come before #722, on the fixtures of #69's first pull request. 3. #72 (viewer UX), after #70, with the selection's links of #73. 4. #312 (a selection laid out by its own links): its test, then yes or no. 5. #1061 (a link as an object). 6. The structure layer of #197 (non-visual navigation) and the probes of #77 (performance and accessibility). 7. #1032 (hostile files, lost context, embedding). 8. #78 (honest map), after #456 and #459. 9. The page and the recipes of #75 |
| Community (F3; F4 needs its first block) | high, xhigh for block 6; tier 2 review | `everygraph-community`, after F2's #316 (the memory of communities); `eg-format` by the path `docs/spec/eg-communities.md` in block 1 | 1. #302 (weights and repeated pairs in the map tree), which #722 and #281 wait for. 2. #1052 (the cost of the map tree), then #1059 (one stored form of every result) [`everygraph-format` with `eg-format`]. 3. #61 (quality protocol) with #455 (quality mode, iterations, stopping rule). 4. #456 (level strength), r3 E5 in the queue first. 5. #280 (Friendster's tree and layout). 6. #60 (out-of-core Leiden), after #434 (memory given back, residency). 7. #259 (performance pass) |
| Quality (F3) | high | `oracle/` (Python), `bench/specs/` and a workflow of its own; no crate | The references and the workflow of #61 (the registry entry it measures exists) |
| Communities in Python (F3) | medium | `everygraph-py`, `everygraph-community`, when no other lane holds them | #281 (communities kept in the file and read by level), after #302 and #1024 |
| Entry points (F4) | high | `everygraph-cli` with `cli-run` and `cli-output`, `everygraph-py`, `everygraph-host`; when F2's lanes do not hold them | 1. #722 (`map` and `open` on the command line), after #69, #71, #302 and #1047. 2. #1033 (`g.map()`), after #1031. 3. The option and the method of #75. 4. #1039 (a selection as code), after #72 |

**The first map that a person sees** comes before the rest of F4: #71 and #69, also for
graphs of 0, 1 and 2 nodes, the places of a small graph (#1047), then #302, then
`everygraph map` and `everygraph open` (#722), with the links between regions and between
nodes at every zoom (#73, ADR 0040). It is the product and not a prototype: what is limited is the number of its
functions, never their quality. The reader, the tiles, the structure of the package and
the drawing are the final ones, with their tests, and a basic choice is made before the
code that rests on it: the viewer's ADR (#71), the arrays of the links and what each
one carries (#69, its first pull request), the places of a small graph (#1047), the directed weights of the
stored tree (#302). After it, one feature at a time, the ones that make the most sense
first: the panel of a node, the search, the links of the selection, a selection laid out
by its own links (#312), a link as an object (#1061), the figure from a script (#1062),
the colours, `g.map()`, the shared page. Each works on any graph and appears from what the graph has.
#69, #71 and #302 can start now. #73 waits for the approval of its
preview, `design/preview/style/links.html`; loops, the size of a node and the smallest
graphs are in `design/preview/style/small-graphs.html`.

- **What F4 shares with F2.** Nothing but the Entry points lane's crates. The Map and
  Viewer lanes read the engine's crates and change none: the layout and the tile builder
  are functions of `everygraph-map`, called by #722; their entries in the registry come
  with #1034. The Viewer
  lane compiles no Rust, so it runs beside F2's builders. The Map lane takes a free
  builder slot before F2's later lanes until the first map is out; after it, only when no
  engine lane waits for one.
- **The map opens before the last choices of its format.** #722 comes before #459, because
  real maps opened by a person show what is missing in the file. A shared map (#75) opens
  with the `viewer.html` that was exported beside it, so a later change of the format does
  not break it.
- **The viewer does not wait for the tiles.** It is built on the fixture maps of
  `everygraph-map` (the example `egmap_sample`); only its sessions and measurements on
  built maps (#72, #77) wait for #69.
- **Experiments** run in the long-run queue and change code only through the lane that
  owns it. F4: the measurements of #1031, and #308, a later check of the frame on Friendster. F3: r3 E5 of #456, #280, #455 (after #61), and the
  phase profile of #259.
- **F3 is one crate.** Its feature work is the Community lane's queue, one block at a
  time; the order puts first what others wait for: the weights of the stored hierarchy
  (#722, #281), the quality protocol, the strength of each level (#78). The tight plan and
  the peak that does not grow with the threads are #316's, in F2: #60 and #280 wait for it.
- **Previews.** What a user sees or types and no approved page draws is in
  `design/preview/map.md` and `design/preview/style/map-states.html`, both approved.
- **Findings** of each lane go to its milestone's findings issue, #941 (F3) or #944 (F4),
  and into the lane's next block. F3 ends with #457, F4 with #462.

## Critical path to 0.1

The longest chain of open issues that each wait for the one before is the map's:

```
#69 (tile builder), #71 (viewer core), #302 (weights in the map tree), #1047 (small graphs)
  ─► #722 (`map` and `open`), with #1031 (layers and measurements)
  ─► #1033 (`g.map()`), with #1032 (embedding), #196 (summary)
  ─► #75 (static export), with #459 (the last choices of `.egmap`)
  ─► #462 (F4's close) ─► #467 (0.1 acceptance)
  ─► #468 (F5's close) ─► #105 (release)
```

Beside it, and needed before the release:

- the engine for a person's own data: #450 waits for the issues of its list, of which the Ingest lane has the
  longest queue: #632 (text as written) ─► #1050 (the input as columns) ─► #33
  (Parquet) ─► #1025 (data in memory);
- F2's close, #451, which holds #1049 (the form of the short lists), the other speed
  themes, #984, #834, #752, #839 and #439 ─► #467;
- the engine after that list, for F2's exit: #444 (pass counts) ─► #434 (memory
  given back, residency) ─► #447 (adaptation); #440 (kernels exposed), #448 (frontier out
  of core) and #435 (directed streams) ─► #54 (determinism CI) and #53 (no-OOM CI); #840
  (queries on nodes) ─► #1037 (views); #984 and #439 (product ingest);
- communities: #316 and #434 ─► #60 (out-of-core Leiden); #302 and #1024 ─► #281
  (communities in Python); both ─► #457 (F3's close);
- the viewer: #72 (viewer UX) ─► #1039 (a selection as code), and #78 (honest map) after
  #456 and #459;
- the command line and the docs: #722 ─► #247 (rest of the command line) ─► #99 (docs
  site);
- the packages: #464 (Python core) with #83, #84 and #85, #723 (Rust interface), #841
  (registries), #100 (public benchmarks) and #472 (triangles past RAM), which #468 waits
  for.

To Graphalytics (#209, every algorithm on every dataset): #226 (large sections), #1029
(compressed runs), #435, #448, #65 (CDLP) and #472 (LCC past RAM, in F5), then the
track's own #470 (datasets) ─► #471 (BFS and SSSP runs) ─► #209 ─► #724 (the close).

No item on these paths waits for people or hardware this host does not have, except the
registry credentials of the release, which need the owner's logins (CLAUDE.md § 8). Agent sessions are formative checks; studies with people and runs on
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
4. **The map is the longest chain.** Its tiles and its viewer run beside F2, on crates that
   no lane of F2 holds.
5. **Generality.** Almost every ratio so far comes from four social graphs and one host.
   The validation matrix, with web, road, bipartite, citation and synthetic graphs and
   the GitHub runners, is the answer.
6. **One maintainer.** Answered by scope discipline and by the funding and governance
   work of #115 (sustainability).
