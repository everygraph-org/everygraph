# ADR 0029 — Random access under a budget: per-phase advice, not plain mmap

- **Status:** accepted, partly validated
- **Accepted:** 2026-11-26, on the load-independent byte counts of #172.
- **Amended:** 2026-11-30, by the review of 2026-12 (audit D-21;
  `docs/research/review-2026-12/REPORT.md` § 3.3, § 6.13): the premise of the cache
  failed. At equal memory it read more bytes than per-phase `MADV_RANDOM`, and no product
  path uses it. Per-phase advice is the decision; the cache stays only where a measured
  comparison shows fewer bytes.
- **Amended:** 2026-12-01, by #411: `BlockCache`, `ReadPool` and Leiden's `read_ahead` are
  deleted; the last commit that holds them is `1939e9c28c59c15d567c7aec87908f33dcba09ae`.
- **Decision:** D11 in [DESIGN.md](../DESIGN.md#4-decisions) (amends ADR 0011: regime 2, "mmap under pressure", for random access)
- **Date:** 2026-11-26

## Context

D11 has three regimes: mmap warm, mmap under memory pressure, and semi-external streams
(ADR 0011). Regime 2 lets the kernel's page cache decide what stays in memory. For scans
this works: Friendster PageRank runs within about 10% of in RAM (ADR 0011). For random
access it does not. The tracer's layout re-read 733 GB of a 15.5 GB graph under 16 GiB
(FINDINGS § M1-01), and level-0 Leiden re-reads the store 6.0–12.8× per sweep below
16 GiB (FINDINGS § M1-02).

The kernel source explains why (`docs/research/sota-io-memory.md` § 3, D11, read by a
helper). A miss in a `MADV_NORMAL` mapping reads 128 KiB around the page. The heuristic
that stops this needs more than 100 net misses, and every hit cancels one, so with most
of the file cached it never stops. Under `memory.max` the extra pages push out pages that
are still needed.

The research proposed two fixes: a budgeted block cache over `ByteSource` (C1) and better
mmap hints now (C5). Experiment #172 tested both on Friendster.
This ADR records what it found and what we do now. Every run of #172 was on a shared
machine. The decision rests on the bytes read, which do not depend on the load; the times
are exploratory, and no document quotes them. No official run is planned: the decision
needs only the byte counts.

## Decision

**Random access whose working set exceeds its budget is not plain mmap.** On a local file
that can be mapped, such a phase uses **`MADV_RANDOM`, set per phase**, not per run, and
reset to `MADV_NORMAL` before a scan phase. It is **never** set when the working set fits
the budget. `MADV_SEQUENTIAL` was not tested and is not part of this decision. The
working set of each phase comes from the registry's counted work (ADR 0031, ADR 0032).

**The explicit budgeted cache over `ByteSource`** (`BlockCache`: frames in memory
reserved from the budget, CLOCK eviction, misses read with `pread`) is not used. At equal
memory it read more bytes than per-phase `MADV_RANDOM` ("The cache as built", below), and
the F0 rework found no product user for it, so #411 deleted it. A source that cannot be
mapped (HTTP range requests, the browser) gets a cache again only with a new design and a
measured comparison at equal memory that shows it reads fewer bytes.

Neither the advice nor the cache changes a result (ADR 0014).

## Evidence

All from `9f0476a5d069:lab/m1-15-mmap-hints-block-cache/results/README.md` and its row files
(`layout_16g.jsonl`, `layout_32g.jsonl`, `leiden_ooc.jsonl`, `leiden_cache.jsonl`,
`leiden_cache_pf.jsonl`, `leiden_inram.jsonl`, `pq_cold.jsonl`). Friendster, 16 threads,
each run under `systemd-run --user --scope -p MemoryMax=<limit> -p MemorySwapMax=0`, on a
cold private copy of the data. Variants alternate within one harness run (A, B, A, B).

How far each kind of number can be trusted:

- **Bytes read are exploratory but independent of load.** They are the process's own
  `read_bytes` from `/proc/self/io`, which includes page-fault reads of mapped files. In 7
  of 8 Leiden rows they agree with the machine-wide `/proc/diskstats` figure to within
  0.1 GB. Within a variant and a limit, they vary by less than 3% from pass to pass.
- **Times are exploratory and are not to be quoted as absolute numbers.** The machine was
  shared: other agents were compiling, and the 1-minute load was 14 to 34. Only ratios
  within one interleaved run are used here, and even those vary widely (one from 0.16 to
  1.05). The official run in the milestone window replaces them.

**1. Plain mmap reads far more than needed under a budget.** Bytes, exploratory:

- Layout (lab `gmap`, uncompressed CSR of 15.5 GB, f32 positions) under 16G, default
  advice: 578–652 GB per run, 37–42× the CSR (`layout_16g.jsonl`). The tracer read 733 GB
  at 32 threads.
- Leiden (M1-02 lab code, async, one iteration, f64 weights, compressed store of
  10.4 GB) level-0 local moving and refinement, default advice: 375 GB at 8G and
  799–933 GB at 4G, 36–90× the store (`leiden_ooc.jsonl`, `leiden_cache.jsonl`).

**2. `MADV_RANDOM` cuts the bytes when the working set exceeds the budget.**

- Layout under 16G: bytes 0.163× (median of three per-pass ratios; 100.0–105.5 GB against
  578.4–651.6 GB). Time 0.448× (0.324–0.652), exploratory. The positions and tile nodes
  have the same SHA-256 in all six runs (`layout_16g.jsonl`).
- Leiden level-0 local moving and refinement, advice on that phase only (`random-lm`):
  bytes 0.152–0.154× at 8G (55.8–58.5 GB) and 0.073–0.088× at 4G (62.9–73.4 GB)
  (`leiden_cache.jsonl`, `leiden_cache_pf.jsonl`). Q 0.598–0.607 for every variant.
- Cold point queries (lab `f1-query` `pq`, single thread, 8G): about 30× fewer bytes per
  degree, neighbours or common-neighbours query, 12× for a bidirectional BFS path
  (`pq_cold.jsonl`).

**3. `MADV_RANDOM` must be per phase.** With the advice on the whole Leiden run, the
level-0 aggregation, which is a scan, took 1.58× (8G) and 1.44× (4G) as long, because
the advice also turns off its readahead. The whole run was 1.06× and 0.90× as long: no
fix (`leiden_ooc.jsonl`; times exploratory).

**4. `MADV_RANDOM` hurts when the working set fits.** The same layout under 32G, where the
CSR fits, one pass each (`layout_32g.jsonl`):

| advice | seconds (exploratory) | bytes read | refault_file | pages taken by global reclaim |
|---|---|---|---|---|
| none | 96.9 | 15.3 GB | 0 | 0 |
| random | 281.4 | 133.6 GB | 28.9 M | 29.9 M (kswapd 20.0 M, direct 9.9 M) |

With the advice the layout was 2.9× slower and read 8.7× more, though its cgroup never
reached its limit (0 `memory.max` events). The whole machine's page cache was full, and
global reclaim took the advised mapping's pages, which have no protection from their
accessed bits. That this comes from a reclaim change in Linux 6.3 is from the issue and
the kernel history; the kernel source was not read. One run, not repeated, not idle. On
an idle machine with free memory it may not happen. The rule "never when it fits" holds
either way: when the working set fits, the advice can only lose the read-around.

**5. The prototype cache meets the byte target, not the time target.** The prototype is
`9f0476a5d069:lab/m1-02-ooc-leiden/src/bcache.rs` (282 lines with its test, no `unsafe`): 4 or 16 KiB
frames, CLOCK per shard, `O_DIRECT` misses, 3.0 GiB at 8G and 0.75 GiB at 4G. With
`--cache-prefetch` the missing frames of each 64-node block are read with one `pread` per
run of neighbouring frames.

- Bytes, level-0 local moving and refinement: 62.5 GB at 8G and 87.3 GB at 4G with 4 KiB
  frames, against 375 GB and 799–933 GB for plain mmap; close to per-phase `MADV_RANDOM`.
  16 KiB frames read 161.5–162.6 GB.
- Cache size matters little: with 16 KiB frames the 0.75 GiB cache missed as often as the
  3 GiB one (10.56 M against 10.49 M misses). Local moving visits blocks in a new order
  each sweep, so one sweep reuses little of the last.
- Identity: deterministic Leiden on lj under 2G gives the same `hash_levels`
  (44ae14c7774277eb) and Q 0.747972 with no cache, a 4 KiB `O_DIRECT` cache and a 16 KiB
  buffered cache. Not checked on Friendster.
- Kernel memory charged to the cgroup: at most 186 MiB at 8G (2.3% of the limit).
  Neither the cache nor per-phase advice raises it.
- **Time, exploratory:** level-0 local moving at 8G with the best variant (coalesced 4 KiB
  cache, `leiden_cache_pf.jsonl`) took 80.9–91.3 s against 42.0 s in RAM in the same
  session (`leiden_inram.jsonl`, 48G, nothing spilled): **1.9–2.2×, not the ≤ 1.5× that
  #172 set.** Against plain mmap in the same run it was 0.53–0.85× (median 0.689); against
  per-phase `MADV_RANDOM`, 0.76–0.88×.

**Inference, not tested: synchronous reads, not bytes, set the time.** Every miss makes a
thread wait for its read and only then compute. Local moving times tend to follow the
number of synchronous reads (17.8 M misses of 4 KiB, 10.5 M of 16 KiB, 5.5 M coalesced
reads) more than the bytes. This comes from two runs at different loads, so it is not a
clean test. When the machine was quieter, the kernel's read-around (375 GB at about
4 GB/s) was no slower than the uncoalesced cache (run A, pass 2). Overlapping the next
block's reads with the current block's compute is the untested missing piece.

