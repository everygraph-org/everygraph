# ADR 0011 — Execution regimes, read modes and the resident share

- **Status:** accepted, partly validated
- **Decision:** D11 in [DESIGN.md](../DESIGN.md#4-decisions)
- **Date:** 2026-11-25
- **Amended:** 2026-11-30, by the review of 2026-12 (`docs/research/review-2026-12/REPORT.md`
  § 6.6–6.9): the choice is by the declared bytes of every holder, not by the O(n) state
  alone; mapped data the page cache can keep counts as in memory; the streamed regime
  gains a read mode chosen from what the operating system states and a resident share
  chosen from rates measured during the run; frontier kernels read active lists; the
  trigger on #46 fired and is recorded; promise 2's cost sentence is corrected. On
  2026-12-08 and 2026-12-26, by ADR 0035: a run that reads its file again says so, is
  not refused, and does not switch to direct streams while it goes (Consequences).

## Context

The product promises never to run out of memory under a user's budget (DESIGN § 2,
promise 2). The engine must pick, before it starts, how to run a kernel on a graph that
may not fit in RAM.

## Decision

The planner (ADR 0031) runs an operation in one of these regimes:

1. **In memory**, when the declared bytes of every holder fit the budget, the graph's
   data in the heap or mapped. Mapped data counts as in memory when the page cache can
   keep it: its data bytes S are no more than M, the memory the operating system could
   give the page cache beside the run (ADR 0031, step 2: the smaller of the machine's
   available memory and what a limit leaves, less what the process's ledger holds for
   other calls and the plan's peak; each figure counts the cached bytes of the data part
   once). Bytes the page cache already holds count only within M: the run's peak would
   evict them otherwise. Mapped warm and heap cost the same (below).
2. **Streamed**, otherwise: the graph is read once per pass, in node order, and only
   per-node state and the holders of the pass stay in memory. The stream has a **read
   mode**, chosen per run: **direct** (no page cache) only when M < S and the page cache
   does not already hold the data part (Linux asks with `cachestat`, or `mincore`);
   **buffered** otherwise, because the page cache then keeps what it can for repeated
   passes and repeated calls. macOS, Windows and file systems that refuse direct I/O
   stream buffered. The number of passes does not decide the mode.

   With direct reads, the stream may keep a **resident share** of the data in memory,
   decoded in place, for later passes. After the first streamed pass the executor knows
   C, the compute time of a pass; B, the read rate; S, the bytes a pass reads. The policy
   fills the leftover budget with the most re-read data, and keeps less only when the
   measured rates show with margin that residency gains nothing:
   `f* = max(0, 1 − C·B / S)` is 0 with C·B / S above 1 by more than the measurement's
   spread. With buffered reads there is no resident share: it would hold the bytes the
   page cache already holds.

   **Frontier kernels** (BFS, SSSP, k-core) streamed read the lists of active nodes.
   Each level reads them by their offsets or scans the data part, whichever reads fewer
   bytes. A pass bound stays as a safety net (ADR 0031).
3. **Random access under a budget smaller than its working set** follows ADR 0029.

The regime, the read mode and the resident share change time and bytes read, never the
result (ADR 0014). A switch happens only at a pass boundary and is recorded in the
result's run facts (#419).

