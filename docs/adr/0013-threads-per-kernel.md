# ADR 0013 — Thread count is chosen per kernel

- **Status:** accepted, partly validated
- **Decision:** D13 in [DESIGN.md](../DESIGN.md#4-decisions)
- **Date:** 2026-11-25
- **Amended:** 2026-11-30, by the review of 2026-12 (`docs/research/review-2026-12/REPORT.md`
  § 6.8, coherence G6): the default is the physical cores the process may use; a kernel
  uses more only on evidence from more than this host.

## Context

The machine has 16 cores and 32 hardware threads. Memory-bound kernels may gain nothing
from SMT siblings or lose to contention; compute-bound kernels may gain. Using all threads
everywhere is the naive default.

## Decision

The default thread count is the number of **physical cores the process may use**: its
CPU affinity mask and its cgroup CPU quota, counted in physical cores. The user may set
a thread count; nothing else is required. A registry entry (ADR 0032) may declare that
its kernel gains from SMT siblings, and then the planner uses all hardware threads for
it. An entry declares that only on evidence from the validation matrix (ADR 0030) on
more than one machine shape, never from this host alone. Today no entry declares it.

The command line uses the same default through the planner (audit D-14: it used all
hardware threads).

## Evidence

From 16 to 32 threads (FINDINGS "Idle-machine re-runs"; idle; uncompressed arrays;
`79446ebc88b2:lab/b1-core/results/bench/kernels.jsonl` for orkut kernels,
`lab/b2-leiden/results/summary.txt` and `lab/b2-leiden/results/scaling/` for communities):
- orkut, no gain or a loss: PageRank f32 0.37 → 0.38 s; components 13 → 15 ms; BFS
  22 → 22 ms; k-core 0.30 → 0.37 s.
- orkut, a gain: triangles 2.51 → 1.46 s; Louvain async 0.88 → 0.65 s; Leiden async
  1.43 → 1.24 s.
- lj: Leiden async 0.76 → 0.78 s; Louvain async 0.42 → 0.38 s (small gain); and on both
  graphs every deterministic run is slower at 32 (Leiden det lj 2.30 → 2.51, orkut 3.48 → 3.77 s;
  Louvain det lj 0.85 → 0.99 s). The gain for community detection depends on the graph and
  the mode.
- Friendster: PageRank looked flat from 8 threads up (FINDINGS § B1), but only on a loaded
  machine; there is no idle scaling curve, and the memory-bandwidth explanation is not
  confirmed with counters.

- Compressed scans pass the raw ceiling at 16 threads (#118, 2026-11-25; idle; FINDINGS
  § M1-13; `9f0476a5d069:lab/m1-13-compressed/results/scan.jsonl`, `9f0476a5d069:lab/m1-13-compressed/results/perf.jsonl`):
  a raw scan tops out at 12.4–13.7 G entries/s on lj, orkut, twitter-sym and Friendster
  (49.6–54.9 GB/s of 4-byte targets, arithmetic), the compressed scan (default decoder,
  8,192-entry batches) reaches 14.9–27.5; orkut PageRank f32 runs at IPC 0.49 raw and 1.97
  compressed and takes 0.37 s vs 0.27 s. Consistent with a memory-bandwidth limit that
  compression relieves; 16 → 32 threads was not measured on the compressed form.

Evidence is two graphs for communities, one for the other kernels, one machine.

## Consequences

- Triangles and async community detection gained from SMT on orkut, here. That is one
  CPU and two graphs (coherence G6), so it is a lead for the matrix, not a default.
  Deterministic community detection lost from SMT on both graphs.
- The planner does not choose threads from a time model (ADR 0031). Leiden's tables no
  longer make its peak grow with the threads up to 16 (C19; ADR 0015, "Third amendment").
- Benchmarks state the thread count used for every number (docs/WORKER.md § 1).

## What would change our mind

- On the matrix, a kernel gains from SMT siblings on several machine shapes, by more
  than the run-to-run spread of the paired gate (#55): its registry entry declares it.
- On a machine shape of the matrix, physical cores lose clearly against fewer threads for
  a kernel (memory bandwidth saturated earlier): the default becomes a count from the
  kernel's counted work, by an amendment.

## Closed by

#22 (memory-bandwidth ceiling, idle Friendster scaling); #259 (thread scaling of production
Leiden).
