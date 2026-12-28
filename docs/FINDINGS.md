# Findings — the measurements behind the Everygraph design

One workstation: Ryzen 9 7950X (16 cores, 32 threads), 61 GB RAM, Samsung 990 PRO NVMe, RTX
4090 (not used by the pipelines). Datasets: com-LiveJournal (`lj`, 4.0 M nodes / 34.7 M
edges), com-Orkut (`orkut`, 3.1 M / 117.2 M), com-Friendster (65.6 M / 1.806 B),
twitter-2010 (41.7 M / 1.468 B arcs, directed).

**Read this first.** Each section says how its numbers were taken. A section marked
"shared" was measured while other experiments used the machine (load average 20–40): its
timings are pessimistic and noisy (±30% typical, more for 32-thread and cold-I/O runs);
sizes, hashes, counts and modularity do not depend on load. Relative orderings were
stable. Extrapolations are marked as such. Code and raw results are in `lab/<experiment>/`
(raw files under `results/`) and `bench/results/`.

| Section | What it answers | Machine state |
|---|---|---|
| § R | Landscape and prior art, from web research | reading, no measurement |
| § G | The core in the browser | shared |
| § F2 | Query engines, Python bindings, NetworkX backend | shared |
| § E | Layout, tiles and viewer | shared |
| § F1 | Identifiers, point queries, properties, views | shared |
| § B1 | Ingest, kernels, larger-than-RAM execution | shared; superseded for its main numbers by the idle re-runs and § M1-13 |
| § B2 | Parallel and deterministic Louvain and Leiden | shared; superseded for its main numbers by the idle re-runs |
| § C | Storage and compression | shared; superseded for the default storage by § M1-13 |
| § Idle-machine re-runs | The first lab's main numbers again, on an idle machine, with the reference tools | idle |
| § M1-13 | The default compressed storage end to end (#118) | idle |
| § M1-01 | Friendster from text to a map under 16 GiB (#15) | idle |
| § M1-02 | Out-of-core Leiden (#16) | idle |
| § M1-20 | LDBC Graphalytics as oracle and workload (#177) | shared; matches and hashes do not depend on load |
| § M1-05 | A hierarchy the map can use (#19) | official rows idle, others exploratory |
| § M1-18 | Our layout against published large-graph layouts (#175) | shared; deterministic metrics |
| § M1-03 | The async Louvain collapse on Friendster (#17) | shared; exploratory |
| § M1-04 | The sub-round rule of deterministic Leiden (#18) | shared; exploratory |
| § M1-06 | Connections on the map with nothing selected (#20) | shared; counts load-independent |
| § M1-07 | Layout area and the gap between top regions (#21) | shared; deterministic metrics |
| § M1-09 | Node orders against our codec and kernels (#23) | shared; sizes load-independent |
| § M1-12 | The lab viewer without a discrete GPU (#26) | shared; exploratory |
| § M1-14 | Seeded relabelling at ingest (#146) | shared; sizes and Q load-independent |
| § M1-15 | mmap hints and a budgeted block cache (#172) | shared; bytes load-independent |
| § M1-17 | Chunked hub records before the `.eg` freeze (#174): no-go | shared; counts load-independent, times interleaved A/B |
| § Official product runs against their targets | The streamed regime (#46) and parity with GAP, missed | idle |
| § Review 2026-12 | Which numbers above the review refuted, corrected or narrowed, and its own experiments | exploratory; one official file cited |
| § F3-02 | The schedule of deterministic Leiden (#454) | shared; exploratory |
| § F3-05 | Refinement out of core: options B and D (#532) | shared; exploratory |
| § F2-22 | SSSP's relaxation waited on a row copy (#553) | shared; counts and interleaved A/B |
| § F2-25 | `Buckets` at 16 threads: one key read per move (#564) | shared; counts and interleaved A/B |
| § K | Constants of the kernels and queries, measured in their pull requests | shared; exploratory |
| § Quality of the communities | Leiden beside six reference tools on six graph families, on planted graphs and under three node orders (#61) | shared; modularity load-independent |
| § Memory and native I/O | What set the allocator, page backend, reserve, maps and direct reads of `everygraph-core` and `everygraph-io` | shared; exploratory |

A new experiment adds a section at the end and a row here. Lab experiments without a
section are reported in their own README, in git at `9f0476a5d069:lab/<dir>/README.md`.

---

## R — landscape and prior art (web research)

1. **Nobody covers the full stack.** No product combines ingest, beyond-RAM storage,
   parallel analytics, query and visualization above 10^7 edges in one embeddable,
   permissively licensed package. The closest map prior art: Uncharted Salt/Aperture-Tiles
   (Spark/HBase, 2.3M nodes / 9.9M edges, archived 2023, "patent pending" in 2015 — needs a
   patent check) and MSAGLJS tile pyramids (arXiv 2605.17498, May 2026: 32,768 nodes /
   236,978 edges). *Note 2026-11-25:* the literature reviews (`docs/research/README.md`,
   A1) found more prior art for the parts:
   - Uncharted's pipeline (Langevin et al. 2015): Louvain hierarchy → recursive in-parent
     layout → data-tile pyramid → web map;
   - a fan-out cap of 64 and recursive re-clustering (ASK-GraphView 2006);
   - compressed adjacency faster than raw in parallel (Ligra+ 2015);
   - Elias–Fano offsets (webgraph-rs);
   - seeded relabelling (DSLM 2018);
   - refusal before a run (Neo4j GDS).

   What remains ours is the combination. *Note 2026-12:* the review narrowed the list
   below; identity across threads and platforms in RAM exists elsewhere (item 3), and
   so does a resident set sized from the budget (§ Review 2026-12). Within it, three
   properties were found nowhere else:
   - identity across threads, budgets, regimes and view representations;
   - a deterministic, budgeted text → CSR build;
   - a 1.8 B-edge map under a budget with declared omissions (an aim; not yet run end
     to end, § M1-01).
2. **The incumbent bar rose in 2026.** Gephi 0.11 claims up to 10M elements with a new
   OpenGL engine (vendor claim). DuckDB 2.0 recursive CTEs with `USING KEY` claim ~40× on
   reachability. Grafeo (Rust, Apache-2.0, embeddable, WASM, GQL) and LadybugDB (Kùzu fork,
   v0.22.3) ship fast. We must win above 10^8 edges, on the map, on analytics breadth and on
   reproducibility — not on drawing 10^6 points.
3. **Determinism is feasible and a differentiator.** Recipes: Mt-KaHyPar synchronized move
   application (arXiv 2112.12704); LD-Leiden snapshot + per-thread buffers + serial commit
   (arXiv 2502.18497). *Note 2026-11-25 (`docs/research/sota-kernels.md`,
   `sota-communities.md`):* LD-Leiden is repeatable only per thread count, not
   deterministic. Deterministic sub-round local moving is itself prior art (Mt-KaHyPar-SDet
   2022, DSLM 2018). What no work read offers is a Leiden, refinement included, that gives
   identical bytes for any thread count, platform and memory budget. *Note 2026-12
   (corrected):* clust-libreville-rs gives thread- and platform-identical Leiden in RAM
   (review r3 T11). What stays ours is identity across memory budgets and storage tiers,
   out of core (§ Review 2026-12, row N3).
4. **Beyond-RAM is backed by literature.** ACGraph (PACMMOD 3(6), December 2025, presented at SIGMOD 2026; its PageRank is forward push, not power iteration, so its numbers are not comparable with ours): semi-external, 4 KB blocks,
   async io_uring. GBBS: compression lets 225B edges fit in 330 GB. Cologni & Vigna (WAW
   2026): new webgraph-rs codecs up to 15% smaller than BV, up to 54% faster random access
   than Zuckerli.
5. **PMTiles v3 can carry arbitrary payloads** (tile type 0x00, 64-bit offsets, Hilbert
   ids, JSON metadata, 16 KB bootstrap request) — confirmed in practice by experiment E.
6. **Distribution channels are unclaimed.** NetworkX backends: only GPU-only nx-cugraph
   thrives (134 of 797 dispatchable functions); graphblas-algorithms unreleased since
   2023-10. Polars has only toy graph plugins. graph-tool still has no PyPI wheels.
7. **Governance is a feature.** Kùzu was acqui-hired (archived 2025-10-10); CozoDB, IndraDB,
   lance-graph dormant; Memgraph merged MAGE into its BSL core. Permissive licence, a
   published format spec and a foundation path matter.
8. **Query: reuse.** Rust parsers exist (`ocg`, Grafeo's GQL parser); DataFusion for
   relational operators. SQL/PGQ was reverted from PostgreSQL 19 (2026-09-07). Full GQL is
   not a v1 priority.
9. **Funding** (as of 2026-11): NLnet NGI Zero Commons final call closed 2026-06; Sovereign
   Tech Fund rolling (infrastructure, €50k–1.3M); NumFOCUS small grants ≤$10k; ERC PoC
   ~€150k.
10. **Unverified items** to re-check before citing publicly: AWS–DuckDB Labs deal, exact
    webgraph-rs licence, whether the Uncharted patent was granted, SNAP-tFDP code
    availability.

## G — browser / WebAssembly tier: GO with conditions

- The same Rust core runs in the browser: wasm32 + `wasm-bindgen-rayon`, CSR built in two
  passes from a dropped `File`, all in a worker, COOP/COEP headers. Results are identical
  across native / wasm32 / wasm64 / Node / Chromium and 1–32 threads.
- lj end to end in Chromium (drop file → CSR → PageRank → CC): ~3 s vs ~1.3 s native.
  PageRank 20 it.: native 0.33 s (32t); Chromium threaded 0.52 s (16t) — 0.44 s with the
  optimizing tier forced.
- **V8 tiering trap:** a kernel executed as one long call stays in the baseline compiler
  (4.6× slower: 25.3 s vs 5.5 s with the optimizing tier forced; lj, PageRank, 1 thread,
  `9f0476a5d069:lab/g-wasm/results/chromium.jsonl`; 25.3 s against native 2.81 s is 9.0×, which mixes
  tiering with wasm-vs-native). Kernels must be many short calls;
  ship only the threaded build.
- **Ceilings:** 4 GiB linear memory *and* no single allocation above 2 GiB. Two-pass build
  fits ~265M undirected edges; honest promise 10–50M "in seconds", ~100M defensible.
  memory64 is ~3× slower on PageRank and absent from Safari: do not rely on it.
- OPFS works as a spill/persistence layer (684 MB/s write) but there is no mmap.
- **Constraints on the core from day one:** no `std::fs`/mmap/threads inside algorithms
  (I/O behind a chunked, positional, re-readable byte-source trait); two-pass builders;
  rayon behind a facade; u32 node ids with u64 offsets on disk; segmentable arrays
  (≤ 2 GiB chunks); fallible, pre-estimated allocations; restartable API (panics abort).
- Toolchain: threads need a pinned nightly + `-Z build-std` and explicit linker flags
  (`--shared-memory --import-memory …`); module is 189 KB.

## F2 — query-engine bar, Python bindings, NetworkX backend

Query bar on lj, 3 threads, warm (answers cross-checked against igraph):

| engine | load s | neighbors ms | 2-hop ms | shortest path ms | PageRank |
|---|---|---|---|---|---|
| python-igraph 1.0 | 7.9 | 0.0006 | 0.48 | 291 | 8.3 s (1t) |
| rustworkx 0.18 | 3.6 | 0.0018 | 0.035 | 4,785 | n/a |
| LadybugDB 0.22.3 | 12.1 | 0.09 | 0.64 | 2,550 | algo ext. failed to load |
| DuckDB 1.3.2 + DuckPGQ | 1.2 | 0.45 | 4.7 (SQL) | OOM > 6 GB | 7.0 s |
| GFQL (polars) | 0.23 | 268 | 1,206 | no operator | – |
| Neo4j 5.26 CE + GDS | 51 | 2.6 | 11.4 | 6.4 | 10.0 s (+5 s projection) |
| lab Rust kernel | – | – | – | – | 1.07–1.33 s |

- **Out of date; to re-run** (2026-11-26, `docs/research/sota-review-2026-11.md`): the DuckPGQ and LadybugDB rows are from older versions. DuckPGQ moved to DuckDB 2.0.1 on 2026-11-19, and LadybugDB 0.23.0 (2026-11-25) fixes the algorithm extension load. Do not cite these two rows as a reason until they are re-run with pinned current versions.
- DuckPGQ did not work on DuckDB 2.0.1 when measured (parser error); GFQL scans the whole edge frame
  per hop. Embedded engines are weakest at shortest path.
- **Python binding (PyO3, abi3-py310, maturin):** zero-copy verified by buffer address for
  NumPy views into the mmap and for Arrow PyCapsule export into pyarrow / Polars / pandas
  (4M-row result → table in 0.5–4.4 ms). GIL released; Python = native speed. One abi3
  wheel for CPython 3.10–3.14 (about 525 KB — estimate, not in a result file; free-threaded
  builds need separate wheels). Per-call cost 28–40 ns for an empty method call
  (`9f0476a5d069:lab/f2-python/results/goalB_lj_dev.json`, `goalB_lj_t32.json`): the API must be
  bulk/columnar.
- **NetworkX backend (~200 lines):** dispatch, fallback and zero-code-change routing work.
  On an existing `nx.Graph`, conversion dominates: lj PageRank 2.0× including conversion
  (23.4 s to convert), 29–38× on the cached graph; CC 0.92× (slower) including conversion,
  121× kernel-only (an earlier upper bound of 177× is not in the result file). With native
  loading (graph read by the engine, not converted), kernel time only: PageRank 15.6× at
  tol 1e-10 and 70× at the default tolerance, components 24–53×; with loading included,
  9.0× and 5.9× (`9f0476a5d069:lab/f2-python/results/goalC_lj_dev.json`, 3 threads). Semantic traps: PageRank `tol` scaled by N, default
  `weight="weight"`, arbitrary hashable labels, insertion order. Coverage needed for a
  credible claim: ~100–150 of 797 functions (2–3 months for ~60, 6–9 for ~150).

## E — the map: layout, tiles, viewer

| | lj | orkut |
|---|---|---|
| layout 32t / 1t | 3.3 s / 23.1 s | 8.1 s / 51.3 s |
| layout peak RSS | 0.88 GB | 2.1 GB |
| tile build 32t | 8.5 s | 15.0 s |
| tiles / single file | 173,017 / 851 MB | 63,846 / 460 MB |
| tile gzip median / max | 4.2 / 20.5 KB | 5.9 / 21.6 KB |
| first view | 152 KB, 18 requests | 143 KB, 18 requests |
| zoom-to-node session | 5.0 MB, 546 requests | 3.9 MB, 454 requests |
| search, cold | 2 requests, 47 KiB | 2 requests, 44 KiB |
| edge weight shown at deepest zoom | 53% | 10% |

- Hierarchy-constrained disc packing (area ∝ node count, small force solve per parent,
  derived intermediate levels when a parent has > 384 children) is cheap and readable;
  a FastRP-like embedding + PCA is a featureless blob (median edge length ÷ random-pair
  distance 0.244 vs 0.014).
- A real **PMTiles v3** file with custom payload works (official Python reader opens it).
- Layout and tile file are byte-identical across thread counts after one fix.
- Exact aggregates: 1,403,208 lj communities match the community experiment, 0 mismatches.
- Viewer: dependency-free WebGL2; 16.67 ms frames on the RTX 4090 (vsync-capped);
  SwiftShader 29–136 ms mean, 567 ms worst.
- **What does not work:** hierarchies with parents of up to 100,929 children force
  meaningless derived regions (identical "627 nodes" bubbles); discs cover only 1–3% of
  the map; inter-continent distances mean little (top quotient graph nearly complete);
  edges become fog inside giant communities; thread scaling of layout is only 6–7×.
  Hierarchy quality matters more than layout tuning (fallback hierarchy: 3× worse).
- Extrapolation to 1B edges, made before it was measured: layout 2–4 min, ~20 GB RAM;
  9–13 GB of tiles. *Corrected 2026-11-25 with the measurement (§ M1-01; Friendster, 1.8 B
  edges, 32 threads, idle, map-shaped Louvain hierarchy, uncompressed CSR in the heap, 56 GiB
  limit):* layout 69.6 s with 17.7 GiB anonymous; tiles 244.5 s with 29.1 GiB anonymous,
  a 6.84 GB file (`bench/results/tracer/20261125T122609Z-3e764d115d86.jsonl`, rows 22–23
  and 29). Under 16 GiB the layout needs the graph memory-mapped (405.1 s) and the tiles do
  not finish.
- Needed for readable edges: distance-adaptive aggregation, on-demand ego edges from a
  per-node adjacency index, hub suppression, bundling along the hierarchy.

## F1 — identifiers, point queries, properties, views

- **ID dictionary (65M–500M keys).** FST is the wrong default: on random keys (Ethereum
  addresses as 20-byte binary) it is 1.9× the raw key size (1.03× as 42-byte hex text)
  and builds single-threaded (113–200 s for 65M). On URL-like keys it is the smallest form
  measured (0.28× raw). Minimal perfect hash (`ptr_hash`): 500M keys, MPHF built in
  10.8 s at 32t (whole dictionary with its key store 19.4 s), 2.61 bits/key (163 MB), forward lookup 0.56 µs, batch mapping 132 M/s unverified. Front-coded sorted
  blocks give prefix search (3 µs) at 18 B/key for URL-like keys. Ingest bottleneck is
  the first dedupe pass: 15 M keys/s (≈4 min per 3.6B endpoints, extrapolated).
  *Note 2026-11-25 (D8, ADR 0008, #34):* the product does not use the `ptr_hash` crate;
  it implements the same construction in the workspace. The MPHF numbers above belong to
  the crate, not to that implementation. The implementation's official numbers are in
  ADR 0008 (`bench/results/id-dictionary/`).
- **Point queries on mmapped *uncompressed* CSR, warm, single thread (p50), shared machine:**
  degree/neighbors 0.1–0.6 µs; common neighbors 0.4–0.8 µs; 3-hop with 10k budget
  56–115 µs; bidirectional BFS 0.3 ms (lj), 0.6 ms (orkut), 1.5 ms (twitter). p99 tails
  on hubs: up to 15 ms (2-hop) and 113 ms (path).
  *Corrected 2026-11-25:* the same `f1-query` binary re-run unchanged on the idle machine
  (§ M1-13, `9f0476a5d069:lab/m1-13-compressed/results/summary.txt` § 10, files `baseline_f1_*.json`;
  lj, orkut, twitter-2010 directed, p50) is 1.5–2.8× faster on bidirectional BFS:
  0.15 ms (lj), 0.40 ms (orkut), 0.53 ms (twitter); neighbors 0.14–0.22 µs, degree
  0.10–0.11 µs, common neighbors 0.27–0.54 µs, 3-hop with 10k budget 40–53 µs. The
  shared-machine figures above are kept for the record and are not to be quoted.
- **Cold / out-of-core:** neighbors 0.1–0.25 ms (2 I/Os; pin offsets in RAM to make it 1);
  frontier prefetch is essential (orkut 2-hop 8.7 → 0.47 ms); shortest path 25 ms p50 on
  10^8-edge graphs but 0.8 s on Friendster — needs resident topology or a landmark index.
  Under a 3 GiB cgroup on Friendster (15 GB): neighbors 105 µs p50.
- **Directed graphs:** CSC costs +4.23 B/arc (twitter +6.2 GB), built in 12.3 s at 32t.
- **Properties:** duplicate small hot columns per CSR entry; edge-id indirection makes
  weighted PageRank 1.7× (4 threads) to 2.1× (32 threads) slower — one kernel, orkut.
  *Note 2026-11-25 (ADR 0028):* the adjacency stores pairs, so a hot column is per pair
  (indexed by entry offset) or per event (indexed by event offset), not "per CSR entry".
  On a graph without repeated pairs the two are the same, which is the case measured.
  **Bitset masks never clearly beat the unfiltered scan** (0.91–2.09× per PageRank
  iteration); a materialized filtered CSR (47–135 ms to build on orkut at 32 threads)
  gives PageRank at 0.09× for 1% selectivity and 0.09–0.17× for 10% (4 / 32 threads), and
  was faster per iteration than the mask at every selectivity measured (1–90%). The
  mask/materialize crossover depends on the number of passes and on memory; it was not
  measured (#834 derives the rule). Roaring only below ~5% density.
- **Temporal:** time-sorted lists make window scans 2–4× faster but lose sorted-merge
  intersection; prefer neighbor-sorted canonical CSR plus time-partitioned segments.

## B1 — Rust core: ingest, kernels, larger-than-RAM

Prototype: ~2,400 lines of Rust (`glab-core`, `glab-cli`), `lto=fat`, `target-cpu=native`,
no hand-written SIMD. The machine was never quiet (load 10–45): the same orkut PageRank took
1.01 s at load 36 and 0.46 s at load 13.

**Ingest (text edge list → validated symmetric CSR, 32 threads):**

| graph | budget | seconds | M edges/s | peak RSS | reference |
|---|---|---|---|---|---|
| lj | 8 GB | 0.37 | 93 | 0.74 GB | numpy 51 s; DuckDB 2.0.1 3.60 s (from .gz) |
| orkut | 8 GB | 0.90–1.22 | up to 130 | 2.2–2.4 GB | numpy 197 s; DuckDB 12.57 s (from .gz) |
| Friendster (32.4 GB text, 1.8B edges) | 32 GB | 20.1 | 90 | 13.2 GB | – |
| Friendster | 8 GB | 33.2 and 45.3 (two runs) | 40–54 | 3.6 GB | – |

- One code path for in-RAM and out-of-core (partition by source range into buckets, sort
  each bucket in parallel). Output is byte-identical to the reference CSR in every mode.
- gzip inflate is the bottleneck by 10–20× (0.3–0.6 GB/s vs 7–10 GB/s parse-only).
- Out of core the bottleneck is temp-file traffic (128 GB of NVMe I/O at an 8 GB budget),
  not CPU. O_DIRECT helps for input, **hurts** for small appending temp writes
  (74.6–81.4 s vs 33.2–45.3 s). Parallel `pwrite` into one output file does not scale.
- **Write-heavy ingest is bounded by the drive's sustained write rate, not by the CPU**
  (benchmark harness, idle machine, 2026-11-25; Friendster text → uncompressed CSR with
  `glab`, 32 threads, `O_DIRECT` input, output memory-mapped, no `fsync`, 48 GiB memory
  limit; Samsung 990 PRO 2 TB, ext4). Each run writes 45.1 GB at a 32 GB budget and
  55.4 GB at 8 GB (the cgroup's `io.write_bytes` in every row; `temp_disk` 29.6 / 39.9 GB
  plus the CSR). The first ingest after a light period took 17.7 and 19.5 s at 32 GB
  (92–102 M edges/s; repetition 1 of `bench/results/headline/20261125T101402Z-79634d76b95b.jsonl`
  and of `…/20261125T104322Z-79634d76b95b.jsonl`, row 37) and used 14–16 cores on
  average; the back-to-back repetitions after it took 27.2–30.8 s and used 7.8–9.3 of 32
  cores (rows 38–39 of the same files). So the CPU was waiting, not saturated.
  - *Cause (inference with strong support, exploratory, not in a committed result file;
    recorded in the investigation of PR 136):* a 64 GB `O_DIRECT` write probe showed this
    drive writing its first ~10 GB after 5 idle minutes at 5.3 GB/s, then 1.4–1.6 GB/s, at
    49–55 °C with no thermal throttling. A 45–55 GB ingest therefore runs mostly in the
    slow region unless the drive has rested. `/proc/pressure/io` stall time tracks the
    slowdown: 9.7 s of stall in a 22.5 s ingest, 18.3 s in a 33.6 s one (exploratory runs).
  - *Ruled out (same exploratory investigation):* deleting the previous run's output
    before the next, write-back left over from the previous run, ext4 discard, drive
    temperature, and other load on the machine (the harness's disturbance check saw others
    at ≤ 0.31 cores and ≤ 0.5 MB/s in every official window).
  - *Protocol that follows:* a case that writes tens of gigabytes per repetition runs one
    untimed warm-up repetition (`warmup = 1` in `79446ebc88b2:bench/specs/headline.toml`,
    `ingest-friendster`), so that every measured repetition meets the sustained rate that
    back-to-back ingests meet; the rested-drive figure is reported beside it, never instead
    of it. Under that protocol: 29.06 s at 32 GB and 36.97 s at 8 GB (§ Idle-machine
    re-runs). The lab's single Friendster runs (21.1 s and 52.4 s) had no such control.
  - Not measured: another drive, or the same ingest with `fsync`. What it implies: the
    ingest's speed on large graphs depends on bytes written, so the #35 reductions of
    temp traffic (no spill pass, 6-byte bucket entries) are speed work, not only space work.

**Kernels in RAM (orkut, 32 threads):** PageRank 20 it. 0.40–0.46 s (NetworKit 3.42 s);
WCC (Afforest) 27 ms (NetworKit parallel 302 ms); BFS 35 ms; k-core 0.27–0.42 s;
triangles 2.82 s. Friendster: PageRank 3.8–4.1 s/iter, WCC 0.55 s, BFS 0.43 s, k-core 9.3 s,
triangles 57.5 s.

- **Thread scaling is not proven near-linear.** Triangles 13.7× (1→32); PageRank/WCC/BFS
  3–6× on orkut; Friendster PageRank is flat from 8 threads up — consistent with a
  memory-bandwidth ceiling on a dual-channel desktop (not confirmed with counters).
  Cache-blocked PageRank or locality reordering is the only route past it.

**Larger than RAM (Friendster, 14.4 GB of targets, hard cgroup limits):**

| limit | PageRank f32 s/iter (semi-external / naive mmap) | RSS |
|---|---|---|
| none | 4.37 / 3.81–4.06 | 1.47 GB / 14.7 GB |
| 16 GB | 4.18 / 3.91 | 1.47 GB / 14.7 GB |
| 8 GB | 5.12 / 5.17 | 1.47 GB / 7.96 GB |
| 2 GB | 4.26 / – | 1.35 GB |

- *Note 2026-12:* these are lab figures on raw arrays. The product's official streamed
  PageRank on Friendster under 2 GiB is 1.35–1.47× of in RAM (§ Review 2026-12, row N2).
- Going out-of-core costs 0–35% for PageRank, whose per-iteration cost in RAM happens to
  be close to the time needed to read the adjacency from this NVMe. It is **not** a general
  figure: a kernel that is cheap in RAM pays for the read (WCC: 0.34–0.55 s in RAM,
  2.8–6.1 s cold or streamed). Semi-external does not beat mmap
  on speed; it wins on a fixed, small, predictable RSS. WCC at 8 GB: 5.6–6.1 s.
- The only OOM was anonymous O(n) state (WCC at 1 GB). **Planner rule: choose the regime
  by the size of the O(n) state, not by graph size**, and account memory explicitly
  (mmap "RSS" is misleading).

**Probes (orkut PageRank):** mmap-warm = heap (mmap can be the only in-RAM mode);
u64 target ids cost +70–80% (keep u32 dense ids by default); node reordering gives nothing
on orkut (random order costs 15–25%), unmeasured on Friendster; huge pages ≤ 10%.

Prototype limits: original ids < 2^32, undirected, unweighted. Not measured: Friendster from
.gz, Parquet and string-id ingest, reordering on Friendster. Estimated effort to
productionize: 4–5 engineer-months.

## B2 — parallel hierarchical community detection (Louvain / Leiden)

Prototype: ~1,900 lines of Rust; GVE-style Louvain and Leiden with an async (racy) mode and
a deterministic mode over the same decision rule. All timings noisy (load 15–38); quality
numbers, hashes and level sizes are not affected. Modularity computed by one common routine.

| 32 threads unless noted | lj | orkut |
|---|---|---|
| Leiden async | 0.85 s, Q 0.7496, 0 disconnected | 1.56 s, Q 0.6743, 0 disconnected |
| Louvain async | 0.77 s, Q 0.7480, 87 disconnected | 0.75 s, Q 0.6623, 22 disconnected |
| Leiden deterministic (16t) | 2.57 s, Q 0.7480 | 4.06 s, Q 0.6760 |
| GVE-Leiden binary, same machine | 2.35 s, Q 0.7276 | 1.55 s, Q 0.6567 |
| best reference (NetworKit ParallelLeiden) | Q 0.7704 | Q 0.6911 |
| Leiden async, 3 iterations (dev cores) | Q 0.7652 | Q 0.6935 |

- **Visiting order matters more than Louvain vs Leiden.** Processing in id order (what GVE
  and PLM do) costs 3–4 modularity points in these shared runs (6 dev threads: lj 4.2,
  orkut 2.6) and yields 3–4× more communities; a block-permuted order (blocks of 64 ids)
  fixes it at 1.5–2× the time. Idle, like for like (one iteration, 16 threads): 2.0–2.1
  points and 1.38–1.63× the time (see the idle re-run below).
- One iteration is 0.7–2.7% below the best reference in these shared runs (idle: 2.7% on
  lj, 3.2–3.4% on orkut); 3 iterations are within 0.7% (lj) or
  above it (orkut). Each extra iteration costs roughly one more run.
- Leiden had 0 disconnected communities in every run only thanks to an explicit
  split-last step (it fired: +27 communities on lj, +476 on Friendster).
- vs GVE (shared-machine runs suggested 2.3–3.4× faster; **the idle re-run below corrects
  this to 1.0–1.3× for Leiden and 2.2–2.6× for Louvain**), with 0.5–2.7 points more
  modularity. The published 400M+ edges/s was not reproduced by any implementation on lj.
- Aggregation is the scaling bottleneck: 35–40% of time at 16 threads, 58–69% on Friendster.

**Determinism (bit-identical output for any thread count):** hashed sub-rounds with frozen
decisions, commutative commit, smaller-label anti-oscillation rule, fixed-point convergence
sums, deterministic refinement and aggregation. Verified: identical FNV hash at
T = 1, 2, 4, 8, 16, 32 for Louvain and Leiden on both graphs.

| det / async time | T=4 | T=8 | T=16 | T=32 |
|---|---|---|---|---|
| Louvain | ~1.0× | 1.1–1.3× | 1.3–1.5× | 2.0× |
| Leiden | 1.4–2.0× | 1.9–2.3× | 2.3–3.0× | 2.7–3.6× |

Modularity cost ≤ 0.4%. "Deterministic with ≤ 30% overhead" holds for Louvain up to ~8
cores, **not** for Leiden (≈2× at 4–8 threads). Deterministic Leiden stops scaling at ~8
threads (coarse-level sub-rounds too small — untested fix: adaptive sub-round size).
Bit-identity needs exact totals: fine for unweighted/integer weights; f32 weights need
fixed-point totals (designed, not implemented).

**Hierarchy for the map:** Louvain is shallow with huge fan-out (orkut 3.07M → 9,042 → 115);
Leiden's refined levels shrink 3.5–18× per level but remain heavy-tailed (parents with up
to ~100k children in these runs; the idle re-run has 102,821 on lj and 338,769 on orkut,
`lab/b2-leiden/results/hier/`). A fan-out cap (64) during coarsening plus level compaction (ratio ≥ 3)
bounds fan-out on all but the top 1–2 levels at a cost of 2–5 modularity points
(lj 0.750 → 0.727, orkut 0.685 → 0.631; idle re-run 0.749 → 0.726 and 0.680 → 0.630). Structural limit: top levels are star-like
(giants with thousands of satellite communities). Recursive sub-clustering and nested
resolution levels were tested later (§ M1-05, #19): recursive sub-clustering of the
partition is the method chosen for the map. Exact per-level aggregates verified independently.

**Memory / out-of-core:** O(n) state is small (21–53 B/node); the dominant term for Leiden
is the level-1 quotient graph (22–44% of input entries). Friendster: Leiden in RAM
154.5 s (32 threads, shared machine), Q 0.6033, 31,960 communities, 22.6 GiB anonymous peak
(does **not** fit a 16 GiB limit). *Added 2026-11-25:* on the idle machine, one async
iteration at 16 threads takes 82.4 s on raw arrays and 82.0 s on the compressed default
(one repetition each, Q 0.6050 / 0.6008; § M1-13, `leiden_big.jsonl`). The two times are
not comparable with each other as a speed-up: different thread count and machine state. Louvain under a hard 16 GiB limit completes in 109.6 s with 3.8 GiB anonymous, but
the partition is poor (Q 0.4647; explained in § M1-03: concurrent moves of heavy coarse vertices). *Not reproduced (2026-11-25, § M1-01, idle):*
plain Louvain under 16 GiB again (async, 1 iteration, f32 weights, `--lowmem`, 32 threads,
as here; this time on an idle machine and with level compaction `--min-ratio 3`) gave
Q 0.6038 with 33,306 communities, the largest 19.8 M nodes, against 35,682 and 33.4 M here
(`bench/results/tracer/20261125T122609Z-3e764d115d86.jsonl` row 15;
`9f0476a5d069:lab/m1-01-tracer/results/b2_louvain_plain_16G.json`;
`lab/b2-leiden/results/big/friendster_louvain_semiext16g.json`). Both runs are draws from one
distribution, not a difference of flags or limits: § M1-03 (#17). Scaled-down semi-external test (orkut,
limit ≈ edge array): 5.6× slower; below it, 51× slower or OOM. **Semi-external community
detection is not yet a product feature:** aggregation needs a sequential sort/bucket
implementation and the level-1 graph must be budgeted or spilled.
*Corrected 2026-11-25 by § M1-02 (#16, idle, Friendster, async, 1 iteration, 16 threads,
f64 weights, compressed level 0):* the 22.6 GiB need is that
of this lab's member-order aggregation, which holds the level-1 graph in memory. With
sequential aggregation into budgeted buckets and spilled quotient graphs, the same Leiden
runs under 16 GiB in 87.4 s, 1.17× the same algorithm in RAM (74.8 s), and under 8 GiB at
2.34×; 0 disconnected communities
(`bench/results/ooc-leiden/20261125T160906Z-e501e2cf5727.jsonl`,
`…20261125T174959Z-b61036e59740.jsonl`). The orkut figures above are superseded by the
same method: under 447 MiB (50% of the edge array) 3.10× the same algorithm in RAM, not
5.6× or 51×. What remains is the production implementation (#60), not feasibility.

Not done: twitter-sym, directed graphs, deterministic mode at 10^9 edges, quality on
non-social graph families, Miri/TSan on the shared-memory code.

## C — topology storage and compression

Heavily shared machine; 32T rows are official runs under the lock, 6T rows are noisy.

**Codec bake-off (bits/edge incl. index; scan in M edges/s; one pull-PageRank iteration at 32T):**

| graph | codec | bits/edge | scan 1T | scan 32T | PR iter | random list |
|---|---|---|---|---|---|---|
| orkut | raw u32 CSR | 32.8 | 4,715 | 12,734 | 0.026 s | 113 ns |
| orkut | delta + Stream VByte | 16.7 | 1,757 | 9,773 | 0.051 s | 369 ns |
| orkut | BVGraph (webgraph-rs, w7) | 15.4 | 94 | 1,079 | 0.18 s | 1,713 ns |
| twitter-sym | raw | 33.1 | 5,055 | 13,623 | 0.83 s | 93 ns |
| twitter-sym | Stream VByte | 16.1 | 1,756 | 21,688 | 0.85 s | 300 ns |
| twitter-sym | BVGraph w7 | 13.9 | 120 | 990 | 2.9 s | 1,416 ns |
| uk-2005 (web) | raw | 34.7 | 3,843 | 12,347 | 0.128 s | 94 ns |
| uk-2005 | Stream VByte | 11.4 | 1,400 | 21,744 | 0.084 s | 273 ns |
| uk-2005 | BVGraph w7 | 2.1 | 282 | 4,221 | 0.28 s | 768 ns |
| uk-2005 | varint + zstd blocks (6T) | 2.4 | 688 | – | – | 44 µs |

- **Social graphs barely compress** (13.5–16.7 bits/edge whatever the codec, on orkut and
  twitter-sym; *corrected 2026-11-25:* with the same byte codec lj takes 18.1 and Friendster
  23.2 bits/edge, so "16–17 bits/edge on social graphs" does not hold in general — § M1-13,
  `9f0476a5d069:lab/m1-13-compressed/results/encode.jsonl`); Stream VByte
  decodes 9.1–21.9× faster than BV for ~1–2 bits more (sequential scan, 1 and 32 threads;
  5.0–5.2× on uk-2005). **Web graphs need bit-level coding or
  inter-list copying** (2.1–2.4 bits/edge); byte codecs stay ≥ 9.5.
- At 32 threads Stream VByte scans **faster than raw** on twitter-sym (raw hits memory
  bandwidth at ~54 GB/s); PageRank on twitter is the same for raw and byte codecs
  (random gathers dominate). On orkut raw PageRank is 2× faster. *Corrected 2026-11-25:*
  not reproduced. With sequential access decoding batches of lists, orkut PageRank
  (20 iterations, f32, idle) takes 0.27 s compressed vs 0.37 s raw at 16 threads (0.73×)
  and 3.65 vs 3.66 s at 1 thread; decoding list by list costs 1.35× at 1 thread (§ M1-13).
- **Cold from NVMe (6T):** raw ~1.0 G edges/s; Stream VByte 1.24–1.77 G edges/s; BV is
  decode-bound (0.2–0.5). **Under an 8 GB cap on twitter-sym** raw (10 GB) re-reads disk
  every pass (1.2 G e/s) while Stream VByte (4.8 GB) stays resident: 6.4 G e/s, 5.2× faster.
- **Node ordering (orkut, BV bits/arc):** original 15.25; random 20.0; degree 17.75;
  BFS 14.98; flat community id 14.84; **LLP 11.32 (−26%)**, which also makes raw PageRank
  32% faster. A flat community id gains almost nothing; a multi-level lexicographic key is
  needed. Leiden-hierarchy order not tested.
- Gap formats are id-width agnostic (identical bits/edge with ids shifted by 2^33);
  offsets must be u64 or Elias–Fano (0.13–0.16 bits/edge measured).
- webgraph-rs: Apache-2.0 OR MIT since 0.7.0; best on web graphs and for LLP; but
  ~100 M arcs/s per core, four breaking releases in 12 months, and non-optional native
  dependencies that make WASM unlikely. **Recommendation: own codec (~400 lines: Stream
  VByte gaps in node-aligned ~64K-edge blocks + Elias–Fano offsets, 4 KiB-aligned
  sections) as the default storage; webgraph-rs as an optional import/export/archive
  feature.** This overturns the "raw by default, compressed when it does not fit" plan.

Not done: per-list Elias–Fano, SIMD prefix sums, orderings on twitter, io_uring streaming,
cold scans at 32 threads.

---

## Idle-machine re-runs (2026-11-24, nothing else running)

These supersede the shared-machine timings above where they overlap.

**B1 — ingest and kernels**

The ingest rows are the benchmark harness's official idle runs of 2026-11-25
(`bench/results/headline/20261125T101402Z-79634d76b95b.jsonl` = run 1,
`…/20261125T104322Z-79634d76b95b.jsonl` = run 2, `…/20261125T114658Z-0ffe756ac9ac.jsonl`
= the Friendster re-take with one untimed warm-up repetition): `glab`, text → uncompressed
CSR, page cache warm for the text, no `fsync`, 8 GiB memory limit (48 GiB for Friendster),
each repetition a separate process. lj and orkut are the median of 6 repetitions (3 per
run). The lab's values of 2026-11-24 (`79446ebc88b2:lab/b1-core/results/bench/ingest.jsonl`), now
superseded, were one run each, except lj and orkut at 32 threads (best of 3 runs in one
sequence; medians 0.428 / 0.889 s), and are kept in brackets. Its Friendster 32 GB run followed
only the small lj and orkut runs, so it met a rested drive (inferred from the order of
the file, not measured). Kernel rows are the lab's idle re-run of 2026-11-24.

| measurement | idle result |
|---|---|
| lj / orkut text → CSR, 32 threads, 8 GB budget, output memory-mapped | 0.386 s (0.370–0.395) / 0.781 s (0.754–0.806): 90 M / 150 M edges/s (rows 1–6 of runs 1 and 2; lab, best of 3: 0.42 s / 0.89 s) |
| lj / orkut, 1 thread | 1.182 s / 3.965 s (rows 31–36 of runs 1 and 2; lab: 1.22 s / 4.20 s) |
| parse only, 32 threads | 0.0467 s (lj), 0.118 s (orkut) (rows 10–12, 22–24; lab: 0.047 / 0.123 s) |
| from gzip (in-process / pigz pipe) | lj 1.134 / 1.054 s; orkut 3.70 / 3.549 s (rows 13–18, 25–30; lab: lj 1.24 / 1.14 s, orkut 3.93 / 3.66 s) |
| Friendster (1.806 B edges from 31 GiB of text, `O_DIRECT` input, output memory-mapped, 32 threads), 32 GB budget | **sustained** (after an untimed warm-up, back to back): 29.06 s (27.52–29.56, 3 runs), 62 M edges/s, peak RSS 13.3 GiB (re-take, rows 1–3). **Rested drive** (first ingest after a light period): 17.7 s and 19.5 s, 102 / 92 M edges/s (row 37 of runs 1 and 2). Lab single run, on a rested drive (inferred): 21.1 s, 86 M edges/s |
| Friendster, 8 GB budget | **sustained**: 36.97 s (35.06–37.14, 3 runs), 49 M edges/s, peak RSS 3.6 GiB (re-take, rows 4–6); runs 1 and 2 without a warm-up, right after the 32 GB case: 32.6–41.0 s (rows 40–42). Lab single run: 52.4 s (33–45 s in earlier shared runs); the gap to 37.0 s is not explained |

The spread between rested and sustained Friendster ingest is the drive's, not the code's:
see § B1, "Write-heavy ingest is bounded by the drive's sustained write rate".

| measurement | idle result |
|---|---|
| orkut PageRank f32, 20 it. | 3.57 s (1T) → 1.87 → 0.96 → 0.53 → 0.37 (16T) → 0.38 (32T) |
| orkut PageRank f64, 20 it. | 0.43 s (16T) |
| orkut WCC | 81 ms (1T) → 13 ms (16T) |
| orkut BFS | 99 ms (1T) → 22 ms (16T) |
| orkut k-core | 1.35 s (1T) → 0.28 s (8T) → 0.30 (16T) → 0.37 (32T) |
| orkut triangles | 9.24 s (4T) → 1.46 s (32T) |
| u64 vs u32 targets, PageRank f32 | 0.70 s vs 0.375 s (+87%) |
| node order, PageRank f32 | original 0.38, BFS 0.38, degree 0.41, random 0.47 s |
| Friendster PageRank f32 in RAM (mmap) | 3.37 s/iter |
| Friendster PageRank, semi-external, no limit / 8 GB / 2 GB | 3.71 / 3.69 / 3.64 s/iter, RSS 1.35–1.47 GB, 3.9 GB/s read |
| Friendster WCC in RAM / semi-external under 8 GB | 0.34 s / 3.55 s |
| Friendster BFS | 0.34 s |

Scaling on an idle machine is better than the shared runs suggested (PageRank 9.7× at 16
threads on orkut). SMT adds nothing for PageRank, WCC, BFS and k-core, but helps triangle
counting (2.51 s at 16 threads → 1.46 s at 32) and asynchronous community detection on
orkut — not on lj (async Leiden 0.76 → 0.78 s), and deterministic community detection is
slower at 32 threads on both graphs. Leaving
RAM costs ~10% for PageRank and ~10× for WCC (I/O-bound). Ingest timings exclude `fsync`.

**B2 — community detection (wall seconds, best of N)**

| graph | algo, mode | T=1 | T=4 | T=8 | T=16 | T=32 | modularity |
|---|---|---|---|---|---|---|---|
| lj | Leiden async | 6.09 | 1.76 | 1.02 | 0.76 | 0.78 | 0.7497 |
| lj | Leiden det | 9.63 | 3.44 | 2.56 | 2.30 | 2.51 | 0.7480 |
| lj | Louvain async | 3.61 | 0.99 | 0.57 | 0.42 | 0.38 | 0.7483 |
| lj | Louvain det | 4.88 | 1.51 | 1.01 | 0.85 | 0.99 | 0.7453 |
| orkut | Leiden async | 15.47 | 3.73 | 2.09 | 1.43 | 1.24 | 0.6689 |
| orkut | Leiden det | 16.41 | 5.75 | 4.09 | 3.48 | 3.77 | 0.6760 |
| orkut | Louvain async | 10.53 | 2.37 | 1.37 | 0.88 | 0.65 | 0.6726 |
| orkut | Louvain det | 8.86 | 2.49 | 1.51 | 1.20 | 1.13 | 0.6684 |

- Price of determinism at 8 / 16 threads: Leiden 2.0–2.5× / 2.4–3.0×; Louvain 1.1–1.8× /
  1.4–2.0×. The earlier claim "Louvain within 30% up to 8 cores" holds on orkut only.
- Quality mode (3 iterations, 16 threads): async lj 2.00 s Q 0.7647, orkut 3.58 s
  Q 0.6922; deterministic lj 5.06 s Q 0.7651, orkut 7.06 s Q 0.6905, same hash at 16 and
  32 threads.
- Natural (id) order, 16 threads: Leiden lj 0.55 s Q 0.7302; orkut 0.88 s Q 0.6475 —
  block order costs 1.38–1.63× the time; id order is 2.0–2.1 points worse at one
  iteration (3.5–4.5 points against three iterations). One iteration is 2.7% (lj) and
  3.2–3.4% (orkut) below the best reference.
- GVE timings printed during this script were taken while it still shared the machine;
  the clean GVE numbers are in the baseline table below.

**A — reference tools on the same idle machine** (pinned: NetworKit 11.3, python-igraph 1.0.0,
scipy 1.18.1, rustworkx 0.18.1, DuckDB 2.0.1, GVE from puzzlef). Graphs were
built from the same CSR arrays; modularity computed by one routine. GVE times exclude loading.

| tool (threads) | task | lj | orkut |
|---|---|---|---|
| NetworKit (32) | build graph from arrays | 7.8 s | 29.0 s |
| NetworKit (32) | PageRank, 20 iterations | 1.40 s | 2.79 s |
| NetworKit (32) | parallel components | 0.17 s | 0.25 s |
| NetworKit (32) | k-core | 0.26 s | 1.23 s |
| NetworKit (32) | BFS from the hub (sequential in NetworKit) | 0.85 s | 1.38 s |
| NetworKit (32) | local clustering coefficient, non-turbo (not a plain triangle count) | 4.8 s | 24.0 s |
| NetworKit (32) | PLM | 4.9 s, Q 0.7485 | 6.6 s, Q 0.6731 |
| NetworKit (32) | PLM + refine | 7.6 s, Q 0.7635 | 10.0 s, Q 0.6864 |
| NetworKit (32) | ParallelLeiden | 6.0 s, Q 0.7688 | 9.4 s, Q 0.6720 (0.6882 at 1 thread) |
| igraph (1) | PageRank / components | 11.1 s / 1.04 s | 32.0 s / 1.71 s |
| igraph (1) | multilevel (Louvain) | 146 s, Q 0.7493 | 460 s, Q 0.6746 |
| igraph (1) | Leiden, 2 iterations | 41.9 s, Q 0.7695 | 126 s, Q 0.6924 |
| scipy (1) | PageRank 20 it. / components | 3.3 s / 1.45 s | 7.8 s / 3.70 s |
| rustworkx (1) | build / components / k-core | 10.5 s / 3.7 s / 16.2 s | – |
| GVE-Louvain (32) | communities | 0.82 s, Q 0.7218 | 1.70 s, Q 0.6606 |
| GVE-Leiden (32) | communities | 1.02 s, Q 0.7223 | 1.45 s, Q 0.6636 |
| DuckDB (32) | CSV → relabeled, symmetric, sorted adjacency in Parquet | 1.91 s | 5.37 s |

Peak RSS: NetworKit 2.1 / 6.5 GiB before community detection (up to 9.8 GiB during it);
igraph 6.9 / 23.1 GiB (`ru_maxrss`, recorded in MiB).

**What the comparison says (lab prototype, idle machine)**

- Ingest: 0.386 s / 0.781 s (harness medians, 2026-11-25; the lab's single runs: 0.42 s /
  0.89 s) against DuckDB's 1.91 s / 5.37 s (4.9–6.9×). DuckDB runs general SQL
  and writes compressed Parquet, so this bounds the gain rather than declaring a winner.
- Kernels on orkut against NetworKit at its best thread count: PageRank in f64 0.43 vs 2.79 s
  (6.5×; 0.37 s in f32), components 13 vs 247 ms (19×), k-core 0.28 vs 1.23 s (4.4×).
  Triangle counting has no like-for-like reference here: the NetworKit row is its local
  clustering coefficient in non-turbo mode. All lab kernels ran on uncompressed arrays
  (for the same kernels on the compressed default, see § M1-13: orkut, 16 threads, PageRank
  f64 0.31 s, components 17 ms, k-core 0.22–0.36 s).
- Communities against GVE: Leiden 0.76 vs 1.02 s on lj (+2.7 modularity points) and
  1.24–1.43 vs 1.45 s on orkut (+0.5); Louvain 0.38 vs 0.82 s and 0.65 vs 1.70 s.
- Communities against the quality leaders: three-iteration Leiden reaches Q 0.7647 in 2.0 s on
  lj (NetworKit ParallelLeiden 0.7688 in 6.0 s; igraph Leiden 0.7695 in 41.9 s) and Q 0.6922 in
  3.6 s on orkut (igraph 0.6924 in 126 s; NetworKit 0.6720–0.6882).

---

## M1-13 — the default storage end to end (#118; 2026-11-25, idle machine)

**Question.** D4 makes compressed adjacency the default storage, but every kernel,
community and point-query number above was taken on uncompressed arrays, and the
compressed form had been measured only for scans and one PageRank iteration, on a shared
machine. What do the headline numbers become on the default format, and when should the
planner decode it to raw arrays?

**Setup.** Code: `79446ebc88b2:lab/m1-13-compressed/` (`bench.sh`, `summarize.py`); raw
results: `9f0476a5d069:lab/m1-13-compressed/results/`;
every table below is in `results/summary.txt` (section numbers given), every row in
`results/*.jsonl`, keyed by graph, algorithm, threads and configuration.

- *Format measured:* per node `[degree LEB128][Stream VByte of zigzag(first − v), then
  gaps − 1]` (byte-identical to lab C's Stream VByte records), node-aligned blocks of about
  64K entries, Elias–Fano over the n + 1 per-node byte offsets. All six stores (lj, orkut,
  twitter-sym, Friendster, twitter-2010 out and in) decode to the input arrays on every
  access path with all three decoders (`verify.jsonl`); kernel outputs (PageRank to 1e-9),
  query answers and deterministic-Leiden hashes are identical in every configuration.
- *Like for like:* one binary (commit `5c4f94f`, `target-cpu=native`), the same kernels,
  precision and thread count in three configurations: **A** raw arrays; **B** compressed,
  decoded on the fly; **C** compressed on disk with a raw copy decoded into RAM at open.
  Graph in anonymous memory unless a row says mmap; warm; kernel time only (open and decode
  reported separately); best of 3 unless noted. 1 and 16 threads.
- *Graphs:* lj, orkut, twitter-sym (2.41 B entries), Friendster (3.61 B entries);
  twitter-2010 directed with in-adjacency for point queries.
- *Idle evidence:* recorded run 03:40–06:33 (`results/logs/bench_run.log`). At the start
  of each of the 13 stages (`stages.jsonl`) the 1-minute load average was 0.99–2.99 and
  MemAvailable 58.8–59.5 GiB. Before every row, CPUs used by other processes over 0.5 s
  (`busy_cpus_before`, gate 0.5) were at most 0.48 over 557 rows, and
  `mem_available_gb_before` at least 57.3 GiB. The per-row load average reaches 24 from
  the experiment's own previous run, which is why the gate counts foreign CPU only. The
  `perf.jsonl` rows and the `baseline_f1_*.json` files were gated but do not carry the
  gate values. Two earlier attempts were discarded whole (experimenter's report on PR 133;
  their rows are not in the repository), one of them because a single-threaded job of
  another session skewed these kernels by 10–42% (`bench.sh` says 10–40%).
- *Baselines:* the lab prototypes re-run unchanged (summary § 10, `baseline_b1.jsonl`,
  `baseline_b2.jsonl`, `baseline_f1_*.json`) reproduce the idle re-runs above within 5%
  except orkut k-core at 16 threads (0.361 vs 0.30 s, +20%), orkut BFS at 16 threads
  (19.3 vs 22 ms, −12%) and orkut PageRank f32 at 1 thread (3.75 vs 3.57 s, +5.1%); B2
  within 7%; F1 is 1.5–2.8× faster than its shared-machine figures (corrected in § F1).
  Configuration A agrees with the lab binaries within 3% for kernels and Leiden; for point
  queries this harness is leaner (degree p50 0.02 vs 0.10 µs on lj, cause not isolated),
  so every A/B comparison below is inside this harness.

**Size and encode** (summary § 1, `encode.jsonl`; encode from an in-memory raw CSR, input
and output held in RAM; write includes `fsync`):

| graph | bits/edge (data + offsets) | raw | encode 16T | encode 1T | write + fsync |
|---|---|---|---|---|---|
| lj | 18.11 (17.69 + 0.41) | 35.7 | 0.064 s | 0.49 s | 0.11 s |
| orkut | 16.66 (16.54 + 0.12) | 32.8 | 0.168 s | 1.35 s | 0.31 s |
| twitter-sym | 16.11 (15.95 + 0.15) | 33.1 | 1.55 s | 14.7 s | 2.39 s |
| Friendster | 23.19 (23.02 + 0.17) | 33.2 | 3.41 s | 74.7 s (not trusted) | 4.77 s |
| twitter-2010 out / in | 16.54 / 15.94 | 33.8 | 0.93 / 0.99 s | – | 1.69 / 1.62 s |

"Bits/edge" is per stored entry (each undirected edge is stored twice). Friendster's ids
have no locality; it is the one social graph here above 18.1.

**Open** (summary § 5, `open.jsonl`; 16 threads; seconds, best of 3 warm, 2 cold):

| graph | A: read raw into RAM, warm / cold | B: open, warm heap / mmap / cold | C: open + decode, warm heap / mmap / cold | raw copy |
|---|---|---|---|---|
| lj | 0.024 / 0.058 | 0.012 / 0.010 / 0.029 | 0.038 / 0.034 / 0.055 | 0.29 GiB |
| orkut | 0.073 / 0.174 | 0.032 / 0.021 / 0.074 | 0.098 / 0.086 / 0.140 | 0.90 GiB |
| twitter-sym | 0.73 / 1.74 | 0.32 / 0.19 / 0.72 | 1.02 / 0.82 / 1.36 | 9.27 GiB |
| Friendster | 1.04 / 2.55 | 0.70 / 0.41 / 1.53 | 1.68 / 1.47 / 2.55 | 13.95 GiB |

The decode step alone at 16 threads, warm: 0.023–0.024 s (lj), 0.060–0.061 s (orkut),
0.60–0.68 s (twitter-sym), 0.92–0.99 s (Friendster), 2.9–4.0 G entries/s; at 1 thread
1.0–1.6 G entries/s. The raw copy costs 4 bytes per entry plus 8 per node of anonymous
memory. Cold, opening Friendster as C costs the same as reading the raw files (2.55 s both).

**Kernels** (summary § 2, `kernels.jsonl`, `kernels_big.jsonl`; seconds, A raw → B
compressed, ratio B/A; f32 and f64 are the PageRank state precision):

| kernel | T | lj | orkut | twitter-sym | Friendster |
|---|---|---|---|---|---|
| PageRank f32 ×20 | 1 | 1.40 → 1.95 (1.40) | 3.66 → 3.65 (1.00) | 94.9 → 105 (1.11; 1 rep) | not run |
| | 16 | 0.152 → 0.144 (0.95) | 0.366 → 0.266 (0.73) | 15.4 → 14.8 (0.96) | 67.2 → 63.9 (0.95; 2 reps) |
| PageRank f64 ×20 | 1 | 2.00 → 2.47 (1.24) | 4.32 → 4.11 (0.95) | 107 → 117 (1.09; 1 rep) | not run |
| | 16 | 0.211 → 0.193 (0.91) | 0.421 → 0.311 (0.74) | 19.3 → 18.8 (0.97) | 75.5 → 72.8 (0.96; 2 reps) |
| WCC (Afforest) | 1 | 0.059 → 0.056 (0.96) | 0.080 → 0.077 (0.96) | 1.99 → 2.48 (1.25) | 3.33 → 5.24 (1.57) |
| | 16 | 0.0107 → 0.0094 (0.88) | 0.0120 → 0.0172 (1.43) | 0.209 → 0.209 (1.00) | 0.365 → 0.497 (1.36) |
| BFS (direction-optimizing) | 1 | 0.073 → 0.136 (1.86) | 0.096 → 0.196 (2.04) | 1.11 → 1.97 (1.78) | 3.14 → 5.79 (1.85) |
| | 16 | 0.0152 → 0.0181 (1.20) | 0.0190 → 0.0280 (1.48) | 0.187 → 0.284 (1.52) | 0.356 → 0.508 (1.43) |
| k-core (PKC) | 1 | 0.569 → 0.580 (1.02) | 1.33 → 1.28 (0.96) | 16.1 → 16.7 (1.04) | not run |
| | 16 | 0.111 → 0.121 (1.09) | 0.22–0.36 in A, B and C (not trusted) | 5.26 → 5.50 (1.05) | 8.74 → 7.65 (0.88) |
| triangles, forward lists raw | 1 | 4.05 → 4.09 (1.01) | 33.1 → 33.5 (1.01) | not run | not run |
| | 16 | 0.294 → 0.290 (0.98) | 2.39 → 2.39 (1.00) | 69.8 → 69.4 (0.99; 1 rep) | 75.8 → 67.5 (0.89; 1 rep) |
| triangles, forward lists compressed | 16 | 0.324 → 0.328 (1.01) | 2.38 → 2.41 (1.01) | 78.2 → 78.4 (1.00; 1 rep) | 84.4 → 78.1 (0.92; 1 rep) |

- Ranges over the four graphs at 16 threads: PageRank 0.73–0.97 (both precisions), WCC
  0.88–1.43, BFS 1.20–1.52, k-core 0.88–1.09 (orkut excluded), triangles 0.89–1.01. At
  1 thread: PageRank 0.95–1.11 on orkut and twitter-sym, 1.24–1.40 on lj; WCC 0.96–1.57;
  BFS 1.78–2.04; triangles 1.00–1.03 (lj, orkut).
- C (raw copy decoded at open) is within 0.97–1.03× of A wherever it was run, except lj WCC
  at 1 thread (0.88×, faster), lj k-core at 16 threads (1.06×) and k-core on orkut at
  16 threads (noise, below).
- Triangle counting never reads the input at random: the lab kernel builds its own
  degree-oriented forward adjacency, so B costs two sequential decode passes. Keeping the
  forward lists compressed as well costs 1.00–1.12× with raw input and 1.01–1.16× with
  compressed input, and stores them in 17.6–25.4 bits per undirected edge instead of 32
  (`result.forward_bits_per_undirected_edge`). Counting without a derived adjacency is
  2.1× slower on orkut (5.14–5.33 s vs 2.39 s; `ablation.jsonl`, label `tc-naive`) and
  is not viable on twitter-sym (sum of degree² 2.5 × 10^14). At 32 threads orkut triangles
  take 1.44 s in A and in B (label `smt`).

**Leiden, 1 iteration** (summary § 3, `leiden.jsonl`, `leiden_big.jsonl`; seconds, graph
in heap; Q is the modularity of the best run):

| graph | mode | T | A raw | B compressed | B/A | Q (A / B) |
|---|---|---|---|---|---|---|
| lj | async | 1 / 16 | 5.97 / 0.764 | 6.54 / 0.792 | 1.09 / 1.04 | 0.7495 / 0.7495 (1T); 0.7496 / 0.7489 (16T) |
| lj | det | 1 / 16 | 9.47 / 2.31 | 10.1 / 2.29 | 1.06 / 0.99 | 0.7480 both |
| orkut | async | 1 / 16 | 14.3 / 1.41 | 15.4 / 1.47 | 1.07 / 1.04 | 0.6836 / 0.6836 (1T); 0.6813 / 0.6811 (16T) |
| orkut | det | 1 / 16 | 15.6 / 3.48 | 16.6 / 3.50 | 1.06 / 1.00 | 0.6760 both |
| twitter-sym | async | 16 | 29.1 (2 reps) | 29.2 (2 reps) | 1.01 | 0.4662 / 0.4626 |
| twitter-sym | det | 16 | 59.1 (1 rep) | 60.0 (1 rep) | 1.02 | 0.4790 both |
| Friendster | async | 16 | 82.4 (1 rep) | 82.0 (1 rep) | 0.995 | 0.6050 / 0.6008 |

Deterministic hashes are identical across raw, compressed, decoded, heap and mmap on every
graph run. C equals A (0.98–1.03×); the graph mmapped instead of in heap changes B by −4%
to +5% (lj, orkut). Only level 0 is compressed; the quotient graphs are the kernel's own raw arrays.
Leiden at 1 thread on twitter-sym and Friendster, and deterministic Leiden on Friendster,
were not run.

**Point queries** (summary § 4, `pq.jsonl`; warm, single thread, in-process, per-query
timer inside, graph in heap; 100,000 inputs for degree, neighbours and common neighbours,
10,000 for the rest; p50 in µs, A → B; in brackets the timer-free mean of the same queries
timed as one batch, which is the figure to use below ~0.2 µs, where p50 moves in 10 ns
steps):

| query | lj | orkut | twitter-sym | Friendster | twitter-2010 directed |
|---|---|---|---|---|---|
| degree | 0.02 → 0.04 [0.002 → 0.012] | 0.02 → 0.04 [0.001 → 0.013] | 0.09 → 0.18 [0.003 → 0.041] | 0.09 → 0.19 [0.003 → 0.049] | 0.09 → 0.20 [0.004 → 0.041] |
| neighbours | 0.03 → 0.06 [0.016 → 0.041] | 0.12 → 0.14 [0.045 → 0.116] | 0.11 → 0.19 [0.040 → 0.146] | 0.12 → 0.21 [0.046 → 0.159] | 0.11 → 0.17 [0.027 → 0.111] |
| common neighbours | 0.22 → 0.20 | 0.46 → 0.52 | 0.42 → 0.66 | 0.50 → 0.71 | 0.34 → 0.52 |
| 2-hop count | 1.84 → 1.82 | 32.4 → 32.5 | 668 → 753 | 14.1 → 16.2 | 4.44 → 5.99 |
| 3-hop, 10k budget | 37.9 → 40.9 | 48.0 → 50.8 | 34.8 → 72.6 | 35.7 → 41.0 | 35.9 → 46.5 |
| bidirectional BFS | 128 → 161 | 341 → 450 | 2,982 → 3,361 | 1,653 → 2,334 | 465 → 562 |

- *Note 2026-12:* these are single-thread latencies. At the query level ADR 0004 names
  (neighbour throughput at 16 threads) the review measured compressed at 1.06× raw on
  orkut and 0.98× on twitter-sym; the 2.1–2.5× of #307 did not reproduce (§ Review
  2026-12, row N1).
- Neighbour lookups cost +0.02–0.11 µs per call on the batch means (2.5–4.2×); bidirectional
  BFS p50 1.13–1.41×; 2-hop count p50 0.99–1.35×; 3-hop with a 10k budget p50 1.06–1.30×
  except twitter-sym, 2.1× at p50 and 2.7× at p95 (twitter-2010 directed: 3.1× at p95).
  The budgeted query stops after 10,000 nodes, but the compressed path decodes a hub's whole
  list before it looks at the first neighbour; the format allows prefix decode, the query
  does not use it (not fixed, not measured).
- Tails are in summary § 4 (p95 / p99); for example twitter-sym common neighbours p99 is
  1,397 → 1,556 µs.
- With the graph mmapped (4 KiB pages) both sides are slower (neighbour batch means
  +16–43%); bidirectional BFS p50 is then 1.09–1.50×. C equals A on lj and orkut, the only
  graphs where it was run.
- Idle, the shortest path between two nodes takes 0.13–0.14 ms on lj on raw arrays and
  0.16–0.17 ms on the default storage (heap / mmap), 0.44–0.47 and 0.56–0.59 ms on
  twitter-2010 directed.

**Memory** (kernels at 16 threads; `rss_anon_gb` = anonymous memory at the end of the
kernel, i.e. graph plus leftovers; `peak_rss_gb` = high-water mark, anonymous plus
file-backed):

| graph, kernel | A raw: anon / peak | B compressed: anon / peak | C decoded: anon / peak |
|---|---|---|---|
| orkut, PageRank f32 | 0.91 / 0.94 GiB | 0.46 / 0.50 | 0.90 / 1.35 |
| twitter-sym, PageRank f32 | 9.27 / 9.74 | 4.77 / 5.24 | 9.27 / 13.79 |
| Friendster, PageRank f32 | 13.95 / 14.68 | 9.76 / 10.50 | 13.98 / 23.71 (BFS row) |
| Friendster, triangles (forward lists raw) | 13.95 / 21.41 | 9.76 / 17.23 | – |

C's peak includes the compressed bytes held in the heap during decode; with the store
mmapped they are file-backed and evictable. Leiden's sampled anonymous peak at 16 threads,
graph in heap: twitter-sym 25.0 GiB (A) vs 21.0 (B); Friendster 37.0 vs 34.3. Subtracting
the graph (arithmetic), Leiden's own memory on Friendster is 23.1–24.5 GiB in both: only the
level-0 graph shrinks. **Compression does not bring Friendster Leiden under 16 GiB.**

**Under a hard memory limit** (summary § 8, `capped.jsonl`; 16 threads, files evicted
first, plain mmap without pre-fault, `MemorySwapMax=0`, best of 2 with the first repetition
cold; PageRank f32 with 5 iterations including the initial degree pass):

| case | A raw | B compressed | C decoded |
|---|---|---|---|
| twitter-sym, 8 GB: PageRank | 7.22 s | 3.84 s (1.9× faster) | killed (exit 137) |
| twitter-sym, 8 GB: WCC / BFS | 0.275 / 0.193 s | 0.210 / 0.287 s | – |
| Friendster, 12 GB: PageRank | 19.4 s | 16.3 s (1.2× faster) | killed (exit 137) |
| Friendster, 12 GB: WCC / BFS | 2.63 / 4.59 s | 0.491 / 0.519 s (5.4× / 8.8× faster) | – |
| Friendster, 2 GB: PageRank (1 rep) | 22.1 s (4.42 s/iter) | 21.6 s (4.31 s/iter) | – |

- When the raw arrays do not fit and the compressed store does, compressed is faster for
  PageRank (1.2–1.9×) and for WCC and BFS on Friendster (5.4–8.8×). BFS on twitter-sym is
  the exception (1.5× slower compressed): it touches a small share of the entries, which
  stay resident even for raw.
- **Under 2 GB, plain mmap gives the format no gain on Friendster.** 4.31 s/iteration
  against 3.19 in RAM on the same format is 1.35×; raw 4.42 against 3.36 is 1.32×
  (arithmetic: a 5-iteration capped run that includes the initial degree pass, against
  20 iterations in RAM). For comparison, the B1 raw-format streaming reader gave 3.64 against
  3.37 s/iteration (1.08×, 32 threads, idle re-runs above). There is no streaming reader for
  the compressed format yet.

**Ablations that explain the result** (summary §§ 6, 7 and 9; `ablation.jsonl`,
`scan.jsonl`, `perf.jsonl`):

- *Batch vs list-by-list decode is the largest effect.* Decoding list by list, interleaved
  with the kernel body, makes orkut PageRank f32 4.92 s at 1 thread and 0.367 s at 16;
  decoding a batch of 8,192 entries first gives 3.65 and 0.266 (1.35× and 1.38×). On lj
  (short lists) batching does not help at 1 thread (1.86 s list by list vs 1.95). perf,
  orkut PageRank f32, 1 thread, whole process: raw 45 G instructions at IPC 0.71 (63 G
  cycles); batched 125 G at IPC 2.08 (60 G cycles); list by list 117 G at IPC 1.40 (83 G
  cycles). Raw waits on memory and the decode fits in the wait; interleaving costs cycles
  without adding instructions, which is consistent with fewer overlapping cache misses
  (not measured directly).
- *Why 16-thread PageRank is faster compressed on orkut:* raw runs at IPC 0.49 and 309 G
  cycles, compressed at 1.97 and 212 G. A raw scan tops out at 12.4–13.7 G entries/s on
  the four graphs at 16 threads (49.6–54.9 GB/s of 4-byte targets, arithmetic); the
  compressed scan with the default decoder and 8,192-entry batches reaches 14.9–27.5 (lj
  14.9, Friendster 17.9, twitter-sym 26.4, orkut 27.5). At 1 thread the compressed scan is
  2.2–2.5× slower. On twitter-sym PageRank the gathers dominate (IPC 0.13 raw vs 0.37,
  cycles within 5%), so it is a tie.
- *Per-node vs block offsets.* With a block directory only, random access to one list costs
  10–33 µs instead of 87–217 ns (1 thread; raw 33–62 ns); orkut BFS at 16 threads takes
  2.24 s instead of 0.028; bidirectional BFS p50 31.8 ms. Per-node offsets are required.
- *Entry-offset index.* An Elias–Fano index of entry offsets (0.11–0.35 bits/edge,
  `verify.jsonl` `degree_index.bits_per_edge`) makes degree a lookup without touching the
  data: BFS at 16 threads becomes 1.01× of raw on orkut, 0.99× on twitter-sym, 1.07× on lj,
  1.22× on Friendster; at 1 thread it stays 1.56–1.75× (lj, orkut). It did not measurably
  improve bidirectional BFS p50 (one repetition, mixed sign). Keeping the degree in the
  traversal state instead (`bfs-ds`): 1.15–1.25× at 16 threads on lj, orkut and
  twitter-sym, no gain on Friendster (1.43×).
- *BFS is instruction-bound:* orkut, 1 thread, 38.8 → 76.0 G instructions and 21.5 →
  43.6 G cycles at about the same IPC. Likely causes (not separated): whole-list decode where
  raw stops at the first hit, a degree lookup per discovered node (17–64 ns against 4–6 ns
  raw), a header pass to find the source.
- *WCC slowdown grows with graph size* (1 thread: 0.96× on lj and orkut, 1.25× twitter-sym,
  1.57× Friendster), although perf on orkut shows 2.8× the instructions in fewer cycles.
  Hypothesis, not tested: the per-node prefix decode reduces overlapping misses once the
  label array leaves the cache. A batched prefix decode is written and unit-tested in the
  lab but was not measured.
- *Decoder:* lab C's decoder is 1.17–1.25× slower than the default on PageRank at 1 thread
  (orkut f32 4.57 vs 3.65 s). On short-list graphs a per-list cost remains: lj PageRank at
  1 thread is 1.24–1.40× with every decoder and batch size (one loop exit per list is the
  likely cause, not proven).
- *Record check* (run later than this section, by `af90ff49ec6f:lab/m2-03-codec` on a shared machine):
  a decoder that checks that every record ends where the index says, not only the batch's
  end, walks the second Elias–Fano sequence: lj 1.28 → 1.10 and orkut 2.37 → 2.17 G
  entries/s (exploratory, interleaved; `af90ff49ec6f:lab/m2-03-codec/results/record-check.jsonl`).
  Keeping the Elias–Fano iteration out of the decode loop makes the scan faster (an
  estimate: no result file).
- k-core, triangles and Leiden at 1 thread on orkut / lj: +20–32% instructions, cycles
  within −4% to +8%. perf counters are whole-process user space (graph loading included),
  multiplexed.

**The planner rule that follows.** Let R = raw bytes (4 per entry + 8 per node), Z =
compressed bytes (0.49–0.70 R measured), S = the kernel's own state, M = the budget.

1. **Z + S ≤ M: run on the compressed store, decoded on the fly, for every kernel.**
   Scans (PageRank, k-core initialisation, the triangle build, WCC sampling) decode batches
   and never decode to raw; heavy random access (k-core peeling, Leiden, triangles on
   derived forward lists) runs on the fly at 0.88–1.09× of raw at 16 threads; a single
   traversal (BFS 0.018–0.51 s at 16 threads compressed) is cheaper than decoding the whole
   graph (0.02–0.99 s).
2. **Build the raw decode cache only if all three hold:** R + S ≤ M with headroom; the
   session repeats traversals or point lookups; the expected saving exceeds the decode time.
   Break-even, arithmetic on measured values (16-thread warm decode time ÷ per-operation
   difference B − A; BFS at 16 threads, queries at 1 thread):
   - orkut (decode 0.060–0.061 s, +0.90 GiB): about 7 BFS runs; about 280 shortest-path
     queries from the mean difference (560 from the p50 difference); about 0.85 M neighbour
     lookups;
   - twitter-sym (0.60–0.68 s, +9.27 GiB): 6–7 BFS runs; 400–460 shortest-path queries
     (1,600–1,800 from p50); 5.6–6.4 M neighbour lookups;
   - Friendster (0.92–0.99 s, +13.95 GiB): about 6 BFS runs; 900–970 shortest-path queries
     (1,350–1,450 from p50); 8.2–8.7 M neighbour lookups.
   These are not measured sessions; a session's total cost follows the mean, not the p50.
   Never build it for PageRank, WCC, k-core, triangles or Leiden.
3. **Z + S ≤ M < R + S: compressed only.** Raw through mmap is slower for scanning kernels
   (PageRank 1.2–1.9×, WCC 1.3–5.4×) and decoding to raw is killed.
4. **Z + S > M: out of core.** Plain mmap of the compressed store gains nothing on
   Friendster under 2 GB; this regime needs a streaming reader for the format (#46).

**Conditions on D4** (ADR 0004): per-node Elias–Fano offsets, not block offsets; batched
sequential decode in the edge-map framework; prefix decode for budgeted queries; an
Elias–Fano index of entry offsets in the format; the raw decode cache as a planner tier
with the break-even above. Open format question: per-list framing costs short-list graphs
1.24–1.40× on single-thread PageRank; a block-framed stream would remove the per-list branch
but complicate random access (not tested).

**Not measured, not trusted.**

- *Not run* (time): PageRank, k-core and triangles at 1 thread on Friendster; triangles at
  1 thread on twitter-sym; Leiden at 1 thread on twitter-sym and Friendster; deterministic
  Leiden on Friendster; configuration C on the big graphs beyond the rows shown (and for
  point queries beyond lj and orkut).
- *Not measured:* point-query throughput at 16 threads (ADR 0004's criterion names 16
  threads; this run measured single-thread latency, as the issue asked); a streaming or
  semi-external reader on the compressed format; ingest writing the format directly, with
  or without `fsync`; an encoder under a memory budget; weighted or directed kernels; web
  graphs; prefix decode for budgeted queries; batched prefix decode for WCC.
- *Not trusted:* k-core at 16 threads on orkut (0.22–0.36 s in A, B and C alike; the
  ratio is meaningless); the one-repetition rows (Friendster and twitter-sym triangles,
  twitter-sym PageRank at 1 thread, twitter-sym deterministic and Friendster Leiden,
  Friendster under 2 GB); Friendster encode at 1 thread (74.7 s with `busy_cpus_before`
  0.36; a discarded run gave 49.2 s); point-query p50 below ~0.2 µs (use the batch means);
  the entry-offset-index point-query rows (one repetition, mixed sign).
- *Machine state:* one foreign single-threaded job skewed these kernels by 10–42% in a
  discarded attempt; 1-thread and bandwidth-bound runs are the most sensitive, which is why
  the gate counts foreign CPU before every row.
- Every "why" beyond the perf counters is inference.

## M1-01 — tracer bullet: Friendster text to map under 16 GiB (#15; 2026-11-25, idle machine)

**Question.** Does the chain text → CSR → communities → hierarchy → layout → tiles → viewer
complete on com-Friendster (65.6 M nodes, 1.8 B edges) inside a hard 16 GiB limit, and what
does each stage cost? **No.** Under 56 GiB it completes, but only with the map-shaped
Louvain hierarchy: the map-shaped Leiden is killed at 56 GiB too.

**Setup.** One official run of `79446ebc88b2:bench/specs/tracer.toml` through the benchmark harness,
revision `3e764d1`, 2026-11-25 12:26–14:36 UTC:
`bench/results/tracer/20261125T122609Z-3e764d115d86.jsonl` ("row N" below is line N of
that file). The gate saw a 1-minute load of 0.85 and 59.2 GiB available; other processes
used at most 0.40 cores during any row (gate 0.5); the per-row load average of 12–32 at
start is the run's own previous stage. Verification, screenshots, the lab tools' own
reports and the failure logs are in `9f0476a5d069:lab/m1-01-tracer/results/`; bare file names below are
relative to it.

- *Tools:* the lab binaries glued by `79446ebc88b2:lab/m1-01-tracer/tracer.py`, no new algorithms: glab
  ingest; b2 Leiden or Louvain, async, 1 iteration, f32 quotient weights, `--lowmem
  --no-populate`, CSR memory-mapped; gmap layout and tiles; the lab viewer in headless
  Chromium on the RTX 4090 through ANGLE, 1600×1000.
- *Conditions:* 32 threads (viewer 1); inputs evicted from the page cache before each stage;
  uncompressed CSR (`glab-csr-v0`); no `fsync`. Each stage in its own scope with
  `MemoryMax=16G` and again with `56G`, `MemorySwapMax=0`.
- *Map-shaped* is experiment E's hierarchy setting, `--cap 64 --max-passes 20 --min-ratio 3`
  (fan-out cap 64, levels kept only if they shrink 3×); *plain* is `--min-ratio 3` alone.
- *Numbers:* times are the harness's primary metric (the tool's own seconds), median of the
  repetitions shown. "anon" is the sampled anonymous peak of the scope. The cgroup peak
  (`memory.peak`, page cache included) reads 16.0 or 56.0 GiB whenever a stage sits at its
  limit, so it is given only where it is lower. Memory in GiB, disk in GB (10^9).

| stage | 16 GiB | 56 GiB |
|---|---|---|
| ingest, text | budget 8 GB: ok, 52.3 s (51.9–59.1, 3 reps after a warm-up), anon 3.6 GiB, disk peak 40.4 GB, CSR 15.5 GB (rows 1–3) | budget 32 GB: ok, 30.7 s (27.5–32.6), cgroup peak 28.0 GiB, anon 13.2 GiB, disk peak 30.1 GB (rows 4–6) |
| ingest from .gz (pigz pipe) | budget 8 GB: ok, 103.8 s (102.7–105.0, 2 reps), anon 3.6 GiB (rows 7–8) | not run |
| Leiden, map-shaped | killed at 460.5 s in pass-0 aggregation, anon 15.9 GiB, 1.80 TB read (row 9) | killed in the warm-up at 117.3 s, after pass 4, anon 55.8 GiB (row 10 only says "failed"; the measurement is in `logs/communities-leiden-56G.warmup1.measure.json`) |
| Louvain, map-shaped | killed at 648.7 and 648.2 s (2 of 2) in pass-0 aggregation, anon 15.9 GiB, 2.72–2.74 TB read (rows 11–12) | ok, 110.7 s (110.6–110.8, 2 reps), anon 42.9 GiB (b2's own 28.3 GiB before the hierarchy write), 42.5 GB written, Q 0.5771 and 0.5757 (80 and 52 top communities; the chain used the second) (rows 13–14) |
| Louvain, plain | ok, 115.1 s, anon 4.2 GiB, 0.46 GB written, Q 0.6038, 33,306 communities, fan-out up to 18.7 M (row 15) | not run |
| layout, plain-Louvain hierarchy | killed: graph in heap at 27.0 s (row 16); graph mmapped at 74.1 s, during depth 3 (row 17) | killed at 93.2 and 89.1 s during depth 3, anon 55.8 GiB (rows 20–21) |
| layout, map-shaped Louvain hierarchy | graph in heap: killed at 15.7 s (row 18); graph mmapped: ok, 405.1 s, anon 3.7 GiB, 733 GB read, 1.99 GB written (row 19) | ok, 69.6 s (69.5–69.8, 2 reps), cgroup peak 33.3 GiB, anon 17.7 GiB, 1.99 GB (rows 22–23) |
| tiles, same hierarchy | graph in heap: killed at 13.2 s (row 26); graph mmapped: cut by the 60-minute timeout after zoom levels 0–10 of 0–11, anon 13.9 GiB (row 27) | ok, 244.5 s (1 rep after a warm-up), cgroup peak 51.7 GiB, anon 29.1 GiB, 6.84 GB file, 847,925 tiles, zmax 11 (row 29) |
| tiles and viewer, plain-Louvain chain | no input, no layout exists (rows 24, 25, 30) | no input (row 28) |
| viewer, on the 56 GiB tile file | ok, 18.2 s, anon 1.9 GiB; first view 163,184 B in 18 requests; session 5,624,158 B in 577 requests; cold search 289,056 B in 2 requests (row 31) | – |

Verification (`9f0476a5d069:lab/m1-01-tracer/results/verify_friendster.json`): the three ingest outputs
(8 GB text, 8 GB gzip, 32 GB text) are byte-identical to the reference CSR
`data/csr/friendster`. On Friendster, byte identity between the graph in the heap and
memory-mapped is shown for the layout only (16 GiB mmap against 56 GiB heap, same SHA-256 of
positions and tree nodes). Only one tile file exists (the 16 GiB one did not finish), so
the file's "identical across variants" for tiles compared it with nothing. The independent
review of the lab PR (#138) found layout and tile file byte-identical between heap and mmap
on lj (map-shaped Louvain, 8 threads), not on Friendster.

- **The 16 GiB claim fails at community detection.** Leiden and the map-shaped Louvain are
  killed in the first aggregation, after the local moves (and Leiden's refinement) have
  finished: Leiden's pass 0 took 65.6 M nodes to 20.9 M communities in 37.8 s of moves and
  6.3 s of refinement, Louvain's to 10.5 M
  (`logs/communities-leiden-16g__graph-friendster__t32.rep1.err.tail`,
  `logs/communities-louvain__graph-friendster__limit-16G__t32.rep1.err.tail`). Anonymous
  memory reached the limit while the 15 GB mapped graph was being re-read: 1.80 TB read by
  Leiden, 2.72–2.74 TB by Louvain (rows 9, 11–12). Leiden's level-1 quotient graph alone is
  about 22 GB (arithmetic: 2.77 B entries × 8 B, from the 56 GiB warm-up log).
  *Addressed in the lab, 2026-11-25 (§ M1-02, #16; Friendster, async, 1 iteration, 16
  threads, compressed level 0, not b2's raw CSR at 32 threads):* with sequential
  aggregation and quotient graphs spilled as compressed stores, Leiden completes under
  16 GiB in 87.4 s (1.17× the same algorithm in RAM) and map-shaped Leiden under 16 GiB in
  164.1 s (Q 0.5900, 27 top communities). The production code is #60; the whole
  chain on Friendster is #1034's.
- **The partition that fits cannot be drawn.** Plain Louvain fits (4.2 GiB anonymous;
  aggregation 74.6 s of b2's 104.3 s, `b2_louvain_plain_16G.json`), but its hierarchy has a
  parent with 18,723,769 children, the largest community 19.8 M nodes and 62 disconnected
  communities. The lab layout builds an unbounded map over the sibling pairs of any parent
  with more than 384 children (code, per the review of #138), and it was killed during
  depth 3 even at 56 GiB (rows 20–21); that the 18.7 M-child parent is the one it died on
  is inference (the log shows depths 0–2 completing).
- **Capped coarsening shrinks slowly, and the prototype keeps every level.** Under the
  fan-out cap, level 1 has 10.5 M communities against plain Louvain's 1.16 M, and the capped
  Leiden's pass 3 still has 1.42 B entries (pass 4: 0.70 B; warm-up log). With `--out-hier`,
  b2 keeps every level's quotient graph in memory (`keep_graphs` in
  `lab/b2-leiden/src/main.rs`); that is what kills the capped Leiden at 56 GiB: about
  51.5 GiB of quotient graphs (arithmetic: 2.77 + 2.03 + 1.42 + 0.70 B entries × 8 B; not
  tested without `--out-hier`). The capped Louvain completes at 56 GiB with a scope
  anonymous peak of 42.9 GiB (rows 13–14), but b2's own anonymous peak, recorded before it
  writes the hierarchy, is 28.3 GiB (`b2_louvain_capped_56G.json`); the difference is most
  likely the writer's transient f64 copy of the quotient weights (the level-1 quotient has
  2.14 B entries, about 16 GiB as f64; inference from the code and these numbers, by the
  review of #138). Plain Louvain: 4.2 GiB at 16 GiB (row 15; b2's own figure 3.7 GiB). The
  capped Louvain writes 42.5 GB of hierarchy, 2.7× the CSR; about two thirds of that is the
  f64 weights of the quotient graphs (arithmetic: 3.49 B quotient entries over passes 1–8
  × 8 B = 27.9 GB), which neither the layout nor the tiles read (gmap reads only the
  `level_k.u32` parent maps). **No Leiden map exists at Friendster scale yet.**
- **With a map-shaped hierarchy, layout fits 16 GiB** if the graph is memory-mapped rather
  than loaded into the heap (the graph alone is 13.9 GiB of heap, arithmetic: 3.61 B
  4-byte targets and 65.6 M 8-byte offsets): 3.7 GiB anonymous, at 5.8× the time (405.1
  against 69.6 s at 56 GiB, arithmetic), re-reading 733 GB. These mmap figures are with
  the kernel's default readahead: gmap makes no `madvise` call, and `MADV_RANDOM` was not
  tried. The map-shaped hierarchy (Q 0.5757; levels 10,511,685 / 1,332,441 / 239,714 /
  69,440 / 13,413 / 52; fan-out ≤ 64 on the four lower levels, then up to 1,094 and 6,478;
  largest community 17.7 M nodes; 25 disconnected) gives 11,346,253 tree nodes, 731
  derived regions and depth 8 (`layout_unl_56G.json`). It is the only map produced.
- **The tile builder does not fit 16 GiB.** It keeps every tile in RAM (gzip bytes, about
  2.55 GB through zoom 10 by the log's per-level sizes) and, per zoom level, a working state
  (candidate sets, per-tile hash maps, positions, order) that is most of the rest: 13.9 GiB
  anonymous together, leaving about 2 GiB of the 16 GiB for page cache. Each zoom level
  re-read the graph, 68–211 s per level for zoom 0–4 and 278–491 s for zoom 5–10, against
  7.1–32.5 s per level at 56 GiB
  (`logs/tiles-16g__chain-unl__graph-friendster__load-mmap__t32.rep1.err.tail`,
  `tiles_unl_56G.json`). At 56 GiB: 5.79 GB of gzip tiles plus a 1.05 GB search index;
  tile median 6.8 KB gzip, maximum 32.8 KB; 7.4% of edge weight shown at the deepest zoom.
- **Slowdown 16 GiB against 56 GiB, same input** (arithmetic on the medians): ingest 1.70×
  (52.3 against 30.7 s), not like for like: the budgets differ, 8 GB and 32 GB; layout 5.8×
  (mmap against heap); tiles at least 14.7× and unfinished.
- **Unlimited, the chain takes 455.5 s of stage time** (30.7 + 110.7 + 69.6 + 244.5,
  arithmetic on the medians, Louvain hierarchy, viewer excluded) and writes 66.9 GB: CSR
  15.5, hierarchy 42.5, layout 2.0, tiles 6.84 (rows 6, 14, 23, 29), plus the 32.4 GB text
  input (`text_bytes` in `79446ebc88b2:lab/b1-core/results/ingest.jsonl`). The ingest work directory
  peaks at 30.1 GB with a 32 GB budget and 40.4 GB with 8 GB, the 15.5 GB output included.
  The whole store of the run (three CSR variants, two hierarchies, two layouts, one tile
  file) was 100.3 GB.
- **The viewer reads well** (screenshots at zoom 1.9 / 4.52 / 7.14 / 9.37 / 11.6 and after a
  search, in git history at `02ef002c:lab/m1-01-tracer/results/viewer/`; the experimenter's visual
  judgment):
  continents of 1–18 M nodes with exact counts, node-level edges inside 64-node
  communities. Fly-to steps cost 0.93–1.47 MB; a pan at node level 0 B. Frames 16.67 ms
  mean, none over 33 ms: vsync-capped, so this shows no dropped frames, not headroom
  (`viewer/viewer.json`). The first view, 163,184 B, is under DESIGN § 6's 250 KB. The
  header shows the store directory "csr.16G-b8" as the graph name (cosmetic).
- **Against the § E extrapolations** (layout 2–4 min and ~20 GB; 9–13 GB of tiles): the
  layout took 69.6 s with 17.7 GiB anonymous and the tiles 244.5 s for a 6.84 GB file, on
  this hierarchy, with 56 GiB. § E is corrected in place.
- **The § B2 Louvain figure was not reproduced:** plain Louvain under 16 GiB gave Q 0.6038
  here against 0.4647 (one run each; § M1-03 explains both). This run's passes
  1–3 converged in 6, 3 and 7 iterations; in the § B2 run passes 1–4 each hit the
  20-iteration cap (`b2_louvain_plain_16G.json`,
  `lab/b2-leiden/results/big/friendster_louvain_semiext16g.json`).
- **The two map-shaped Louvain repetitions differ** (async): Q 0.5771 with 80 top
  communities (row 13) and 0.5757 with 52 (row 14). The map used the second.

**Harness defects** (follow-up to #4; confirmed from the harness code by the review of
#138): a failed warm-up writes a generic "failed" row without its measurement (row 10), so
the Leiden 56 GiB peaks exist only in a log file; on a timeout the harness kills every
process of the scope at once, and its `/proc/self/io` counts only descendants it has
reaped, so row 27 records `read_bytes` 86,016, its own page-fault reads count as others'
storage traffic (3,211 MB/s) and the row is wrongly marked disturbed.

**Not measured.** A Leiden hierarchy under any limit (plain Leiden with hierarchy output,
which fits 34 GiB without it, was not in the spec); layout and tiles on a Leiden hierarchy;
ingest under 16 GiB with a budget other than 8 GB; tiles under 16 GiB to completion;
deterministic or multi-iteration Leiden; the compressed default storage (the lab binaries
read raw CSR); `fsync`; frame-time headroom (vsync-capped); a viewer without a GPU.
Repetitions: 1 for the expected-OOM cases and for tiles, 2 for communities and layout.

---

## M1-02 — out-of-core Leiden (#16; 2026-11-25, idle machine)

Code `9f0476a5d069:lab/m1-02-ooc-leiden`; spec `79446ebc88b2:bench/specs/ooc-leiden.toml`; official runs
`bench/results/ooc-leiden/20261125T160906Z-e501e2cf5727.jsonl` (25 rows, revision
e501e2c) and `…20261125T174959Z-b61036e59740.jsonl` (the same-algorithm in-RAM reference,
6 rows, revision b61036e, which differs from e501e2c only by the review fixes), each with
its `.program.jsonl` (per-pass phases, bytes read and written, accountant report, hashes);
0 disturbed rows. Exploratory records in `9f0476a5d069:lab/m1-02-ooc-leiden/results/`. Times below are
medians of the counted repetitions (1–3 per case).

**Setup.** Friendster, async Leiden, 1 iteration, 16 threads, f64 weights, level 0 in the
D4 compressed store; kernel time only (no open, no evaluation). Out of core = cold private
copy, mmap without pre-fault, sequential aggregation into range-partitioned buckets (RAM
while the accountant allows, else files), quotient graphs as compressed stores on disk,
every large allocation reserved in an accountant stub (budget 0.80 × limit − 64 MiB).
Reference: the same algorithm in RAM (nothing spilled, warm, `--ooc --budget-gb 40` under
48 GiB): 74.8 s (74.4–75.5, 3 repetitions), Q 0.6038 (0.6034–0.6055), anonymous peak
29.0 GiB, 27.3 GB of buckets held in RAM. The member-order `--lowmem` aggregation takes
100.1 s (2 repetitions); M1-13's default member-order aggregation took 82.0 s with no
limit (`9f0476a5d069:lab/m1-13-compressed/results/leiden_big.jsonl`) and is OOM-killed under 48 GiB
(exit 137, `9f0476a5d069:lab/m1-02-ooc-leiden/results/default_agg_oom.jsonl`, exploratory).

**Results**, against the same-algorithm reference (in brackets: against `--lowmem` 100.1 s
and against M1-13's 82.0 s):
- 34 GiB: 77.1 s (1.03×; 0.77×, 0.94×);
- 16 GiB: 87.4 s (1.17×; 0.87×, 1.07×), anonymous peak 8.9 GiB;
- 8 GiB: 175.3 s (2.34×; 1.75×, 2.14×), anonymous peak 4.8 GiB;
- 5 GiB: 215.8 s (2.88×; 2.16×, 2.63×), 1 repetition;
- 4 GiB: 260.9 s (3.49×; 2.61×, 3.18×), anonymous peak 2.7 GiB, 1 repetition.

0 disconnected communities in every row. Async Q 0.598–0.607 with block order, in RAM and
out of core alike (two of the eight out-of-core block-order repetitions are below 0.60:
0.5981 at 16 GiB, 0.5979 at 8 GiB). Deterministic Leiden gives the same partition in RAM
(`--lowmem`, 107.3 s) and under 16 GiB (97.0 s): hash `2a12e5882874c38d`, Q 0.6055, 44,641
communities. On lj and orkut, deterministic, the hashes in RAM and out of core at 0.25,
0.3 and 0.6 GiB budgets are equal (`44ae14c7774277eb`, `ca792d246e7f461f`), with
`--check-agg` confirming every level's quotient graph equal to the member-order aggregation
(6 of 6 levels), and lj also at 1 and 4 threads (`results/determinism.jsonl`, exploratory).
Map-shaped orkut gives the same hash and byte-identical level files in RAM and out of core
(`results/map_identity.jsonl`, exploratory).

**Costs.** Level-0 aggregation takes 1.62× its in-RAM time at 16 GiB (26.3 s against
16.2 s) and 1.94–2.01× at 8–4 GiB, because 20–27 GB of buckets go to files and are read
back (`bucket_disk_bytes`). Below 16 GiB, level-0 local moving with ADR 0015's
block-permuted order re-reads the store (10.4 GB) 6.0×, 8.7× and 12.8× per sweep at 8, 5
and 4 GiB (103.4, 121.0 and 150.2 s of local moving against 35.2 s; 406, 545 and 799 GB
read). At 16 and 34 GiB level 0 reads about nothing: the store read by the strengths pass
stays cached. **Smallest budget within 2.5× of the same algorithm in RAM: 8 GiB** (5 GiB
only against `--lowmem`). The accountant's reservations exceed the measured anonymous peak
(the gap is reserved headroom); no row exceeded its limit; demotion of RAM buckets to files
and waits on memory occur in no official row (`demoted_bytes` and `mem_waits` 0), only in
unit tests and one reviewer reproduction on lj.

Map-shaped Leiden (cap 64, compaction 3), which b2 could not run at 56 GiB (§ M1-01), runs
under 16 GiB in 164.1 s, Q 0.5900, 27 top communities, anonymous peak 10.9 GiB; no in-RAM
reference exists. orkut under 447 MiB (50% of its raw edge array): 6.01 s, 3.10× the same
algorithm in RAM (1.94 s) and 3.42× `--lowmem` (1.76 s); Q 0.6799; anonymous peak 0.23 GiB
(the old lab: 5.6× near the edge-array size, 51× or OOM below it, § B2).

**Survey ideas.** A seeded relabelling plus storage-order visits (L1) reads one store per
sweep and runs Friendster in 95.4 s under 8 GiB and 107.2 s under 4 GiB (1.28× and 1.43×
the block-order same-algorithm reference) with Q 0.611 (0.6097–0.6118); its own in-RAM run
(`--lowmem`) takes 95.0 s. Its costs are compression (+5% on Friendster, +16% orkut, +26%
lj; `results/stores.jsonl`) and, in exploratory runs (`results/orders.jsonl`), in-RAM time
1.21–1.22× on lj and orkut and modularity −0.3 points on lj and −1.7 on orkut. Id order on
Friendster's original ids is unstable (Q 0.558–0.612, 3 exploratory runs,
`results/friendster_idorder.jsonl`). L1's comparison is confounded (ids and order change
together; one graph, one seed; deterministic mode not measured); it is under study in
#146, and ADR 0015 is unchanged. Windowed permutation
(L2) loses the quality of block order unless the window covers the graph; at level 0, L3
finds no inactive blocks (`results/orders.jsonl`); never building level 1 (L4) would cost
about 3× the spill path (arithmetic on official numbers, not measured). L5 not tested.

**Not measured.** twitter-sym and other graph families; more than one iteration;
deterministic mode below 16 GiB; a same-algorithm in-RAM reference for L1 or deterministic
mode; thread counts other than 16 on Friendster; more than 2 async repetitions per budget;
weighted inputs (exactness across budgets relies on integer weights); a disk budget (a full
disk is refused with exit 5, not planned for).

## M1-20 — LDBC Graphalytics as oracle and workload (#177; 2026-11-26, shared machine)

Correctness only: **these are not LDBC Benchmark Results**, and no time below is a
measurement (shared machine, load average about 20). Code: the oracle module
`crates/everygraph-oracle/src/ldbc/` (`everygraph-oracle ldbc`), the lab tool
`9f0476a5d069:lab/m1-20-ldbc-graphalytics` (79446ebc88b2:lab/b1-core kernels); every row is in
`9f0476a5d069:lab/m1-20-ldbc-graphalytics/results/*.json`, reproduced by its `run.sh`. Data:
registry datasets `ldbc-test` (14 graphs), `ldbc-graph500-22`, `ldbc-dota-league`,
`ldbc-com-friendster`, SHA-256 pinned. Match rules of specification v1.0.5 § 2.4: exact
(BFS, CDLP), equivalence (WCC), `|r − s| ≤ 1e-4 |r|` (PR, LCC, SSSP). 8 threads, 8 GB
limit unless stated.

| Algorithm | Implementation | Test graphs (14) | graph500-22 | dota-league | com-friendster |
|---|---|---|---|---|---|
| all six | `spec` (the specification, written in the oracle) | match (every algorithm each graph lists) | match (five; unweighted, no SSSP) | match (all six) | match: BFS, WCC, PR, CDLP in RAM (20 GB limit); LCC not run |
| PR | lab PageRank f64 | match (undirected); skipped (directed: cause 1) | match, 2.9e-14 | match, 1.1e-14 | match, 2.9e-14, in RAM and streamed under 8 GB |
| PR | lab PageRank f32 | match by value, 3.6e-7 (undirected) | match by value, 4.8e-6 | match by value, 1.3e-6 | match by value, 6.5e-6, in RAM and streamed |
| PR | oracle reference (S1 fixed point) | mismatch on the two example graphs (cause 2); match on test-pr-* | not run (> 2^20 edges) | not run | — |
| WCC | lab Afforest and stream union-find | match (directed via merged lists) | match | match | match: Afforest and stream in RAM, semi-external under 8 GB |
| WCC, BFS, SSSP | oracle references | match | not run | not run | — |
| BFS | lab direction-optimizing BFS | match (undirected); **mismatch** on example-directed (6 of 10) and test-bfs-directed (5 of 10): cause 3 | match | match | match in RAM, and on the mapped CSR under 8 GB |
| LCC | oracle reference (clustering, S3) | match (undirected); **mismatch** on example-directed and test-lcc-directed (6 of 10 each): cause 4 | not run | not run | — |
| BFS, WCC, PR | edge-map proof kernels (`everygraph-kernels::proof`, #202): raw arrays and streamed targets, 1 and 8 threads | match; BFS on directed graphs too (all steps top-down there); PR on undirected graphs only (cause 1, ported) | match, the same bits in all four configurations | match, the same bits | not run (the test reads the LDBC text: 26 min) |
| CDLP | `spec` with labels in first-appearance order | **mismatch** on 3 of 4 graphs (cause 5) | **mismatch**, 2,395,176 of 2,396,657 | match | — |

Causes of every mismatch:
1. **The lab PageRank needs symmetric lists.** It pulls over the CSR it divides by, so the
   out-degree and the in-lists are the same array. It cannot run a directed graph.
2. **Stopping rule, not formula.** LDBC runs a fixed number of iterations (2 on the example
   graphs); the oracle's reference and S1 (`docs/spec/graph-semantics.md` § 5.1) define the
   fixed point. The formulas agree: S1 with uniform teleport and sinks spread uniformly
   equals LDBC's equation 2.3 (the `spec` PageRank run for 300 iterations equals the S1
   reference within 1e-9 on every generated graph, property test in
   `crates/everygraph-oracle/tests/all/ldbc.rs`). A conforming PageRank needs a fixed
   iteration count with no convergence stop. Oddity: on test-pr-directed (14 iterations)
   the reference equals the fixed point (relative error 5.9e-16) better than 14 iterations
   (1.3e-6); on test-pr-undirected (26 iterations) it equals 26 iterations (5.9e-8 against
   1.2e-5). Both pass the rule.
3. **The lab BFS assumes symmetric lists.** Its bottom-up step reads a vertex's out-list as
   if it were its in-list, so on a directed graph it follows edges backwards. A directed
   bottom-up step needs the in-lists.
4. **Directed LCC is a different definition.** LDBC counts arcs between neighbours over
   `|N|(|N| − 1)` (§ 2.3.5); our clustering (S3) uses the undirected projection. On a
   directed graph LDBC's value lies between half of ours and ours. An LDBC mode needs the
   arc count per neighbour pair (the `spec` LCC keeps two bits per merged entry).
5. **CDLP depends on the initial-label order.** With initial labels in order of first
   appearance in the edge file, ties go elsewhere. The CDLP decision in
   `design/DECISIONS.md` ("position in the original key order") matches LDBC only if, for
   integer keys, that order is increasing id order. dota-league matches only because its
   edge file lists sources in increasing id order.

**PageRank precision.** f32 passes the 1e-4 rule by value on the graphs measured (largest
relative error 6.5e-6 on com-friendster), but the specification forbids
single precision outright (§ 2.2.1: "We explicitly do not allow the single precision
format"). So the f32 default of #47 does not qualify, whatever its error.

**Data-set defects found.** test-sssp-undirected and test-wcc-directed (archives of
2023-03-05) name the vertex file as the edge file in their `.properties`; the reader
always reads `<g>.v` and `<g>.e` and reports the property.

**com-friendster, the first large-graph references for "the same result for any
budget".** LDBC's com-friendster is SNAP's graph with the same ids: the CSR built from
LDBC's files is byte-identical to the lab's CSR of the SNAP file (ids, offsets and the
3,612,134,270 targets compared with `cmp`). Each lab kernel gave the same bits in RAM
(CSR read into the heap, 20 GB limit) and under an 8 GB limit with the CSR evicted from
the page cache first (semi-external PageRank and WCC, BFS on the mapped CSR; peak resident
8.37 GB including mapped pages, below the 14.4 GB of lists): equal FNV-1a hashes of the
result bits per kernel, in `lab-com-friendster-heap.json` and
`lab-com-friendster-stream-8g.json`, and every result matches LDBC. The `spec` and lab
PageRank f64 differ in their last bits (summation order) and both pass the rule (3.5e-14
and 2.9e-14). Not run: the `spec` sequential BFS on the mapped CSR under 8 GB, which
visits lists in queue order; it read 175 GB in 10 minutes without finishing, and was
killed.

**Proposed `ldbc` profile for #54.** CI (every pull request, in the oracle job): the 14
test graphs, all six algorithms, the `spec` and oracle references, expected outcomes
pinned in `oracle/ldbc-expected.json`; about 1 s of compute after a 10 kB download.
Nightly: graph500-22 and dota-league, all six algorithms (about 5 min on the shared
machine, exploratory: reading 44 s, LCC 225 s, the rest under 15 s; 330 MB download).
Weekly, or before a release: com-friendster, BFS, WCC, PageRank and CDLP, in RAM and under
8 GB. On the shared machine, exploratory: reading the 32 GB edge text took 26 min (the
reader is sequential, so the CSR is built once and kept); the `spec` CDLP took 8–11 min and
the `spec` PageRank 4–5 min; the lab kernels took seconds to minutes. Each product kernel
joins the profile by calling `everygraph_oracle::ldbc::run::row` on its result, as the proof
kernels do in `crates/everygraph-kernels/tests/ldbc.rs` (CI and nightly run it).

**Not done.** LCC on com-friendster (the `spec` LCC would need about 25 GB there, an
estimate: 14.4 GB of lists and 9 GB of forward lists), and CDLP and PageRank `spec` under
a budget; SSSP on a large graph other than dota-league; directed graphs
above the test size (twitter_mpi, cit-Patents, wiki-Talk); the edge-map proof kernels on
com-friendster; any timing for the record.

## M1-05 — a hierarchy the map can use (#19; 2026-11-25/26)

**Question.** How do we get a map hierarchy with fan-out of about 8–64, whose regions mean
something, in bounded memory? **Answer: recursive sub-clustering of the partition T
(`rec`).** It keeps T exactly as one level of the tree. It bounds fan-out at 64 with
90.7–99.9% of parents in 4–64 on five graphs. On Friendster it fits `MemoryMax=16G` and
the lab layout places it.

**Code and records.** Lab driver `79446ebc88b2:lab/m1-05-hierarchy-shaping/shape.py` over
`9f0476a5d069:lab/m1-02-ooc-leiden` (`m102`: deterministic Leiden, one iteration, 16 threads, f64
weights, level 0 in the D4 compressed store). Spec `79446ebc88b2:bench/specs/hierarchy-shaping.toml`.
- Official, Friendster (idle machine; the gate's 1-minute load was 0.73–0.74 at the start
  of each run):
  - `bench/results/hierarchy-shaping/20261125T221248Z-4efe4bc4defe.jsonl`: solve,
    `capin`, metrics and layout rows. Its three shape rows exited 0 but carry status
    `failed` (a boolean metric the harness cannot read); they are superseded by the
    re-run below.
  - `bench/results/hierarchy-shaping/20261126T035728Z-157b423f2463.jsonl`: the shape
    re-run, 3 rows, all ok.
- Exploratory-deterministic (shared machine; the metrics are deterministic, the times and
  memory are not quotable): `9f0476a5d069:lab/m1-05-hierarchy-shaping/results/harness/exploratory-quality-capfix-stability.jsonl`
  (36 rows, spec groups `quality`, `capfix` and `stability`), `results/dev/*.json`,
  `results/dev/*.stab.jsonl`, `results/independence.jsonl`, `results/stopfix.jsonl`,
  `results/determinism.jsonl`. Screenshots: git history, `02ef002c:lab/m1-05-hierarchy-shaping/results/screens/`.

Paths below without a directory are under `9f0476a5d069:lab/m1-05-hierarchy-shaping/results/`.

**Candidates.** All build on the plain deterministic partition T, except `capin`.
- `capin`: the cap during coarsening (cap 64, compaction 3), as produced. `capin+agg`: the
  same plus the aggregate post-pass.
- `sat`: the natural (uncapped) Leiden hierarchy plus aggregates.
- `capafter`: capped coarsening inside every community of T, then T, then aggregates.
- `rec`: every region above 64 nodes is split again by Leiden on its own subgraph, with
  its own null model (local modularity, γ = 1). One Leiden run per round, over that
  round's active regions only. A super level above T is built when T needs more than 63
  communities to cover 90% of the nodes (`rec-up`: always).
- `nest`: as `rec`, with full degrees, the region's own volume as null model, and γ =
  2^(k+1) at the k-th split below T. `nest-up`: with the super level always.
- Aggregates: a region with more than 64 children keeps its 63 largest; the rest go into
  one aggregate, drawn as one hatched area "+N smaller communities".

**Quality, four graphs** (exploratory-deterministic; `dev/<graph>.<variant>.json`, equal to
the `quality-*` rows of the harness file). Fan-out of internal regions (median / maximum,
share of parents with 4–64 children), leaf communities (median / maximum nodes), share of
nodes under an aggregate, modularity of T's level:

| graph | variant | fan-out | parents 4–64 | leaf | under aggregate | Q of T level (plain) |
|---|---|---|---|---|---|---|
| lj | capin | 3 / 613 | 38.6% | 7 / 673 | 0 | 0.7291 (0.7480) |
| lj | sat | 3 / 64 | 30.1% | 2 / 26,119 | 37.2% | 0.7480 |
| lj | capafter | 3 / 64 | 37.6% | 7 / 708 | 17.6% | 0.7480 |
| lj | nest | 41 / 64 | 98.7% | 3 / 64 | 32.8% | 0.7480 |
| lj | rec | 7 / 64 | 98.2% | 16 / 1,046 | 6.6% | 0.7480 |
| orkut | capin | 3 / 79 | 41.3% | 2 / 64 | 0 | 0.6333 (0.6760) |
| orkut | sat | 3 / 64 | 49.9% | 2 / 174,155 | 45.3% | 0.6760 |
| orkut | nest | 34 / 64 | 98.9% | 1 / 64 | 44.9% | 0.6760 |
| orkut | rec | 5 / 48 | 90.7% | 20 / 308 | 0% | 0.6760 |
| web-google | capin | 3 / 2,974 | 37.6% | 3 / 65 | 0 | 0.9753 (0.9775) |
| web-google | sat | 3 / 64 | 34.2% | 3 / 988 | 35.6% | 0.9775 |
| web-google | rec | 7 / 64 | 93.6% | 15 / 861 | 10.2% | 0.9775 |
| roadnet-ca | capin | 7 / 3,027 | 98.3% | 5 / 21 | 0 | 0.9923 |
| roadnet-ca | sat | 2 / 64 | 9.6% | 2 / 7 | 75.4% | 0.9923 |
| roadnet-ca | rec | 10 / 64 | 99.9% | 13 / 64 | 2.9% | 0.9923 |

- For `capin`, "Q of T level" is its own top partition; the plain T is in brackets.
- `capafter` keeps median fan-out 3 and puts 17.6–75.4% of nodes under aggregates on lj,
  web-google and roadnet-ca; `capin+agg` puts 41.7–75.4% under aggregates on web-google and
  roadnet-ca. On lj, orkut and web-google, both have 37.6–41.3% of parents in 4–64.
- `nest` reaches the fan-out band but splits into tiny leaves (median 1–3 nodes on lj, orkut
  and web-google) with 16.4–44.9% of nodes under aggregates.
- Below T, `rec` is weak as a partition of the whole graph: Q at T+1 / T+2 is lj
  0.62 / 0.47, orkut 0.58 / 0.40. Node-weighted conductance at T+1 is 0.36 on lj and 0.40
  on orkut (`summary.txt`).
- The drawn top level has lower modularity than T where it holds an aggregate or a super
  level: lj 0.7423 against 0.7480; web-google 0.9666 and roadnet-ca 0.9812, where the
  super level is built.

**Friendster under `MemoryMax=16G`** (official). Every run is one scope with the driver
and every m102 run it starts. m102 runs out of core with a 10 GB accountant budget. Cold
copy of the store. Times are the tool's own seconds. The cgroup peak reads 16.0 GiB
(the limit) in the solve and shape rows because the page cache fills it, so only the
anonymous peak is given.

| case | time | anonymous peak | read / written | rows |
|---|---|---|---|---|
| plain solve (deterministic Leiden; the reference) | 102.2 s, 113.4 s | 7.4 GiB | 48–50 GB / 30 GB | first file 1–2 |
| `rec` shaping (after the solve) | 499.3 s, 506.1 s | 10.0 GiB | 128.6 GB / 106.8 GB | re-run 1–2 |
| `rec-up` shaping | 610.0 s | 10.0 GiB | 166.1 GB / 134.9 GB | re-run 3 |
| `capin` (capped Leiden and its tree) | 341.0 s | 8.6 GiB | 114.0 GB / 106.5 GB | first file 6 |
| lab layout of the `rec` tree (graph memory-mapped) | 64.7 s | 2.8 GiB | 4.8 GB / 1.9 GB | first file 10 |

- **Plain solve:** Q 0.6055, 44,641 communities, hash `2a12e5882874c38d` in both
  repetitions.
- **`rec` split** (re-run row 1): 9 rounds; cut graphs 67.6 s; Leiden 311.1 s; the
  super-level check 13.4 s (not built: T needs 6 communities to cover 90% of the nodes);
  post-pass 0.04 s. The largest per-round Leiden anonymous peak is 8.4 GiB. The driver's
  own peak RSS is 4.5 GiB, reached between m102 runs.
- **`rec-up`:** the super level costs 108.2 s (one more out-of-core Leiden at γ = 1/2,
  anonymous peak 7.3 GiB).
- **The first window's shape rows** (exit 0, marked failed only for the metric) agree:
  `rec` 507.2 s and 510.3 s, `rec-up` 607.8 s, anonymous 10.0 GiB.
- **Against the tracer's plain Louvain solve** (4.2 GiB, 115.1 s; FINDINGS § M1-01):
  shaping takes about 4.3–4.4× that time and 2.4× its anonymous memory. Not like for like
  (different algorithm and input partition). Against m102's deterministic solve: 4.4–5.0×
  the time.
- **Trees, from the official metrics rows** (first file 7–9, 24 GiB scope, evaluation
  outside the 16 GiB claim; they read the trees the shape rows wrote):

| variant | fan-out | parents 4–64 | leaf | nodes in leaves over 384 | under aggregate | Q drawn top level | Q of T level | Q T+1 |
|---|---|---|---|---|---|---|---|---|
| `rec` | 7 / 64 | 99.7% | 15 / 897 | 4,242 | 2.1% | 0.6055 | 0.6055 | 0.5524 |
| `rec-up` | 7 / 64 | 99.7% | 15 / 897 | 4,242 | 2.1% | 0.5304 | 0.6055 | 0.5524 |
| `capin` | 3 / 603 | 42.0% | 6 / 494 | 1,735 | 0 | 0.5894 | 0.5894 | 0.4838 |

  The trees the metrics read are byte-for-byte the exploratory trees (SHA-256 over
  `par`, `kind`, `nn`, `ncomm`, `role`, `leaf`: `rec` `59087a0b8bbf840c`, `rec-up`
  `6d8ab11a1ae502c1`, `capin` `70013030d9c06734`; PR #162).
- **Layout:** every parent is placed. The 99 groups it derives all lie inside 8 leaves
  that cannot be split: star-shaped regions above 384 nodes, 4,242 nodes in total.

**Stability** (exploratory-deterministic; `dev/{lj,orkut}.stab.jsonl`, `stability` rows of
the harness file).
- **Protocol:** six perturbations: 1% of the undirected edges dropped with 5 hash seeds,
  plus one drop that keeps every node's largest-hash edge, so no node is isolated. Every
  variant is rebuilt on each perturbed graph. Levels are matched by role (super, T, T+1,
  T+2), aggregates are resolved, and nodes the drop isolated are left out.
- **Medians of ARI / NMI:**

| level | variant | lj | orkut |
|---|---|---|---|
| T | all that keep T | 0.754 / 0.792 | 0.831 / 0.871 |
| T+1 | `sat` | 0.656 / 0.772 | 0.831 / 0.856 |
| T+1 | `rec` | 0.437 / 0.810 | 0.554 / 0.809 |
| T+1 | `capin` | 0.020 / 0.563 | 0.048 / 0.525 |
| T+2 | `sat` | 0.667 / 0.795 | 0.825 / 0.821 |
| T+2 | `rec` | 0.329 / 0.872 | 0.376 / 0.801 |

- `rec` below T is less stable by ARI than `sat` and `capafter`, with similar NMI. This
  is a property of `rec`, not an argument for it.
- The automatic super-level decision did not change on any of the 12 perturbed graphs
  (lj needs 42–49 communities against 49 unperturbed; orkut 10–11 against 10).

**Independence of a round** (exploratory-deterministic; `independence.jsonl`). A round's
cut graph holds only that round's active regions, renumbered, so no isolated vertex enters
Leiden's stopping test. A region solved alone and the same region in the union of its
round give nearly the same number of sub-communities. Web-google, 20th region (9,403
nodes): 63 in the union, 58 alone. Before this fix, the reviewer measured 72 in the union
and 1,045 alone. The partitions still differ: ARI 0.69–0.99. The same region alone under
another visiting order gives 0.80–1.0 on web-google and 0.64–0.97 on lj. lj's 589,084-node
giant: 0.34 against 0.64. The regions of a round share Leiden's visiting order and its
global stopping rules. The product solves each region as its own job: a region alone
then gives the same subtree as in the whole map, on the five largest split communities
of lj, web-google and roadnet-ca (exploratory-deterministic, PR #687).

**Per-region jobs and CPM inside a region** (#181, PR #687; exploratory: shared machine,
1-minute load 7–165; deterministic Leiden, one iteration, so counts, hashes and ARI do
not depend on the load). Not like for like with the `rec` rows above: production Leiden
instead of m102, another drop hash, and per-region jobs. `modularity` and `cpm` are the
map's `region_objective`: modularity on the region's subgraph, or CPM at the region's
edge density.
- **Commands** (each under `systemd-run --user --scope -p MemoryMax=8G
  -p MemorySwapMax=0`; `G` is `$EVERYGRAPH_DATA/csr/<graph>`; the example `map_bench`
  was deleted in the F1 close, and is at `84051b6d:crates/everygraph-community/examples/map_bench.rs`):
  - fan-out and hash: `map_bench --graph G --threads 16 [--region-objective cpm]`;
  - independence: `map_bench --graph G --threads 16 [--region-objective cpm] --alone 5`;
  - stability: `map_bench --graph G --threads 16 [--region-objective cpm] --labels L`
    once, then `map_bench --graph G --threads 16 [--region-objective cpm] --drop S
    --compare L` for `S` in 1–5, and `--drop 6 --keep 1 --compare L`.
- **Independence:** all 30 subtrees (5 communities × 3 graphs × 2 objectives) are the
  same alone and in the whole map, region by region (nodes, kind and parent).
- **Hash** over parent, kind and leaf: the same at 1, 4 and 16 threads on web-google and
  lj with both objectives.
- **Fan-out** (16 threads):

| graph | variant | regions | parents in 4–64 | median / max fan-out | under an aggregate | unsplit leaves (nodes) | Q drawn top |
|---|---|---|---|---|---|---|---|
| lj | #225 `rec` | — | 98.2% | 7 / 64 | 6.6% | — | 0.7423 |
| lj | modularity | 238,194 | 98.4% | 7 / 64 | 3.0% | 107 (14,064) | 0.7508 |
| lj | cpm | 990,772 | 99.5% | 26 / 64 | 28.9% | 3 (245) | 0.7508 |
| orkut | #225 `rec` | — | 90.7% | 5 / 48 | 0% | — | — |
| orkut | modularity | 159,629 | 92.5% | 6 / 47 | 0% | 101 (10,415) | 0.6802 |
| orkut | cpm | 592,989 | 99.8% | 18 / 64 | 13.7% | 0 | 0.6802 |
| web-google | #225 `rec` | — | 93.6% | 7 / 64 | 10.2% | — | 0.9666 |
| web-google | modularity | 56,636 | 94.1% | 7 / 64 | 3.0% | 133 (17,451) | 0.9582 |
| web-google | cpm | 119,600 | 99.6% | 15 / 64 | 9.0% | 5 (568) | 0.9582 |
| roadnet-ca | #225 `rec` | — | 99.9% | 10 / 64 | 2.9% | — | 0.9812 |
| roadnet-ca | modularity | 156,552 | 99.95% | 9 / 64 | 5.5% | 0 | 0.9802 |
| roadnet-ca | cpm | 157,192 | 99.95% | 10 / 64 | 5.5% | 0 | — |

- **Stability:** the protocol above (six perturbations, every map rebuilt, nodes without
  a neighbour left out), ARI against the unperturbed map. Median (range); the `rec`
  column is the lab's, not like for like:

| graph | level | #225 `rec` | modularity | cpm |
|---|---|---|---|---|
| lj | T | 0.754 | 0.575 (0.513–0.612) | same T |
| lj | T+1 | 0.437 | 0.377 (0.340–0.398) | 0.422 (0.339–0.517) |
| orkut | T | 0.831 | 0.696 (0.504–0.721) | same T |
| orkut | T+1 | 0.554 | 0.540 (0.472–0.595) | 0.585 (0.384–0.601) |

- CPM's T+1 is more stable than modularity's on both graphs: T+1/T is 0.73 against 0.66
  on lj and 0.84 against 0.78 on orkut. It costs about 4× the regions on lj and orkut
  (2× on web-google), and more nodes under an aggregate: 28.9% against 3.0% on lj,
  13.7% against 0% on orkut. The default stays modularity.
- **Side finding:** level T is less stable here than in #225: lj 0.575 against 0.754,
  orkut 0.696 against 0.831. The Leiden and the drop hash both differ from the lab's,
  so the cause is not shown; a like-for-like check (the same drop set, m102 against
  production) is needed.
- Exploratory reserved peaks (Leiden, then the map, one budget): lj 0.79–1.02 GB, orkut
  1.25–1.39 GB, about the same for both objectives.

**Bins for the regions Leiden cannot split** (#182, whose pull request holds the output;
exploratory: shared machine, 1-minute load 23–75; deterministic Leiden, so counts and
hashes do not depend on the load). A region above the leaf size where Leiden finds one
community is cut into bins: runs of a breadth-first order of its subgraph, at most 64
nodes and 64 children each, of the subcommunity kind. Modularity inside regions,
16 threads, `map_bench --graph G --threads 16`, under `MemoryMax=8G`; A/B without bins
(f767a1cd) → with bins.
- **Regions binned:** every unsplit leaf of the table above: lj 107 (14,064 nodes), orkut
  101 (10,415), web-google 133 (17,451), roadnet-ca 0. The largest leaf with bins is 64
  nodes on all four; without bins it is over 384 on lj.
- **The lab layout** (`9f0476a5d069:lab/e-map/gmap layout --hier DIR` on `map_bench --export DIR`)
  derives 29 groups on lj without bins and 0 with bins.
- **Cost:** lj 238,194 → 238,480 regions, orkut 159,629 → 159,858, web-google 56,636 →
  56,993. Parents with 4–64 children fall a little, because a bin parent of 65–192 nodes
  has 2 or 3 children: lj 98.39% → 98.06%, orkut 92.45% → 92.12%, web-google 94.10% →
  92.33%. Q of the drawn top level is unchanged. Reserved peak: lj 888.8 → 892.2 MB,
  orkut 1,349.8 → 1,363.4 MB, web-google the same.
- **Hash** over parent, kind and leaf: the same at 1, 4 and 16 threads on lj (modularity)
  and web-google (CPM, 5 regions binned).

**The bounds on five graphs, one of them made of hubs** (#63; exploratory: shared machine,
load 16–50; deterministic Leiden, one iteration, `map::build` with its defaults, so the
table does not depend on the load). The hub-heavy graph is the oracle's `Family::HubHeavy`
with 20 hubs of 1,000,000 neighbours in a random body of 4,000,000 nodes (seed 63); the
small one has 3 hubs of 100,000 in 150,000. web-google is the undirected projection.
- **Command**, each under `systemd-run --user --scope -p MemoryMax=8G -p MemorySwapMax=0`:
  `cargo run --release -p everygraph-community --example map_table -- GRAPH 8 OUT.eg`,
  with the `map_table.rs` that PR #981 holds. `GRAPH` is the registry's `.eg` file,
  `20,1000000,4000000` or `3,100000,150000`. It prints a row, what `verify --deep` finds,
  and the bytes below.

| graph | regions | fan-out median / p95 / max | parents in 4–64 | largest leaf | regions binned (nodes) | under an aggregate | Q of T | Q drawn top | loss |
|---|---|---|---|---|---|---|---|---|---|
| lj | 238,480 | 7 / 18 / 64 | 98.06% | 64 | 107 (14,064) | 3.0% | 0.7535 | 0.7508 | 0.27 points |
| orkut | 159,858 | 5 / 11 / 47 | 92.12% | 64 | 101 (10,415) | 0% | 0.6802 | 0.6802 | 0 |
| web-google | 56,993 | 7 / 26 / 64 | 92.33% | 64 | 133 (17,451) | 3.0% | 0.9776 | 0.9582 | 1.93 |
| roadnet-ca | 156,552 | 9 / 13 / 64 | 99.95% | 64 | 0 | 5.5% | 0.9922 | 0.9802 | 1.21 |
| hub-heavy, 20 × 1,000,000 | 886,369 | 34 / 63 / 64 | 99.99% | 64 | 19 (1,500,785) | 62.1% | 0.3749 | 0.3748 | 0.00 |
| hub-heavy, 3 × 100,000 | 22,450 | 30 / 38 / 64 | 100% | 64 | 3 (55,391) | 59.0% | 0.2823 | 0.0023 | 28.00 |

- **T loses nothing** to the shaping: the partition read back from the tree has the
  modularity of the plain one, bit for bit (test).
- **The loss at the drawn top** is that of the super level where there is one (web-google,
  roadnet-ca, the small hub-heavy graph) and of the aggregate under the root elsewhere. The
  small hub-heavy graph has no groups to find: 2,327 communities cover 90% of its nodes,
  and at half the resolution, which meets the cover rule, nearly everything is one group.
- **Hash** over parent, kind and leaf: the same at 1, 8 and 16 threads, the last with a
  budget (1.5 times the one-thread peak; 3.8 and 6.5 times it on the hub-heavy graphs, where
  every worker needs a table for all the neighbours of a hub), and `verify --deep`
  finds nothing wrong in the stored trees.
- **Measures and summaries** of the stored trees declare the bytes they need before they
  reserve a buffer, and their buffers stay within them. In MB, buffers of declared: the
  sum of a `float64` column 39.7 of 39.9 on lj and 29.3 of 30.0 on orkut; pairs or events
  31.6 of 31.8 and 23.5 of 24.2; the 10 commonest of a text column with a distinct text
  for every four nodes 65.2 of 66.7 and 47.6 of 48.6; the 10 nodes of highest score 29.3
  and 21.2, all of what is declared. On the 20 hubs of 1,000,000 a measure declares a
  decode batch with room for a hub for each thread and used 52.4 of 80.2.

**Why the lab tree's edges look shorter on lj** (#63; exploratory; every number is a
function of the positions, so of no load). PR #285 found the median edge length over the
median random pair 7.6% worse on the product's tree than on the lab's capped hierarchy
(0.01239 against 0.01152), and the mean better. **The cause is the layout's packing, not
the regions: the lab's tree is deeper, and the layout shrinks a region at every level.**
The product's tree is not the one of PR #285: at the same φ it now gives 0.01197 instead
of 0.01239, so half of the 7.6% is gone. Leiden's local moving (#526), the jobs of each
region (#687) and the bins (#699) changed the builder since; the part of each was not
measured. The cause below is that of the 3.7% that is left. Same binary
(`9f0476a5d069:lab/e-map/gmap layout --graph lj --hier TREE --phi F`, 8 threads), the
measures of ADR 0017 on both layouts:

| | lab tree | product tree |
|---|---|---|
| median edge ÷ random pair, φ = 0.62 (the lab's number of PR #285 again) | 0.01154 | 0.01197 (3.7% longer) |
| the same, φ = 0.72 | 0.01322 | 0.01346 (1.8% longer) |
| the same, φ = 0.85 | 0.01278 | 0.01268 (0.8% shorter) |
| the same, φ = 0.72, stress solve | 0.01260 | 0.01208 (4.1% shorter) |
| mean edge ÷ random pair, φ = 0.72 | 0.2475 | 0.2231 |
| pairs that cross the top level | 21.0% | 17.1% |
| neighbours kept at one hop, at two (NP₁, NP₂) | 0.247, 0.143 | 0.132, 0.135 |
| normalized stress | 0.207 | 0.209 |
| nearest 10 in the same ground-truth community | 0.786 | 0.797 |

- **On the edges between leaves of both trees** (66% of all) the product's are shorter:
  median 0.0898 against 0.1049, mean 0.326 against 0.353. The lab tree's median comes from
  the short edges.
- **Not the leaf size.** Product trees with leaves of at most 64, 32, 16, 8 and 4 nodes
  give 0.01346, 0.01360, 0.01352, 0.01364 and 0.01357; the last has 2.9 nodes a leaf, the
  lab's 3.2.
- **Not the regions.** Take each edge with the smallest region that holds both its ends.
  Over the radius of that region the edge is no longer in the product's tree (median 1.0 to
  1.4, against 1.2 to 1.4 in the lab's, for regions of 16 to 65,536 nodes). But the
  region itself is smaller in the lab's: a region of 16–64 nodes has 0.19 of the radius
  that its share of the nodes gives, against 0.36, one of 256–1,024 nodes 0.28 against
  0.45; at the top they are equal.
- **The mechanism.** The layout gives the children of a region a share φ of its area, so
  each level scales what is below it by about √φ. A lab region of 16–64 nodes has 5.5
  levels above it, a product one 4.2.
- **The intervention agrees:** the gap closes and changes sign as φ grows, with no change
  of either tree.
- So the median rewards levels that a map does not want, such as the lab tree's parents
  with one child. What the product's tree does cost is NP₁: the layout has nothing to say
  about the nodes inside a leaf of 64, where the lab's have 3. With leaves of 4 it is 0.296.
  The placement inside leaves is the layout's (#67).

**A defect in the stopping test of the lab Leiden** (exploratory-deterministic;
`stopfix.jsonl`).
- Isolated vertices stay singletons at every level. The pass-stopping test counted them,
  so a graph with many of them stopped aggregating one pass early.
- lj with 1% of its edges dropped (seed 11, 7,799 isolated nodes), the m102 of b48f822
  against the fixed one:
  - 6 passes instead of 7;
  - 1,760 communities other than the isolated singletons, instead of 1,688;
  - Q 0.7450 instead of 0.7477;
  - **82 instead of 49 communities to cover 90% of the nodes.**
- orkut (668 isolated nodes): 12 instead of 10.
- This, not the graph, made the super-level decision change under perturbation.
- The fix leaves vertices of strength 0 out of the test. Graphs without isolated vertices
  are unchanged: lj `44ae14c7774277eb`, Friendster `2a12e5882874c38d` (`capfix_lj.jsonl`,
  official solve rows).
- The production Leiden carries the same rule (#57).

**The cap baseline's known bug.** With `--iterations 2`, the second iteration refined into
uncapped communities. Lowest levels on lj: 28,847 and 53,972 children. Fixed by capping the
refined communities too: 71 / 68 / 66 (exploratory-deterministic, `capfix-lj` rows,
`capfix_lj.jsonl`). In deterministic mode the fix also changes the one-iteration capped
run slightly: lj Q 0.7293 → 0.7291, 75 → 78 top communities.
`9f0476a5d069:lab/m1-02-ooc-leiden/results/map_identity.jsonl` (orkut, deterministic, capped) is a
measurement of the old binary.

**The super level** (exploratory-deterministic; `dev/<graph>.rec.json`, `.rec-up.json`;
rule in `design/DECISIONS.md`, "The map's super level").
- An always-built super level lowers the drawn top level against T: lj 0.7226 against
  0.7480, orkut 0.5293 against 0.6760, Friendster 0.5304 against 0.6055 (official metrics
  row 8).
- With the 90%-cover rule (more than 63 communities), the margins measured are lj 14
  below, orkut 53 below, Friendster 57 below, web-google 28 above and roadnet-ca 256 above.
- The rule adopted is a heuristic, with no prior art found: hysteresis on rebuilds (on
  above 72, off below 56).

**Map.** The lab viewer draws three kinds of region, as in the approved design: found
communities (solid), aggregates (one hatched area per parent, "+N smaller communities")
and subdivisions or layout-derived groups (dashed, labelled). Every drawn artificial region
carries a label. An artificial region under 10 px is not drawn (its communities are), and
the head-up display counts those. Tiles are format `GMT1` (48-byte region records).
Screenshots of `rec` and the baselines on lj, orkut, web-google, roadnet-ca and Friendster
are in git history (`02ef002c:lab/m1-05-hierarchy-shaping/results/screens/`).

**Prior art.** Recursive sub-clustering is not new: ASK-GraphView (2006), hierarchical
Infomap, graspologic's `hierarchical_leiden` (`docs/research/sota-communities.md`). This
section records measurements only.

**Not done.**
- Stability on web-google, roadnet-ca and Friendster.
- A degree-preserving rewiring as perturbation, and a no-perturbation control.
- Async Leiden and more than one iteration.
- Fan-out targets other than 64.
- Tiles and the viewer on Friendster: the lab tile builder does not fit 16 GiB, so the
  pictures are drawn from the layout.

## M1-18 — our map layout against published large-graph layouts (#175; 2026-11-26, shared machine)

**Question.** Is hierarchy-constrained disc packing (D17) behind, level or ahead of a
published large-graph layout, on metrics that do not depend on our own hierarchy?
**Answer.** It is ahead on local and community structure and behind on global structure,
on lj and on orkut. Stress on the parent's quotient graph (sota-maps challenge 1,
candidate (a)) closes part of the global gap on orkut, but none on lj.

**Records.** `9f0476a5d069:lab/m1-18-layout-baseline/results/`: `runs/*.json` (what ran, limit, time,
memory), `metrics/*.json` (one script, `metrics.py`, for every layout), `crosslevel_*.json`,
`ab_lj.jsonl`, `table.md`, and the write-up `README.md`. The metrics are deterministic
(fixed seeds). Times and memory are exploratory: the load average was 14–62. The hierarchy
is `data/hier/<g>` (b2-leiden v2, map-shaped, cap 64), not M1-05's `rec`.

**What ran** (8 threads unless stated; hard memory limits):
- ours (`hcl`, 8G) and ours with stress (`hcls`, 8G);
- DRGraph@4f3fda2 with its README options (lj 8G, orkut 24G);
- ForceAtlas2 in cuGraph 26.10 on the GPU, a reference only (8–12G);
- BatchLayout@d2e260d (Barnes-Hut, 600 iterations, random start; its default greedy start
  was killed at 16G).

**OGDF FM³ (foxglove-202510) was killed at 16G and at 24G on lj, and Graphviz sfdp 14.1.2
at 24G,** before either produced a layout.

| | median ratio | mean ratio | NP₁ | Spearman (layout vs hops) | GT 10-NN agreement | GT k-means ARI | NP@10 L2 / L4 / top |
|---|---|---|---|---|---|---|---|
| lj ours | **0.013** | 0.248 | 0.247 | 0.033 | 0.786 | **0.319** | 0.082 / 0.047 / 0.075 |
| lj ours + stress | 0.013 | 0.261 | **0.335** | −0.032 | **0.792** | 0.317 | **0.095 / 0.059** / 0.074 |
| lj DRGraph | 0.079 | **0.133** | 0.015 | **0.311** | 0.553 | 0.306 | 0.002 / 0.013 / **0.202** |
| lj FA2 (GPU) | 0.149 | 0.141 | 0.012 | 0.167 | 0.515 | 0.187 | 0.003 / 0.013 / 0.211 |
| lj BatchLayout | 0.802 | 0.692 | 0.001 | 0.086 | 0.022 | 0.001 | 0.000 / 0.001 / 0.100 |
| lj random | 1.000 | 1.000 | 0.000 | 0.032 | 0.002 | 0.000 | 0.000 / 0.001 / 0.115 |
| orkut ours | 0.088 | 0.369 | 0.102 | 0.035 | 0.524 | **0.199** | 0.094 / 0.079 / 0.045 |
| orkut ours + stress | 0.093 | 0.298 | **0.115** | 0.326 | **0.533** | 0.197 | **0.105** / 0.080 / 0.055 |
| orkut DRGraph | **0.070** | 0.103 | 0.002 | **0.547** | 0.036 | 0.015 | 0.013 / **0.085** / 0.063 |
| orkut FA2 (GPU) | 0.076 | **0.100** | 0.002 | 0.521 | 0.030 | 0.010 | 0.013 / 0.069 / 0.063 |
| orkut random | 1.000 | 1.000 | 0.000 | 0.020 | 0.001 | 0.000 | 0.000 / 0.006 / 0.104 |

- The ground truth is SNAP `com-<g>.top5000`, restricted to nodes in exactly one community
  (lj: 52,592 nodes in 3,320 communities; orkut: 494,179 in 4,589). NP@10 compares the 10
  strongest quotient neighbours with the 10 nearest community centroids. With 100 BFS
  sources, a Spearman |ρ| ≤ 0.03 is noise.
- **Ahead.** NP₁ is 16–50× DRGraph's and FA2's. NP@10 is 4–50× higher on lj L0–L4 and
  2–90× on orkut L0–L3. The ground-truth 10-NN agreement is 0.79 against 0.55 (lj) and 0.52
  against 0.04 (orkut).
- **Behind.** Without stress, layout distance has no correlation with graph distance:
  Spearman equals a random layout's on both graphs. 21% (lj) and 24% (orkut) of edges
  cross the top regions. Their median length is 0.98 and 1.27 of a random pair, against
  0.23 and 0.16 in DRGraph. On orkut even the median ratio is behind (0.088 against 0.070).
- **Stress per parent** is deterministic and costs about 1.8× the solve CPU (interleaved
  A/B, `ab_lj.jsonl`). On orkut it brings Spearman to 0.33 and the top crossing edges to
  0.88. Starting the top tree depths from DRGraph's centroids gives the same (0.30–0.31).
  On lj, where each top region links to 44 of the other 70, neither changes the global
  numbers. Rotating sibling groups to face their outside neighbours changes nothing.
- BatchLayout with a random start stayed near random after 4,795 s. This is not a fair
  picture of the method.
- Stress at the optimal scale does not separate the layouts: random scores 0.21, ours
  0.18–0.22, DRGraph 0.29–0.31. On a small-world graph, nearly constant distances score
  well.
- No layout reaches ADR 0017's trigger "orkut ratio below 0.05" (DRGraph 0.070).
- Cost, exploratory: ours 4–12 s and ≤ 1.2 GB; DRGraph 700 s and 7.0 GB on lj, 919 s and
  18.4 GB on orkut (the paper's figure).

## M1-03 — the async Louvain collapse on Friendster (#17; 2026-11-26, shared machine)

**Every timing in this section is exploratory** (load average 1–79). Q values are lab results.
Async results depend on thread timing, so they are reported over many runs. Code: `lab/b2-leiden`
(new flags `--trace`, `--dump-level1`, `--order-seed`, `--heavy`, `--rollback`, `--true-stop`;
defaults unchanged, lj 1-thread hash `4614ee3ca1c6b9b1`) and `--heavy` in `9f0476a5d069:lab/m1-02-ooc-leiden`.
Write-up and every row: `9f0476a5d069:lab/m1-03-louvain-collapse/` (README, `results/*.jsonl`). At most
16 threads; limits 16G or 24G for Friendster, 8G for the rest.

**Cause: concurrent moves of a few heavy vertices on the coarse levels.** After pass 0 on
Friendster, three level-1 vertices hold 24.3%, 22.8% and 18.8% of the total volume 2m; 8 hold
more than 1%, 61 more than 0.1% (`results/L1-t16-meta.json`, the dump of `results/dump.jsonl`).
Their scans are the longest of the level, so different threads decide them at the same time.
Two of them join the same community, each on a total that does not contain the other. The
pair loses 2·k_u·k_v/(2m)² of modularity. In the next iteration one leaves again, and the cycle
repeats. The claimed gain stays above the tolerance, so the pass runs to the 20-iteration cap,
and the final Q depends on where in the cycle the cap stops. Example: in a replay, vertices of
26.6% and 2.3% of 2m enter the same community in one iteration (Q 0.6033 → 0.5811), leave it
in the next (→ 0.6034), and repeat until the cap (`results/heavy-moves-replay.log`). The § B2
row (0.4647) and the § M1-01 row (0.6038) are two draws from one distribution.

**Reproduction.**
- Full graph, async Louvain, 1 iteration, w32 build, 16 threads: § B2 flags and tracer flags
  interleaved, 5 runs each under 16G and 24G. Q 0.2913–0.6075; 4 of 20 runs below 0.55; the
  worst ends with a 41.0 M-node community. 17 of 20 runs show a merge of two giants inside a
  coarse pass (top community's share of 2m from 0.27 to 0.46–0.80) (`results/full.jsonl`).
- Minimal: the level-1 graph of one run (1,163,162 vertices, 11,254,644 entries) replayed from
  pass 1 on, under 2 s per run. 1 thread: Q 0.6030–0.6036 over 10 visiting orders, no pass at
  the cap. 8 threads: min 0.4873 (w32) and 0.5918 (f64), 10 runs each. 16 threads: 25 of 140
  runs below 0.55 (`results/replay-base.jsonl`, `replay-t16.jsonl`,
  `replay-t16-guards-q0.jsonl`).

**Ruled out.** f32 quotient weights: f64 and w32 give the same distribution at 16 threads
(mean 0.5787 and 0.5755, 50 runs each) and identical results at 1 thread. Page-cache thrash
under 16 GiB: runs collapse under 24G too, and in-RAM replays collapse. `--min-ratio 3`:
level compaction runs after `run()` and only composes levels. Machine state: collapses happen
in replays at load average ~2 and in full runs at 15–50. The deterministic mode: 0.6036 in
every replay, also with 2, 4, 16, 64 sub-rounds and #18's L64k rule (these oscillate: passes
hit the cap, but they did not collapse; 1 run each, printed by hand, README § 3).

**Guards on the 16-thread replay** (40 runs each, w32; `results/replay-t16-guards.jsonl`,
`replay-t16-guards-q0.jsonl`, `replay-heavy-threads.jsonl`):

| guard | Q mean [min, max] | passes at the cap (mean) |
|---|---|---|
| none (50 runs) | 0.5755 [0.4456, 0.6037] | 2.2 |
| iteration cap 5 | 0.5643 [0.4134, 0.6036] | 3.6 |
| stop on the true gain | 0.5325 [0.2289, 0.6016] | 0 |
| rollback of an iteration that lowers Q | 0.6011 [0.5923, 0.6036] | 0 |
| heavy rule, θ = 0.01 | 0.6034 [0.6033, 0.6036] | 0 |
| heavy rule, θ = 0.001 | 0.6034 [0.6034, 0.6034] | 0 |
| heavy rule, θ = 0.001, 4 and 8 threads, f64 and w32 (80 runs) | 0.6034 [0.6034, 0.6034] | 0 |

**The heavy-vertex rule.** In each asynchronous sweep, vertices with k_u > θ·2m are skipped by
the parallel sweep and visited by one thread after it. At most 1/θ vertices qualify, and no two
of them move at the same time; a race between two light vertices misjudges a gain by at most
2θ². On full Friendster runs with θ = 0.001: Q 0.5996–0.6089, 6 of 6 runs, no pass at the cap
(`results/full-heavy.jsonl`). No vertex of Friendster level 0 qualifies (largest degree 5,214,
1.4·10⁻⁶ of 2m). Its cost was not measured. Replays with it took a median 0.17 s against
0.51 s without, because passes converge (exploratory, trace included).

**Other graphs and Leiden.** On lj and orkut (6 visiting orders per cell, 1/4/16 threads) no
pass reaches the cap, and the rule does not change Q beyond the order spread
(`results/small.jsonl`, `small-heavy.jsonl`). The orkut Leiden "drift" (0.6836 at 1 thread,
0.6743 at 32) is visiting-order variance: at 1 thread, the order alone spans 0.6631–0.6836
(0.6836 is today's order); the 16-thread mean is 0.0003 below the 1-thread mean. Async
Leiden on Friendster (m102, out of core, 24G, 16 threads): Q 0.6044–0.6066 in 3 runs without the
rule and 0.6045–0.6056 in 3 with it, no pass at the cap (`results/leiden-ooc.jsonl`). Six runs
cannot exclude a rare collapse.

**Consequence for #57:** the asynchronous `fast` mode may ship only with the heavy-vertex rule
(θ = 0.001), in Louvain and Leiden local moving. The iteration cap stays as a bound on work,
not as a guard. Not done: 32 threads, unlimited memory, an idle full-graph run, the rule in
the deterministic branch, θ other than 0.01 and 0.001, non-social graphs.

---

## M1-04 — the sub-round rule of deterministic Leiden (#18; 2026-11-26, shared machine)

**Every time and every det/async ratio here is exploratory** (load average 15–37; other
processes kept 3–23 cores busy). Modularity, hashes, sub-round counts, iterations and work
do not depend on load. Write-up and rows: `9f0476a5d069:lab/m1-04-det-leiden-scaling/README.md` and
`results/` (PR #208). Code: `lab/b2-leiden` (f64 weights) and `9f0476a5d069:lab/m1-02-ooc-leiden` for
Friendster; the drivers are `79446ebc88b2:lab/m1-04-det-leiden-scaling/ab.py`,
`counts.py` and `seeds.sh`. In-process kernel time, no `fsync`, 8 GiB limit (24 GiB for
Friendster), at most 16 threads. Ratios are medians of in-block ratios over 5 rounds.

**The rule.** Sub-rounds per level = clamp(next_pow2(n_level / 65536), 4, 1024) (`L64k`),
a function of the current level's vertex count only. It is the rule of
`everygraph-community`.

| Measure (lj, orkut; 1 and 3 iterations) | Today's rule (`auto`, 256–1,024) | `L64k` | Source |
|---|---|---|---|
| det/async time, 16 threads (exploratory) | lj 3.39, 3.15; orkut 2.55, 2.09 | lj 2.04, 1.86; orkut 1.53, 1.43 | `results/summary-lj-orkut.json` |
| time ÷ `auto`'s, 16 threads (exploratory) | 1.00 | 0.59–0.73 | same |
| time ÷ `auto`'s, 4 threads (exploratory) | 1.00 | 0.74–1.03 | same |
| sub-rounds, all threads / one thread (lj, 1 iteration) | 3,087 / 15,809 | 905 / 239 | `results/counts-lj-orkut.jsonl` |
| mean modularity over 7 schedule seeds (lj 1 it., orkut 1 it.) | 0.7506, 0.6702 | 0.7506, 0.6721 | `results/seeds-lj-orkut.jsonl` |
| levels ended at the 20-iteration cap (lj 1 it., orkut 1 it.) | 1, 0 | 6, 2 | `results/counts-lj-orkut.jsonl` |

- **A small constant (4–64 sub-rounds) does not work.** It raises total work 1.4–2.3×
  (lj, 1 iteration: 10.4–16.6 level-0 passes against 7.5), and 1–9 levels end at the cap.
- **Determinism holds for every rule:** one hash per (graph, iterations, rule) over 1, 4
  and 16 threads, 36 of 36 combinations; 0 disconnected communities.
- **Missed: the ≤ 1.5× target at 16 threads.** Target 1.5×; measured lj 2.04 and 1.86,
  orkut 1.53 and 1.43 (exploratory, loaded machine). The rest of the cost is level-0 local
  moving (1.5–2.1× async) and refinement (1.8–3×), which no sub-round rule changes, and
  non-convergence on coarse levels.
- **Found, not asked:** deterministic modularity on orkut is about 1 point below async at
  1 iteration (0.6702–0.6725 over 7 seeds against 0.6816 over 11 runs); on lj it is
  slightly higher (0.7498–0.7511 against 0.7494).
- **Friendster** (out of core, 24 GiB, 16 threads, one run each, exploratory): det/async
  `auto` 1.44, `L64k` 1.31; Q 0.6055–0.6057; hashes identical at 8 and 16 threads.
- **1 thread:** det/async 0.95 (lj) and 1.24 (orkut), one round, loaded.

**Not done.** No idle-machine run: the official table (`79446ebc88b2:bench/specs/det-leiden.toml`)
was never run and is owned by #259 (performance pass). No per-phase profile
(barrier wait, decide, commit); the afterburner and colouring candidates were not tried.

---

## M1-06 — connections on the map with nothing selected (#20; 2026-11-26, shared machine)

**Counts and checks are load-independent; frame-time ratios are exploratory** (load 1–55,
states interleaved in one page). Sources: `9f0476a5d069:lab/m1-06-edge-rendering/results/` and PR #275,
which holds the commands. Graphs: lj and orkut, the lab map (cap-64 hierarchy, lab tiles).
The design choice is in `design/DECISIONS.md` (2026-11-26, "Connections with nothing
selected").

- **The exact matrix of each parent's children.** Oracle on every tree node: 0
  mismatches on 1,579,902 (lj) and 857,967 (orkut) nodes; all 34,681,189 and 117,185,083
  edges assigned. The pair weights of the 26 lj top regions that are level-6 communities
  equal lab b2's quotient graph on 325 pairs (`results/overview_{lj,orkut}.json`).
- **The strongest links alone miss the coupled pairs.** On lj the 12 heaviest links show
  25% of the weight between the 71 top regions; 11 of 12 touch the largest region; 0 of the
  10 most tightly coupled pairs are among them. On orkut (14 top regions) 12 links show 79%.
  The matrix shows 100% (same files).
- **Bytes** (load-independent): the matrices of every parent are 11.2 MB gzip on lj (1.25%
  of the 895 MB map) and 8.5 MB on orkut (1.10%); largest parent block 11.9 KB and 6.2 KB.
  The top-partner glyph adds about 2.2% (lj) and 1.5% (orkut) of raw tile bytes: arithmetic
  from bubble counts (`results/tiles_*.json`), not a rebuilt tile.
- **Frame cost** (exploratory, Canvas 2D preview, 1080×807; Chromium on the GPU,
  SwiftShader, Firefox): glyph 1.01–1.10× a plain frame, 12 ribbons 1.14–1.20×, 50 ribbons
  1.25–1.50×, a 20-link selection 1.45–1.86× (`results/preview_*.json`).
- **Zoom consistency** (load-independent): 36,293 lj nodes (0.91%) and 20,544 orkut nodes
  (0.67%) appear at one zoom, vanish at the next and come back; no region vanishes
  (`results/popping_{lj,orkut}.json`).
- **Contrast:** the light theme's region outlines d3 and d5 measure 2.67–2.68:1 against
  their tint, below WCAG 1.4.11's 3:1 (`results/contrast.json`); for #77.

**Not done.** The task study with 3–5 people (no participants; moved to #73). Distance-
adaptive aggregation, per-tile bundling and ego edges from a per-node section were not
prototyped; ego-edge bytes were not measured.

---

## M1-07 — layout area and the gap between top regions (#21; 2026-11-26, shared machine)

**Quality metrics and areas are deterministic; times are exploratory** (load 6–147).
Write-up and every row: `9f0476a5d069:lab/m1-07-layout-area/results/README.md` (PR #258). Code:
`9f0476a5d069:lab/e-map/gmap`; lj and orkut, the #175 hierarchy, 8 threads, f32 positions.

| Measure (lj, orkut) | `hcls` (disc packing + stress) | `cells` (power-diagram cells) | `cellsd` (cells inside bubbles) |
|---|---|---|---|
| map area covered by node discs | 1.7%, 1.7% | 64.0%, 65.8% | 8.9%, 7.7% |
| NP₁ | 0.335, 0.115 | 0.197, 0.093 | 0.286, 0.109 |
| ground-truth 10-NN | 0.792, 0.533 | 0.755, 0.493 | 0.783, 0.524 |
| top-region edges ÷ random pair (median) | 1.037, 0.876 | 1.024, 0.924 | 1.030, 0.908 |
| time at 1 thread ÷ `hcls` (exploratory) | 1.00 | 2.92, 2.36 | 5.41, 3.27 |

- **Cells give 39–40× more area to nodes but lose every local and community measure** and
  do not fit the approved bubble style. The layout to build (#67) is `hcls`.
- **The gap between top regions is not member placement.** A pull of each child towards
  its outside neighbours (`hclsb`) moves the regions' centroids with it; the facing measured
  from the centroid stays 0.02 (lj) and 0.00 (orkut), and 3×–100× stronger pulls change
  nothing (`gap_extra_<g>.json`). On lj an edge between top regions goes to the region
  ranked 46th of 70 by centroid distance (median); only 2.6% go to one of the 3 nearest.
- **Determinism:** positions, tree and order byte-identical at 1 and 8 threads, 36 of 36
  files (`determinism.txt`).

**Not done.** Disc packing with compaction or a larger φ; a placement of linked top
regions next to each other; any idle-machine time.

---

## M1-09 — node orders against our codec and kernels (#23; 2026-11-26, shared machine)

**Sizes, log-gap costs and modularity are load-independent; kernel ratios are
exploratory** interleaved A/B in one process (load 25–75; A/A rows within ±7% on CPU
time, up to 0.64 on wall time). Write-up and rows: `9f0476a5d069:lab/m1-09-hierarchy-order/results/README.md`
(PR #241). Codec: `everygraph-format` codec 0, index included. Kernels: the edge-map proof
kernels, 16 threads.

Codec 0 bits per entry, change against the input ids (`results/summary.txt`):

| order | lj | orkut | twitter-sym | Friendster |
|---|---|---|---|---|
| random | +25.8% | +16.0% | +31.3% | +5.3% |
| Leiden hierarchy DFS | −14.2% | −12.2% | +7.6% | −15.2% |
| hierarchy DFS, cap 64 | −16.7% | −13.6% | +11.5% | not run |
| BP (lab) | −12.5% | −16.4% | −8.3% | not run |

- **No order is better on every graph.** twitter-sym's input ids are already a good order:
  the hierarchy DFS makes it 7.6–11.5% larger. A default order must not make a graph worse.
- **The log-gap cost predicts our bits:** Pearson 0.998–1.000 within each graph across its
  orders, so an order can be ranked from one pass without encoding.
- **BV gains more than our codec from the same order:** best order −24% (lj) and −29%
  (orkut) BV bits against −16.7% and −16.4% for codec 0 (`results/bv.jsonl`).
- **Random ids slow every kernel on every graph** (exploratory): PageRank 1.05–2.08×, BFS
  1.07–1.61×, WCC 1.09–2.08×, wall and CPU time both above 1 in every row.
- **BP is slow:** 74 s (lj), 282 s (orkut), 9,714 s (twitter-sym) at 16 threads on the
  loaded machine (exploratory). Our BP is weaker than the paper's on LiveJournal (11.91 BV
  bits against their 10.73; different graph files, not like for like).

**Not done.** uk-2005 (not in the data directory); LLP and BP on Friendster; LLP on
twitter-sym; the layout half of the issue; production kernels; any idle-machine time.

---

## M1-12 — the lab viewer without a discrete GPU (#26; 2026-11-26, shared machine)

**Every time is exploratory** (load 1–55, `9f0476a5d069:lab/m1-12-viewer-no-gpu/results/load.txt`):
ratios within one run, or frames drawn per second. Bytes are load-independent. Sources:
`9f0476a5d069:lab/m1-12-viewer-no-gpu/results/` and PR #275, which holds the commands. Headless
Chromium 159 on the RTX 4090 and on SwiftShader; lj and orkut lab maps.

- **On the GPU** a frame (draw + `readPixels`) stays at or below the 0.2 ms timer
  resolution in every view, and the session draws 60 frames per second
  (`results/viewer_{lj,orkut}_chromium-gpu.json`).
- **On SwiftShader, caps on entities help only down to about 600;** below that, pixels set
  the cost. At node level a 600 cap gives 0.37–0.54 of the uncapped frame; half resolution
  plus 600 gives 0.16–0.21 (`results/viewer_*_chromium-swiftshader*.json`).
- **The software defaults:** half resolution while moving, 600 edges and nodes, draw only
  on change: 25–40 frames per second while moving in the scripted dive, also with 4 CPUs,
  against 5–11 fixed. The adaptive caps gave 15–33 and oscillated; they stay off by default.
- **First view:** lj 161,383 B in 18 requests, orkut 134,820 B in 17, in every configuration.
- **Firefox:** headless Firefox 159 cannot create WebGL on this host
  (`results/firefox_webgl.jsonl`); the viewer then shows its message. Range requests,
  workers, `DecompressionStream` and `OffscreenCanvas` work in both browsers
  (`results/probe.json`).

**Not done.** No integrated Intel or AMD GPU, no Apple-silicon laptop, no Safari, no Firefox
with a display: this host has none. Moved to #77.

---

## M1-14 — seeded relabelling at ingest (#146; 2026-11-26, shared machine)

**Answered in part** by the #23 runs (PR #241; `9f0476a5d069:lab/m1-09-hierarchy-order/results/README.md`,
section "#146"). Sizes and modularity are load-independent; kernel ratios are
exploratory, as in § M1-09.

- **A random relabelling costs storage:** codec 0 +25.8% (lj), +16.0% (orkut), +31.3%
  (twitter-sym), +5.3% (Friendster); BV +61% and +31% on lj and orkut.
- **It slows every kernel on every graph** (§ M1-09).
- **Leiden quality in RAM** (lab b2, 16 threads, 3 async runs each; `results/leiden_orders.jsonl`):

| graph | stored order, visit | Q |
|---|---|---|
| lj | input ids, block order (ADR 0015) | 0.7491–0.7505 |
| lj | BP, storage order | 0.7548–0.7566 |
| lj | random, storage order | 0.7476–0.7549 |
| orkut | input ids, block order | 0.6756–0.6829 |
| orkut | BP, storage order | 0.6631–0.6731 |
| orkut | random, storage order | 0.6663–0.6838 |

  On lj BP in storage order matches block order; on orkut both locality orders stay 0.5–1
  point of Q below block order. Deterministic mode gives one Q per order, the same for both
  visits.
- **Decision:** no relabelling at ingest; ADR 0015's order stays.

**Not done.** The out-of-core arm at 16, 8 and 4 GiB, the issue's motivating case, was never
run; it moved to #60 (out-of-core Leiden). "Leiden's quality does not need relabelling"
rests here on lj only; the web, road and weighted families are in "Quality of the
communities" below.

---

## M1-15 — mmap hints and a budgeted block cache (#172; 2026-11-26, shared machine)

**Bytes read are load-independent; times are exploratory** (load 14–34). Write-up and rows:
`9f0476a5d069:lab/m1-15-mmap-hints-block-cache/results/README.md` (PR #221); decision in ADR 0029.
Friendster, 16 threads; bytes are the process's `read_bytes`, page-fault reads included.
Code: `9f0476a5d069:lab/e-map/gmap`, `9f0476a5d069:lab/m1-02-ooc-leiden` (`src/bcache.rs`), and
`79446ebc88b2:lab/m1-15-mmap-hints-block-cache/cgprobe.py`.

| Case | Default advice | `MADV_RANDOM` | Lab block cache, 4 KiB frames | Source |
|---|---|---|---|---|
| layout, uncompressed CSR 15.5 GB, 16 GiB | 578–652 GB | 0.163× the bytes | — | `layout_16g.jsonl` |
| Leiden level-0 local moving + refinement, 8 GiB | 375 GB | 0.152–0.154× (per phase) | 62.5 GB | `leiden_ooc.jsonl`, `leiden_cache*.jsonl` |
| same, 4 GiB | 799–933 GB | 0.073–0.088× (per phase) | 87.3 GB | same |
| cold `neighbors` query | 256 KiB | 8.2 KiB | — | `pq_cold.jsonl` |

- **`MADV_RANDOM` hurts when the working set fits:** the layout under 32 GiB read 133.6 GB
  against 15.3 GB and took 2.9× the time, because global reclaim took the unprotected
  pages (one run, exploratory).
- **Whole-run `MADV_RANDOM` is wrong for Leiden:** its sequential aggregation becomes
  1.44–1.58× slower (exploratory). Per-phase advice is ADR 0029's decision.
- **Missed: the ≤ 1.5× time target of the block cache.** Target: level-0 local moving at
  8 GiB within 1.5× of in RAM. Measured: 1.9–2.2× (80.9–91.3 s against 42.0 s in RAM, same
  session, exploratory). Its reads are synchronous.
- The product block cache built later read more bytes than `MADV_RANDOM` at equal memory
  (§ Review 2026-12, N6) and is deleted (#411).

**Not done.** No official run: the `mmap-hints` run
(`79446ebc88b2:bench/specs/mmap-hints.toml`) is dropped, because the cache it compared is
deleted. One graph, one layout hierarchy, async Leiden only; `MADV_SEQUENTIAL` not tested.

---

## Official product runs against their targets (2026-11-27, idle machine)

Two official runs of the product missed the targets that their issues set. Each row is
target, measured, source. Like-for-like conditions are in the row.

**Streamed regime (#46; D-08).** `bench/results/semi-external/20261127T002845Z-2510b9c16c0a.jsonl`:
Friendster, PageRank f32, 10 iterations, 16 threads, in-process kernel time, compressed
storage streamed in 4 MiB windows with buffered reads, against the same kernel with the
compressed graph in the heap (20 GiB limit). Medians of 3 repetitions.

| Target | Measured |
|---|---|
| streamed ÷ in memory ≤ 1.35× at 2 GiB (#46; ADR 0011) | **1.47×** (51.0 s against 34.7 s) |
| anonymous peak ≤ 1.6 GB | **1.70 GB** at 2, 4 and 8 GiB |
| twitter-sym repeated scans, raw stream ÷ compressed stream 4× (PageRank f32, 8 GiB) | **1.87×** (26.8 s against 14.4 s; best of 3 in one process, median of 3 processes) |

In the same file, components (sampled) streamed under 8 GiB take 2.1× the time in memory
(1.01 s against 0.48 s). The cause is the buffered read mode (ADR 0011, "The product's
streamed regime (#46) and the review of 2026-12"; exploratory).

**Parity with GAP (the M3 exit bar).** `bench/results/references/20261127T023349Z-2510b9c16c0a.jsonl`:
orkut, uncompressed arrays in memory, 16 threads, in-process kernel time, medians of 6
processes (`bench/results/README.md`). Target: GAP's time. Everygraph ÷ GAP:

| Kernel | Measured |
|---|---|
| BFS with parents | 5.4× (0.0836 s against 0.0156 s) |
| connected components | 1.43× (0.0181 s against 0.0127 s) |
| SSSP, f64 costs | 1.25× (0.232 s against 0.185 s) |
| PageRank, f64, 20 iterations | 1.11× (0.505 s against 0.456 s) |

Causes and work: REPORT § 4.2 (`docs/research/review-2026-12/REPORT.md`), #437
(#437) and #438 (kernel gaps). One graph, one host.

**Promised official runs that were not run** (D-23): the `det-leiden` table (§ M1-04) is
owned by #259; the product build on Friendster of #35 by #439; `mmap-hints` (§ M1-15) is dropped.

---

## Review 2026-12 — numbers refuted, corrected or narrowed, and the review's experiments

The review of 2026-12 (`docs/research/review-2026-12/REPORT.md`) re-measured some of
the figures above and read the sources of others. All its runs are exploratory, on this
host unless a row says otherwise; one official file is cited. Each row links the
write-up that holds the raw data. **M** marks a mechanism or a count that holds on any
graph and machine; **S** a ratio from the named graphs and this host only.

**Refuted, corrected or narrowed.** Do not quote the old figure.

| # | Old figure or claim | Where it was | What holds now | Evidence |
|---|---|---|---|---|
| N1 | Compressed neighbour throughput 2.1–2.5× slower than raw at 16 threads on orkut | #307, #337, ADR 0004 | **Refuted.** At the query level: 1.06× (orkut) and 0.98× (twitter-sym) with the Elias–Fano index; p50 at 16 concurrent queries passes ADR 0004's 1.5× on twitter-sym only with a flat index. Single-list latency fails it on both (1.66×, 2.18×). The source of #307's numbers is unknown. S | [r5 E1](research/review-2026-12/r5-storage/experiments/e1.md) |
| N2 | Out of core "close to in-RAM cost" (lab raw stream 1.08×, § Idle re-runs) | DESIGN § 2, promise 2 | **Lab only.** Product, official: 1.35–1.47× at 2 GiB, Friendster PageRank (`bench/results/semi-external/20261127T002845Z-2510b9c16c0a.jsonl`). The gap is buffered reads: direct reads give 1.07–1.11× for this compute-bound kernel (exploratory). A drive-bound kernel is not close: components 3.40× with direct reads, 1.44× fully resident. M (mechanism), S (ratios) | [r1 P1–P3](research/review-2026-12/r1-ooc/experiments/p1-p3.md), [r1 P2](research/review-2026-12/r1-ooc/experiments/p2.md), [r1 E4](research/review-2026-12/r1-ooc/experiments/e4.md), [r11 E2](research/review-2026-12/r11-architecture/experiments/e2.md) |
| N3 | No deterministic parallel Leiden exists (§ R item 3) | README, DESIGN | **Narrowed.** Thread- and platform-identical Leiden exists in RAM (clust-libreville-rs). Ours: identical also across budgets and storage tiers, out of core | REPORT § 4.3 (r3 T11) |
| N4 | No competitor offers partial residency | README, DESIGN | **Narrowed.** GraphMP, NXgraph, G-Store, ChunkGraph and TurboGraph++ size a resident set from the budget. Ours: out of core under a hard budget with results that do not depend on it | REPORT § 4.1 (r1 T14) |
| N5 | The planner's time constants (fit on orkut, `cost.rs`) | planner, `explain` | **Refuted out of sample:** off by 0.36–7.8×; two pass counts wrong; per-entry cost of random-state kernels grows 11× from orkut to Friendster. On the GitHub runners the guessed storage kind moved one estimate 23×, and in-memory estimates were 4–22× low. The time model is deleted; the plan shows no seconds | [r11 E3](research/review-2026-12/r11-architecture/experiments/e3.md), [runner probe](research/review-2026-12/r11-architecture/experiments/runner-probe.md) |
| N6 | The product block cache reads fewer bytes than `MADV_RANDOM` (ADR 0029's premise) | ADR 0029, #172 | **Refuted by its own table:** deterministic Leiden at 8 GiB read 305–331 GB against 263 GB with `MADV_RANDOM` | ADR 0029; REPORT § 4.3 |
| N7 | Regression gate: a threshold from one A/A run | bench gate, earlier "no regression" statements | **Unsound:** 47% false alarms on unchanged code; paired rounds inside one run give 0–2% per case. M (cause), S (rate) | [r7 E5](research/review-2026-12/r7-trust/experiments/e5.md) |
| N8 | The oracle's invariant checkers catch wrong outputs | oracle | **Too weak alone:** they accepted 10 of 10 seeded wrong outputs; certificates are needed. The oracle also refused zero weights that the semantics allow. M | [r7 E3](research/review-2026-12/r7-trust/experiments/e3.md) |
| N9 | Literature figures: Toggle Tree 2× over Liu for k-core; FastCC 10–55× over Afforest | issue texts | **Corrected at the source:** Toggle Tree 1.18× (Friendster) and 1.33× (Twitter), preprint, 4 sockets; FastCC 1.3–3.5× at 64–96 cores | REPORT § 4.2 (r2 T18), `coherence.md` |

**New measurements of the review** (not repeated above; the write-ups hold the numbers):

| Question | Result, in short | Write-up |
|---|---|---|
| Sampled or one-pass components when streamed? | directed out-lists: one pass is exact and 22% faster; symmetric lists: sampling 2.15× faster. M (bytes), S (speed) | [r2 C17](research/review-2026-12/r2-kernels/experiments/c17.md) |
| Is there a cliff where the estimate is smooth? | PageRank 1.20× from 10.75 to 11 GiB (streamed → in memory) on Friendster; components none. S | [r11 E4b](research/review-2026-12/r11-architecture/experiments/e4b.md) |
| One large segment or 1 GiB segments? | PageRank 1.00×, union–find 1.47–1.56× slower with segments; one segment runs 2^29-node WCC and PageRank in memory, peaks within 0.3% of the plan. M; S | [r8 E1](research/review-2026-12/r8-scale/experiments/e1.md) |
| Are memory estimates monotone in the budget? | yes, over 48,384 steps. M | [r7 E4a](research/review-2026-12/r7-trust/experiments/e4a.md) |
| Same bits and peaks on other machines? | one hash per case on five machines (this host, Linux x86-64 AMD and Intel, Linux arm64, macOS arm64 with 16 KiB pages, Windows); peaks under the estimate everywhere, equal across platforms to 0.1 MB. M (bits, peaks); S (two small graphs) | [runner probe](research/review-2026-12/r11-architecture/experiments/runner-probe.md) |
| Unused dependencies? Do release builds differ on the fuzz corpora? | one unused dependency (`xxhash-rust`, CLI); no difference over 4,253 inputs × 3 builds. M | [r7 E8](research/review-2026-12/r7-trust/experiments/e8.md), [r7 E10](research/review-2026-12/r7-trust/experiments/e10.md) |

Generality: almost every ratio above, old and new, comes from four symmetric social
graphs and this host. The validation matrix (REPORT § 8) is where they are checked on
other graph families, sizes, budgets and machines.

---

## M1-17 — chunked hub records before the `.eg` freeze (#174; 2026-12-01, shared machine)

**Counts are load-independent; times are interleaved A/B ratios** (load average 4–74).
Write-up, commands and tables: `9f0476a5d069:lab/m1-17-chunked-hub-records/README.md`; raw rows in its
`results/`. Decision: `docs/spec/eg-adjacency.md` § 4. Product kernels at `main` b84efff3
on the compressed adjacency, 16 threads unless said, `MemoryMax=16G`.

**The decode surplus on `main`, by cause** (prefix decode merged). Compressed BFS decodes
1.47× (orkut), 1.86× (twitter-sym) and 1.87× (Friendster) the entries it examines, from
the node of largest degree (1.74–2.04× from another node); #266 measured 8.47×, 16.25×
and 20.60× before prefix decode. Components: 1.76×, 1.69× and 1.67×.

- Whole-block decode: none left (decoded = handed on every run of eight graphs).
- List tails: all of the rest. They are the overshoot of prefix decode's pieces (16
  entries, then 4× the last). On the Kronecker graphs BFS decodes 3.5–4.9× what it
  examines: in the main bottom-up step on rmat-20-a570 a list is examined for 1.3
  entries on average and decoded for 6.8. Road graphs: 1.00×.
- Long lists decoded by one task: 1.00–1.08× of span in BFS and components on every
  graph but the small rmat-20-a570 (1.24×), in a span model in entries (an estimate).
  k-core on twitter-sym and sk-2005 is the exception in the model (2.75× and 1.38×): its
  exact counts decode each sampled hub in one task. The timed A/B below does not confirm it: decode is a small part of k-core's
  time.

**Timed A/B** (`ch ab`: product kernels over three arms of one source, interleaved, 5
rounds at 16 threads and 3 at 1 thread; chunks of 256, 1,024 and 4,096 entries, each
decodable alone; hub lists above 1,024 or 4,096 entries held raw; result hashes equal
across arms). Time of the arm over base in the same round, median:

| Case | chunks of 1,024 | raw lists above 1,024 |
|---|---|---|
| BFS, 3-hop, k-core, `PageRank`, forward lists of triangle counting; twitter-sym, sk-2005, Friendster; 16 threads | 0.81–1.09, no range wholly below 1 but one (sk-2005 BFS from the hub, 0.97) | 0.80–1.08; wholly below 1 on sk-2005 only: BFS from the hub 0.92, k-core 0.84 |
| the same at 1 thread (BFS, 3-hop, forward lists) | 0.91–1.12 | 0.87–1.14 |
| one hub's whole list, the 64 largest, 16 threads (twitter-sym, sk-2005) | 0.42, 0.54 | 0.29, 0.28 |
| common neighbours of 32 hubs and 256 nodes, 16 threads (twitter-sym, sk-2005) | 0.003, 0.001 | 0.005, 0.001 |

- Chunks of 256 are slower on twitter-sym: `PageRank` 1.41×, forward lists 1.35×.
- Times are from a loaded machine (load average up to 74): single-thread rounds of one
  cell range from 0.33 to 1.32. Both lab arms also skip the product's per-list target
  check, which favours them; this alone gives BFS 0.87–0.98× at one thread, so the
  sk-2005 BFS-from-hub cell (0.97) is not a gain of chunks. The no-gain result holds
  despite the bias.
- Restart offsets cost 0.011 bits per entry at 1,024 entries per chunk on twitter-sym
  and sk-2005 (0.055–0.069 at 256), against 16.09 and 11.09 bits per entry for the store.

**Decision: no-go for version 1** (`docs/spec/eg-adjacency.md` § 4): chunks gained only
on queries that read one hub. Hub lists held raw beside the store need no format change
and gain more on a hub's whole list (0.29× against 0.42×) and about as much on common
neighbours (0.0047× against 0.0035× on twitter-sym, ranges overlapping), at a memory
cost: raw lists above 1,024 entries hold 4.0 GB on twitter-sym and 5.5 GB on sk-2005,
against 1.6 and 1.7 GB of compressed hub records. An intersection against a hub that is
not held raw (out of core, or a small budget) is the case left; a later block codec value
can add a chunk directory, and one such block makes the adjacency unreadable to
version-1 readers.

**Not done.** No out-of-core or browser-tier run, so the case left is not measured. No
official run. Friendster ran close to its 16 GB limit (noisy) and without chunks of
256. SSSP, Leiden, and k-core and `PageRank` at one thread were not run. The chunked arm
is a lab construction (each hub's chunks a small adjacency of its own, decoded by nested
parallel tasks); a driver that hands each chunk to its own task was not built.


---

## F3-02 — the schedule of deterministic Leiden (#454; 2026-12-01, shared machine)

**Every time and time ratio here is exploratory** (load 6–63; other agents ran builds).
Modularity, hashes, sweep counts and bytes read do not depend on load. Production Leiden
through `leiden_bench` (in-process Leiden time), raw CSR source unless stated, 16
threads, greedy refinement, γ = 1, one run per seed, the arms of a seed run in one round
in rotated order, each under `systemd-run --user --scope -p MemoryMax=8G -p
MemorySwapMax=0` (twitter-sym 32G; Friendster 8G and 16G). "Before" is `main` at
7c785f19; "after" is the schedule of ADR 0015's amendment. Rows:
`bench/results/leiden-schedule/exploratory/20261201-*.jsonl`.

**Before against after against the fast mode** (7 seeds; twitter-sym 3; median [min,
max] of modularity; "against the spread" places the median of after in before's range):

| Graph | Iter. | Before: Q | After: Q | After against before's spread | Time, after ÷ before | Levels at the sweep cap, before → after | Fast mode: Q | After ÷ fast mode, time |
|---|---|---|---|---|---|---|---|---|
| web-google | 1 | 0.97755 [0.97745, 0.97761] | 0.97757 [0.97746, 0.97760] | in | 0.96 [0.88, 1.05] | 5 → 0 | 0.97748 [0.97742, 0.97751] | 1.42 |
| web-google | 3 | 0.97811 [0.97810, 0.97812] | 0.97812 [0.97809, 0.97812] | in | 1.00 [0.96, 1.15] | 5 → 0 | – | – |
| roadnet-ca | 1 | 0.99193 [0.99189, 0.99200] | 0.99213 [0.99209, 0.99215] | above | 1.02 [0.87, 1.12] | 10 → 9 | 0.99231 [0.99229, 0.99232] | 3.01 |
| roadnet-ca | 3 | 0.99315 [0.99311, 0.99318] | 0.99316 [0.99312, 0.99318] | in | 0.95 [0.75, 1.07] | 15 → 10 | – | – |
| lj | 1 | 0.75344 [0.74838, 0.75621] | 0.75250 [0.74644, 0.75630] | in | 0.90 [0.85, 1.01] | 6 → 0 | 0.75305 [0.74743, 0.75841] | 1.39 |
| lj | 3 | 0.76916 [0.76507, 0.77092] | 0.77015 [0.76573, 0.77103] | in | 0.99 [0.89, 1.05] | 8 → 1 | – | – |
| orkut | 1 | 0.67023 [0.66432, 0.68339] | 0.67359 [0.66424, 0.67962] | in | 0.99 [0.93, 1.36] | 3 → 0 | 0.67819 [0.67641, 0.68188] | 1.19 |
| orkut | 3 | 0.69135 [0.68852, 0.69739] | 0.68790 [0.68270, 0.69390] | **below** | 0.96 [0.51, 1.28] | 3 → 0 | – | – |
| twitter-sym | 1 | 0.46645 [0.46520, 0.47653] | 0.47704 [0.47675, 0.47829] | above | 1.04 [1.01, 1.50] | 2 → 0 | 0.47593 [0.47176, 0.48081] | 1.15 |
| europe-osm | 1 | 0.99838 [0.99837, 0.99839] | 0.99838 [0.99837, 0.99839] | in | 1.17 [0.97, 1.58] | 7 → 9 | 0.99887 [0.99887, 0.99887] | 2.96 |
| europe-osm | 3 | 0.99892 [0.99891, 0.99892] | 0.99893 [0.99892, 0.99893] | above | 0.96 [0.88, 2.80] | 17 → 18 | – | – |
| graph500-22 | 1 | 0.07038 [0.06981, 0.07054] | 0.06961 [0.06922, 0.06993] | **below** | 1.01 [0.74, 1.14] | 0 → 0 | 0.06999 [0.06926, 0.07026] | 1.07 |
| graph500-22 | 3 | 0.07515 [0.07473, 0.07531] | 0.07497 [0.07446, 0.07505] | in | 0.89 [0.79, 1.06] | 0 → 0 | – | – |

- **Same bits everywhere:** one hash per graph at 1, 4 and 16 threads (seed 1, seven
  graphs); on web-google, roadNet-CA, lj and orkut also over the streamed, memory-mapped,
  compressed and block-cached sources and under a budget near the peak (four threads
  through the cache too). Friendster's level 0 gives one hash at 8 GiB through the cache
  and at 16 GiB through a memory map.
- **Orkut, three iterations,** is below before's range by its median over seeds 1–7
  (0.68790 against 0.68852–0.69739). Over seeds 1–14 it is inside (median 0.68727 in
  0.68156–0.69739), with a mean 0.0022 lower (0.68710 against 0.68927).
- **graph500-22** (Kronecker, Q about 0.07) loses about 1% at one iteration, on every
  seed. Swap prevention costs it, not the blocks: with blocks of one node and E1's
  cancellation rule, Q is 0.06737–0.06793 over 5 seeds, the same as with blocks.
- **The block size is not a constant** (E forced at every level, E1's cancellation rule,
  7 seeds, one iteration):

  | Graph | E from counts | E = 2^10 | E = 2^12 | E = 2^14 | level-0 sweeps at 2^10, 2^12, 2^14 |
  |---|---|---|---|---|---|
  | web-google | 0.97757 [0.97752, 0.97761] | 0.97755 [0.97753, 0.97760] | 0.97756 [0.97755, 0.97760] | 0.97756 [0.97738, 0.97760] | 4, 4, 4 |
  | roadnet-ca | 0.99213 [0.99209, 0.99220] | 0.99212 [0.99205, 0.99216] | 0.99213 [0.99207, 0.99219] | 0.99209 [0.99204, 0.99217] | 7, 9, 12 |
  | lj | 0.75109 [0.74607, 0.75637] | 0.75291 [0.74661, 0.75679] | 0.75134 [0.74693, 0.75572] | 0.75108 [0.74591, 0.75640] | 5, 6, 6 |
  | orkut | 0.67073 [0.65764, 0.68058] | 0.67089 [0.66347, 0.67974] | 0.67385 [0.00294, 0.67973] | 0.67074 [0.65765, 0.68057] | 6, 6, 6 |
  | europe-osm | 0.99838 [0.99837, 0.99839] | 0.99839 [0.99838, 0.99840] | 0.99839 [0.99837, 0.99840] | 0.99838 [0.99838, 0.99839] | 4, 4, 4 |
  | graph500-22 | 0.06801 [0.06744, 0.06835] | 0.06783 [0.06707, 0.06830] | 0.06776 [0.06743, 0.06815] | 0.06801 [0.06744, 0.06822] | 3, 3, 3 |

  Forced to 2^12, orkut seed 1 collapsed to Q 0.0029 (3 communities): a coarse level of
  38 nodes was one block, so every node decided at once. Hence E from counts (ADR 0015,
  "Amendment").
- **Swap prevention, two forms** (5 seeds, one iteration, the rule's blocks): cancelling
  the moves to the larger label gives graph500-22 0.06787 [0.06744, 0.06835] and orkut
  0.66473 [0.65764, 0.67762]; keeping the direction of larger total gain gives 0.06961
  [0.06922, 0.06981] and 0.67124 [0.66424, 0.67962]; none gives 0.07028 and 0.67086 but
  roadNet-CA 0.72220 and 5–7 levels at the sweep cap. On roadNet-CA, lj and web-google
  the two forms are within 0.0003.
- **Friendster out of core** (level 0 only, `--source cached`, 2.5 GiB of 4 KiB frames,
  direct reads, K = 64, `MemoryMax=8G`; the store's data part 10.3 GB): before 330.7 GB
  (both runs), after 288.0 and 287.5 GB. Local moving alone (refinement off): before
  106.5 GB, after 63.2 GB; less the 20.3 GB that whole scans read, that is 2.09 and
  1.04 stores per sweep (4 sweeps). Refinement still reads 224–225 GB, about 21.8 stores. Times: after ÷
  before 0.81 and 0.77, local moving alone 0.81.

## F3-05 — refinement out of core: options B and D (#532; 2026-12-01, shared machine)

**Every time ratio here is exploratory** (load 3–52; other agents ran builds and
benchmarks). Modularity, hashes, counts and bytes read do not depend on load. Lab arms on
the product's schedule (`9f0476a5d069:lab/f3-05-refinement-ooc/`, `arms.patch`, chosen by
`EG_REFINE`): `today` (a refinement sub-round per node), `b` (option B: a sub-round per
block of local moving, block-sequential with a per-block overlay, frozen state across
blocks), `d` (option D, pLeidenR: one drawn neighbour per node, a forest, prefix of
positive gains; `dbest` picks the largest gain). Deterministic mode, greedy refinement,
16 threads, each case under `systemd-run --user --scope -p MemoryMax=… -p
MemorySwapMax=0`. Rows: `bench/results/refinement-ooc/exploratory/20261201-*.jsonl`;
commands and the full tables in the lab README.

**Bytes, level 0, block cache of about a quarter of the store** (direct reads, K = 64,
seed 1; 8 GiB, twitter-sym 16 GiB; Friendster 2.5 GiB of frames at 8 GiB, two rounds,
run without `--seed`, so the bench's seed 0):
stores read by refinement in its pass, and in total:

| Graph | Today | B | D | Refinement off, total |
|---|---|---|---|---|
| web-google | 21.24 / 28.51 | 1.04 / 8.29 | 1.95 / 9.23 | 6.26 |
| roadNet-CA | 37.31 / 56.65 | 1.22 / 20.38 | 1.77 / 20.95 | 18.26 |
| lj | 60.03 / 69.38 | 1.04 / 10.35 | 1.96 / 11.31 | 8.32 |
| orkut | 25.09 / 34.43 | 1.05 / 10.43 | 1.96 / 11.37 | 8.38 |
| twitter-sym | 24.49 / 30.60 | 1.04 / 7.17 | 1.96 / 8.13 | 5.13 |
| Friendster | 21.53–21.65 / 28.62–28.74 | 1.01 / 8.11 | 1.89–1.96 / 9.00–9.10 | 6.12 |

- **Friendster level 0 at 8 GiB** (store data 10.32 GB): today 295.4 and 296.7 GB, B
  83.7 GB (both rounds), D 92.9 and 94.0 GB, refinement off 63.1 and 63.2 GB. Peak RSS
  6.78–6.93 GiB in every arm with refinement. Time ÷ today, paired by round: B 0.37 and
  0.41, D 0.38 and 0.39. One level gives one partition in every arm
  (`d6e3ae5f3626bed9`, as in § F3-02): refinement acts on the next level.
- **Quality in RAM** (7 seeds, Q median against today's range; one and three
  iterations; twitter-sym one iteration):

  | Graph | Iter. | Today: Q | B: Q | B against today | B time ÷ today | D against today | dbest against today |
  |---|---|---|---|---|---|---|---|
  | web-google | 1 | 0.97757 [0.97746, 0.97760] | 0.97757 [0.97751, 0.97761] | in | 1.04 | **below** | in |
  | web-google | 3 | 0.97812 [0.97809, 0.97812] | 0.97812 [0.97809, 0.97813] | in | 1.01 | **below** | **below** |
  | roadnet-ca | 1 | 0.99213 [0.99209, 0.99215] | 0.99232 [0.99228, 0.99234] | above | 0.99 | above | above |
  | roadnet-ca | 3 | 0.99316 [0.99312, 0.99318] | 0.99317 [0.99315, 0.99318] | in | 0.89 | **below** | **below** |
  | lj | 1 | 0.75250 [0.74644, 0.75630] | 0.75211 [0.74611, 0.75656] | in | 0.96 | **below** | in |
  | lj | 3 | 0.77015 [0.76573, 0.77103] | 0.77027 [0.76562, 0.77099] | in | 1.00 | **below** | in |
  | orkut | 1 | 0.67359 [0.66424, 0.67962] | 0.67163 [0.66681, 0.67990] | in | 0.99 | in | in |
  | orkut | 3 | 0.68790 [0.68270, 0.69390] | 0.69352 [0.68624, 0.69429] | in | 1.01 | **below** | in |
  | twitter-sym | 1 | 0.47802 [0.47675, 0.48036] | 0.47789 [0.47480, 0.48014] | in | 1.00 | SIGKILL at 32 GiB | SIGKILL at 32 GiB |

- **twitter-sym rests on seeds 4–7, added after seeds 1–3 (optional stopping).** With
  seeds 1–3, B's median (0.47667) was below today's range (0.47675–0.47829). Paired by
  seed over 7 seeds, B is lower on 5 (mean −0.085%, worst −0.47%, seed 2). The D and
  dbest runs ended with SIGKILL under the 32 GiB limit on a loaded machine; which killer
  was not recorded. Today's seed 6 was killed once while other jobs ran
  and completed when re-run alone.
- **D grows the next level.** Level-1 quotient entries ÷ today (median, one iteration):
  orkut D 2.63, dbest 2.64; lj 1.12 and 1.35; twitter-sym D 1.50 (seed 1, a run stopped
  after two levels at 33.6 GB of RSS); B 0.87–0.99 on every graph.
- **Same bits.** One hash per graph and arm at 1, 4 and 16 threads (seed 1; twitter-sym
  today and B). Full runs through the block cache give the raw source's hash in all 20
  cases (web-google, roadNet-CA, lj, orkut × today, B at 16 and 4 threads, D, dbest).
- **Decision:** option B (ADR 0015, second amendment); #60 implements it.
  Not done: greedy refinement only (randomized and directed refinement go to
  #60), option E built, twitter-sym at three iterations, sk-2005, budgets below a
  quarter of the store.

## F2-22 — SSSP's relaxation waited on a row copy (#553; 2026-12-01, shared machine)

**Every time ratio here is exploratory** (load 2–40; other agents ran builds and
benchmarks). Instruction and store-to-load conflict counts do not depend on load; cache
fill counts do. `edge_map_bench run --source raw --kernel sssp` (uniform costs, f64,
in-process kernel time), 8 GiB scope. "Base" is `main` before #548 (aa77f5db), "main" is
#548 (Buckets, 1939e9c2), "head" adds `#[inline(always)]` to `Step::relax` (7bbacd60):
the counters and the A/B tables below ran on these three commits. The fusion-queue
changes of #563 (08e41372) against 7bbacd60, 16 threads unless stated: roadnet-ca 0.934
[0.810, 1.177], europe-osm 0.997 [0.958, 1.034], web-google at one thread 0.993 [0.987,
1.005].

- **The cause is not the order of the relaxations.** At one thread, the rounds hold the
  same nodes in both builds (the same counts and entries per round, in increasing order),
  yet the same rounds take about 1.35× as long. The old near/far SSSP built on #548's
  framework (`list_into` restored) is as slow as main (1.30× base), so the slowdown is
  not in `Buckets`.
- **The cause is a failed store-to-load forward per row.** The driver writes each `Row`
  with 8-byte stores and hands the body a pointer; after #548 the body (with `relax` a
  separate call) copies it with 16-byte loads first. Zen 4 cannot forward such a load:
  it waits until the stores retire, so each row waits for every older miss, and the misses
  of consecutive rows no longer overlap. `ls_bad_status2.stli_other` per run on
  web-google at one thread: base 3.7 M, main 9.0 M, head 5.0 M. An old-style driver
  call (no `Stop` check, so the body is inlined into the run loop) also gives 4.0 M.
  Other frontier kernels do not show it (k-core, BFS, components: equal or fewer
  conflicts than base).
- **Counters per run** (`perf stat`, difference of 6 and 2 iterations, over 4):

  | graph, threads | build | cycles | instructions | DRAM demand fills | L3 fills | store-to-load conflicts |
  |---|---|---|---|---|---|---|
  | web-google, 1 | base / main / head | 910 / 1312 / 869 M | 1074 / 1038 / 1008 M | 3.8 / 5.0 / 3.7 M | 14.0 / 10.6 / 11.6 M | 3.7 / 9.0 / 5.0 M |
  | web-google, 16 | base / main / head | 2586 / 2345 / 1888 M | 1460 / 1244 / 1206 M | 2.9 / 3.3 / 2.6 M | 14.7 / 12.1 / 12.8 M | 6.3 / 9.6 / 5.8 M |
  | orkut, 1 | base / main / head | 10877 / 13946 / 11059 M | 13512 / 13959 / 13861 M | 68.5 / 79.7 / 65.7 M | 128 / 122 / 135 M | 11.9 / 26.2 / 13.6 M |
  | orkut, 16 | base / main / head | 19611 / 21034 / 17447 M | 14344 / 14520 / 14417 M | 25.9 / 34.3 / 25.6 M | 168 / 164 / 172 M | 19.7 / 29.9 / 17.6 M |

- **What is left at 16 threads is `Buckets`' own work.** On web-google at 16 threads the
  rounds take the same time in base and head (about 20 ms per run each); head's pops take
  22–29 ms, and base spends about 25 ms outside its rounds (setup included). Per run on
  orkut at 16 threads: 64 ms of pops (the moved nodes' distribution 13 ms, bucket 0's
  filter 9 ms, the redistribution of higher buckets 22 ms, the pop's dedup into a set
  16 ms), against about 37 ms of near/far work in base (an estimate: base's 87 ms
  outside the rounds less head's 48 ms of setup, which both builds share). A distribution that reads each key once cuts
  web-google at 16 threads to 0.98× base, but its scratch is 24 bytes per moved node
  against the 8 that k-core declares: not merged. Since #596 the buckets are node sets,
  and § F2-25 follows this up.
- **Interleaved A/B** (`everygraph-bench run --interleave --compare-by build=base`, 10
  rounds, median of 3 iterations per process; ratio with its 99.58% sign-test interval,
  95% over the 12 pairs together; one hash per graph across the three builds):

  | graph | threads | main ÷ base | head ÷ base | head ÷ main |
  |---|---|---|---|---|
  | web-google | 1 | 1.307 [0.719, 1.388] | 0.958 [0.534, 0.984] faster | 0.735 [0.695, 0.754] faster |
  | web-google | 16 | 1.244 [1.124, 3.963] slower | 1.146 [1.029, 1.416] slower | 0.921 [0.316, 1.259] |
  | orkut | 1 | 1.216 [0.949, 1.328] | 1.109 [0.906, 1.666] | 0.898 [0.874, 1.255] |
  | orkut | 16 | 1.165 [0.864, 1.292] | 1.141 [0.821, 1.263] | 0.972 [0.870, 1.058] |
  | roadnet-ca | 16 | 0.683 [0.584, 1.109] | 0.590 [0.490, 0.673] faster | 0.848 [0.570, 0.980] faster |
  | europe-osm | 16 | 0.432 [0.413, 0.511] faster | 0.373 [0.352, 0.442] faster | 0.860 [0.762, 1.033] |

  twitter-sym (compressed store, memory-mapped, 16 threads, 24 GiB scope, 10 rounds,
  head ÷ base): SSSP 0.958 [0.873, 0.991], strong components 0.997 [0.970, 1.019]; one
  hash per kernel.

## F2-25 — `Buckets` at 16 threads: one key read per move (#564; 2026-12-05, shared machine)

**Every time ratio here is exploratory** (load 5–480 during the runs; the load per round
is in the pull request). Key reads and moves are counts and do not depend on load.
`edge_map_bench run --source raw --kernel sssp` (uniform costs, f64, in-process kernel
time, median of 3 iterations per process), 8 GiB scope. "Base" is the near/far SSSP of
`main` before #548 (aa77f5db); "main" is 2bff9311, whose buckets are node sets (#596);
"head" is this change.

- **Since the buckets became node sets, SSSP at 16 threads is no longer slower than
  base.** The 24 bytes of scratch per moved node of § F2-22's prototype do not arise:
  each bucket is a node set, and a key is read in place. Main ÷ base, 16 threads, 20
  rounds: web-google 0.947 [0.878, 1.069], orkut 1.004 [0.877, 1.270].
- **Where the pops spent their time.** Per run on web-google at 16 threads (main, timers
  in a probe build, load about 60): pops 36–53 ms of 110–130, as the moved nodes'
  distribution 9–15 ms, bucket 0's filter 3–8 ms, the least key of the split bucket 8–14
  ms, its redistribution 13–18 ms. Every pop but one split a bucket: in SSSP the next key
  is `k + 1`, which is in a higher bucket after an odd `k`.
- **What changed.** A split reads each key once: `base` becomes the least key of the
  bucket's range, not the least key held, so no pass looks for the least key first. Where
  keys are dense, as SSSP's, the two are the same. Bucket 0 is read again only if it
  held nodes before the call. Key reads per run, main / head (one thread; 16 threads
  within 0.01%): web-google 5.53 M / 2.92 M, orkut 29.3 M / 16.5 M, roadnet-ca 1.36 M /
  0.73 M, europe-osm 27.1 M / 13.8 M. Moves into a bucket: equal on the road graphs,
  +8 on web-google (2.61 M) and +19 on orkut (12.76 M), from splits that did not reach
  bucket 0 at once.
- **At one thread the saving is smaller than the counts.** The pass that looked for the
  least key brought the keys into cache for the redistribution after it: on orkut at one
  thread (probe build, load about 60) the split's two passes took 288 ms a run in main,
  and the one pass 288 ms in head.
- **Interleaved A/B, head ÷ main** (20 rounds; sign-test intervals, 95% over the pairs
  of a run together; one hash per graph across base, main and head): web-google 16
  threads 0.901 [0.769, 1.039], 1 thread 0.910 [0.756, 1.111]; orkut 16 threads 0.956
  [0.826, 1.061], 1 thread 0.919 [0.850, 1.132]; roadnet-ca 16 threads 1.046 [0.793,
  1.194], 1 thread 0.958 [0.768, 1.196]; europe-osm 16 threads 1.009 [0.812, 1.143].
  Head ÷ base, 16 threads: web-google 0.860 [0.719, 0.911] (faster), orkut 1.007
  [0.758, 1.543], roadnet-ca 0.528 [0.391, 0.708] (faster), europe-osm 0.193 [0.152,
  0.214] (faster); one thread: web-google 0.890 [0.742, 1.277], orkut 1.079 [0.917,
  1.276], roadnet-ca 0.627 [0.510, 0.672] (faster), europe-osm 0.119 [0.072, 0.218]
  (faster; 10 rounds at load 25–125).
- **K-core shares the buckets**, head ÷ main (15 rounds, `--kernel kcore`): web-google
  16 threads 0.861 [0.638, 1.046], 1 thread 0.971 [0.879, 1.188]; orkut 0.931 [0.510,
  1.224], 0.941 [0.730, 1.039]; roadnet-ca 0.931 [0.632, 1.348], 0.934 [0.890, 1.018]; no
  detectable change, one hash per graph.
- **What is left: the passes over a node set run in too few tasks on a small graph.** A
  pass over more than 1,024 marked words takes one task per 2^18 nodes: 4 tasks on
  web-google, 12 on orkut. With one task per 2^14 nodes, SSSP on web-google at 16
  threads took 0.763 [0.596, 0.937] of head's time (orkut 0.949 [0.883, 1.132]), but on
  europe-osm (50 M nodes, 3,000 tasks a pass, most of them empty) its median was 1.18 of
  main's ([0.94, 2.38], 10 rounds at load 25–125). Tasks cut
  by marked words rather than by node ranges would serve both; not done here (the node
  set is shared by every frontier kernel).

## K — constants of the kernels and queries, measured in their pull requests (shared machine)

**Every number here is exploratory**: taken on a loaded host while the constant was set,
as an interleaved A/B or a count. The code names the constant and points here; the pull
request holds the command and its output.

- **The proof that a target is in range** (`kernels/src/edge_map/node.rs`). The bounds
  checks cost up to a third of the time of WCC on orkut at one thread (interleaved A/B
  against `79446ebc88b2:lab/b1-core`, PR #202).
- **Triangles by rank, not by id** (`kernels/src/triangles.rs`). Ranks take 19% fewer
  instructions and 15% fewer cycles on orkut at 16 threads (`perf stat`, the pull
  request of #51).
- **`BLOCKS` and `SKEW` of the triangle intersection** (`kernels/src/triangles.rs`).
  Branches guessed wrong, 8 threads, raw arrays, the merge node by node → blocks of 4 nodes
  where both lists hold 16: com-orkut 5,002 → 1,458 M, rmat-20-a570 1,518 → 410 M,
  com-livejournal 492 → 306 M. Short lists pay for the blocks: from 8 nodes, com-orkut has
  1,266 M and web-google, whose misses do not fall, takes 5 % more instructions; from 16,
  1 % (`perf stat`, PR #1088). com-livejournal and com-orkut take 13 % and 6 % more
  instructions on 1 thread and miss 35 % and 65 % fewer branches. Time of the whole count over
  the kernel before the blocks, 1 thread, on half of a loaded host: com-orkut 0.76 (0.69 to
  0.95; that kernel against its own copy spreads from 0.81 to 1.18), com-livejournal 0.85,
  roadnet-ca 0.92, dblp-author-paper and usa-road-d-usa 0.98, web-google 1.05 (its own copy
  1.04). A `SKEW` of 16 against 32 takes 6 % fewer instructions on
  rmat-20-a570 and misses 2 % more; elsewhere the two differ by 2 % at most. Time on 16
  threads, quiet host, blocks from 16 nodes over the merge (medians of 4 turns): com-orkut
  0.74, rmat-20-a570 0.69, com-livejournal 0.89, five others 0.97 to 1.01; from 4 and 8
  nodes level. On 1 thread (2 turns) web-google and dblp-author-paper pay 2 %. A `SKEW` of 8,
  16 and 32 is level on the eight graphs, 64 loses 4 % on rmat-20-a570; on twitter-sym 8,
  32 and 64 take 55.4, 55.9 and 56.4 s (medians of 4 counts; 16 was not run there).
- **One exact sum per worker in `PageRank`** (`kernels/src/pagerank.rs`). One per
  reduction block cost 4% of the time on orkut (interleaved A/B, PR #339).
- **`LONG` of k-core** (`kernels/src/kcore.rs`). On twitter-sym a limit of 1,024 entries
  gave 11,741 subrounds against 2,185 without one, and a slower peel than 16 parts
  (counters and an interleaved A/B, PR #291).
- **`FUSE` and `BATCH` of SSSP** (`kernels/src/sssp.rs`), raw arrays. Joined without a
  bound, the rounds of dblp-author-paper relax 395 M entries for 216 M, since one round
  holds most of the graph. Bounds of 1,024 / 4,096 / 16,384 nodes a worker, 16 threads, quiet
  host, time over the kernel that joins only rounds of up to 1,024 nodes (medians of 5
  turns): usa-road-d-usa 0.57 / 0.50 / 0.51, roadnet-ca 0.71 / 0.68 / 0.68, web-google 0.83
  for each, com-livejournal 0.90 / 0.92 / 0.93, com-orkut 0.98 / 0.99 / 0.99,
  dblp-author-paper 1.04 / 1.10 / 1.09. So 1,024: it has the least harm. Rounds at 1 thread,
  before and with 1,024: roadnet-ca 715 → 687, usa-road-d-usa 7,944 → 7,049, web-google
  170 → 163, com-livejournal 247 → 240. A worker that relaxes a node at once and not in
  groups of 64 takes 6 % more instructions on roadnet-ca. Two rules by the exact size of the
  round were tried with 4,096: rounds of more than 65,536 nodes, or of more than n / 64, are
  not joined. Both lose to 1,024 alone on dblp-author-paper (1.13 and 1.12), com-livejournal,
  web-google and com-orkut, and gain on usa-road-d-usa only (0.53) (PR #1088).
- **The loop of SSSP** (`kernels/src/sssp.rs`), dblp-author-paper, 1 thread, instructions of
  a search over four sources. A call for each node lowered, and a set's `insert`, whose
  result nobody reads, take 7,759 M; inlined, and with `add`, 7,506 M; the kernel before
  7,511 M. The entries depend on the source: over 16 sources drawn at random, 2,502 M before
  and 2,480 M now, from 8 % fewer to 7 % more for one source (counts). Time over the kernel
  before, 1 thread, on half of a loaded host (medians of 3 turns): 0.97 over the 16 sources,
  which were drawn after a loss was seen on three others, and 1.14 over those; one source
  gains 13 % and another loses 18 %, since the order of a search sets how many entries it
  reads again. usa-road-d-usa and web-google 0.95. 16 threads (9 turns): usa-road-d-usa 0.68,
  web-google 0.91, dblp-author-paper 1.00 and 1.02 (PR #1088).
- **`SMALL` of SSSP** (`kernels/src/sssp.rs`), with `FUSE` at 1,024. Rounds at 1 thread when
  no round relaxes its nodes at once → rounds of up to 1,024 nodes do: roadnet-ca 1,225 →
  687, with 1 % more entries, web-google 229 → 163, with the same. Up to 4,096 nodes gives
  689 and 163 rounds, and 1 % more entries again on roadnet-ca (counts, PR #1088).
- **`QUEUES` of SSSP** (`kernels/src/sssp.rs`): 64, not measured; twice the threads of the
  reference host. They cost 4 bytes a node at the most, and 1 MiB.
- **No pass for the marks of `Buckets`** (`kernels/src/edge_map/buckets.rs`). A node put in
  its bucket as its key changes gives SSSP 2 to 10 % fewer instructions than marks that the
  next `pop` applies: roadnet-ca, web-google, rmat-20-a570 (PR #1088).
- **No pass for the loops in k-core** (`kernels/src/kcore.rs`). Without the pass over the
  lists, on the compressed file: 9 % fewer instructions on roadnet-ca, 10 % on web-google,
  15 % on rmat-20-a570. A peel that takes any graph as one without loops, and goes back when
  it meets one, was tried: with one loop in the last round of roadnet-ca it took 78 % more.
  Hence the record of the file chooses. Time over the kernel with the pass, quiet host, raw
  arrays, eight graphs: 0.86 to 0.92 on 16 threads (5 turns), 0.86 to 0.98 on 1 (3 turns)
  (PR #1088).
- **`REST` of the strong components** (`kernels/src/scc.rs`). Instructions, 1 thread, raw
  arrays, rounds alone → the rest by one thread: web-Google with its directions 2,291 →
  1,219 M, roadnet-ca with 30 % one-way streets 3,674 → 1,758 M, sx-stackoverflow 4,014 →
  2,196 M; Tarjan alone 250, 311 and 1,452 M. The whole graph, a half and a quarter are
  equal; at an eighth web-Google takes a round more, 1,651 M. Time on 16 threads, quiet host,
  over the rounds alone (medians of 6 turns): 0.70, 0.64 and 0.76 at a quarter, the same at
  a half within 2 %, and web-Google 12 % slower at an eighth than at a quarter. A quarter is
  taken since the most that its copy may hold is half as much (PR #1088).
- **`RUN_ENTRIES` of a frontier run** (`kernels/src/edge_map/mod.rs`): `frontier` on
  orkut, 300 nodes per call (PR #291).
- **`TASK_WORDS` of a node set** (`kernels/src/edge_map/node.rs`): 32. One round of BFS
  on roadnet-ca at 16 threads: 16 and 32 close, 8 and 64 slower (PR #697).
- **`PASS_TASKS` of a node set** (`kernels/src/edge_map/node.rs`). 2^14 nodes a task
  gave SSSP on web-google at 16 threads 0.76 of the time of 2^18 (PR #662; § F2-25).
- **`SLOTS` of a community table** (`community/src/table.rs`): 2^16, of which half hold
  keys. Twice and four times as many count as faster on none of 19 graphs, but on
  ldbc-graph500-22 with the pieces of before (ADR 0015, third amendment).
- **`WHOLE`, `PIECE` and `TASK` of the quotient graph** (`community/src/table.rs`,
  `shared.rs`, `aggregate.rs`): 2^18, 2^13 and 2^14 entries, by counts (#1080). The entries
  of the busiest thread against the mean, in the pass that builds a quotient graph, when each
  task and each piece goes to the thread that is free first; for each of the first three
  quotient graphs of ego-facebook, com-youtube, web-google, roadnet-ca, com-livejournal,
  com-orkut, rmat-20-a570, sx-stackoverflow and ldbc-graph500-22, at 16 and 32 threads. The
  largest ones, and what a size costs:
  - `PIECE` 2^15, 2^14, 2^13, 2^12, at 32 threads: 2.96, 1.83, 1.35 and 1.14 on the second of
    ldbc-graph500-22; 1.68, 1.30, 1.13 and 1.06 on that of rmat-20-a570; at 2^13 the
    rest with wide rows is at 1.13 or less, but for the third of com-youtube, which is small
    (2.27). A half makes twice the pieces and a fifth more additions to the shared array (2.5, 3.1,
    3.8 and 4.6 M for the 33.1 M entries of rmat-20-a570), and takes 0.1 % more instructions
    of the whole run on one thread. At 2^13 the smallest row that is set aside, of 2^18
    entries, has a piece for each of 32 threads.
  - `TASK` 2^16, 2^15, 2^14, 2^13, at 16 threads: 1.16, 1.06, 1.03 and 1.01 on the second of
    com-youtube, 1.40, 1.38, 1.04 and 1.04 on the third of web-google, 1.36, 1.13, 1.02 and
    1.02 on that of roadnet-ca. Instructions of the whole run on one thread over 2^16: at
    2^14 0.04 % more on com-youtube and 0.14 on rmat-20-a570, at 2^13 0.09 and 0.26.
  - `WHOLE` at a half reads 24 % more entries through the shared array on rmat-20-a570, with
    0.7 % more instructions; twice as large, one thread holds the largest row of the third of
    com-youtube, and the ratio goes from 1.41 to 1.86 at 16 threads.
- **Chunks handed out one at a time** (`core/src/par.rs`), not in rayon's groups of about one
  a thread. Paired rounds with an A/A arm, 7 operations at 16 and 32 threads on com-livejournal,
  com-orkut, rmat-20-a570, web-google and roadnet-ca, and at 16 on com-youtube; a difference
  counts when it is above 3 %, passes a sign test and does both again in 21 new rounds. BFS on
  com-livejournal takes 0.85 of the time at 16 threads and 0.90 at 32. Triangles take 1.06 and
  1.05 on rmat-20-a570 and 1.04 on com-orkut at 16 with the kernel of before #1088; with the
  kernel of #1088 no cell passes (0.996 to 1.012). The cause of neither was measured. No other
  cell passes; communities are between 0.98 and 1.00.
- **Bits or a table for the nodes a query has seen** (`query/src/seen.rs`). Bits up to 8
  times the table's memory made 3-hop queries with a limit of 10,000 on orkut 1.12×
  slower (interleaved A/B, the pull request of #90).

---

## Memory and native I/O — what set the choices of `everygraph-core` and `everygraph-io` (shared machine)

Exploratory numbers, taken in the pull requests named, on this host while other work
ran. Ratios are interleaved A/B; byte and fault counts do not depend on load. The code
cites this section where a choice rests on one of them.

- **glibc keeps freed blocks outside the ledger.** In the dictionary builds of PR #158
  and PR #203 the process held 1.2–2.3× the budget while the ledger stayed within it:
  glibc raises its mmap threshold after each free of a mapped block, up to 32 MiB
  (mallopt(3)), and keeps the blocks below it. Hence the page backend (`PAGES`) that maps
  large blocks on their own.
- **Large blocks from 128 KiB.** With the threshold of `PAGES` at 1 MiB, the 500 M-key
  dictionary build held 1.08–1.10× its ledger; at 128 KiB, glibc's own first threshold,
  0.95× (PR #219).
- **Freed blocks kept for reuse.** Unmapping every freed block made `wcc` called 9 times
  on orkut 1.10× slower than glibc's reuse, and Leiden on roadNet-CA 1.08× slower, with
  116,155 minor page faults against 18,225 (PR #527 and its review in PR #536).
- **Kept blocks show in the anonymous peak, not in a plan's estimate** (exploratory, a
  loaded host). PageRank on
  com-orkut, 2 iterations, forced streamed on 16 threads at 658,882,561 bytes, cold, alone
  in a control group whose limit is the budget: the anonymous peak was 60.0–68.1 MB above
  the ledger's peak and 5.4–13.4 MB above the plan's estimate of 295.9 MB; with no block
  kept (`KEPT_BLOCKS = 0`) it was 5.2–5.3 MB above the ledger (4 interleaved pairs,
  PR #948). A stream's reader frees its buffer each time its window doubles, and the
  freed blocks stay kept while the root's limit has room for them. The anonymous peak of
  a run can so pass its plan's estimate, and not its budget. Sampled at one moment, the
  memory beyond the ledger and the kept blocks does not grow with the window: 4.9–6.3 MB
  at budgets from 380 MB to 2 GB, one run each (PR #955).
- **Kept blocks in the room of a call's reserve killed a run** (exploratory, a loaded
  host, PR 979). PageRank on wdc-host-2012 on 8 threads at 3,425,599,097 bytes, a budget
  that the planner names, cold, alone in a control group whose limit is the budget: 8 of
  50 runs were killed while the freed blocks could fill the budget up to the process's
  16 MiB, with an anonymous peak of 3,388 to 3,398 MB; none of 50, at 3,231 to 3,241 MB,
  once they leave room for the call's threads, page tables and index too (runs of the
  two in turn). Hence a claim's reserve is held from the claim on.
- **The page tables of kept blocks killed a run** (exploratory, a loaded host, PR 988). A
  reserve has the page tables of its call's ledger. After a call that filled a budget of
  12 GB, one with a ledger of 1.7 GB ran beside 11.55 GB of kept blocks and 23.8 MB of
  page tables, and was killed in 3 runs of 3 alone under a limit equal to the budget;
  none of 3 once a kept block counts with its page tables. Hence `Kept::bytes` and the
  room of the written bytes both count them.
- **A kept block is given back whole** (exploratory, a loaded host, 8 threads, PR 988).
  Unmapping only the tail of the largest block that was still over the limit, in steps of
  2 MiB, against the whole block, in turn, in the cases where the cut acts:
  - The build of rmat-20-a450 at its smallest budget: 29 cuts in 716 blocks given back;
    0.99 of the time and 0.98 of the page faults (the medians of 24 pairs).
  - The build of com-orkut at 304,260,403 bytes: 61 cuts in 892 blocks; 0.95 of the time
    and 1.10 of the page faults (6 pairs, enough for a large effect only).
  - PageRank on wdc-host-2012 at 3,425,599,097 bytes: a peak of 3,340 to 3,342 MB of
    anonymous memory in place of 3,231 to 3,240 MB, in 0.99 of the time (17 pairs).

  A single run of PageRank or of the k-core on com-orkut and europe-osm gives no block
  back at its budget, so it says nothing of the cut.
- **The parallel fill of a per-node array.** Safe code writes a `Vec` in parallel only
  after its elements exist; that second pass costs 1.70× the parallel fill at 2^24
  four-byte elements and 2.12× at 2^27, at 16 threads; at 3 M elements the two are within
  noise (PR #527).
- **Thread heaps outside every ledger.** A directed ingest on 16 threads held 64 MiB in
  glibc's thread heaps and was killed at a budget it fits (PR #576). Hence `Heap`, the
  global allocator of the command line and of the Python module, which maps large blocks
  as `PAGES` does.
- **Freed blocks of a page to 128 KiB stayed in glibc's thread heaps.** The build of
  dblp-author-paper (`--ids string`, a budget of 348,586,183 bytes, 8 threads, alone
  under a limit of 500 MB): the anonymous peak passed the ledger's peak by 39.2 to
  57.1 MB (5 runs), by 21.5 MB with glibc's per-thread cache off, 37.3 MB with one
  arena, 41.1 MB with both. With glibc's mmap threshold at 65,536 and 32,768 bytes it
  passed it by 36.9 and 45.7 MB, and at 16,384 and 4,096 it stayed 25.6 and 18.4 MB
  below, at 1.4 to 1.8 times the processor time: the blocks are buffers of 16 to
  32 KiB. With jemalloc 5.3 in place of glibc below 128 KiB: killed with its default
  decay, 3.7 MB above and 3.2 MB below with `dirty_decay_ms:0,muzzy_decay_ms:0`;
  with mimalloc 3: 100.3 MB, and 31.4 MB with `MIMALLOC_PURGE_DELAY=0`. With the slabs
  of `Heap` it stayed 0.6 to 5.6 MB below (3 runs), at 1.05, 0.89 and 1.04 of the
  processor time of glibc in three pairs, which is no detectable change on a loaded
  host. Under a limit equal to the budget, glibc's build was killed and the slabs'
  build ran (anonymous peak 312.2 MB), and one byte below it was refused. On 1 thread
  the anonymous peak was 255.0 and 257.7 MB with the slabs against 317.4 and 319.9 MB.
  The test of `tests/heap.rs` (buffers of 16 to 64 KiB, the build's sizes and larger
  ones of the same kind, freed below small blocks that live on, then as many bytes in
  one block): 29.6, 59.0, 118.0, 236.0 and 473.0 MB beyond the ledger's peak at 1, 2,
  4, 8 and 16 threads with glibc, and at most 0.8 MB with the slabs (PR #930).
- **One lock for the slabs made threads wait; per-shard bounds trade memory for
  faults.** Each of T threads made 20,000 blocks of 16 to 64 KiB at random, filled
  each and kept the last 16 (exploratory, a load of 12 to 60; a microbenchmark in
  PR #930's fix round). glibc: 0.019 s at 8 threads, 0.028 at 16, 0.051 to 0.068 at 32.
  One lock and one bound of 2 MiB for the process: 0.19 to 0.23, 0.42 to 0.63 and 1.4
  to 1.7 s, with 7 to 8 times glibc's minor faults (315,000 against 44,000 at 8
  threads) and most of the time in the system. One lock with the bound at 32 MiB: the
  faults fell to 3,400 and 9,400, and 32 threads still took 0.84 s, 9.6 s of it in
  the system (the lock's waits). In 64 shards, a thread's own, each bound to 512 KiB,
  1, 2 and 4 MiB: 0.44, 0.19, 0.041 and 0.046 s at 8 threads; 0.99, 0.45, 0.10 and
  0.09 at 16; 2.4, 1.1, 0.22 and 0.15 at 32, with peaks of 40, 53, 79 and 109 MB
  against glibc's 31 at 32 threads. The faults are pages given back and faulted in
  again: a shard's freed slots serve only blocks of their own slot size, and twelve
  sizes in turn need about 2 MiB of them. In product runs the shards changed nothing
  measurable:
  Leiden on com-livejournal (`run communities`, 4 GB, 16 and 32 threads, 3 rounds
  each, interleaved) took 4.4 to 6.0 s with one lock and 4.3 to 7.0 s with shards of
  1 MiB, with 6 to 10 MB more anonymous peak; the build of dblp-author-paper (2 GB, 16
  and 32 threads) took 9.7 to 16.5 s against 11.0 to 19.0 s, at 58 to 78 s of
  processor time in both, and counted 0.6 to 1.5 MB more beyond the ledger, the
  header pages of more slabs. The same build at a budget of 400 MB, its anonymous peak
  less its ledger's peak: with the shards, -79.0, -52.1, 1.4, 26.1, 33.9 and 35.1 MB
  at 1, 2, 8, 16, 16 and 16 threads (4 threads was refused at its checkpoint, which
  named 410 MB); with one lock, 0.1 at 8 threads and 23.5 and 23.7 MB at 16. The
  reserve at 16 threads is 50.3 MB: the shards' freed slots took about 11 MB of its
  room there. And each shard maps slabs of its own, a header page and a page of page
  tables for each slab of each slot size a thread used: in the no-OOM suite (`cgroup`,
  `the_process_stays_within_its_budget`) Leiden on 16,384 nodes held 147 to 156 KB of
  page tables against 139 to 147 KB allowed. The slabs keep one lock (PR #930).
- **`Heap` is not inlined.** Inlined at every allocation site, it made the Python
  extension 2.0 MB larger than the system allocator; called, 0.2 MB (stripped, PR #582).
- **The reserve.** The terms of `everygraph_core::reserve` and the validation matrix runs
  that check them (no kill and no anonymous peak above the budget, 1 to 16 threads on this
  host, 1 to 4 on the GitHub runners, every graph read through the page cache) are in
  PR #546 and its result files.
- **The page cache's index is charged to the first reader.** PageRank on com-friendster
  (a file of 10,738,262,016 bytes) on one thread, at the smallest budget its plan named,
  2,308,595,324 bytes, under `MemoryMax` = budget. With the file out of the page cache,
  the kernel killed 12 runs of 12 after the first pass over the edges, while the rank
  arrays were filled: the group then held 2,259,230,720 bytes of anonymous memory,
  25,006,080 of page tables, 24,049,072 of slab and 49,152 of file pages, which is the
  limit. With the file read before by another group, no run of 13 was killed and the
  slab was 51,088 bytes. The slab is the page cache's tree of the pages the run had
  read: a node for each 64 pages and a node above each 64 nodes, 592 bytes charged for
  each (the whole file is 2,621,646 pages and 41,617 nodes, 24.6 MB). Under the run's
  limit the kernel freed none of them (`workingset_nodereclaim` 0). Hence the reserve's
  term for the index of a mapped file, the file's bytes / 435; with it the smallest
  budget is 2,333,330,682 bytes with the page tables' upper levels counted too; 3 cold
  runs of 3 passed the point of the kill at 49,698 bytes less (the stricter case), with
  18.0 MB of file pages beside 49.1 MB of kernel memory (PR #846).
  The term is a bound. A file of 4 GiB (16,645 nodes, 9,853,840 bytes at 592), read
  once from cold, left this much `slab_reclaimable` in the reader's group (one run
  each; the rows under a limit below the file change from run to run with what the
  kernel frees, and the review of PR #846 measured 8.3 MB and 1.08 MB for the third and
  the fifth):

  | Read | Limit | `slab_reclaimable`, bytes | Nodes freed |
  |---|---|---|---|
  | Map | 8 GiB | 9,848,168 | 0 |
  | Map, the file read before by another group | 8 GiB | 840 | 0 |
  | Map | 1 GiB | 9,774,168 | 128 |
  | Map | 256 MiB | 5,625,432 | 7,287 |
  | Buffered | 256 MiB | 5,697,064 | 7,040 |
  | Direct | 256 MiB | 4,000 | 0 |

  A file of 2 GiB read cold through a map in a scope of 4 GiB held 4,912,984 to
  4,928,968 bytes in 10 runs (8,320 nodes at 592 are 4,925,440; PR #846).
- **The reserve is checked as a whole, under a tight limit** (ADR 0035, decisions 2 and
  6). A check of each figure of the kernel against its term of the reserve was red on
  memory that killed no run. The build cells of the validation subset broke it 146
  times on 90 cells (the long-run queue, 2026-12-09, b8f21ad01). The nightly sizes of
  the no-OOM suite failed it on 11 records of 1,000, builds and dictionaries of 2^20
  text identifiers on 4 and 16 threads: 737,280 to 2,019,328 bytes of page tables
  against 381,675 to 1,837,601 for the term and its slack, with 3.1 to 12.4 MB of the
  kernel's memory in all (75f6fb90b); and on 4 of 1,000, Leiden on a path of 2^20 nodes
  on 4 threads: 368,640 to 376,832 bytes against 313,777 to 331,460, with 0.78 to
  0.79 MB in all (de491e212). The reserve there is 25 MB or more. So the check went,
  and a run under a tight limit took its place: a cold cell of the planner's choice
  runs again, at the same budget and with the same plan, under a hard limit of its
  peak plus its plan's reserve, where what the system holds beyond the reserve has no
  room (exploratory, PR #949, a loaded host; one run each).

  | Run | Cells | First runs killed | Under the tight limit in the first run | Second runs | Second runs killed |
  |---|--:|--:|--:|--:|--:|
  | The build, PageRank and components of com-orkut and rmat-20-a450, `--limit 5G` (`20261210T004748Z-tight-limit-linux-x86_64`) | 88 | 0 | 13 | 7 | 0 |
  | PageRank and components of the same, the reserve's fixed part seeded at 64 KiB and 16 KiB a thread (`20261210T004536Z-tight-limit-seeded-linux-x86_64`) | 64 | 24 | 0 | 4 | 3 |

  In the first run the 32 warm cells passed: 16 refusals, 8 runs of the in-memory
  regime forced, 4 on the other thread count and 4 at the default budget, each on the
  graph's own file. The second runs kept the plan of their first (regime and threads)
  and held 0.3 to 2.9 MB of the kernel's memory in reserves of 18.9 to 52.6 MB; the
  limit fell most at the change into memory, from 596.9 to 108.4 MB for components on
  com-orkut. In the seeded run the cells at a threshold have no slack and were killed
  in their first run; the 4 cells at the change into memory, at budgets of 98.6 to
  609.6 MB, passed it, and 3 of them were killed in their second run with 1.1 to
  3.1 MB of the kernel's memory against reserves of 0.7 to 2.7 MB. The fourth held
  4.2 MB less anonymous memory than in its first run. The two terms are 0.4 to 2.2 MB
  on these files, inside the margin: a missing term shows only from a file of 4 to 8 GB
  up on one thread and of 12 to 22 GB up on 16 (arithmetic), in cells whose budget is
  above the bytes of their edges, which a run under 5 GB does not reach. The tight
  limit starts from the anonymous peak, so these runs check the kernel's memory and the
  file pages it cannot drop, not the anonymous memory beyond the ledger: PageRank on
  com-orkut held 302.9 MB of anonymous memory against an estimate of 295.9 MB and
  passed under 346.1 MB.
- **File pages of a run on the map at its smallest budget.** Under `MemoryMax` = budget
  the pages of the graph file get what the ledger and the kernel leave of the limit:
  19 to 224 MB at the end of the runs below. A scan needs no more. PageRank, 2
  iterations, each run a process alone in its group, on a private copy out of the page
  cache (read-ahead 128 KiB; exploratory, a loaded host, PR #906). The pages read again
  are the group's `workingset_refault_file`, checked against `pgsteal` or the bytes
  read: the counter counts short when the kernel reclaims its shadow nodes (42 % short
  on a com-orkut scan in the review of PR #906).

  | Graph | Budget, bytes | Threads | Pages of the lists of a pass | Passes | Pages read again | Major faults |
  |---|--:|--:|--:|--:|--:|--:|
  | com-friendster, forced on the map | 2,333,330,682 | 1 | 2,519,753 | 3 | 5,134,156 | 3,206 |
  | twitter-2010 | 1,575,805,611 | 1 | 693,430 | 2 | 693,678 | 22 |
  | twitter-2010 | 1,840,658,182 | 16 | 693,430 | 2 | 698,706 | 399 |
  | sk-2005, forced on the map | 1,915,212,284 | 1 | 614,017 | 2 | 614,291 | 307 |
  | europe-osm, forced on the map | 1,717,954,194 | 1 | 48,632 | 3 | 97,356 | 9 |

  The pages read again are those of the passes after the first, within 2 %. The kernel
  reclaims the pages that the scan has passed (7,684,500 on com-friendster), and the
  scan does not ask for them again in that pass: reclaim at the limit is not a second
  read. K-core is different. On 1 thread at its smallest budget it read again 91 to 204
  times the pages of its lists, 22 to 37 pages for each major fault: a miss in a map
  reads 128 KiB around the page (ADR 0029), and the group cannot keep those pages until
  the lists in them are peeled. With `MADV_RANDOM` on the data part for the whole phase
  of a kernel whose access is `Mixed` it read again 4 to 10 times fewer pages, still 24,
  34, 10 and 22 times its lists, and made 1.4 to 2.3 times the major faults:

  | Graph | Budget, bytes | Pages of the lists | Pages read again | Major faults | Read again, `MADV_RANDOM` | Major faults, `MADV_RANDOM` |
  |---|--:|--:|--:|--:|--:|--:|
  | com-orkut | 148,555,006 | 117,406 | 22,984,864 | 747,508 | 2,813,439 | 1,073,040 |
  | rmat-20-a450 | 42,679,022 | 18,803 | 3,836,205 | 121,298 | 631,503 | 199,342 |
  | europe-osm | 805,846,059 | 48,632 | 4,576,150 | 205,276 | 478,464 | 476,730 |
  | ldbc-graph500-22 | 108,795,652 | 67,552 | 6,152,398 | 167,955 | 1,468,298 | 336,871 |

  The counts repeat within 5 % (4 more runs of rmat-20-a450 and 2 of europe-osm, each
  way). The times do not decide: in interleaved pairs on a host with a load average of
  5 to 54, the run with `MADV_RANDOM` took 0.43× the time on com-orkut (1 pair), 0.34×
  to 1.39× on rmat-20-a450 (5 pairs), 0.86× on ldbc-graph500-22 (1 pair) and 1.01× to
  1.16× on europe-osm (3 pairs). Whether the advice is a gain is undecided until paired
  runs on an idle host (#448). Room short of the lists lowers
  the second reads: at 388,555,006 bytes, 240 MB above its smallest budget, com-orkut
  k-core kept 310 MB of file pages at its end and read again 4,345,066 pages, 37 times
  its lists, in 41 s, against 198 times and 223 s at 148,555,006 (the review of PR #906,
  one run each). Why the plan counts no room for them: ADR 0035, decision 9.
- **Page tables have upper levels.** A map of 4 GiB read whole held 8,404,992 bytes of
  page tables in each of 4 runs: 2,048 tables of 512 entries and the 4 tables above
  them. The reserve's term counted the last level alone, 8,388,608 bytes: a page short
  for each GiB mapped. Hence `(m + l) / 511`, which counts every level (8,405,025 for
  that map). A table is a whole page: 4 maps of a 2 GiB file, each read whole, held
  16,814,080 to 16,818,176 bytes in 6 runs against 16,810,049 in the term, one or two
  pages more, for the top tables and for what the reader itself touched; the term
  without the upper levels is 16,777,216 (PR #846, the same test).
- **Copies out of a map.** One `memcpy` may run back to front, and the kernel reads
  nothing ahead of a descending read of a map: the check of a 2.2 GB graph took four
  times as long as when each piece was first touched front to back (PR #576). Pieces of 64 KiB
  copied a warm map at 0.83× the speed of one copy, 256 KiB at 0.96×, a page at a time at
  0.4× (PR #589).
- **Direct reads in flight.** orkut `targets.u32` read with `O_DIRECT`, one 8 MiB read
  per segment per thread, with no bound: 8 threads read at 0.74–0.81 of the rate of 4
  threads, 32 threads at 0.68–0.76 (PR #151). The official numbers, on Friendster, are in
  `bench/results/io/20261125T205022Z-21498df39590.jsonl`.
- **What a build holds above its ledger as the input grows** (the retention test of
  `everygraph-ingest`). After dictionary builds of 250,000 to 1,000,000 keys at a 32 MiB
  budget on 8 threads, the excess over the ledger grew by 18–52 MB on glibc's heap in 5
  runs, and by 3 MB or less with the page backend in 50 (four cores, a loaded machine,
  PR #270). During a build the kernel's anonymous peak (`VmHWM`) was 1.5–7.7 MB below
  the ledger's, by an amount that changed from run to run and was largest at the
  smallest build: the ledger counts a block when it is reserved, the kernel a page when
  it is first written. Hence the test reads the excess after the build, and allows it to
  grow by 8 MiB.
- **What a row of an ingest costs** (#1050; instructions in user space by `perf stat`, so
  the load of the host changes little; undirected, 8 threads, a budget of 8 GB, one run
  each). com-livejournal, 34,681,189 rows, as text: 3,684 instructions a row at 0d93e44ca,
  3,530 with the adjacency of #1049, and 1,750 when the build takes batches of columns, a
  row is read 8 bytes at a time and equal targets are found in one scan. The same rows with
  text identifiers (`user_N`): 5,554, 5,398 and 4,011; with integers spread below 2^64:
  6,317, 6,163 and 3,473. The peak of the first is 1,344 MB, that of #1049. The Parquet
  reader alone, 1 thread, Snappy: 443 instructions a row before, 177 when whole columns are
  copied, the sums taken included; with Zstandard 599, of which most is the decompression.

---

## Quality of the communities, beside the reference tools (#61; 2026-12-28, shared machines)

**Exploratory.** Modularity and the other measures of a partition do not depend on the
load; no time is quoted. Everygraph's Leiden and the references on the same graph: loops
dropped, direction ignored, a pair counted once, or by the sum of its weights on a
weighted graph. γ = 1, 7 seeds. The tools, their versions and iterations, and what each
measure means: `oracle/README.md`, "The quality of the communities". The program's own
modularity equals the one measured on every partition, within 1e-15. Rows, in
`bench/results/quality/exploratory/`; `oracle-ref quality report FILE` prints every tool
and every measure:

- the small graphs and the planted ones, on a GitHub-hosted runner (EPYC 9V74, 4 CPUs, 15.6
  GiB, 4 threads; run 52199830634 of `oracle.yml`): `20261228T011225Z-3b532fd3d314.jsonl.xz`
  (the revision is the test merge of 34c9b4107);
- the middle graphs, on the workstation, 8 threads, under `tools/bound.sh 14G`:
  `20261228T010159Z-a263260cd824.jsonl.xz` (cit-patents),
  `20261228T021331Z-72abfc2402b9.jsonl.xz` (com-livejournal),
  `20261228T012414Z-72abfc2402b9.jsonl.xz` (dblp-author-paper). Without leidenalg.

**When two means differ.** When a two-sided permutation test on their two sets of 7 seeds
gives p < 0.01; else the seeds do not tell them apart. The test is exact, and its smallest
p is 0.0006. The bar is 0.01, not 0.05, for the section makes about 80 such comparisons.
`oracle-ref quality report` prints each of them. The best reference is picked by its mean
on the same seeds, which favours it a little.

**The six families.** Mean modularity (minimum–maximum over the seeds). "Best reference" is
the one of the highest mean among NetworKit's ParallelLeiden (3 iterations) and PLM,
igraph's Leiden (2 iterations) and multilevel, leidenalg (2 iterations) and GVE-Leiden:

| Graph | Family | Pairs | Default, 1 iteration | 3 iterations | Fast mode | Best reference | Default − best (p) | 3 iterations − best (p) |
|---|---|--:|---|---|---|---|--:|--:|
| karate | social | 78 | 0.4185 (0.4151–0.4198) | 0.4198 (0.4198–0.4198) | 0.4188 (0.4188–0.4188) | NetworKit Leiden 0.4198 (0.4198–0.4198) | −0.0013 (0.0699) | +0.0000 (1.0000) |
| ego-facebook | social | 88,234 | 0.8351 (0.8347–0.8355) | 0.8357 (0.8355–0.8358) | 0.8351 (0.8347–0.8355) | NetworKit Leiden 0.8357 (0.8355–0.8358) | −0.0006 (0.0017) | −0.0000 (0.6871) |
| com-youtube | social | 2,987,624 | 0.7221 (0.7203–0.7252) | 0.7297 (0.7270–0.7322) | 0.7227 (0.7199–0.7250) | NetworKit Leiden 0.7313 (0.7292–0.7322) | −0.0091 (0.0006) | −0.0016 (0.1072) |
| com-livejournal | social | 34,681,189 | 0.7526 (0.7464–0.7563) | 0.7696 (0.7657–0.7710) | 0.7532 (0.7477–0.7582) | NetworKit Leiden 0.7671 (0.7642–0.7692) | −0.0145 (0.0006) | +0.0026 (0.0274) |
| web-google | web | 4,322,051 | 0.97755 (0.97746–0.97758) | 0.97811 (0.97809–0.97812) | 0.97750 (0.97748–0.97753) | NetworKit Leiden 0.97818 (0.97816–0.97819) | −0.00063 (0.0006) | −0.00006 (0.0006) |
| roadnet-ca | road | 2,766,607 | 0.99213 (0.99209–0.99222) | 0.99316 (0.99314–0.99318) | 0.99231 (0.99227–0.99235) | NetworKit Leiden 0.99315 (0.99312–0.99317) | −0.00102 (0.0006) | +0.00001 (0.1469) |
| synth-bipartite-300x200 | bipartite | 3,000 | 0.2526 (0.2475–0.2609) | 0.2667 (0.2620–0.2726) | 0.2342 (0.2295–0.2381) | leidenalg 0.2648 (0.2564–0.2688) | −0.0122 (0.0012) | +0.0019 (0.4161) |
| dblp-author-paper | bipartite | 30,397,851 | 0.7893 (0.7883–0.7900) | 0.8208 (0.8202–0.8212) | 0.7880 (0.7857–0.7893) | NetworKit Leiden 0.8177 (0.8172–0.8183) | −0.0284 (0.0006) | +0.0031 (0.0006) |
| w-karate | weighted | 78 | 0.4264 (0.4191–0.4362) | 0.4288 (0.4228–0.4362) | 0.4312 (0.4312–0.4312) | GVE-Leiden 0.4312 (0.4312–0.4312) | −0.0048 (0.0699) | −0.0024 (0.3963) |
| wiki-clickstream | weighted | 820,555 | 0.8449 (0.8442–0.8456) | 0.8531 (0.8526–0.8535) | 0.8442 (0.8435–0.8452) | NetworKit Leiden 0.8523 (0.8520–0.8527) | −0.0074 (0.0006) | +0.0007 (0.0023) |
| soc-epinions1 | directed | 405,740 | 0.4477 (0.4412–0.4521) | 0.4544 (0.4524–0.4564) | 0.4456 (0.4344–0.4524) | NetworKit Leiden 0.4515 (0.4490–0.4538) | −0.0039 (0.0186) | +0.0029 (0.0122) |
| cit-patents | directed | 16,518,947 | 0.8107 (0.8102–0.8118) | 0.8352 (0.8345–0.8357) | 0.8100 (0.8091–0.8112) | igraph Leiden 0.8332 (0.8323–0.8335) | −0.0225 (0.0006) | +0.0020 (0.0006) |

- **The default is below the best reference on every graph, by 0.0006 to 0.028.** The seeds
  show it on nine; on the two karates (p 0.07) and soc-epinions1 (p 0.019) they do not. The
  references run 2 or 3 iterations. With 3, Everygraph is above the best one on cit-patents,
  dblp-author-paper and wiki-clickstream, below it on web-google, by 0.0001, and not told
  apart on the other eight. The number of iterations, the stopping rule and the refinement
  are #455's to decide.
- **w-karate** (34 nodes): the exact optimum is 0.4362. The default finds it with 1 seed of
  7, 3 iterations with 3, NetworKit's and igraph's Leiden with 1 and leidenalg with 2; the
  other seeds end in one of a few local optima. The gap is the choice of the seed on a graph
  this small. On karate the optimum, 0.4198, is what 3 iterations always give, and the
  default with 3 seeds of 7.
- **Connected communities:** no partition of Everygraph, of NetworKit's, igraph's or
  leidenalg's Leiden or of GVE-Leiden has a disconnected community. The two Louvain
  implementations, PLM and igraph's multilevel, leave some in 56 of their 154 partitions
  each, up to 127 (the median over the seeds, dblp-author-paper).
- **Poorly connected communities** (a minimum cut of at most log10 of the nodes): the
  default has a larger share than NetworKit's and igraph's Leiden on three graphs, 0.19 of
  the communities on soc-epinions1 (0.13, 0.13), 0.16 on roadnet-ca (0.14, 0.14) and 0.55 on
  the synthetic bipartite graph (0.30, 0.36). On the others the shares are close: 0.35 on
  com-livejournal (0.39, 0.36), 0.24 on com-youtube (0.26, 0.21), 0.23 on web-google (0.25,
  0.25), 0.02 on cit-patents (0.03, 0.03).
- **From seed to seed the partitions differ far more than their modularity.** The
  element-centric similarity of two seeds of the default is 0.94 on web-google, 0.52 on
  com-livejournal, 0.51 on roadnet-ca, 0.45 on cit-patents and 0.39 on dblp-author-paper; the
  references are between 0.38 and 0.98 on those graphs. Three iterations raise it by 0.02 to
  0.14.
- **SNAP's 5,000 best groups:** the community that fits a group best holds 0.97 of its
  nodes on com-livejournal and 0.86 on com-youtube, but is far larger (precision 0.11 and
  0.01). No tool has a precision above 0.17 and 0.022 at γ = 1.

**Deterministic against fast.** The seeds tell the two apart on two of the twelve graphs:
the fast mode is 0.0002 above on roadnet-ca, as in § F3-02, and 0.018 below on the synthetic
bipartite graph. On the ten others the largest differences are 0.005 on w-karate, where the
fast mode is above (p 0.07), and 0.0021 on soc-epinions1, where it is below (p 0.47). On the
planted graphs it is above by 0.0002 on lfr-0.2 (p 0.0006), and by 0.028 and 0.085 on
nested-sbm-0.2 and 0.4 (p 0.04 and 0.19), where the defect below stops the default on more
seeds.

**Planted communities.** Each planted community of LFR and of the nested block model is
connected (a run refuses the graph otherwise). "Recovered" is the median element-centric similarity with the planted
partition:

| Graph | Default | 3 iterations | Fast mode | Best reference | Default − best (p) | 3 iterations − best (p) | Recovered: default, best reference |
|---|---|---|---|---|--:|--:|---|
| planted-20x100-80-8 | 0.2654 (0.2555–0.2739) | 0.2842 (0.2792–0.2876) | 0.2517 (0.2435–0.2668) | igraph Leiden 0.2840 (0.2766–0.2901) | −0.0186 (0.0006) | +0.0002 (0.9266) | not kept |
| lfr-0.2 | 0.7781 (0.7774–0.7782) | 0.7781 (0.7774–0.7782) | 0.7783 (0.7783–0.7783) | 4 of 6 tools 0.7783 (0.7783–0.7783) | −0.00025 (0.0006) | −0.00025 (0.0006) | 0.70, 0.72 |
| lfr-0.4 | 0.5806 (0.5804–0.5808) | 0.5806 (0.5804–0.5808) | 0.5808 (0.5806–0.5809) | igraph Leiden 0.5809 (0.5808–0.5809) | −0.00027 (0.0006) | −0.00027 (0.0006) | 0.54, 0.57 |
| lfr-0.6 | 0.3805 (0.3801–0.3807) | 0.3809 (0.3807–0.3811) | 0.3805 (0.3800–0.3809) | igraph Leiden 0.3811 (0.3810–0.3812) | −0.00059 (0.0006) | −0.00015 (0.0478) | 0.33, 0.34 |
| lfr-0.7 | 0.2782 (0.2750–0.2812) | 0.2837 (0.2826–0.2852) | 0.2789 (0.2748–0.2814) | igraph Leiden 0.2831 (0.2801–0.2854) | −0.00486 (0.0023) | +0.00065 (0.4528) | 0.20, 0.19 |
| nested-sbm-0.2 | 0.8070 (0.7898–0.8501) | 0.8070 (0.7898–0.8501) | 0.8351 (0.7944–0.8501) | 6 of 6 tools 0.8501 (0.8501–0.8501) | −0.0431 (0.0210) | −0.0431 (0.0210) | 0.10, 1.00 |
| nested-sbm-0.4 | 0.7157 (0.5969–0.8005) | 0.7157 (0.5969–0.8005) | 0.8005 (0.8005–0.8005) | 5 of 6 tools 0.8005 (0.8005–0.8005) | −0.0848 (0.1923) | −0.0848 (0.1923) | 1.00, 1.00 |
| nested-sbm-0.6 | 0.7514 (0.7514–0.7514) | 0.7514 (0.7514–0.7514) | 0.7514 (0.7514–0.7514) | 6 of 6 tools 0.7514 (0.7514–0.7514) | +0.0000 (1.0000) | +0.0000 (1.0000) | 1.00, 1.00 |
| nested-sbm-0.7 | 0.7248 (0.7248–0.7248) | 0.7248 (0.7248–0.7248) | 0.7225 (0.7090–0.7248) | 6 of 6 tools 0.7248 (0.7248–0.7248) | +0.0000 (1.0000) | +0.0000 (1.0000) | 1.00, 1.00 |

- No tool recovers the planted communities of LFR whole at γ = 1. At 0.6 and 0.7 of mixing
  3 iterations are not told apart from the best reference: there the gap of the default is
  the number of iterations (#455).
- **planted-20x100-80-8:** local moving stops too early on a graph of so low a modularity.
  It is the case that #455 gives for its stopping rule; 3 iterations close the gap.
- **A defect: an iteration can end too early.** A level on which local moving makes no move
  ends the iteration (`level`, `crates/everygraph-community/src/leiden.rs`), also when a
  community still has several refined nodes. The communities then never are nodes that could
  join. Leiden ends when every community is one node (Traag et al. 2019).
  - *The nested block model.* With 0.4 of mixing the default ends at 0.597 to 0.614 on 3
    seeds of 7, and with 0.2 at the 100 inner blocks (0.7898) on 5 of 7, where the references
    find the 10 groups (PLM not with every seed at 0.4). More iterations change nothing. On
    seed 2 at 0.4, level 1 has 1,834 nodes in 82 communities, and no node gains by a move
    alone.
  - *LFR at 0.2 and 0.4.* The same rule stops the later iterations: 3 iterations end at the
    modularity of the first on all 7 seeds, 0.0003 below the best reference.
  - *A trial* of `let last = stats.communities == n` in its place (the change, the commands
    and their output are in PR #1137), 7 seeds:

    | Graph | Default: today → trial | 3 iterations: today → trial |
    |---|---|---|
    | nested-sbm-0.2 | 0.8070 → 0.8499 | 0.8070 → 0.8501 |
    | nested-sbm-0.4 | 0.7157 → 0.8005 | 0.7157 → 0.8005 |
    | lfr-0.2 | 0.77809 → 0.77821 | 0.77809 → 0.77832 |
    | lfr-0.4 | 0.58062 → 0.58062 | 0.58062 → 0.58073 |

    On lfr-0.2 that closes the gap of 3 iterations (p 0.02). On lfr-0.4 it closes 0.0001 of
    0.0003; the cause of the rest is not measured, and #455 has it. The means of lfr-0.6,
    lfr-0.7, com-youtube, com-livejournal, web-google, roadnet-ca and cit-patents move by less
    than 0.0001, and that of planted-20x100-80-8 by +0.0007 and −0.0002, one seed each.

  The rule is part of the stopping rule of #455.

**The order of the stored nodes** (#146 measured it on lj and orkut only). The same graph
with its ids as published, renumbered at random, and in the recursive bisection order (BP)
of § M1-09 (how it is made: `oracle/README.md`); 7 seeds, 8 threads,
`20261228T092648Z-5a15fdaec8ee.jsonl.xz`:

| Graph | Iterations | As published | Random | BP |
|---|--:|---|---|---|
| web-google | 1 | 0.97755 (0.97746–0.97758) | 0.97756 (0.97754–0.97759) | 0.97757 (0.97752–0.97760) |
| web-google | 3 | 0.97811 (0.97809–0.97812) | 0.97812 (0.97811–0.97813) | 0.97812 (0.97811–0.97815) |
| roadnet-ca | 1 | 0.99213 (0.99209–0.99222) | 0.99213 (0.99210–0.99216) | 0.99218 (0.99213–0.99223) |
| roadnet-ca | 3 | 0.99316 (0.99314–0.99318) | 0.99315 (0.99311–0.99317) | 0.99316 (0.99311–0.99319) |
| wiki-clickstream | 1 | 0.84491 (0.84417–0.84565) | 0.84477 (0.84388–0.84537) | 0.84449 (0.84379–0.84511) |
| wiki-clickstream | 3 | 0.85305 (0.85257–0.85349) | 0.85270 (0.85249–0.85287) | 0.85273 (0.85235–0.85339) |

The seeds tell no two of the orders apart (p < 0.01). The nearest are BP above random on
roadnet-ca at 1 iteration, by 0.00005 (p 0.016; above the published ids p 0.054), and the
published ids above random on wiki-clickstream at 3 iterations, by 0.0004 (p 0.054). So "no
relabelling at ingest" (§ M1-14) holds for the quality on the web, road and weighted
families too. A renumbered graph keeps of a partition what another seed keeps: on roadnet-ca
the similarity at the same seed is 0.52 against 0.51 from seed to seed, on web-google 0.94
and 0.94, on wiki-clickstream 0.67 and 0.66, on soc-epinions1 0.47 and 0.45.

**Not done.** com-orkut, europe-osm, twitter-2010 and com-friendster. leidenalg on the
three middle graphs. A larger web graph: sk-2005 was not run, and uk-2005 needs a reader of
the WebGraph format (#720).
