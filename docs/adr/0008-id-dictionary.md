# ADR 0008 — ID dictionary: typed keys and a minimal perfect hash

- **Status:** accepted, partly validated
- **Decision:** D8 in [DESIGN.md](../DESIGN.md#4-decisions)
- **Date:** 2026-11-25

## Context

Real inputs name nodes with integers, hex strings (blockchain addresses) or arbitrary
strings (URLs, user names). Ingest must map billions of endpoint occurrences to dense ids
(ADR 0003) and results must come back with the original ids.

## Decision

Keys are typed. Integers map through a rank bitmap; hex keys are stored as fixed-width
bytes; strings use a minimal perfect hash (`ptr_hash`) plus an id-ordered key store; an
optional front-coded index gives prefix search. No FST by default (ADR 0000).

## Evidence

From the identifier experiment (FINDINGS § F1; shared machine):
- **MPHF at 500 M keys** (20-byte binary keys, 32 threads;
  `9f0476a5d069:lab/f1-query/results/dict_mphf_ethbin_500000000_t32.json`): MPHF built in 10.8 s; the
  whole dictionary with its key store in 19.4 s; 2.61 bits/key (163 MB); warm forward
  lookup p50 0.56 µs; batch mapping in the ingest test 132 M lookups/s, unverified
  (FINDINGS § F1).
- **FST at 65 M keys** (single-threaded build): 1.91× the raw key bytes on random binary
  keys (113 s), 1.03× on hex text (201 s), 0.28× on URL-like keys (53 s)
  (`9f0476a5d069:lab/f1-query/results/dict_fst_ethbin_65000000_t4.json`,
  `9f0476a5d069:lab/f1-query/results/dict_fst_eth_65000000_t4.json`,
  `9f0476a5d069:lab/f1-query/results/dict_fst_user_65000000_t4.json`). The FST is the smallest form on
  URL-like keys; it loses on random keys and on build time.
- **Front-coded sorted blocks**: prefix search in about 3 µs at 18 bytes/key on URL-like
  keys (FINDINGS § F1; `9f0476a5d069:lab/f1-query/results/dict_fc_user_65000000_t4.json`).
- **First dedupe pass**: about 15 M keys/s, which is about 4 minutes for 3.6 B endpoints —
  an extrapolation, not a measurement (FINDINGS § F1;
  `9f0476a5d069:lab/f1-query/results/dict_dedupe_eth_65000000_t32.json`). Spilling was not tested.
- **Integer keys through a rank bitmap**: not measured in the lab.

## Consequences

- #34 builds the dictionary with a spilling dedupe; its results are below.
- The ingest bottleneck for string-id inputs is the dedupe pass, not the lookup;
  #439 (ingest product) measures it on Friendster-shaped inputs (it takes #25's scope).
- A mapping by sorting was compared with this one and lost (amendment of 2026-12-05,
  below): the dictionary stays.

## What would change our mind

- A mapping by sorting that writes less scratch per edge than the dictionary and is as
  fast on the validation matrix (ADR 0030); or the dictionary cannot be built under the
  budget that a mapping by sorting needs.
- String-id inputs with long shared prefixes turn out to dominate, and an FST built in
  parallel beats the MPHF plus key store on size by more than 2× at comparable build time.

## Amendment (2026-11-25, #34): the hash function is implemented in the workspace

The decision (typed keys, a minimal perfect hash, an id-ordered key store, no FST) stands;
the crate it named does not. `ptr_hash` 2.1.5, checked in the pull request of #34 and in
its review:

- **Its output differs from run to run.** Its global seed is fixed
  (`ChaCha8Rng::seed_from_u64(31415)`, `src/lib.rs`), but the solver's evictions draw from
  `fastrand::Rng::new()` (`src/build.rs`), which is seeded from a thread-local generator
  initialized from the clock and the thread's id. The same keys give a different
  function, and so different stored bytes, on every run. That conflicts with "What
  'repeatable' promises" (`design/DECISIONS.md`; `docs/api-sketch.md` § 2.11): the
  dictionary is part of the file whose sections are content-hashed, and the build must be
  the same at any thread count and budget. This is the strongest reason.
- **`cargo deny` fails.** `colored` (MPL-2.0, refused by `deny.toml`) is a dependency
  that no feature removes; with all features `rayon` also comes in outside
  `everygraph-core`, which `deny.toml` bans (`rayon` itself is optional).
- **Its stored form is not ours to specify.** With its `epserde` feature it is a zero-copy
  image of the crate's internal structures (behind `unsafe`); with `serde`, the same
  structures through a serializer. Either way the layout follows the crate's version.
- The wasm32 build fails without default features, because `rand` 0.10 pulls `getrandom`
  0.4, which needs its `wasm_js` feature on `wasm32-unknown-unknown`. That is probably
  one feature flag away, so it is a weak reason on its own. Without default features the
  crate still brings 38 other crates on that target, among them `tempfile`, `colored`,
  `rand` and three procedural-macro crates.

Decision: the same construction — skewed buckets (`PtrHash`'s cubic function), one 8-bit
pilot per bucket, 3.5 keys per bucket, load factor about 0.99, the slots past `n`
remapped into the holes below it — written in safe Rust in `everygraph-ingest`
(module `ids`), with parts of about 2^15 keys solved independently and deterministically
(each part is a function of its keys only: the ids are independent of threads and
budget, and so are the stored bytes), and a stored form specified in
the module's documentation for readers. The key hash is XXH3-128, a published algorithm.

Dense integers: integer keys in sorted order are kept as a rank bitmap when every key is
in `0..2^32` (from the column's zero) and the largest key `m` satisfies `m + 1 ≤ 64 · n`,
so that the bitmap takes at most 8 bytes per key, less than the hashed form of 8-byte
keys (12.3 bytes per key: the key, slot to id, the hash function). Otherwise, and for
integers in first-appearance order, they go through the hash function as 8-byte keys.

Consequences:

- **The solver is ours to maintain** (about 550 lines with its tests, `ids/mphf.rs`):
  correctness was tested exhaustively for parts of 0–400 keys in the review, and the
  build retries the next hash seed when a part cannot be solved.
- **The format is ours**, and so is its compatibility: the `ids.*` sections are specified
  in the module documentation (enough for an independent reader) and versioned in
  `ids.header`.
- **Performance must be re-validated.** The lab's figures were measured with the crate,
  not with this implementation. The official run of `bench/specs/id-dictionary.toml`
  (below) covers the first two targets of #34; the third failed, then held on a
  re-run.

Evidence (exploratory, shared machine, not to be quoted as performance): 2.61 bits per
key for the hash function at 2 M, 65 M and 500 M keys, as the lab's `ptr_hash` (2.61,
`9f0476a5d069:lab/f1-query/results/dict_mphf_eth_65000000_t32.json`); 24.33 bytes per key for 20-byte
keys in the split layout, the figure #34 expected; a single-thread solver speed of
5.69 M keys/s on parts of 2^15 keys in the review (the lab's crate: about 1.45 M keys/s
per thread at 32 threads, whole build).

Official run (2026-11-25, idle, 16 threads,
`bench/results/id-dictionary/20261125T220117Z-c855fdd77cf9.jsonl`): 65 M hex keys built
in 9.3–9.6 s (split layout) and 10.0 s (slot layout), target < 15 s; 2.61 bits per key for
the hash function; 3.6 B mappings in 34–38 s, target < 60 s; cold forward lookup p50
93.8 µs (split) and 53.8 µs (slot). The 500 M-key build with a 4 GiB budget under a
5 GiB `MemoryMax` was OOM-killed.

Re-run (2026-11-26, idle, 16 threads, after the memory bounds of pull request 203,
`bench/results/id-dictionary/20261126T042659Z-c0d7f248bb47.jsonl`): the same 500 M-key
build, 20-byte keys, 4 GiB budget, 5 GiB `MemoryMax`, finished in 76.4 s with
24.3 bytes per key, an anonymous peak of 3.5 GiB and no OOM event. The third target
holds, and #34 is closed.

## Amendment (2026-12-05, #412): compared with a mapping by sorting; the dictionary stays

The review of 2026-12 (REPORT § 6.13) asked whether a mapping by sorting, as some
production loaders use, is simpler and meets the scale path (#500;
scratch within about 1–2× the output: #1029).

**Production loaders.** The single-node loaders hash: DuckDB (radix-partitioned hash
aggregate and hash join, spilling by partition) and Kùzu (`COPY` builds a primary-key hash
index; relationship endpoints are looked up in it). Neo4j's `neo4j-admin import` sorts
encoded ids in memory and finds each endpoint by binary search. Only Spark (GraphFrames)
joins every endpoint by sorting, because its shuffle moves the rows anyway. The code
references are in pull request 620.

**The arm.** A lab arm (pull request 620, commit `207e87f2`,
`crates/everygraph-ingest/examples/ids_ab.rs`; deleted after the measurement) maps by sorting: endpoints go to key-hash partitions as `[key | position]`;
each partition is sorted by (key, position) and grouped (distinct keys, first
positions); first positions are ranked by a distribution by position (the ids, first
appearance); endpoint records `[position | key reference]` go to position buckets and
are placed, which gives the ids in input order. It builds no stored dictionary.

**Measurement** (exploratory: interleaved A/B in one process, 16 threads, load average
12–57 from other work; Friendster-shaped input: sources in order, targets drawn with
density ∝ 1/√x, 27.5 edges per node; the same ids in both arms, checked by a hash over
every endpoint):

| Keys, endpoints, budget | Time A/B (95 % interval, pairs) | Scratch written per edge, A / B | Ledger peak A / B (GiB) | Anonymous peak A / B (GiB) |
|---|---|---|---|---|
| hex (42 bytes), 500 M, 4 GiB | 0.70 ± 0.50 (3) | 34 / 82 | 4.0 / 1.4 | 3.3–4.0 / 1.5–1.7 |
| hex, 500 M, 16 GiB | 0.65 ± 0.26 (3) | 22 / 82 | 10.2–10.4 / 5.3 | 7.3–8.1 / 5.3–5.5 |
| URL-like, 500 M, 4 GiB | 0.56 ± 0.47 (3) | 49–51 / 110 | 4.0 / 1.1 | 3.4–4.2 / 1.3 |
| URL-like, 500 M, 16 GiB | 0.70 ± 0.25 (3) | 31 / 110 | 10.5–10.9 / 4.1 | 8.8–9.5 / 4.2–4.4 |
| hex, 3.6 B, 4 GiB | 0.73 ± 0.03 (2) | 45 / 82 | 4.0 / 1.5 | 3.9–4.0 / 1.6 |
| URL-like, 3.6 B, 16 GiB | 0.53 ± 0.72 (2) | 58 / 111 | 16.0 / 4.3 | 14.6–14.7 / 4.6–4.8 |

A builds the whole stored dictionary in that time; B only maps, and B was not tuned: it
used about a third of its budget or less (ledger 1.1–1.6 GiB of 4 GiB, 4.1–5.3 GiB of
16 GiB). With n = 2–3 pairs per cell and a loaded host, the intervals are wide. Scratch
read equals scratch written in B; in A every file is read at least once.

**Why the dictionary stays.**

- **Scratch.** B writes every endpoint with its key, then every endpoint with a key
  reference: 82 bytes per edge for 20-byte normalized keys and 110–111 for URL-like keys,
  at any budget and any repetition of keys. That term cannot shrink below the key bytes
  of two endpoints per edge, and sorted runs of random keys compress little. A writes
  per distinct key, not per endpoint: 22–58 bytes per edge here, 926–1,609 bytes per
  distinct key, about 21–28 run records per key at 3.6 B endpoints. That is more than
  threads × distinct keys: each worker's table holds every key it sees, and a table that
  fills its share of the budget is written as a run and starts again. The requirement is
  about 6–12 bytes per edge on Friendster (its `.eg` is 5.9 bytes per edge). Neither arm
  meets it today. A can, by routing keys to the workers by hash before the tables
  (DuckDB's radix partitioning), so that each key is in one table. An estimate of A's
  scratch then, per distinct key: one or two run records (two when one worker's share
  does not fit its part of the budget), one phase-C order record (about 40 bytes), and
  the dictionary's sections, which pass through the scratch (the key, about 20 bytes,
  and the id arrays): about 3–4 records per key, so about 4–6 bytes per edge at this
  shape. That is inside the requirement, with little margin. The change is
  #500's.
- **Lines.** The stored dictionary (the hash function, the key store, the slot-ordered
  arrays: `mphf.rs`, `dict.rs`, phases B–D of `build.rs`) is part of the `.eg` file and of
  the byte-identity promise, so B cannot delete it; B could replace only the distinct-key
  tables (`table.rs`, the collector of `build.rs`, about 950 lines) and would add an
  endpoint join in the build (289 lines in the lab, without memory accounting or failure
  paths). It is not simpler.
- **Time.** A was faster in all 16 interleaved pairs (pair ratios 0.36–0.84), although
  its time includes building the stored dictionary. B was untuned, so the ratio says
  little about a tuned sorting arm; the scratch counts carry the decision.

Consequences: `ids/` is kept (6,447 source lines before, 6,448 after). Its 1 GiB caps now
follow the segment rule of ADR 0002 (same pull request): the prefix index takes
more than 2^26 keys (83 M text keys built and searched under a 4 GiB budget: heap peak
4.16 GB). What the index reserves is in the amendment of 2026-12-09, below. The
per-worker tables' scratch goes to #500 (ingest at scale).

## Amendment (2026-12-09, #836): the prefix index as built, the key buffers of a check and of a renumbering, and the lists of the hash function

The decision stands: an optional front-coded index gives prefix search. This amendment
states the index as it is built, and how the dictionary follows ADR 0035, decision 1 (a
buffer is reserved when it grows with the keys or the threads), outside its build.

**The prefix index.** It serves the kinds whose keys are stored as they are: text,
bytes and fixed-size binary. The first prefix search builds it from the key store; it
then stays in memory, inside the budget of the dictionary. The build reserves each part
before it allocates it, at its exact size:

- First the working set: every key, read straight into one buffer of the size that the
  sections give, and 16 bytes per key for the sort. There is no buffer for one key and
  no buffer that grows by doubling. Keys longer than their sections say are refused as
  corrupt.
- Then what stays: the keys in sorted order, front-coded in blocks of 16, with 8 bytes
  per block and 4 bytes per key (its id). The working set is given back once these are
  built.

A search reads the front-coded keys in place and decodes none. Each array is one
allocation, so the segment rule of ADR 0002 limits the index on 32-bit targets only
(1 GiB of keys, 67 million keys).

**A check and a renumbering.** `Dictionary::verify` (`everygraph verify --deep`) reads
each key into a buffer with room for the longest key of the kind (64 KiB for text and
bytes), one buffer for each thread of the call, all reserved before the first key is
read. `Dictionary::renumber` reserves each of its buffers where it makes it: a chunk of
ids or records, the longest key or record, and the write buffers of the two sections it
writes at once at most. It writes each record through the reserved write buffer of its
range: it holds no second buffer per range. The key buffers are allocated once at their
full size. A buffer that grows with its keys can hold twice what is reserved for it.

**The lists of the hash function.** A build reserves, before it solves the parts, the
lists that grow with them, one part for about 2^15 keys: the parts and the start of each
part's slots, at their final size, which stay with the dictionary; and the first id of
each unit of parts, until the ids are given. The task of a unit reserves what its parts
hold, and its reservation joins the hash function's. Each round of tasks of a phase
reserves its lists of grants and results with its tasks.

**The runs of the distinct-key pass.** A worker appends every run it spills to one
scratch file, and the index of each run is in that file. The pass holds nothing in
memory for a run.

Evidence (exploratory, the counting allocator of `crates/everygraph-ingest/tests/heap_peak/`,
pull request 877):

- The heap peak of the index's build equals its reservation to the byte: 7,085,803 B on
  short text keys, 22,737,299 B on URL-like keys and 14,153,483 B on 20-byte binary
  keys, each on 450,000 draws from 300,000 keys
  (`the_prefix_index_reserves_what_it_holds`).
- A build, a prefix search, a look-up of every key, a check, a renumbering and a check
  of its result hold less than 12 KB beyond the ledger in any phase (11,578 B at the
  most in three runs), on nine sets of keys, among them 1.1 M short keys and keys of up
  to 64 KiB (`every_reservation_of_a_dictionary_covers_its_heap`; its bound is 32 KiB).
- One worker that reads the same keys holds the same heap beyond the ledger when it
  spills 24 runs and when it spills 192
  (`the_distinct_key_pass_holds_the_same_heap_however_many_runs_it_spills`).

Not measured again: the 83 M keys of 2026-12-05 (the ignored test
`a_dictionary_above_2_26_keys_builds_and_searches_by_prefix`).

## One layout of the arrays (amended 2026-12-25, #702)

The hashed form had two layouts: *split* (the id of each slot, and the keys in id order)
and *slot-ordered* (a record of key and id in each slot, and the slot of each id). No
command and no call ever asked for the second, so no graph file has it, and its sections
(`ids.records`, `ids.record_offsets`, `ids.id_to_slot`) and its layout code 2 are gone with
its code: a dictionary that says 2 is refused as unreadable. The official runs above, and
those of `bench/results/id-dictionary/` until this date, measured both.

Why the split layout: it built 65 M hex keys in 9.3–9.6 s against 10.0 s, and the build's
second pass, which looks up every identifier of every row and compares none, reads 4 bytes
a key in it and a whole record in the other. What is lost is a look-up of an unknown key
in one read of a cold file in place of two.

## Rules for files built by appends (2026-11-25, ADR 0028; for #111, not built in 0.1)

Segments do not exist yet; these rules are written now so that the dictionary and graph
order of 0.1 do not have to change when they arrive.

- **Graph order** in a file built by appends is the order of the base followed, for each
  segment in turn, by its new identifiers in the order that segment's input first names
  them. A fresh ingest of the concatenated inputs gives the same order only when ids are
  assigned by first appearance. A sorted-key or rank-bitmap order (dense integers) cannot
  place a new key between old ones without renumbering every id and every stored result.
- **The dictionary of a segmented file is layered:** the base dictionary plus, per
  segment, a dictionary of its new keys with ids from `n_{i−1}` (the node count before
  it); a lookup probes the layers newest first; a merge may rebuild one dictionary for
  the runs it merges, and the rebuilt dictionary keeps every id (otherwise stored results
  and the promise that merging never changes a result would break). The minimal perfect hash is static, and rebuilding it on every
  append would cost O(n) per append.

## Closed by

#33 (the Parquet reader); #439 (string ids and compressed files at
Friendster scale).