**The memory ledger** backs the no-OOM guarantee. It counts every holder, exactly or by
a declared upper bound (ADR 0032). **Mapped file pages are not holders:** the operating
system can drop them, so the engine does not count them and its correctness does not
rely on them. Buffered reads fill the page cache outside the ledger, and it still costs
CPU time (r1 E4). A plan whose file does not stay in the page cache beside its state says
so before the run (#1021).

## Evidence

- **mmap warm = heap** (FINDINGS § B1 probes; idle; orkut, 32 threads,
  `79446ebc88b2:lab/b1-core/results/bench/kernels.jsonl`, label `probe`): PageRank f32 0.380 s mmap vs
  0.375 s heap; f64 0.435 vs 0.468 s.
- **Iterative scan out of core** (FINDINGS "Idle-machine re-runs"; idle; Friendster
  1.8 B edges, PageRank f32, 32 threads; `79446ebc88b2:lab/b1-core/results/bench/kernels.jsonl`,
  `79446ebc88b2:lab/b1-core/results/bench/semiext.jsonl`): 3.37 s/iteration in RAM (mmap) vs
  semi-external 3.71 (no limit), 3.69 (8 GB limit), 3.64 s (2 GB limit), RSS 1.35–1.47 GB:
  +8–10%. PageRank's in-RAM iteration happens to cost about one sequential read of the
  graph from this NVMe, which is why the penalty is small.
- **Single-pass kernel out of core** (same files): Friendster components 0.34 s in RAM vs
  3.55 s semi-external under 8 GB — 10×, I/O-bound.
- **The only OOM** (FINDINGS § B1; shared): semi-external components under a 1 GB limit
  was killed (exit 137) — its O(n) state did not fit (`79446ebc88b2:lab/b1-core/results/ooc_friendster.jsonl`,
  label `lim1-wcc-semiext`).
- **Community detection does not follow the rule** (FINDINGS § B2; shared;
  `lab/b2-leiden/results/big/friendster_leiden_inram34g.json`,
  `lab/b2-leiden/results/big/friendster_louvain_semiext16g.json`,
  `lab/b2-leiden/results/semiext/`): Leiden's O(n) state is small (21–53 B/node) but its
  dominant term is the level-1 quotient graph (22–44% of input entries). Leiden on
  Friendster at 32 threads peaked at 23,648,132 KiB of anonymous memory (22.6 GiB) and does not fit 16 GiB. Louvain under 16 GiB finished
  with 3.8 GiB anonymous but Q 0.4647 against Leiden's 0.6033. On orkut with a limit near
  the edge-array size, Leiden ran 5.7× slower (23.8 vs 4.2 s, 6 threads); below it,
  Louvain ran 51× slower (163.9 vs 3.2 s) or was killed.
- **Measured end to end, 2026-11-25** (#15, FINDINGS § M1-01; idle; Friendster, lab
  binaries, 32 threads, f32 quotient weights, uncompressed CSR memory-mapped;
  `bench/results/tracer/20261125T122609Z-3e764d115d86.jsonl`):
  - Under 16 GiB, Leiden and fan-out-capped Louvain are killed in pass-0 aggregation, after
    the local moves, while re-reading the mapped graph (1.80 TB and 2.72–2.74 TB read;
    rows 9, 11–12). The level-1 graph is the term that does not fit, as above.
  - Plain Louvain under 16 GiB finished in 115.1 s with 4.2 GiB anonymous and Q 0.6038
    (row 15): the Q 0.4647 above was not reproduced (one run each, not diagnosed, #17).
  - With hierarchy output the prototype keeps every level's quotient graph in memory: the
    capped Leiden was killed at 56 GiB (about 51.5 GiB of quotient graphs by arithmetic;
    not tested without hierarchy output). The capped Louvain completed with a 42.9 GiB
    anonymous peak (rows 13–14), 28.3 GiB before writing the hierarchy; the rest is most
    likely the writer's transient f64 copy of the weights (inference, review of #15's lab
    PR).
  - The map stages follow the regime rule only when their graph is not in the heap: the
    layout fits 16 GiB with the graph memory-mapped (3.7 GiB anonymous) at 5.8× its time
    with 56 GiB, re-reading 733 GB with default readahead (rows 19, 22–23); the tile
    builder, which keeps every tile and each zoom level's working state in RAM, did not
    finish in 60 minutes (row 27).
  None of this is #16's experiment, so "What would change our mind" has not fired.

So the rule is measured for PageRank and components on one graph (Friendster). It is not
valid for community detection, whose memory is set by an intermediate graph. That is why
the planner now counts the exact bytes of every holder, the intermediate graphs included
(ADR 0031), instead of the O(n) state alone.

## Result of #16 (2026-11-25)

FINDINGS § M1-02; idle; Friendster, Leiden, 1 iteration, 16 threads, f64 weights, level 0
in the D4 compressed store; lab code `9f0476a5d069:lab/m1-02-ooc-leiden`;
`bench/results/ooc-leiden/20261125T160906Z-e501e2cf5727.jsonl` and
`…20261125T174959Z-b61036e59740.jsonl` (official, 0 disturbed).

- Community detection fits the regimes once its intermediate graph is treated like the
  input: aggregation streams in node order into range-partitioned buckets held in RAM
  while the accountant allows and spilled to files otherwise, and every quotient graph is
  written as a compressed store and memory-mapped. Every large allocation is reserved in
  an accountant stub first; the anonymous peak stayed under the hard limit in all 31 rows.
- Against the same algorithm in RAM (74.8 s, nothing spilled), async: 16 GiB 87.4 s
  (1.17×), 8 GiB 175.3 s (2.34×), 5 GiB 2.88×, 4 GiB 3.49×; 0 disconnected communities
  everywhere; Q 0.598–0.607 in RAM and out of core alike, with one of the two 16 GiB
  repetitions at 0.5981. Deterministic: the same partition in RAM and under 16 GiB (hash
  `2a12e5882874c38d`, Q 0.6055). Map-shaped Leiden completes under 16 GiB (164.1 s).
- The cost below 16 GiB is level-0 local moving re-reading the store 6.0–12.8× per sweep
  in block-permuted order, plus 1.6–2.0× on level-0 aggregation from bucket files.
- "What would change our mind" (first bullet) did not fire: under 16 GiB the run
  completes with 0 disconnected communities within 2.5× (1.17×), and Q ≥ 0.60 holds in
  the deterministic mode and for the async median, though not for every async repetition.
  The decision stands. Its status stays *accepted, partly validated*: one graph, one
  iteration, the deterministic mode not measured below 16 GiB, and a lab prototype, not
  the product's planner and accountant. Those close in #60 (production out-of-core
  Leiden); the iterative-scan half is the next section.

