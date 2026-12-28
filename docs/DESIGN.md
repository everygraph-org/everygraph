# Everygraph — product and architecture

Every decision below cites the measurement that supports it (see [FINDINGS.md](FINDINGS.md));
a decision without a measurement is marked **unvalidated**. The record of each decision,
with its amendments, is its ADR under `docs/adr/`. Numbers are from one workstation (Ryzen 9
7950X, 61 GB RAM, NVMe) unless they say otherwise. A number labelled "exploratory" or
"shared machine" was taken while other work ran; the others are from an idle machine.
Almost every ratio comes from four symmetric social graphs (lj, orkut, twitter-sym,
Friendster) and this host. So no default rests on them alone: a default enters the
product only after the validation matrix of [ADR 0030](adr/0030-validation-matrix.md),
across graph families, sizes, budgets and machine shapes.

## 1. The problem

People who work with graphs choose between tools that are comfortable but do not scale
(NetworkX, Gephi) and tools that scale but are not comfortable (cluster frameworks,
low-level libraries, server databases). To prepare, analyze, query and look at one graph
they chain three to five tools, converting data at every step, and most of the machine
sits idle. No free tool does all four at any size on one machine.

## 2. The product

**Everygraph: every graph, every size, every machine.** One embeddable engine, one open
file format, one map viewer.

Three promises, each measurable:

1. **Open anything fast.** A file becomes an analysis-ready graph at about 100 M edges/s
   while what the ingest writes fits in memory or in the drive's fast-write burst. A graph
   whose ingest writes more is bounded by the drive's sustained write rate, not by the
   CPU: about 60 M edges/s for Friendster on the lab machine (ADR 0026). Measured with the
   lab prototype through the benchmark harness (idle machine, text to raw arrays, 32
   threads, no `fsync`; `bench/results/headline/`, 2026-11-25): lj 35 M edges in 0.386 s
   and orkut 117 M in 0.781 s (90 M and 150 M edges/s, median of 6); Friendster 1.8 B
   edges in 29.06 s with a 32 GB budget and 36.97 s with 8 GB when ingests run back to back
   (62 M and 49 M edges/s, median of 3 after a warm-up), 17.7–19.5 s on a rested drive
   (92–102 M edges/s). Encoding to the default compressed storage is a further 0.06 s,
   0.17 s and 3.4 s at 16 threads, measured separately. The product's build has not been
   measured on Friendster yet (ADR 0026).
2. **Never run out of memory.** The engine's memory stays within a budget. The user gives
   the budget, or the engine takes the smaller of a share of the memory the process may
   use and the memory available when the run starts less a reserve; on Windows, also no
   more than the commit charge available. One ledger per process serves every graph and
   every call. The engine plans before it starts, from the declared bytes of every
   holder; when no plan fits, it refuses and names the smallest budget that would
   ([ADR 0031](adr/0031-planner-v2.md)). The engine's own memory stays within the budget
   on every platform. What this guarantees for the process as the system counts it
   depends on the platform, and the table of `docs/ux-contract.md` P-21 names the
   systems on which it is verified ([ADR 0035](adr/0035-what-the-budget-covers.md)):
   on Linux it is enforced (the command line under a cgroup `MemoryMax` equal to the
   budget is never OOM-killed); on macOS and Windows it is measured (the validation
   matrix records the process's peak memory beside the ledger's); embedded in Python or
   another program, it bounds the engine's memory, not the host's. Out of core, a run
   costs time, never a different result (promise 3, D14). How much time depends on the
   kernel ([ADR 0011](adr/0011-execution-regimes.md)):
   - a compute-bound kernel stays close to its in-RAM cost when the graph is streamed with
     direct reads: PageRank on Friendster under 2 GiB at 1.07–1.11× of in RAM
     (exploratory; one kernel, one graph, this NVMe, Linux; r1 P1–P3). The product's
     stream reads buffered today and measured 1.47× (official,
     `bench/results/semi-external/20261127T002845Z-2510b9c16c0a.jsonl`, Friendster,
     PageRank f32, 16 threads); direct reads in the product are not built yet;
   - a drive-bound kernel reads the data once per run: components on Friendster at 3.40× of
     in RAM with direct reads and 1.44× with the data resident (exploratory, r11 E2). With
     direct reads the engine fills the leftover budget with resident data, unless the
     rates it measures during the run show that residency gains nothing.
3. **See it and trust it.** A zoomable map of the whole graph with exact numbers at every
   level, bit-identical across runs and thread counts, shareable as one static file.

What it is not: a transactional graph database, a distributed system, a GNN framework, a
hosted service, or a figure editor. It imports from and exports to the tools that are.

### Users, in order of priority for v0.1

| User | Wants | Uses |
|---|---|---|
| Data scientist / researcher, graphs of 10^6–10^9 edges | fast analytics inside Python, no cluster | `pip install everygraph` |
| Analyst / investigator | load a file, understand the structure, share it | CLI + map viewer |
| Researcher at 10^9–10^11 edges | scale, reproducibility, rigor | CLI, server-class machine |
| Developer | embed a graph or a map in an app | Rust crate, map file format, viewer component |
| AI agent | question a huge graph | MCP server (after v0.1) |

### Where we must win, and where we do not try

The 2026 bar: Gephi 0.11 claims 10 M elements; DuckDB, LadybugDB and Grafeo own embedded
querying; NetworKit and GVE own in-RAM kernels. Everygraph wins on the combination and on
four things nobody else offers together: graphs above 10^8 edges on a workstation or
laptop, a hierarchical map down to single nodes, a hard memory budget, and reproducible
results. It does not try to beat Gephi at styling 10^4 nodes or Neo4j at Cypher.

Most of the parts are prior art (checked 2026-11-25, `docs/research/README.md` A1):

- a hierarchical map served as data tiles: Uncharted / Aperture Tiles, Langevin et al. 2015;
- a fan-out cap of 64: ASK-GraphView 2006;
- compressed adjacency faster than raw in parallel: Ligra+ 2015;
- recursive sub-clustering of oversized communities: ASK-GraphView, hierarchical Infomap,
  graspologic;
- Elias–Fano offsets: webgraph-rs;
- seeded relabelling of the node order: DSLM 2018;
- planning and refusing before a run: Neo4j GDS memory estimation.

What we can claim, because no work we read does it:

- identical results across threads, platforms, memory budgets and storage tiers, in
  memory and out of core — new for graph engines as far as read. Not new:
  thread- and platform-identical parallel Leiden in RAM (`clust-libreville-rs`, r3 T11);
  decomposition-invariant sums in HPC (Hallberg–Adcroft 2014); data independence of
  floating-point aggregation in databases (Müller et al. 2018;
  `docs/research/sota-numerics.md` § 5, `docs/research/README.md` N7);
- a deterministic, budgeted text → CSR build;
- a map of a 1.8 B-edge graph on one machine, under a budget, byte-identical, with declared
  omissions (the aim; not yet demonstrated end to end, § 5 item 2);
- one seeded permutation for storage, layout and visiting order. The ordering itself is
  not new (Rabbit Order, LLP); reusing the product's own hierarchy for all three is.

Two more claims hold only in part:

- a resident share of the streamed graph chosen from rates measured during the run, in an
  exact ledger, with results that do not depend on it (designed, not built). Research
  systems size a resident set from the budget (GraphMP, NXgraph, G-Store, ChunkGraph,
  TurboGraph++); none chooses it from measured costs, and none is a product (r1, r6 T5,
  corrected by the second reading);
