# ADR 0031: the planner counts memory exactly, takes the obvious choice, and predicts no time

- **Status:** accepted
- **Open:** #448, frontier kernels that read only the lists of active nodes from the drive
- **Open:** #435, streams of the in-lists and of the projection
- **Open:** #434, data kept in memory beside a stream, and memory that is given back between two
  passes when another holder needs it
- **Open:** #447, a rule by measured rates, if keeping the data always is not the best
- **Open:** #464, one budget for the process, set from Python
- **Open:** #525, the checks of these rules on more graphs, drives and file systems

## Context

The user gives a budget, or none, and configures nothing else. The product promises to stay
within that budget on any graph and machine, and to refuse only what cannot fit. So before a run
something must decide how the graph is read, on how many threads, and if the run can start.
[ADR 0011](0011-execution-regimes.md) has the ways to read a graph;
[ADR 0035](0035-what-the-budget-covers.md) has what the budget covers and the reserve.

## Decision

### The guarantee of memory

- **One ledger for each process.** Every graph, call and thread reserves from it. A call plans
  against what the ledger has left.
- **The guarantee is the refusal at allocation, not the estimate.** The ledger refuses every
  reservation past the budget, with a typed error. The plan decides if a run starts, with which
  choices, and names a budget that works.
- **A call is admitted by one reservation,** in the engine (`Plan::admit`): the peak of its
  plan, or the whole budget when the run is decided at its checkpoint (step 1). When another
  call took the memory since the plan was made, the call is planned again in what is left, or
  refused. An admitted call is never refused because of another call. No arbiter moves memory
  between running calls.
- **The default budget** is the smaller of four fifths of the memory that the process may use
  and what is available now less the reserve. The memory that it may use is the limit of its
  control group or job object, else that of the machine. On Windows what is available is at most
  the commit charge that is left.
  - The figures are questions to the operating system, never a probe of the hardware. On Windows
    a limit that is set only on an outer job object is not seen.
  - Where the system gives no figure, the default is the smallest budget that fits the plan.
- **A budget above the memory of the machine is an error of use.** It is never lowered in
  silence. One above what is available now is taken, with a warning.

### The three steps of a plan

**Step 1. What fits, from declared holders.**

- *A run is a sequence of stages.* Each holder of memory belongs to a stage and declares
  `{least, most, elastic}`: the bytes that it needs, the bytes that it can reach, or no bound,
  and if it can work with less than `most`. They come from the operation's entry
  ([ADR 0032](0032-operation-registry.md)) and the counts stored in the file. The peak of a plan
  is its largest stage.
- *Admission has three bands.* A plan has two figures: what the run holds until its next
  checkpoint, and its peak. A checkpoint is the end of a pass that counts.
  1. The peak is within the budget: the run starts.
  2. What it holds until the checkpoint is above the budget: the call is refused before any work.
  3. Between the two: the run goes to its checkpoint. The same function plans again from the
     counts, with the same three bands.
- *An operation can count more than once.* Its entry says what each count finds, and what a count
  still ahead leaves open. A holder that a later count decides stays at its least until then, and
  its most is what the counts so far bound it by. At the last count the two figures are one.
- *What a refusal names.* Without a count ahead, the exact smallest budget. With one, both
  figures: the least that reaches the count, and the budget that is enough whatever it finds. It
  never calls the second the smallest, because a smaller one may do, and nobody knows it yet. A
  call that is not deterministic counts otherwise at every run: at any count its refusal says
  what this run needed, and as enough the budget that its plan named before the first count,
  which holds for every run.
- *At a checkpoint the run goes on as it runs* when the new plan fits on its threads, beside what
  its session keeps. When only a plan on fewer threads fits, or one with nothing kept beside it,
  the run begins again on that plan: a kernel has no way to give back half of its threads'
  buffers in the middle of a pass. When none fits, it is refused, and the budgets that it names
  are of the fewest threads. When the count is not the last and the second figure does not fit on
  the fewest threads either, the run goes on and warns that it may still need more.
- *An operation without a checkpoint has no band in between.* It is refused before any work,
  because a refusal at any other point could not name an exact budget.
- *A run that goes to its checkpoint keeps nothing beside it:* its session first drops the
  representations that the run does not read. It reads the edges as the plan that needs least,
  so every budget that a refusal names is of one way to read. A refusal at a checkpoint gives
  back all that the run took, and leaves the graph file unchanged.
- *Threads* are those of [ADR 0013](0013-threads-per-kernel.md). A plan takes fewer only while
  what it holds until its checkpoint, or its peak when it has none, is above the budget. So a
  bound that the count will lower takes no thread away, the plan at a checkpoint is that of the
  threads that run, and a refusal names the smallest budget over all thread counts. A run
  goes to its checkpoint only on more threads than a plan that ends whatever it counts, so a
  larger budget never gives fewer threads.

**Step 2. The obvious choice.** With `S` the bytes of the graph's lists in the file, and `M` the
memory that the system could give its page cache beside this run (what is available, less what
the ledger holds elsewhere, less the peak of this plan; without a figure of the system, the
budget stands for what is available):

| Regime | When |
|---|---|
| `in_memory` | every holder fits, and the graph was never written to a file or `S ≤ M` |
| `streamed` | else, when the operation scans the out-lists and its readers fit |
| `mapped` | else: operations that read by frontiers or at random, that read the in-lists or the projection, or whose readers do not fit |

- When nothing fits, the refused plan is the one that needs less, so that the refusal names the
  smallest budget.
- *A stream reads direct,* past the page cache, when `M < S` and the page cache does not hold
  the data already, or when only the direct stream fits the budget. Else it reads through the
  page cache, and always where direct reads are not possible. The number of passes does not
  decide.