## The product's streamed regime (#46) and the review of 2026-12

**The product's official run missed #46's targets** (D-08;
`bench/results/semi-external/20261127T002845Z-2510b9c16c0a.jsonl`; Friendster, PageRank
f32, 16 threads, buffered reads): 1.47× of in RAM under 2 GiB, against the 1.35× of the
second bullet of "What would change our mind"; a resident peak of 1.70 GB against
1.6 GB; twitter-sym raw stream ÷ compressed stream 1.87, against 4. The trigger fired;
this amendment is the change it asked for.

**The cause is the read mode, not streaming** (r1 P1–P3, E4; exploratory; Friendster,
PageRank f32, 16 threads, this NVMe, Linux, a cgroup at the budget;
`docs/research/review-2026-12/r1-ooc/experiments/p1-p3.md`, `e4.md`):

- Buffered reads under 2 GiB: 1.40× of in RAM. Direct reads: 1.08×. Fully cached
  buffered reads: 1.15×. With direct reads the user time equals in RAM; buffered reads
  add about 145 s of system time.
- With P2 and E2 the direct-read range is 1.07–1.11×. More threads or more reads in
  flight do not close the rest.
- Without a cgroup, the memory left over goes to the page cache: buffered 1.19× at
  60 GiB and 1.35× at 8 GiB; direct 1.09×.

**The resident share follows f*** (r11 E2; exploratory; Friendster; direct reads;
`docs/research/review-2026-12/r11-architecture/experiments/e2.md`):

- PageRank: f* = 0. Keeping all of the data resident changes time by 3.5%.
- Components (one pass): 3.40× of in RAM with nothing resident, 1.44× fully resident,
  with a smooth knee. A one-pass kernel gains from residency only across runs of a
  session.
- A resident byte copied into a window costs 0.66 core-seconds per GB. So resident data
  is decoded in place, or the in-memory regime is the f = 1 end.

**On other machines** (runner probe; free GitHub runners: x86-64 Linux, arm64 Linux,
macOS arm64, Windows; `docs/research/review-2026-12/r11-architecture/experiments/runner-probe.md`):
direct reads change nothing on a drive capped at 0.41 GB/s; Windows direct reads drop
cached pages; macOS `F_NOCACHE` still serves cached pages. So the read mode is chosen
per platform, and the rates come from the run, not from a guessed storage kind.

