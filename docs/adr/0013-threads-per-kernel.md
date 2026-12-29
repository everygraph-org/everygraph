# ADR 0013: a run takes the physical cores it may use

- **Status:** accepted
- **Open:** #1054, a number of threads and a place that follow from what the operation does
- **Open:** #438, the limit of the memory bandwidth
- **Open:** #259, how Leiden scales with the threads

## Context

Many machines run two hardware threads on each core. A kernel that waits for memory can gain
nothing from the second one, or lose; a kernel that computes can gain. To use every hardware
thread everywhere is the simple default, and it is wrong for part of the kernels.

## Decision

- **The default is the number of physical cores that the process may use:** its set of allowed
  processors and its quota, counted in cores. Python, Rust and the command line share it. The
  user may set another number, and needs to set nothing.
- **A small graph gets fewer threads,** one for each task, so that no thread starts without
  work.
- **A plan that does not fit the budget is tried with fewer threads.** For an operation that
  counts what it needs on the way, what it holds until its next count decides (ADR 0031).
- **The planner never chooses the threads from a model of time** (ADR 0031).
- **A kernel uses more than the cores only on evidence from more than one shape of machine**
  (ADR 0030). None does today.

The number of threads never changes a result (ADR 0014).

## Why

From 16 to 32 threads on 16 cores (orkut, raw lists, idle host, exploratory):

- **No gain, or a loss:** PageRank 0.37 to 0.38 s, components 13 to 15 ms, BFS 22 to 22 ms,
  k-core 0.30 to 0.37 s. Deterministic Leiden is slower, on orkut and on com-livejournal.
- **A gain:** triangles 2.51 to 1.46 s.

This is one processor. On compressed lists PageRank also gains from the second thread, and
kernels that write here and there in shared state lose when the threads are on two caches: this
is the subject of #1054.

## Consequences

- A user with two threads on each core sees half of them idle. That is on purpose.
- Only Linux tells the engine which hardware threads share a core. On macOS, Windows and where
  the topology cannot be read, the default counts hardware threads.
- Every published number says its threads.

## What would change it

- On several shapes of machine a kernel gains from the second thread of a core by more than the
  spread of the paired benchmark gate.
- On some machine fewer threads than cores are clearly faster, because the memory is the limit.