- The regime never changes the thread count.
- What a call builds only for itself is counted apart from what its session keeps, so keeping a
  representation never raises the smallest budget.
- Random reads follow [ADR 0011](0011-execution-regimes.md).

**Step 3. Adaptation between passes** is decided and not built (#434, #447). The first pass of a
stream measures the rate of the reads and the time of the compute. Budget that is left then
holds the data that is read again (#434). It holds less, by the measured rates, only if to hold
always the most loses somewhere on the matrix (#447). A change happens only between two passes,
never changes the result, and is written in the facts of the run.

### No prediction

No predicted seconds, no probe before a run, no stored profile of a machine, no constant of a
machine. The planner knows what the operating system says: memory, processors, page size, which
pages of a file are cached. `explain` shows the stages with their holders, the regime, the read
mode and its reason, the bytes and the passes, and never a predicted time. An expert can force a
regime, a read mode or a thread count. Such a choice exists only for a measured case where the
default is wrong, is off by default, is always shown by `explain`, and changes no result.

### The memory that no reservation sees

- **Allocators.** The command line and the Python module have one global allocator,
  `everygraph_io::Heap`, which counts what it holds. A block of 128 KiB or more is mapped on its
  own and unmapped when it is freed. On Unix a block from a page up to that size comes from
  slabs of 2 MiB, whose freed pages go back to the system once they pass 2 MiB. A smaller block
  comes from the system allocator. No option of the process is set, so the Python module changes
  nothing in its host. A fork takes the locks of the allocator, so that the child can allocate.
- **Written pages.** Bytes written to a file and not yet on the drive are memory that the kernel
  cannot drop. `everygraph-io` counts them, in one count for the process, in pieces of 256 KiB.
  When they would pass the room that the ledger leaves, the write waits until they are on the
  drive. A failed write to the drive is kept for its file, and every later write and sync of the
  file fails.
- **Linux.** A direct write can go through the page cache without notice on some file systems
  (ext4 with `data=journal`, ZFS before 2.3), and pages sent to an NFS server stay in the client
  until the server has them. These are not counted.
- **macOS and Windows.** No limit can be set on a process of macOS. Windows refuses an
  allocation above the commit charge, which the default budget counts. `docs/ux-contract.md`
  P-21 has the systems on which the guarantee is verified.

## Why

- **A prediction of time fails.** A model fitted on one host was 0.36 to 7.8 times off on graphs
  that it had not seen, and one estimate moved 23 times between two runs on machines of one
  label. PostgreSQL's constants of cost are the known example: right on one machine, wrong on
  the next.
- **A count of memory does not.** On five machines, with three systems, the peaks were within
  the estimate and equal to 0.1 MB. For PageRank on 2^29 nodes the estimate was within 0.3 % of
  the peak.
- **Engines in production enforce at allocation.** DuckDB, Velox, ClickHouse and Spark all do,
  and none trusts a figure made before the run. Neo4j GDS estimates a range, and refuses only
  what certainly does not fit. DuckDB's default is also 80 % of the memory.
- **The checkpoint** is there because some sizes are known only after a pass. A refusal on the
  upper bound refused runs that fit: the named budget of communities was up to 3.95 times their
  peak.
- **Two figures and not one.** Until the count, the upper bound of communities was named as the
  smallest budget that works: 520 MB on web-google, where 260 MB runs, and 4.3 GB on com-orkut,
  where 800 MB runs. A person who believes it buys memory, or gives up.
- **The threads follow the first figure.** When they followed the peak, communities of
  com-friendster at the default budget of a machine with 64 GB took 1 thread and 985 s, where 16
  threads take 113 s and hold about a quarter of that peak.
- **Direct only when the page cache cannot hold the data:** a second pass through the page cache
  takes 0.009 to 0.34 times the time of a second direct one.
- **The map on all threads, not a stream on fewer,** rests on one case: PageRank on
  com-livejournal at 190 MB, where a stream on 15 threads took 2.09 [1.46, 2.71] times the map
  on 16.
- **Slabs of our own:** glibc kept 39 to 57 MB of freed blocks in a build, which was then killed
  at its smallest budget. mimalloc and jemalloc as global allocators were killed in 8 and 6 of 9
  builds where this one finished. One lock and not shards: shards held 6 to 11 MB more, and no
  run of the product was faster.
- **Written pages:** on a slow drive they filled 61 MB beside a full ledger at a budget of 191
  MB, and builds were killed.

All exploratory.

## Consequences

- One function plans before the run, at a checkpoint, and for `explain`. Builds are planned
  through the same stages.
- A kernel says what it holds in its entry, and a container of a fixed size makes a holder
  exact.
- A run that reads its file many times is slow and not refused.
- The checks: the runs under a hard limit equal to the budget (`everygraph-memtest`), and the
  matrix of [ADR 0030](0030-validation-matrix.md).

## What would change it

- The matrix shows cells where the plan is clearly slower than the best measured one, with one
  cause that a model of cost would remove: that model enters, in the form that removes it.
- Most runs that go to a checkpoint are refused there, or the pass that counts is a large part
  of the run: then the band in between is refused before any work.
- Calls fail during a run because another call took their memory: then an arbiter enters.
- A run at the default budget ends out of memory or swaps, or leaves other programs too little:
  then the share falls or the reserve grows.
- Short runs lose too much because the first pass is spent on measuring: then a stored profile of
  the measured rates enters, for each machine and drive, and goes when they change.
- To fill all the budget that is left is as good as the rule of the measured rates: then that
  rule goes.