**On other graphs and machine shapes** (r11 G1; exploratory; the sk-2005 web graph and
the europe-osm road graph; 4 and 16 threads; this NVMe and emulated drives of 500 and
150 MB/s; `docs/research/review-2026-12/r11-architecture/experiments/g1-generality.md` §§ 2–3):

- Direct beats buffered only when the page cache cannot hold the data and the drive is
  fast: 1.34–1.47× on sk-2005, 1.04–1.10× on europe-osm. On a slow drive it gives nothing
  (buffered 0.94–0.99× of direct).
- When the page cache can hold the data part and the run reads it more than once,
  buffered wins on every drive: 0.34–0.70× of direct for PageRank, down to 0.009× for a
  repeated components run on a slow drive. Direct reads the data again in every pass.
  The budget is a ledger, not a cgroup, so this room is common. Hence the per-run choice
  above, and no fixed mode per platform.
- f* from measured C, B and S holds on both graphs and all five shapes (within 0.03 where
  the drive dominates, 0.14 at the knee). Its value changes with the graph (PageRank on
  this NVMe: sk-2005 0.53, europe-osm 0.09, Friendster 0), the drive and the cores.
- Fully resident, the stream still costs 1.22–1.65× of in RAM (a per-node cost of the
  stream path), so in memory stays the choice when it fits.
- Frontier kernels read the data part once per level when streamed with full scans:
  k-core 12–195 parts, BFS 3 to more than 708 (europe-osm, unfinished). Hence active-list
  reads chosen per level by bytes, with the pass bound only as a safety net (ADR 0031).
- Cold, a one-pass components run gains 1.05–1.08× from direct on this NVMe and 0.97× on the
  emulated slower drives; a repeated one-pass run is 0.009–0.34× buffered against direct.
  Hence no "one pass → direct" rule.

Not measured: a real slow drive (the emulation has no latency), macOS and Windows
drives, a page cache shared with other programs.

## Consequences

- The planner (ADR 0031) counts the declared bytes of every holder and refuses with the
  smallest budget that fits. The streamed source exists (#46), with its read modes
  chosen by the plan (#421). The resident share is #434 (read mode residency), its
  decision at pass boundaries #447 (planner adaptation), and active-list reads for
  frontier kernels #448 (frontier out of core). The no-OOM suite tests the product sources (#53).
- For community detection the planner counts the level-1 graph (22–44% of input entries
  in the lab) — part of #60 — and, for the map hierarchy, every level's quotient graph
  unless they are streamed to disk.
- The documentation says plainly what out of core costs, per kernel: close to in RAM for
  compute-bound kernels; one read of the data per pass for drive-bound
  kernels unless data stays resident. Promise 2 of DESIGN § 2 says this, with the
  numbers above.
- A run that reads its file again says so and goes on (#1021). It does not change its
  regime while it goes (ADR 0035).

- Regime 2 for random access whose working set exceeds the budget: amended by
  [ADR 0029](0029-random-access-under-a-budget.md), accepted 2026-11-26, from #172: an
  explicit budgeted cache over `ByteSource` (built in #178) where it reads fewer bytes at
  equal memory, per-phase `MADV_RANDOM` elsewhere.

## What would change our mind

- Production out-of-core Leiden (#60) cannot reach in-RAM quality under a budget smaller
  than in RAM on Friendster: the product claim narrows to the smallest budget it reaches,
  by ADR.
- On the validation matrix (ADR 0030), the planner's streamed plan loses clearly against
  the best measured plan at the same budget (its regret), and adaptation at pass
  boundaries does not close it: the choice gains a cost model across plans (ADR 0031,
  "Kept as research").
- On a cell of the matrix the read mode chosen by the rule above loses clearly against
  the other mode: the rule changes, by an amendment.
- The f* rule does not beat "always fill the leftover budget" on the matrix (both are
  forced baselines there, with "never"): the rule is deleted, and the resident share
  always fills the leftover budget.

## Closed by

#60 (production out-of-core Leiden) for community detection; #1021 (slow runs said);
#434 and #447 for the resident share; #448 for frontier kernels; #525 and ADR 0030 for
graphs beyond the four social ones.