- a planned, typed refusal before work starts. Neo4j GDS also refuses before a run;
  DuckDB and Velox fail mid-run.

The map's super-level rule is our heuristic; no prior art was found for it.

## 3. Architecture

```
            CLI        Python        Rust API        (later: WASM, MCP, GQL bridge)
             └─────────────┬─────────────┘
                 derived from the OPERATION REGISTRY (one entry per operation:
                 params, result schema, capability sheet, counted work, run)
                           │
   request + budget ──► PLANNER ◄── GRAPH STATISTICS (written in the .eg at build)
   (default budget:      1. feasibility: declared bytes per holder
    min(share of the        per stage: {least, most, elastic}
    process limit,       2. in memory if it fits (mapped data the
    available now −         page cache can keep counts); else
    reserve))               streamed: read mode from what the OS
                            states; frontiers read active lists
                         3. later passes: resident share from
                            rates MEASURED in the first pass
                           │  plan (printable; explain)
                           ▼
                        EXECUTOR ── reserves in ──► MEMORY LEDGER (one per process;
                        runs passes; measures            per holder; reclaimable kind)
                        rates; guarded adaptation
                        at pass boundaries ──► provenance, measured rates
                           │
              PRIMITIVES: per-node array · frontier · bucketing · edge-balanced
                          splits · deterministic group-by · intersection
                           │
              SEALED SOURCE: compressed (mapped | streamed buffered | direct)
                             · resident share · raw tier · flat index · view
                           │
              FORMATS: .eg (identity chain, sections, stats, results with lineage)
                       .egmap (one file: tiles and arrays)
```

**The rule that holds it together:** every physical choice changes time and bytes, never
bits (D14). It holds because reduction blocks are cut by the graph's offsets alone (node
count and entries), lists are whole, and every source hands out the same lists.

- **The operation registry** (D28, [ADR 0032](adr/0032-operation-registry.md)): one entry
  per operation, beside its kernel, collected by the `everygraph-engine` crate above
  kernels and community. Every interface and the planner read it.
- **The planner** (D27, [ADR 0031](adr/0031-planner-v2.md)): declared memory per stage,
  admission in three bands with a checkpoint, the obvious choice, adaptation from rates
  measured during the run. The ledger enforces the budget at allocation. No probe, no machine constants,
  no predicted seconds.
- **The executor and the ledger** (D11): one ledger per process counts every holder of
  every graph and call, exactly or by a declared upper bound; mapped file pages are not
  holders. At a pass boundary the executor releases reclaimable holders (a resident
  share, a raw copy) before it reserves the next pass; data the running phase reads
  again is never released.
- **Graph statistics** in the file: degree histograms, list counts above each power of
  two, multiplicity, bytes per section and block, id locality. Counts only, written at
  build; the planner reads them.
- **Primitives** (D12, [ADR 0034](adr/0034-per-node-array.md)): one per-node array type,
  a frontier layer with active-list reads, bucketing, edge-balanced hub splits, a
  deterministic group-by, sorted-list intersection; each added with its second user.
- **The sealed source** (D12, D11, D4): the compressed source with a read mode and a
  resident share; views. Derived representations (in-lists, the undirected projection,
  oriented lists, the raw tier, the flat index) are built by registry entries of their
  own, with counted work, under the budget.
- **Results** (D29, [ADR 0033](adr/0033-result-model.md)): typed columns over a declared
  domain, with the run's facts, a per-operation version, and the results they derive from.

Crates: `everygraph-core` (types, memory ledger, parallel facade, ByteSource — no file
system, no mmap, no OS threads assumed), `-io`, `-format`, `-ingest`, `-kernels`,
`-community`, `-engine` (the registry, dispatch and the planner), `-map`, `-query`, `-py`, `-cli`,
`-wasm`, `-bench`, and `-oracle` (the independent correctness oracle, a test tool, not
product code); the viewer is a separate TypeScript package.

## 4. Decisions

