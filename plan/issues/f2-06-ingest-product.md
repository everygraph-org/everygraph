---
title: Product ingest measured on Friendster and real inputs, and its gaps to the best loaders
milestone: F2 · Engine on every machine
labels: type:feature, area:ingest, P0, risk:medium, size:M, lab-evidence
---
**Goal.** A measured product build of Friendster and of real inputs (text with integer, hex and string ids; gzip; Parquet), under a budget: time, bytes read and written, peak memory and identical output. Then close the gaps the profile shows.

**Context**
- Promise 1 ("a file becomes a graph") has no product measurement on Friendster (REPORT § 4.5). m2-08's three byte criteria closed without evidence (audit D-23).
- The `.eg` freeze ({{#m2-36-format-freeze}}) writes its corpus with the product ingest; this measurement comes before it, so the frozen format is the one a measured ingest writes.
- Build gaps (PR #215, exploratory): lj 1.30–1.84 s, orkut 5.7–6.2 s. Profile on orkut: parsing twice 26%, finishing buckets 18%, dictionary collection 13%, shared atomic item counts 11%, id look-ups 10%, scatter 12%. The build's column items carry every column and send values through scratch files even when the build is in RAM (PR #269 review).
- Ids: 3.6 B mappings in 34–37 s official (`bench/results/id-dictionary/20261125T220117Z-c855fdd77cf9.jsonl`); a speed-up is optional (from m2-25).
- Real inputs (from m1-11): hex and string ids, Parquet ({{#m2-06-parquet-reader}}) and gzip at scale were never run through the product.
- A pure-Rust parallel gzip decoder matches rapidgzip (review r5 T7). Sorted in-lists by a stable scatter avoid a sort (r5 T22). Published loader numbers do not measure our output contract (r5 T20), so comparisons state what each loader produces.
- The transpose gap is in {{#f2-05-kernel-gaps}}.

**Design.** Production loaders (DuckDB's CSV reader, Polars, rapidgzip) parse once in parallel blocks and keep values in memory when they fit. Simplest form:
- one parse of the text where the dictionary allows it; values kept in memory when the build fits; only the declared columns carried;
- parallel gzip decompression as an arm, kept if the interleaved A/B shows a gain on a compressed input;
- in-lists by a stable scatter that writes them sorted.
{{#f0-07-ingest-ids}} kept the dictionary and its perfect hash (ADR 0008, 2026-12-05); this issue measures what ships.

**Acceptance criteria**
- [ ] The disk checks of P-5 (`docs/ux-contract.md` § 3.1): before any work, the build checks the upper bound of its scratch estimate against the free space of the scratch directory and the upper bound of its output against the output directory, and refuses the first that fails with `InsufficientDisk`, exit status 4, naming the directory and the bytes; a disk that fills during the run is `InsufficientDisk` too. Python has the class and no Rust code raises it; {{#m3-02-planner}} closed without it. Tests: the fault injection of § 8 ("each of the three checks of P-5 fails in turn") with a small scratch quota (moved from {{#f1-39-ingest-holds-what-it-plans}}, 2026-12-06)
- [ ] A harness spec `ingest-product` builds Friendster, twitter-2010 and one graph with string ids from text, and one gzip and one Parquet input, under `MemoryMax` at two budgets; rows record time, bytes read and written, peak, and the output hash. The output is identical across budgets and 1 and 16 threads, and `verify --deep` accepts it.
- [ ] m2-08's byte criteria re-checked on these rows and recorded.
- [ ] Each build item above is kept or dropped on an interleaved A/B, recorded in the pull request.
- [ ] A like-for-like comparison with the best known loader for the same output (CSR with an id map), stating what each tool writes and whether it syncs; each gap has its cause and an issue.
- [ ] ADR 0026's protocol in every row: one untimed warm-up repetition before the measured ones, the bytes written (the cgroup's `io.write_bytes`), the drive and its state (sustained, after a warm-up, or rested), and the case each quoted time is; promise 1 (`docs/DESIGN.md` § 2) and ADR 0026 restated with the product's numbers, the sustained figure reported.
- [ ] The `slow-gzip` warning of `docs/ux-contract.md` § 6.2 (worked example "slow gzip input") is printed when a gzip input is read on one core of several, with the faster way offered only when the disk has room; or it is retired, in the contract and its schema, if the parallel gzip arm above is adopted
- [ ] An ingest's scratch estimate is never below what it writes (friendster: 27 GB planned, the plain copy alone 32.4 GB) and its output estimate is near the result (21 GB planned, 10.5 GB written; orkut 1.0 GB against 488 MB): the free-disk check depends on it (dogfood of the F1 close)
- [ ] A compressed input is sampled before its plain copy (`Sample::of`), so its plan has `sampled` figures and `MODEL_COMPRESSION_RATIO` goes (`everygraph_host::build`, used by `crates/everygraph-py/src/read.rs`; review of PR #712); `Sample` says explicitly when it is a model's guess (from {{#f1-39-ingest-holds-what-it-plans}})

**Depends on** {{#m3-28-ingest-first-pass}}, {{#m2-06-parquet-reader}}