**Why a cache and not `MADV_RANDOM` alone,** from the measurements above: `MADV_RANDOM`
reads about the same bytes as the cache but loses its pages to any global reclaim, and
its pages are counted as file cache, not in the ledger. The cache's memory is exact, small
enough to matter little, and immune to global reclaim (anonymous, no swap). It also works
over sources that cannot be mapped (OPFS, HTTP ranges; D2).

Not measured: one graph, one layout hierarchy, async Leiden only. No official run. The
refinement loop and the deterministic mode do not announce blocks to the cache. No
asynchronous read-ahead, no batching across blocks, no io_uring.

## Consequences

- **#178, the block cache,** was built, with asynchronous read-ahead of the next
  blocks (a pool of `pread` threads); at equal memory it read more bytes than the advice,
  and no product path used it (audit; REPORT § 6.13). #411 deleted it; the last commit
  that holds it is `1939e9c28c59c15d567c7aec87908f33dcba09ae`.
- **Advice is chosen per phase.** The callers of `advise()` that #29 provided —
  the edge-map framework, out-of-core Leiden, the layout, the tile builder, point queries
  — take the advice from the plan for each phase. The planner (#45) sets
  `MADV_RANDOM` only for a random-access phase whose working set exceeds its budget,
  resets `MADV_NORMAL` for scans, and never advises random when the working set fits.
- **Access order is the bigger lever.** Every variant still reads the whole store once per
  sweep: about 62 GB, six reads of the 10.4 GB store for five sweeps and refinement. Only
  an order that reuses data across sweeps reads less: storage-order visits on relabelled
  ids (#146) for Leiden, and a store renumbered by the hierarchy for the layout
  (`docs/research/memory-bounded-algorithms.md`, addendum § E). The cache does not replace
  that work.
- The documentation must not say "mmap under pressure" for random access. It says:
  random access under a budget smaller than its working set uses per-phase
  `MADV_RANDOM`, and costs a few reads of the data per pass.
- **Not to implement** (the review of 2026-11-26, [sota-review-2026-11.md](../research/sota-review-2026-11.md) (index in [docs/research/README.md](../research/README.md))): SPDK (it takes the drive from the kernel's
  driver and file system), and an io_uring runtime (Glommio, tokio-uring and the like).
  Asynchronous reads, if a measurement brings them back, use a pool of `pread` threads;
  io_uring is at most an optional Linux backend of the same interface, through the plain
  `io-uring` crate, kept only on the evidence of #263 and with a fallback to the pool on
  `EPERM` or `ENOSYS`.
- A comment in the M1-02 lab code (`leiden.rs`) says `/proc/self/io` does not count page
  faults on a mapped file. The #172 rows show it does. The lab is frozen; the product's
  measurement code must not repeat the claim.

## The cache that was measured (#178, deleted by #411)

The code is in commit `1939e9c28c59c15d567c7aec87908f33dcba09ae`. The block cache was a
`ByteSource` over another: 4 KiB frames in memory reserved from the budget, CLOCK per
shard, and misses next to each other read together in reads of at most 64 KiB. A frame
earned its reference bit only on its second read (the fresh-frame rule below). A pool of
64 `pread` threads read frames ahead. Leiden announced to the source, before each window
of 16,384 visits, the lists of the next window and of `K - 1` blocks of 256 nodes past it
(`K` in the table below). Kernels read the cache with a 4 KiB window.

**Measured** (exploratory). Friendster, production Leiden with one level (`max_levels`
1, an option of commit `fb787fbd` since removed: level-0 local moving and refinement, no
quotient graph), one iteration, 16 threads;
the 10.3 GB data part read with `O_DIRECT`, so cold; bytes from `/proc/self/io` and the
cache's counts. The machine was shared (load 16–58), so times are weak ratios. Rows and
commands: `bench/results/block-cache/exploratory/20261126-friendster-review.jsonl` (the
code as merged; the cache, its pool and Leiden in one budget of 7,424 MiB) and
`…/20261126-friendster.jsonl` (before the review: no fresh-frame rule, the cache outside
the budget).

At equal memory, deterministic mode: the cache run peaked at 7.08–7.10 GiB resident
(`VmHWM`), and the map was run under `MemoryMax=7250M`, which it filled (7.05 GiB):

| source | limit | K | hash = in RAM | bytes read (in scans) | resident peak | time / in RAM |
|---|---|---|---|---|---|---|
| cache, 2.5 GiB of frames | 8G | 0 | yes | 304.7 GB (30.4) | 7.08 GiB | 2.5× (load 35) |
| cache, 2.5 GiB of frames | 8G | 64 | yes | 330.7 GB (30.7) | 7.10 GiB | 1.44× (load 22) |
| map, `MADV_RANDOM` whole run | 7250M | — | yes | 262.6 GB | 7.05 GiB | 2.9× (load 29) |
| map, `MADV_RANDOM` whole run | 8G | — | yes | 218.4 GB | 7.97 GiB | 2.1× (load 22) |

The in-RAM run took 115.2 s at load 16 (hash `753f4fff229657f6`, Q 0.57281).

- **At equal memory, `MADV_RANDOM` read fewer bytes than the cache**: 262.6 GB against
  304.7 GB (K = 0) and 330.7 GB (K = 64). So the cache does not replace per-phase
  `MADV_RANDOM` on local files on this evidence (D11). Hypotheses, not tested: the
  kernel's reclaim keeps better pages than CLOCK; the stream's reads end at whole 4 KiB
  frames past the record while a fault reads only its page; read-ahead claims evict
  frames before their bytes are needed, and its merges read over held frames.
- **The cache was faster**: 166 s at K = 64 against 336 s for the map at equal memory
  (loads 22 and 29). Not like-for-like loads, so the time decides nothing.
- **The ledger holds on Friendster**: with the cache, its pool and Leiden in one budget,
  the budget's peak was 6.75 GiB and the resident peak 7.08–7.10 GiB, under
  `MemoryMax=8G`; 0.33–0.35 GiB was outside the ledger (the index, read into the heap,
  is 139 MB of it).
- **Read-ahead and the fresh-frame rule**: before the review, K = 64 read 332.6 GB and
  K = 0 304.9 GB (+9%); with frames read ahead earning their reference bit only on
  their second read, K = 64 read 330.7 GB (+8.5%). The rule did not remove the extra.
- **Deterministic mode at 4 GiB cannot run**: Leiden itself reserves 4.22 GiB at its
  peak on level 0 of Friendster, more than the limit before any cache.
- **The deterministic mode reads 3–5 times the fast mode's bytes, and refinement most of
  them** (rows before the review, 8G, 2.5 GiB of frames, K = 64): without refinement,
  local moving read 85.7 GB in 4 sweeps (2.1× the data part a sweep); with it, 302 GB.
  Local moving's sub-rounds then visited groups of 16 nodes, and refinement's single nodes, so
  a 4 KiB frame (the records of about 26 nodes) is read again in many sub-rounds of one
  pass. A cache does not fix that; an order that keeps a frame's nodes in one sub-round
  would.
- **The fast mode** (rows before the review): 63.7 GB in local moving and refinement at
  K = 1 over 5 passes, against the prototype's 62.5 GB over 6 passes: 12.7 against
  10.4 GB a pass, 22% more, with a 2.5 GiB cache of production Leiden against the lab
  Leiden's 3.0 GiB cache. Its sweeps vary from 4 to 6 between runs and the two in-RAM
  runs took 68.6 and 93.9 s, so its time ratio, 1.2–1.8×, is not a measurement. K from 1
  to 512 changed neither the bytes nor the reads, but then K below 64 announced each
  window only when it started; K now always announces the next window.

## What would change our mind

- An official run shows per-phase `MADV_RANDOM` reading as many bytes as the default
  advice, or making local moving slower than the default, on the matrix's graphs: the
  advice is dropped.
- A cache, at equal memory, reads fewer bytes than the advice on a local file (for
  example with an order that keeps a frame's nodes in one sub-round): it replaces the
  advice for that phase, by an amendment.
- An idle-machine run of the 32G layout with `MADV_RANDOM` shows no slowdown: this does
  not change the rule (the advice has nothing to gain when the data fits), but the 2.9×
  is then reported as a case of global memory pressure only.

## Closed by

#60 (out-of-core Leiden in the product, the main random-access user under a budget); the
F0 item on `BlockCache` (REPORT § 6.13: wire it where a comparison at equal memory shows
fewer bytes, else delete it).