| # | Decision | Evidence | Status |
|---|---|---|---|
| [D1](adr/0001-rust-core.md) | **Rust core, no C/C++ dependencies in the core.** | Lab kernels are 4.4–19× faster than NetworKit on orkut (idle machine; lab at 8–16 threads, NetworKit at its faster 32; uncompressed arrays); the same code runs in the browser. | accepted |
| [D2](adr/0002-portable-core.md) | **Core is portable by construction:** I/O behind a chunked, positional, re-readable `ByteSource`; builders are two-pass; allocations are fallible and pre-estimated; parallelism behind a facade. **Segment rule:** one segment as large as needed on 64-bit native targets, segments of at most 1 GiB on wasm32 only, applied by one per-node array type with placement and a u64-capable index ([ADR 0034](adr/0034-per-node-array.md)). | wasm32 has a 4 GiB memory and a 2 GiB single-allocation limit; two-pass build halves peak memory (lj in Chromium: 850 MB → 438–505 MB). 1 GiB segments cost 1.00× for the PageRank pull and 1.47–1.56× for union–find at 2^29 nodes; one large segment runs WCC and PageRank at 2^29 nodes in the product, peaks within 0.3% of the plan for PageRank, and removes audit defect D-01 (r8 E1, exploratory, two synthetic graphs). | accepted (the array type: [ADR 0034](adr/0034-per-node-array.md), accepted, partly validated) |
| [D3](adr/0003-dense-u32-ids.md) | **Dense u32 node ids inside, u64-capable outside:** kernels, per-node state and the stored adjacency use u32; public ids and result columns are u64-capable; u64 offsets on disk; a u64-id build for n ≥ 2^32 later. **Ids are never reused.** | u64 targets cost +71% (f64) to +87% (f32) on PageRank (orkut, 32 threads, idle). Every stored result and map is indexed by node id, so a reused id would change what it describes (r9 R4). | accepted |
| [D4](adr/0004-compressed-adjacency-default.md) | **Compressed adjacency is the default storage:** per-node delta + Stream VByte records in node-aligned ~64K-edge blocks, 4 KiB-aligned sections; own codec (~400 lines). Conditions (amended 2026-11-25 by #118): per-node Elias–Fano byte offsets (not block offsets only); an Elias–Fano index of entry offsets in the format; sequential access decodes batches of lists in the edge-map framework; budgeted queries decode list prefixes; raw CSR is an in-RAM decode cache that the planner builds only for sessions of repeated traversals or point lookups that fit the budget and repay the decode; a flat index (16 B per node) is a budgeted tier for point queries when the Elias–Fano index leaves the last-level cache (amended by the review of 2026-12). **Amended by [ADR 0042](adr/0042-lines.md) (2026-12-27; built by #1049):** the index becomes lines of 64 bytes for 48 nodes, which give the degree and the place of a list; a list of up to 15 entries is stored as differences from its node, a longer one as the same record; no blocks. | End to end on an idle machine (#118; lj, orkut, twitter-sym, Friendster; same binary, raw vs compressed, graphs in RAM): 16.1–18.1 bits/edge, Friendster 23.2 (raw 32.8–35.7); compressed ÷ raw time at 16 threads PageRank 0.73–0.97, Leiden (one iteration, async and deterministic) 0.99–1.04, WCC 0.88–1.43, BFS 1.20–1.52 (1 thread: BFS 1.78–2.04, PageRank on lj 1.24–1.40); neighbour lookup +0.02–0.11 µs, 1 thread; under a cap the raw arrays exceed, PageRank 1.2–1.9× and Friendster WCC/BFS 5.4–8.8× faster compressed. The first lab's "raw PageRank 2× faster on orkut" (shared machine) is not reproduced. Point queries at the query level, 16 threads (r5 E1, exploratory): Elias–Fano index 1.06–1.28× of raw in throughput, neighbour p50 1.18× (orkut) and 1.83× (twitter-sym), 1.26× with the flat index; a single list at the source level stays 1.66–2.18× of raw with the flat index — the rest is decode. Not validated: web graphs, weighted or directed kernels, the speed of ingest writing the format, direct reads on it. Lines against the best reader of the first index, in one program, 16 threads, eight graphs of six families (#1049, exploratory): −9 to −19% on the kernels, −46% on a random read, +4% in the worst case (PageRank on orkut); index and data of one adjacency −12.6 to +14.3% on graphs above 3 MB, more on small ones; the index in memory, on the same graphs, 10.7 to 126.5 bits a node (8.5 to 27.7 before). | accepted, partly validated (#834, #840, #438, #525) |
| [D5](adr/0005-webgraph-optional.md) | **webgraph-rs is an optional feature** (BV import/export, LLP ordering, archival tier for web graphs), not the core codec. | BV: 2.1 bits/edge on web graphs but 5.0–21.9× slower sequential decode (9.1–21.9× on social graphs; 1 and 32 threads, shared machine); native deps make WASM unlikely (judged, not tried); 4 breaking releases in a year. | accepted |
| [D6](adr/0006-in-adjacency.md) | **Directed graphs store out- and in-adjacency**; the in-adjacency is a derived artifact. | CSC built in 12.3 s for 1.47 B arcs (twitter-2010, 32 threads, shared machine); needed for in-neighbors and directed bidirectional BFS. | accepted |
| [D7](adr/0007-eg-container.md) | **One `.eg` file per graph, in every state** (builds in progress write `NAME.eg.partial` and keep intermediates in the job's scratch; [ADR 0027](adr/0027-single-file-builds.md)): a table of contents behind two alternating header blocks, BLAKE3-hashed sections, derived artifacts appended and committed by a crash-safe protocol, `compact` to reclaim space (`docs/spec/eg-container.md`). Maps are exported as a separate standard PMTiles v3 file. | PMTiles v3 with custom payload works and is readable by the official reader. Container (#28, tests, no timing): opening costs two reads on a synthetic 15 GB file; a crash at every write step, under every image the sync model allows (argued, not measured on hardware), leaves the previous or the new commit with every section the file held unchanged, and so does a real `kill -9` (process death only); an independent Python reader lists and verifies a file written by Rust. Results kept in the file and found by the graph's identity (its pairs with their multiplicities, ADR 0028 S9) and a cache key (#39), maps by range (#204) and one writer at a time across processes (#205): tests, no timing. | accepted |
| [D8](adr/0008-id-dictionary.md) | **ID dictionary: typed keys + minimal perfect hash.** Dense integers in sorted order (all in `0..2^32`, largest + 1 ≤ 64 × count) → rank bitmap; hex, UUID, base58 and fixed-size binary keys → fixed-width bytes; other keys → MPHF (the `PtrHash` construction, implemented in the workspace: the `ptr_hash` crate's output differs from run to run and it fails `cargo deny`; amended 2026-11-25 by #34) + id-ordered key store; optional front-coded index for prefix search. No FST by default. | With the replaced `ptr_hash` crate (lab, shared machine): MPHF over 500 M keys built in 10.8 s at 32 threads (whole dictionary with key store 19.4 s), 2.6 bits/key, 0.56 µs lookup; batch mapping 132 M/s in one unverified run — these belong to the crate. The implementation that replaced it, official run (16 threads, idle; `bench/results/id-dictionary/20261125T220117Z-c855fdd77cf9.jsonl`): 65 M hex keys built in 9.3–10.0 s at 2.61 bits/key, 3.6 B mappings in 34–38 s; 500 M 20-byte keys built under a 4 GiB budget and `MemoryMax` 5 GiB in 76.4 s, 24.3 bytes/key, anonymous peak 3.5 GiB, no OOM event (`bench/results/id-dictionary/20261126T042659Z-c0d7f248bb47.jsonl`). FST 1.9× raw size on random binary keys (0.28× on URL-like keys), single-threaded build. Compared with a mapping by sorting (#412; exploratory, interleaved, Friendster-shaped, 500 M and 3.6 B endpoints, 4 and 16 GiB): the dictionary wrote 22–58 bytes of scratch per edge (21–28 run records per distinct key) against 82–111, and was faster in all 16 interleaved pairs (pair ratios 0.36–0.84; its time includes building the stored dictionary, and the sorting arm was untuned); with keys routed to the workers by hash, its scratch is about 4–6 bytes per edge (estimate). Kept (ADR 0008, amendment 2026-12-05). | accepted, partly validated (#33) |
| [D9](adr/0009-property-columns.md) | **Properties are Arrow-compatible columns.** The adjacency stores pairs; a pair's events are found through the adjacency's `.events` offsets ([ADR 0028](adr/0028-pairs-and-events.md), amended 2026-11-25). Small hot columns aligned with each adjacency (duplicated across its ends): per event (timestamp, each row's weight) by event offset, per pair (the pair aggregates kernels read) by entry offset; wide/cold columns once per edge behind an edge id (itself a per-event column; u64 from 2^32 events). | Edge-id indirection makes weighted PageRank 1.7× (4 threads) to 2.1× (32 threads) slower — one kernel, orkut, shared machine. Column sections (#37, `docs/spec/eg-columns.md`): pyarrow and Polars read them without Everygraph, every buffer in place at a multiple of 4096 (`tools/check_columns_python.py`, in CI); tests, no timing. The build carries the columns (tests). Not yet: weighted PageRank on a per-pair column against the unweighted kernel, measured on the weighted graphs of the matrix (#834). | accepted, partly validated (#834) |
| [D10](adr/0010-views-mask-or-materialize.md) | **Views: mask or materialize, chosen by the planner.** A bitset mask or a materialized filtered CSR (`edge_map::View`); the planner's rule comes from a measured crossover (#834). The rule in use is provisional: it materializes for work of two passes or more that fits (`planner::view_form`). | orkut, shared machine: a bitset mask never clearly beats the unfiltered scan (0.91–2.09× per PageRank iteration); a materialized view runs PageRank at 0.09× (1%) and 0.09–0.17× (10%; 4 / 32 threads) and costs about 1–2.5 unfiltered iterations to build. It was faster per iteration than the mask at every selectivity measured (1–90%); the mask saves build time and memory. | open — needs experiment (#834) |
| [D11](adr/0011-execution-regimes.md) | **Execution regimes, read modes and the resident share.** In memory when the declared bytes of every holder fit the budget; mapped data counts as in memory when the page cache can keep it (the memory the operating system could give it beside the run, what it holds of the data counted once, is at least the data bytes). Otherwise streamed, with a read mode chosen per run: direct only when the page cache can neither keep nor already holds the data part; buffered otherwise, and on macOS and Windows. With direct reads a resident share fills the leftover budget unless the rates of the first streamed pass show with margin that it gains nothing (`f* = max(0, 1 − C·B/S)` = 0). Frontier kernels read active lists, sparse or dense per level by bytes. Random access under a budget smaller than its working set uses per-phase `MADV_RANDOM` on local files, never plain mmap ([ADR 0029](adr/0029-random-access-under-a-budget.md)). One memory ledger per process backs the no-OOM guarantee; mapped file pages are not holders. | mmap-warm = heap. Friendster PageRank f32 under 2 GiB: lab raw stream 1.08×; product buffered stream 1.47× (official, `bench/results/semi-external/20261127T002845Z-2510b9c16c0a.jsonl`), above #46's 1.35× — the trigger fired; buffered 1.40×, direct 1.08×, direct user time equal to in RAM (r1 P1–P3, exploratory). Residency (r11 E2, exploratory, Friendster, direct reads): PageRank f* = 0 (3.5% from none to all resident); components 3.40× → 1.44× from none to all resident, a smooth knee. On a web and a road graph at five machine shapes (r11 G1, exploratory): f* holds and changes with graph, drive and cores; direct wins only with a tight page cache and a fast drive (1.34–1.47×), buffered wins when the page cache holds a data part read more than once (0.34–0.70×; a repeated one-pass run 0.009–0.34×), and cold one-pass direct gains 1.05–1.08× at most on this NVMe; full-scan BFS reads the data once per level, 3 to more than 708 times. Leiden's memory is set by its quotient graph, not the O(n) state; with it spilled, one Leiden iteration on Friendster runs under 16 GiB at 1.17× and under 8 GiB at 2.34× in the lab (#16, idle, 16 threads). Random access under a budget (#172, Friendster, shared machine, bytes load-independent): plain mmap read 37–90× the data; per-phase `MADV_RANDOM` cut the bytes to 0.07–0.16×; the block cache read more bytes than the advice at equal memory (305–331 against 263 GB). | accepted, partly validated (#60, #1028, #525) |
| [D12](adr/0012-edge-map-framework.md) | **One edge-map framework** so each kernel is written once for all regimes and for WASM (many short calls). The `Source` trait is sealed, with three sources (compressed with read modes and a resident share; raw; view), and kernels are written on shared primitives. | In production (#44, PR #202) one kernel body runs over raw, compressed, mapped and streamed sources (tests); on orkut, raw source, 16 threads, PageRank takes 1.09–1.10× the lab's time, WCC 1.05×, BFS 0.93× (official, `bench/results/edge-map/20261127T062155Z-3b3befb5cf63.jsonl`). V8 keeps a one-shot kernel in the baseline tier (4.6× slower: lj, 1 thread, Chromium, shared machine). The trait is sealed with three implementations (raw, compressed, view); a `compile_fail` doc test shows that no other crate can implement it (#421). Four copies of the frontier loop existed at the review (r11 § 3.1, code read). | accepted |
| [D13](adr/0013-threads-per-kernel.md) | **Thread count: the physical cores the process may use** (affinity mask and cgroup quota), for every kernel, in every interface. A registry entry uses SMT siblings only with evidence from more than one machine shape of the matrix. | From 16 to 32 threads (idle, orkut): no gain for PageRank, components, BFS, k-core; triangles 2.51 → 1.46 s; async Louvain 0.88 → 0.65 s; every deterministic community run is slower at 32 (lj and orkut). One CPU, two graphs (coherence G6). | accepted, partly validated (#22, #259) |
| [D14](adr/0014-deterministic-by-default.md) | **Deterministic by default.** Same input + seed → same output for any thread count, any platform, any memory budget and whichever way the planner executes it (in memory or out of core; a view as a mask or materialized). The planner never substitutes a lower-precision variant by itself. "Same input" is the same stored graph, its order included: not a graph whose ids `compact --order` renumbered. Nodes without edges change no community. A map built again over an earlier map depends on it (the super level of ADR 0016 keeps the earlier choice inside its band). Not covered: results cut short by `timeout`, and the opt-in `fast` mode for community detection. The price in quality: none measured against `fast` mode on lj and orkut (mean modularity over five seeds within 0.003 either way, below the spread from seed to seed; exploratory, ADR 0014), and on twelve graphs of six families 7 seeds tell the two apart on two only: `fast` is 0.0002 above on roadnet-ca and 0.018 below on a synthetic bipartite graph. The largest difference the other way is 0.005, on w-karate (34 nodes; p 0.07). On two nested planted graphs `fast` is 0.028 and 0.085 above, by a defect that ends an iteration too early and stops the default on more seeds (#455; FINDINGS, "Quality of the communities"; exploratory). The table of what is guaranteed, shown in the lab or not promised is in ADR 0014, "Reproducibility". Widened on 2026-11-25 (`design/DECISIONS.md`, "What 'repeatable' promises"); narrowed only by ADR, and for Leiden by the ladder ADR 0014 fixes in advance (identity across budgets and storage tiers yields first; across threads and platforms it stays). The supported platforms are x86-64 (any `target-cpu`), aarch64, i686 with SSE2 and wasm32 without `relaxed-simd`; i586/x87 and 32-bit ARM NEON floating point are not among them (Rust RFC 3514; `docs/research/README.md` N6). | Leiden/Louvain hashes identical at 1–32 threads (lj, orkut); layout and tiles byte-identical; PageRank and components agree across native and wasm; the pinned math, the exact accumulator and the counter-based RNG give the bits of their golden files (#187, #188; `crates/everygraph-core/tests/all/numerics_golden.rs`, wasm32 in CI); every kernel and Leiden on a view as a mask and materialized give the same bits (`crates/everygraph-determinism/tests/all/views.rs`); Leiden with nodes without edges added gives the same bits, and `compact` keeps it (`crates/everygraph-determinism/tests/all/leiden_views.rs`); every kernel gives the same bits over the sources of the edge-map framework, the streams in every read mode included (`crates/everygraph-determinism/tests/all/suite.rs`), and a stream gives the hashes of Linux x86-64 on macOS, Windows and Linux aarch64 (`tests/read_modes.rs`, `ci.yml`'s platforms job); identity in every forced regime and under two budgets not yet tested for kernels (#54; the case that could narrow it: out-of-core Leiden, #60); PageRank and WCC give one hash on five machines (x86-64 Linux, arm64 Linux, macOS arm64, Windows, this host) in every regime (runner probe, exploratory). Three kernel classes (unique answer, choice-bearing, order-sensitive); only synchronous rounds of order-sensitive kernels cost real time: deterministic Leiden 2.4–3.0× of async at 16 threads and 0.95–1.24× at 1 (lab, lj and orkut), so the price is in the parallel execution; deterministic clustering elsewhere costs 1.16–1.24× like for like (r3 T14). | accepted, partly validated (#54, #60) |
| [D15](adr/0015-leiden-visiting-order.md) | **Leiden with block-permuted visiting order and an explicit connectivity guarantee**; 1 iteration = fast, 3 = quality. The deterministic mode draws local moving's sub-rounds per block of entries (at most 2^14, fewer on small levels) with swap prevention (amended 2026-12-01 from r3 E1, #454); refinement draws per block of the same schedule, block-sequential with a per-block overlay (option B; second amendment, #532; implemented by #60). A worker sums a row in a small table, and every thread builds the wide rows together, so the memory of a run does not grow with its threads (third amendment, #316). | Order matters more than Louvain vs Leiden: id order costs 2.0–2.1 modularity points at one iteration (idle, 16 threads; 2.6–4.2 in earlier shared runs), the two algorithms differ by ≤ 0.4; block order takes 1.38–1.63× the time; 3 iterations land within 0.74% of the best reference (lj, orkut). The deterministic schedule: Q in or above the seed spread of the previous rule on web-google, roadNet-CA, lj, orkut, twitter-sym and europe-osm at one iteration, about 1% below on graph500-22 and, at three iterations, 0.3% lower on average on orkut; one hash at 1, 4 and 16 threads; Friendster level 0 at 8 GiB reads 288 GB against 330.7 GB (FINDINGS § F3-02, exploratory). Refinement per block (lab arm): 1.01–1.22 stores per refinement pass against 21–60 per node, Friendster level 0 83.7 GB against 296 GB, Q in or above the per-node rule's seed spread on web-google, roadNet-CA, lj and orkut at one and three iterations, and on twitter-sym at one iteration (7 seeds); one hash at 1, 4 and 16 threads (FINDINGS § F3-05, exploratory). | accepted, partly validated: 2 social graphs (#455, #259) |
| [D16](adr/0016-two-community-outputs.md) | **Two community outputs, one artifact:** the partition T (best modularity) and a map tree built from it by recursive sub-clustering (local modularity per region, or CPM at the region's density as an option (PR 687); a super level above T by a 90%-cover rule; one "+N smaller communities" aggregate per parent). T is a flagged antichain of the tree, never a depth. | Natural hierarchies have parents with up to 102,821 (lj) and 338,769 (orkut) children. Recursive sub-clustering: fan-out at most 64, 99.7% of parents in 4–64 on Friendster and 90.7–99.9% on four smaller graphs; T kept exactly (the cap baseline loses 1.6–4.3 modularity points); both bounds hold on graphs with hubs of 10^5 and 10^6 neighbours, and `verify --deep` checks them; Friendster shaping under `MemoryMax=16G` in 499–506 s, anonymous peak 10.0 GiB (official, `bench/results/hierarchy-shaping/`; FINDINGS § M1-05). Weak and forced splits are kept and labelled, not removed (r3 T8). | accepted, amended 2026-11-26 (FINDINGS § M1-05) and by the review of 2026-12; levels below T less stable than T (#61) |
| [D17](adr/0017-layout-disc-packing.md) | **Layout = hierarchy-constrained disc packing**, deterministic, stored as a result of the graph file: a disc for every region and node in the frame of its parent. Siblings are placed by stress on the links between them, then drawn together a little. It shows local and community structure; distance between large regions carries little meaning, and the map's text and legend do not suggest otherwise. | On the product's map tree (lj, orkut, roadNet-CA, web-google; deterministic metrics, exploratory times): NP₁ 0.13 to 0.76, against 0.002 to 0.17 for DRGraph; ground-truth 10-NN agreement 0.80 vs 0.55 lj, 0.59 vs 0.04 orkut; behind on global structure (Spearman layout vs hop distance −0.04 vs 0.31 lj, 0.34 vs 0.55 orkut; edges between top regions longer on every graph). The nodes' discs cover 1.7 to 6.2% of the map. orkut in 2.3 s on 16 threads; its plan on 8 threads is 67 to 89 MiB. The same bytes at any thread count and budget, and on wasm32. | accepted, partly validated (#1034) |
| [D18](adr/0018-data-tiles.md) | **Data tiles, not pixels,** in PMTiles v3; dependency-free WebGL2 viewer; static mode and live mode. The tiles hold no edge: the file holds them all, in map order, in arrays beside the tiles (D35), and a list larger than the memory gets there through scratch. A tile that shows nothing new is not in the file, and the nearest one above it is drawn. What the file says of its data: D32. | lj, sizes: first view 152 KB / 18 requests; tiles median 4–6 KB; search in 2 requests. Not measured: live mode, integrated GPUs, Firefox, Safari. Above 117 M edges, only the Friendster tracer (#15, idle, RTX 4090): first view 163,184 B / 18 requests, 6.84 GB file, median tile 6.8 KB. | accepted, partly validated (#77, #1034) |
| [D19](adr/0019-python-pyo3-arrow.md) | **Python via PyO3 abi3 + Arrow PyCapsule, bulk columnar API;** two stable-ABI wheels per platform (`cp310-abi3`, `cp315-abi3.abi3t`); methods derived from the registry. | Zero-copy verified; one abi3 wheel for CPython 3.10–3.14 (size 525 KB: estimate, not in a result file); per-call cost 28–40 ns (lj, shared machine). The first slice of the product package (PR #229, part of #81): an abi3-py310 wheel built by maturin; numeric result columns lent to Arrow without a copy; the GIL released around the build and every kernel (tests, no timing). | accepted |
| [D20](adr/0020-networkx-backend.md) | **NetworkX backend is an adoption channel, not the product**, built after v0.1 (#86; `design/preview/choices.md` D5), as a lazy `nx.Graph` subclass that converts only when a call needs it. | lj, 3 threads, shared machine: 0.92–2.0× on an existing `nx.Graph` including conversion (conversion dominates); with native loading, kernel time only, PageRank 15.6–70× and components 24–53×. | accepted; #86 tests whether NetworkX's dispatched readers remove the conversion, which would re-decide the timing by ADR |
| [D21](adr/0021-queries-traversal-api.md) | **Queries v0.1: traversal API with budgets; no query language.** GQL/Cypher subset later, by bridging to one embedded engine (LadybugDB or Grafeo), not by building our own (ADR 0021, amended 2026-11-26); a bridge's u64 copy of the structure is counted in the budget. | Bidirectional BFS 0.3 ms on lj in-process, on raw arrays, single thread, shared machine (idle, #118: 0.13 ms raw, 0.16 ms on the compressed default, p50), vs 6.4 ms (Neo4j) and 0.3–4.8 s (embedded engines) through their query interfaces, 3 threads, shared machine — different measurement levels. | accepted, partly validated (#91) |
| [D22](adr/0022-browser-tier.md) | **Browser tier after v0.1:** wasm32 threaded build with a single-thread fallback; its memory limits measured before they are fixed. | lj end to end in ~3 s in Chromium (threaded build, shared machine); ceiling at 265 M edges; Chromium and Node only. | accepted, partly validated (#108) |
| [D23](adr/0023-licence-and-open-specs.md) | **Licence Apache-2.0 OR MIT; published format specs.** | Kùzu, Memgraph MAGE, CozoDB lessons. | accepted |
| [D24](adr/0024-visual-system.md) | **One visual system ("Vernier") for viewer, docs, notebook, terminal and figures**: warm paper and soft black, one ink-blue accent, every number in monospace, the two-ring mark; values in `design/system/tokens.css`, rules in `design/preview/style/SPEC.md`. | Three rounds of previews; data palette and text contrast measured (worst categorical pair ΔE 15 normal vision, ~7.3 colour-blind; all text tokens ≥ 4.5:1). | accepted (approved by the owner, 2026-11-25) |
| [D25](adr/0025-user-facing-choices.md) | **User-facing choices are fixed in `design/DECISIONS.md`**: API shape and names, CLI messages, graph-semantics defaults, map style (bubbles, dark canvas, links at every zoom (D35), a hue family per top-level region, artefact regions drawn as such). | Owner approved the previews in `design/preview/` as a whole. | accepted; each can be reopened when built |
| [D26](adr/0030-validation-matrix.md) | **Every graph, every machine: the validation matrix.** A default, a constant or a planner rule enters the product only after the matrix: graph families × sizes × budgets × machine shapes. Every cell checks the guarantees (no OOM; a refusal names a smallest budget that then runs; the same bits; estimates monotone in the budget) and records comparisons (regret against the best measured plan, steps across budgets, the gap to the best known implementation like for like). No numeric targets. A cell is within its budget by the part of its peak the budget covers: the cgroup's anonymous peak on Linux, the peak footprint (`phys_footprint`) on macOS, the peak commit charge on Windows; clean pages of a mapped graph are the file's (ADR 0030; #573). | The time model fitted on orkut was 0.36–7.8× off out of sample (r11 E3); on five machines bits and memory peaks held and every time estimate failed (runner probe); fixed targets were missed without a record (audit D-08). | accepted; its guarantees validated at the F1 close (`docs/reports/F1.md`), its timing subset open (#451) |
| [D27](adr/0031-planner-v2.md) | **The planner: declared memory, the obvious choice, adaptation from measured rates.** Feasibility from declared holders: each belongs to a stage and declares `{least, most or null, elastic}`, and the peak is the largest sum over stages. Admission in three bands: `high` within the budget runs; what the run holds until its first checkpoint above the budget is refused before any work (its whole peak, for an operation whose kernel has no checkpoint); in between, the run goes to its checkpoint (the end of a counting pass with exact holders) and continues or is refused there with the exact smallest budget, the graph file unchanged. Enforcement at allocation by the ledger is the guarantee against OOM; the plan is admission. A call takes all its plan counts from the process's ledger in one reservation (its whole budget when it is decided at its checkpoint, lowered there to the plan of what it counted), and plans again in what is left when another call took it; no memory arbiter between calls. In memory if it fits, else streamed with the read mode the operating system's figures give (M = min(machine available, limit available) − the ledger's use − the plan's peak, each figure counting the reclaimable page cache once); the resident share for later passes from rates measured in the first pass, switched only at pass boundaries. Default budget: min(four fifths of the memory the process may use, the memory available at run start minus a reserve), on Windows at most the commit charge available, and where the system reports no memory figure the smallest budget that fits; one ledger per process; one allocator in the command line and the Python module, which maps large blocks and counts the bytes held beyond the ledger, a run fact checked against the reserve; bytes written to files and not yet on the drive counted with the ledger's kept blocks, and written back before they pass the room the limit leaves beside the ledger (#631). No probe, no stored profile, no machine constants, no predicted seconds; `explain` shows bytes, passes and measured rates. | DuckDB's default memory limit, Spark's adaptive execution, Neo4j GDS's memory estimate (a range; it blocks only runs certain not to fit); DuckDB, Velox, ClickHouse and Spark enforce at allocation; PostgreSQL's cost constants as the anti-example. Ours: r11 E3, E4b (a 1.20× step hidden by a smooth estimate), the runner probe (a guessed storage kind moved one estimate 23×), r7 E4a (estimates monotone over 48,384 budget steps), G1 (read mode and residency), r8 E1 (an estimate that is an upper bound: WCC 12.54 GiB against 8.53 used); the review of PR #578 (named budgets 1.9–2.3× the peak for BFS, up to 3.95× for communities) and the planner's design review (`docs/research/planner-review-2026-12/review.md` § 1). | accepted, partly validated (#53, #1028, #447, #448) |
| [D28](adr/0032-operation-registry.md) | **One operation registry in an `everygraph-engine` crate** above kernels and community: one entry per algorithm (typed parameters with ranges checked before planning, result schema, capability sheet, the representations it reads, counted work per node, entry and worker and per pass, with each holder's least and most bytes and whether it is elastic, a holder without a most refused in a stable entry, run), and one per derived representation (in-lists, undirected projection, oriented lists, raw tier, flat index), from which the CLI, Python, help, completions, JSON usage and the planner's inputs are derived. Operations land `experimental` and become `stable` by the quality gates. | 11 algorithms exist, 5 reach the CLI and Python; one operation spans 8 files; Leiden cannot be dispatched (r11 § 3.1, code read). DataFusion, DuckDB and GDAL wire an operation in 1–19 lines (r11 T6, r12 T9). | accepted, partly validated (#54, #641) |
| [D29](adr/0033-result-model.md) | **The result model:** typed columns over a declared domain (nodes, pairs, levels, node-keyed rows and groups, one row), declared before the run; the run's facts attached; a version per operation; graph or external ids only, u64-capable in public; a derived result names its inputs, the columns it read by their digests. Stored as Arrow columns with a descriptor and a null rule, keyed by a logical graph identity computed at build (`eg-container.md` § 6). | Today one per-node column type and one version for every operation (r11 § 3.1, fact 9, code read). A schema; nothing measured. Stored form: reading a result as Arrow columns costs no more than EGRES (exploratory A/B, ADR 0033). | accepted, partly validated (#273) |
| [D30](adr/0035-what-the-budget-covers.md) | **What the budget covers: exact inside, bounded outside, watched, verified on named systems.** The engine's own memory is exact on every platform: a holder is reserved when it grows with the nodes, the entries, the threads or the read window; a fixed holder below 1 MiB lives in the process's part of the reserve. A kind of the system's memory for the process enters the reserve as a formula only when it grows with the data and has killed a run under a hard limit equal to its budget or under its tight limit: the page tables of what the plan maps and the page cache's index of what the plan reads through the cache; the same constants on every platform, each a bound; a build uses the same function for what it maps and counts no index of its files. A new charge is first removed by the way the engine reads or writes, and counted only when it cannot be. The fixed part (16 MiB and 2 MiB a thread) is a margin for everything else, checked in two parts: the process's own anonymous memory beyond the ledger by the no-OOM suite's count of that heap and by the anonymous peak against the budget in every cell of the validation matrix; the kernel's memory and the file pages it cannot drop by a second run of each cold cell of the planner's choice, on Linux, under a hard limit of its peak plus its plan's reserve (the tight limit), where they have no room beyond the reserve. The process's ledger holds a call's whole reserve from its admission, so the blocks that the engine keeps for reuse, each counted with its page tables, never take its room. A run records the peaks of the kernel's memory as facts, which no check compares with a term, and under a hard limit the monitor stops a run that holds more than its reserve outside the ledger, with a refusal that names a budget. No calibration per system and no reset of the ledger to the system's figure. A run that reads its file again says so before it starts and while it runs; it is never refused for it, and does not switch to another regime. The systems on which the process stays within the budget are a table of `docs/ux-contract.md` P-21 (enforced, measured, watched, the engine only); a system enters it by a green run of the validation matrix. | PR 846: a kill at the smallest budget from 24.0 MB of uncounted index, found only on a cold file of 10.7 GB; one term cost 342 changed lines in 14 files and 14,744 baseline lines for 1.07 % of that budget. The two terms that grow with the data are 0.43 % of the mapped bytes, 2.0 % of com-friendster's smallest budget, so a flat share as Spark's cannot replace them; the reserve there is 69.0 MB (3.0 %) (arithmetic). A file of 1 TB is charged 4.26 GB also when the plan maps none of it (arithmetic). A check of each term against the kernel's figures was red on memory that killed no run: 146 times on the 90 build cells of the validation subset, and in 15 runs of the no-OOM suite for page tables 41 to 410 kB above their term, where the kernel held 0.8 to 12.4 MB in all inside a reserve of 25 MB or more (the long-run queue, 2026-12-09 and 2026-12-10). Runner subset of the matrix: no kill and no anonymous peak above the budget on Linux 6.12 and 7.0, no commit peak above it on Windows, no footprint peak above it on macOS (exploratory, small graphs). Not measured: other file systems, pages above 4 KiB on Linux, the stop rule. | accepted, partly validated (#298, #525, #1028) PR 895: a stream counts the page tables of what it maps, not of its data part: com-friendster PageRank's smallest budget is 2,313,211,225 B streamed, cold, one byte below refused (was 2,333,330,682 mapped). |
| [D31](adr/0036-repositories.md) | **The organisation's repositories: the product here, the rest beside it.** `everygraph` holds the product, its tests, the checks that decide a merge, the decisions and the plan; `everygraph-bench` the comparisons with other systems, timing grids and official runs; `everygraph-site` the site; `everygraph-research` (private) the research material no decision cites. The moves happen at the close of Speed (#451), by an audit of who cites what. | The owner's decision of 2026-12-08 (ADR 0030: timing grids leave); 98,000 lines of `docs/research` and 35,000 of `bench/` against 137,000 of product code. |
| [D32](adr/0037-what-a-map-says-of-its-data.md) | **A map says what its data are,** so that one format fits any graph: it names its measures (pairs, events, the sum of a column; inside, out and in; integers, decimals, or a binary64 sum shown as rounded), the grouping its regions come from (communities, a column, one computed elsewhere), the kind of its layout, the view it shows (`null` for the whole graph, never left out) and the origin of each layer, data from outside named by a digest. A reader opens a map with names that it does not know, and says so. | Arithmetic from the counts, before gzip: 0.1 writes on LiveJournal and Friendster one measure, 6.6 MB and 112 MB (the pairs of siblings extrapolated from one tree), as many bytes as the one weight that it replaces, and under 1 KB of metadata for the rest. Precedents: logical types beside physical ones (Parquet), `vector_layers` (TileJSON), `edges` and `crs` (GeoParquet), axis types (OME-Zarr). | accepted, partly validated (#1031) |
| [D33](adr/0038-one-graph-model.md) | **One graph model, and what stays outside it:** nodes, pairs all directed or all undirected (in a mixed graph an undirected edge is two opposite arcs that a column marks), the events of each pair, and columns over them. Types, layers, signs and probabilities are columns; types of nodes that number themselves apart are named at the ingest, and the type is part of the name (`film:1`); a relation of three or more nodes is a node of an incidence graph; growth is a new state per batch. A graph is derived by a view, inside the engine, or by an operation that writes a new graph naming its parent. A layout is a result; a map is a plane. Extension is by Arrow and the Rust interface, not plugins. A name is reserved before a freeze when a later change would cost a major version; the general form is built at its second concrete use. | A decision on scope, nothing measured: 18 proposals judged with the practice of nine products (`docs/research/handoff-2026-12/register.md`). A table of two types of node that both count from 1 is read as one set of nodes: a wrong graph (observed). | accepted |
| [D34](adr/0039-how-a-default-is-chosen.md) | **How a default or an option is chosen when graphs disagree:** first one solution that is good for both; then the engine chooses, from a count of the graph and never from its family's name, when the gain is large; else the smaller harm in the worst case, and the simpler of equals; an option only when it changes the meaning or the promise of a result, or when the user knows what the engine cannot. An option that serves only to go faster is a defect. | The options of today's command line and Python read against it: none serves only speed. | accepted |
| [D35](adr/0040-every-link-has-one-mark.md) | **Every link of a map has one mark, at every zoom:** its own line, one band between two sibling regions, or it is inside a closed region. In each open region the maximum spanning forest by coupling, then the heaviest, by the room on the screen and never by a count of the whole graph; three exact amounts say what is drawn, closed and left out; a selection has all its links; a link is an object. Tiles hold none: the file holds the adjacency in map order, `matrix.*`, `outer.*` and `regions.disc`. | Ten graphs on a prototype: 0–8% of the median view is ink; the adjacency in map order is 12–72% smaller on six graphs, counted by a second program. | accepted, partly validated (#73, #77) |
| [D36](adr/0041-viewer-package.md) | **The viewer is one package, `viewer/`, with no runtime dependency:** TypeScript, built into one ES module and one page that opens from a disk; four pinned development tools. Its checks are one script, run by the gate and by a hosted workflow, in Chromium and Firefox on software renderers. Ten modules with fixed borders; one alone knows WebGL. What is drawn is a pure function of the view state and the loaded data, by depth: discs, the links under the next discs, then nodes and labels; ink never adds up. A tool or a view beside the map reads and sets the state, asks the data source, and never reaches the renderer. | A trial on this host: the same pixels in Chromium (SwiftShader and an RTX 4090) and Firefox (llvmpipe); headless Firefox has WebGL 2 only with a display (Xvfb). So does the hosted runner. Not measured: frame times. | accepted, partly validated (#73, #77) |
| [D37](adr/0043-what-a-tile-shows.md) | **From far, a region has the names of its main members, and a tile leaves nothing out:** a region's label is its most connected members whose degree chance does not explain, at most three, with the count; no node of a closed region is a point. The only limit of a tile is the least size of what is drawn: 2 px of radius for a node, 3 px for a region. A region whose radius is above 9/10 of that of the drawn region around it is not drawn, and what it holds is drawn there: so a chain of regions has a bound. Labels change at each quarter of a zoom, and go on 4 zooms past the last tiles; the label of a region ends with its outline. The viewer computes the zoom of a link; the file does not hold it. | A prototype of the layout on six graphs: two to four times as many regions with a name on the screen; the fullest tile has 1,827 entities and 42 KB (exploratory, #69). The rule of 9/10 hides 10 regions on five graphs, each with 99 % of its parent and the same main members. | accepted, partly validated (#1047, #77) |

## 4b. How it looks and reads

The design is not described here but shown: `design/preview/README.md` indexes the
previews (viewer, API, command line, choices), `design/preview/style/` holds the full
style guide, and `design/DECISIONS.md` records what was chosen. Issues that build
something a user sees or types carry a "Design reference" paragraph pointing to the
exact page.

## 5. What is not solved yet

Each item names the issue that owns it. The order of work is `docs/ROADMAP.md`.

1. **Community detection beyond RAM works in the lab for one case, not yet in the
   product.**
   - *The lab case* (#16, FINDINGS § M1-02; idle machine;
     `bench/results/ooc-leiden/20261125T160906Z-e501e2cf5727.jsonl` and
     `…20261125T174959Z-b61036e59740.jsonl`): one iteration of Leiden on Friendster, 16
     threads, f64 weights, level 0 in the compressed store, against the same algorithm in
     RAM (74.8 s). Under 16 GiB: 1.17×, the deterministic mode gives the in-RAM partition
     (same hash, Q 0.6055). Under 8 GiB: 2.34×; under 4 GiB: 3.49×. Below 16 GiB the cost
     is level-0 local moving, which re-reads the store 6–13× per sweep.
   - *The product* reads far more in the deterministic mode: 288 GB at 8 GiB for level 0
     of Friendster, 330.7 GB before ADR 0015's amendment (FINDINGS § F3-02, exploratory).
     Local moving now reads about one store per sweep (1.04); refinement, which still
     draws a sub-round per node, reads about 21.8 stores per pass. Refinement per block
     (option B, ADR 0015's second amendment) reads 1.01 stores per pass in the lab arm,
     83.7 GB for level 0 (FINDINGS § F3-05, exploratory); #60 (out-of-core Leiden) builds it
     in the product. The escape hatch is a
     seeded relabelled working copy, 1.28–1.43× under 8 and 4 GiB in the lab (FINDINGS §
     M1-02). Owner: #60.
2. **The map of a 10^9-edge graph under a budget has not been built end to end.** The lab
   chain did not complete under 16 GiB (tracer, #15, FINDINGS § M1-01). Its two failures
   are not needed by `.egmap`: tiles hold no edges, and one Hilbert sort orders every
   zoom. Built: the map tree, a layout that reads the graph's lists in passes and never
   holds them (D17), and the builder of the map file, whose tiles read no edge (D18).
   Missing: the map tree of Friendster inside a budget and one plan for the whole
   chain (#1034), the last choices of `.egmap` (#459, #1124). The builder on Friendster needs
   about 3–5 GB (arithmetic, r4) without its links, which are put in map order through
   scratch space (D35): that cost is not measured (#1034).
3. **Map hierarchy quality.** Recursive sub-clustering of the partition T bounds fan-out
   at 64, with 90.7–99.9% of parents in 4–64 on five graphs, and keeps T exactly (#19,
   FINDINGS § M1-05; D16). Open: levels below T are less stable than T (#61). A region
   Leiden cannot split is cut into labelled bins (#182).
4. **Edges on the map.** The rule of D35 was tried on a prototype and judged by no person.
   A view where every region is tied to every other (com-orkut) reads only as such, and at
   web-google's top 35% of the amount is drawn. Owners: #73, #77.
5. **Cost of determinism for Leiden:** 2.4–3.0× of async at 16 threads on orkut and lj
   (idle machine), 0.95–1.24× at 1 thread. Where the time goes is not known; a phase
   profile comes first (r3 E1). Owner: #259.
6. **Memory bandwidth** on graphs whose state exceeds the cache. Owner: #22.
7. **The planner's choices are not validated.** The rebuilt planner (D27) chooses without
   seconds; whether its obvious choice and its adaptation lose time against the best
   measured plan is known only once the matrix records regret, with "always fill the
   leftover budget" and "never" as forced baselines for the resident share (ADR 0030).
   Direct reads are measured for one compute-bound kernel on one graph and one NVMe
   (1.07–1.11×); slow drives, macOS, Windows, file systems that refuse direct I/O and a
   page cache shared with other programs are not (#525, #447).
   The process's peak memory on macOS and Windows has not been measured (ADR 0031).
8. **Generality.** Nothing was measured on a web graph in crawl order, a road graph as a
   kernel input, a graph without a giant component, a bipartite, temporal or Kronecker
   graph, a slow drive or a NUMA machine. Community quality rests on two social graphs.
   The matrix datasets are #24.
9. **Scale.** Per-node state is one array as large as the budget allows on 64-bit targets
   (ADR 0034): WCC and PageRank run in memory at 2^29 nodes in the product (exploratory,
   the matrix's `scale` subset). The path to graphs of 10^11 edges on a workstation of
   64–128 GB and 1–2 TB, in this order: an ingest with an external sort of
   compressed runs, as webgraph-rs writes them (#1029, then #500); u32 ids to 4.29 G nodes, u64 ids after that (#114); node
   state on disk when it exceeds the budget (open between a spill and a 2-D layout; r8 E3
   decides)
   (`docs/research/review-2026-12/REPORT.md` § 6.12). The path covers PageRank and WCC
   first; frontier kernels, Leiden, triangles and the map have no route at 10^10 edges and
   more yet. Disk binds before RAM: today's ingest writes 25–31 B of scratch per edge
   (about 2.5–3 TB at 10^11 edges, extrapolation), and in-lists double the store. By
   arithmetic, 10^11 edges take about 200 GB at our codec's 16 bits per arc on
   twitter-2010, and Hyperlink 2012 (3.56 G nodes) needs about 43–57 GB of node state for
   semi-external PageRank at 12–16 B per node, about 85 GB at 24 B per node with f64
   state: marginal on 64 GB, so external node state is needed before u64 ids matter.
10. **Non-technical.** Two granted patents have elements near the tile pyramid
    (`docs/legal/patent-check.md`), and a US trademark application for the name is pending
    (`docs/legal/name-check.md`); the owner accepted both risks, and professional opinions
    are advisable before the release (#122). One maintainer (#115). The short name `eg` is
    a package on PyPI, crates.io and npm, so the command is `everygraph`.

## 6. Success criteria for v0.1

There are no numeric targets ([ADR 0030](adr/0030-validation-matrix.md)). A result is
judged by the guarantees and by a recorded like-for-like comparison with the best known
implementation. 0.1 ships when:

| Criterion | Checked by |
|---|---|
| The guarantees hold in every cell of the validation subset: no OOM; every refusal names a smallest budget that then runs; the same bits for deterministic operations across machines, budgets, regimes and thread counts; estimates monotone in the budget; the operating system's peak memory of the process recorded beside the ledger's on Linux, macOS and Windows | the matrix harness on this host restricted and on GitHub runners (Linux, macOS, Windows) |
| A file becomes a graph; every 0.1 operation runs inside a budget, also on a graph of more than 2^27 nodes | the matrix; the product ingest on Friendster |
| Communities run on Friendster under a budget smaller than in RAM, deterministic, with quality compared with the best references on six graph families | #60, #61 |
| The map of a 10^9-edge graph is built under a budget and opens from a static URL | the map chain (#722, #1034, #75) |
| `pip install` works on Linux, macOS and Windows; the CLI and Python list the same operations from one registry | the wheels, built and checked by `wheels.yml`, and their upload (#1045, else #105); the registry (D28) |
| The certificates catch the wrong outputs of r7 E3; the paired-round gate runs on benchmark changes | #192, #55 |
| Every kernel has an official like-for-like comparison with the best known implementation, and every gap is recorded with its cause and an issue | the milestone windows; #100 |
| The last simplification pass found no unused or duplicated code | each milestone's close (`docs/close.md`) |

**Why community references are same-machine runs** (`docs/research/README.md` A2, A3;
`docs/research/sota-communities.md` § 3). A fixed modularity is not a quality claim. On
Friendster, published values are 0.622 for sequential Louvain and 0.627 for NetworKit PLM
(DSLM, Hamann et al. 2018, mean of 10 seeds, their 2 × 14-core hosts) and 0.626 for
Grappolo; ours at one iteration are 0.6038–0.6055 (FINDINGS § M1-01, § M1-02). Three
iterations have not been run on Friendster; #61 measures them with the references, run
on this machine on the same graph with the same preprocessing. On lj, over 7
seeds, our three iterations give 0.7696, NetworKit's Leiden 0.7671 and igraph's 0.7651; our
default, one iteration, 0.7526 (exploratory; FINDINGS, "Quality of the communities").
Traag et al.'s 0.7739 is the best of 10 replications × 10 iterations on their machine.

**Where the criteria stand.**

- *Out of core, PageRank on Friendster under 2 GiB:* the product's buffered stream 1.47×
  of in RAM (official); direct reads 1.07–1.11× (exploratory, lab and patch). In the
  product with its read modes (PageRank f32, 20 iterations, 16 threads, interleaved, six
  rounds; exploratory, PR of #421): direct 1.10–1.22× of in RAM (one round at 1.51× ran
  beside a build), buffered 1.39–1.63×. The choice per run is #424's.
- *Ingest:* the lab prototype is measured (promise 1, ADR 0026); the product build on
  Friendster is not (#439).
- *Communities beyond RAM:* § 5 item 1.
- *The map:* § 5 item 2. The tracer's first view of the Friendster map was 163,184 B in 18
  requests, held 60 fps on an RTX 4090 capped by vsync
  (`bench/results/tracer/20261125T122609Z-3e764d115d86.jsonl`, row 31); integrated GPUs
  are not measured (#77).
- *Kernels against the best known implementation* (orkut, 16 threads, official,
  `bench/results/references/20261127T023349Z-2510b9c16c0a.jsonl`): PageRank 1.11× GAP,
  components 1.43× GAP, SSSP 1.25× GAP, k-core 1.26× of Parallel-KCore, BFS with parents
  5.4× GAP (a third pass, since removed: `9f0476a5d069:lab/f2-04-bfs-parents/README.md`; the new
  official number is in the window of #451). One graph, one host.
