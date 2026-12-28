# ADR 0011: how a run reads a graph that may not fit in memory

- **Status:** accepted
- **Open:** #448, streams that read only the lists of the active nodes, for frontier kernels
- **Open:** #434, a resident share of a streamed file, and the rule that sizes it
- **Open:** #60, Leiden out of core
- **Open:** #1021, a plan that says when a run will read its file again
- **Open:** #585, advice to the operating system that does what it says
- **Open:** #525, a slow drive, and files that are not on a local block device

## Context

A run must stay within its budget (ADR 0035), and the edges of a graph can be larger than the
memory of the machine. The planner (ADR 0031) must choose, before the start, how the run reads
them. What makes it hard is that the operating system also keeps pages of the file, outside
the budget: a run on a mapped file can be as fast as in memory, or read the same file dozens of
times.

## Decision

**Three regimes.** The regime follows from counted bytes, never from a guess of time:

1. **`in_memory`:** every holder fits the budget, and the edges are in memory or the page cache
   can keep all of them beside the run.
2. **`streamed`:** the page cache cannot keep them, and the operation scans. The edges are read
   once for each pass, in node order, with positional reads. Only the per-node state and the
   windows of the readers are in memory, and all of that is in the budget.
3. **`mapped`:** the page cache cannot keep the edges, and the operation reads lists here and
   there (a frontier kernel), or reads the in-lists of a directed graph, or scans with readers
   that do not fit. The lists are read from the memory map as they are needed.

The page cache can keep the edges when M, the memory that the operating system could give it
beside the run, is at least S, the bytes of the edges. Bytes that it already holds count only
within M.

**Mapped pages are not in the budget.** The system can take them back at any time, so no result
depends on them. The page tables of a map do count (ADR 0035).

**A stream has a read mode:**

- **`buffered`,** through the page cache, by default;
- **`direct`,** around it, when M is less than S and the cache does not hold the edges already,
  or when no other plan fits: a direct stream needs no room for the index of the page cache.

Where the platform or the file system cannot read around the cache, and always on macOS and
Windows, a stream is buffered. The number of passes does not decide the mode.

When a pass wants the lists of less than half of the nodes, a stream reads only those lists. It
joins ranges that are less than 16 KiB apart, and its window goes up to 8 MiB. It decodes in
place what is already in memory.

**Only a file on a local block device is mapped.** One on a network, on a removable drive or
behind FUSE is read with positional reads. An error of the device under a map ends the process
with `SIGBUS`, where a read returns an error that the engine can say. **This is not built** (#525):
today every file is mapped in the same way.

**Advice belongs to a phase, not to a run.** Before a phase that reads at random, with a working
set larger than the memory it has, a map gets `MADV_RANDOM`; before a scan it gets the normal
advice again. A working set that fits never gets `MADV_RANDOM`.

**The regime, the read mode and the advice never change a result** (ADR 0014). The regime never
changes the number of threads either. A run does not change its regime while it goes. A run that reads its file
again is not refused for it, and will say so (#1021; ADR 0035, decision 9).

## Why

All figures are exploratory, on Friendster (1.8 billion edges) with 16 threads and one NVMe
drive, unless a line says otherwise. Record:
`3ee50142d:docs/adr/0029-random-access-under-a-budget.md`.

- **A warm map costs what memory costs.** PageRank takes 0.380 s from the map and 0.375 s from
  the heap (orkut, 32 threads).
- **A stream is close to memory when the kernel computes a lot.** PageRank under 2 GiB takes
  1.08 times its time in memory with direct reads, and 1.40 with buffered ones (1.47 in the
  official run), because the cache costs processor time. A kernel that waits for the drive is
  not close: components take 3.40 times.
- **Direct reads win only when the cache is small and the drive fast:** 1.34 to 1.47 times on a
  web graph. When the cache can hold the edges and the run reads them again, buffered takes 0.34
  to 0.70 times the time of direct, on every drive.
- **Without advice, random reads through a map read far too much.** A miss reads 128 KiB around
  a page. Under a budget the layout of a map read 37 to 42 times the edges, and one level of
  Leiden 36 to 90 times. With `MADV_RANDOM` on that phase they read 0.16 and 0.07 to 0.15 times
  those bytes.
- **The same advice hurts elsewhere.** On a whole run it made the scans 1.44 to 1.58 times
  slower. On a graph that fits it read 8.7 times more (one run).

**Tried and lost:**

- *An own block cache with a budget.* At equal memory it read 305 to 331 GB where the advice
  read 263 (deterministic Leiden, 8 GiB). A source that cannot be mapped, such as HTTP, gets a
  cache only with a design that reads fewer bytes at equal memory. The code is at commit
  `1939e9c28c59c15d567c7aec87908f33dcba09ae`.
- *Direct reads for every kernel of one pass.* The gain is 1.05 to 1.08 times when the file is
  cold, and a second run loses up to a hundred times.
- *One fixed read mode for each platform.* The room for the cache changes with each run.
- *SPDK,* which takes the drive from the system, and *a runtime on io_uring.* A pool of threads
  with `pread` is the form of asynchronous reads; io_uring can be at most an optional way to
  serve it.

**A resident share** is not built. With direct reads, part of the edges could stay in memory
between passes. Its best size is `max(0, 1 − C·B/S)`, with C the time a pass computes, B the
speed of the reads and S the bytes of a pass. It is 0 for PageRank on Friendster, 0.09 on
europe-osm and 0.53 on sk-2005. #434 builds the simpler rule, "always fill the budget", and
measures it against none. #447 builds this one only if the simpler one loses somewhere.

## Consequences

- A user can run a graph far larger than the memory, and the time depends on the operation. The
  documents say which operations stay close to memory and which wait for the drive.
- A frontier kernel (BFS, SSSP, k-core) on a graph larger than the memory reads through the map
  today. On a graph with long paths it can read the file many times.
- Every kernel of today also scans, so no plan asks for `MADV_RANDOM` yet. The rule is for the
  phases of Leiden and of the layout out of core. `MADV_SEQUENTIAL` was not tested.
- Leiden needs memory for the graph of its first communities, which can have 22 to 44 % of the
  entries of the input. The planner counts it as a holder (ADR 0015).
- An order of visits that uses a page again before it leaves memory saves more than any advice
  or cache.

## What would change it

- On the validation matrix (ADR 0030), the plan that the rule chooses loses clearly against the
  best plan at the same budget. The choice then needs a model of cost (ADR 0031).
- The read mode that the rule chooses loses clearly against the other one on some graph, drive
  or machine.
- A phase with `MADV_RANDOM` reads as many bytes as without it, or a cache reads fewer at equal
  memory.
