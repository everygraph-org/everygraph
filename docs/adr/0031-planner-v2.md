# ADR 0031: the planner counts memory exactly, takes the obvious choice, and predicts no time

- **Status:** accepted
- **Open:** #435, frontier kernels that read only the lists of active nodes from the drive
- **Open:** #435, streams of the in-lists and of the projection
- **Open:** #435, data kept in memory beside a stream, and memory that is given back between two
  passes when another holder needs it
- **Open:** #1057, a rule by measured rates, if keeping the data always is not the best
- **Open:** #1027, one budget for the process, set from Python
- **Open:** #1226, the checks of these rules on more graphs, drives and file systems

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
- **The default budget** is the smallest of three figures:
  1. *the share:* four fifths of the memory that the process may use, which is the limit of its
     control group or job object, else the memory of the machine;
  2. *the room of the others:* what the machine has available now, less 1 GiB, or less half of it
     when that is smaller. On Windows what is available is at most the commit charge that is left;
  3. *the limit:* what the limit of the process leaves. Nothing comes off it, because the peak of
     every plan has its reserve already.
  - It is 0 when less than the reserve is available.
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

**Step 3. Adaptation between passes** is decided and not built (#435, #1057). The first pass of a
stream measures the rate of the reads and the time of the compute. Budget that is left then
holds the data that is read again (#435). It holds less, by the measured rates, only if to hold
always the most loses somewhere on the matrix (#1057). A change happens only between two passes,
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
  what certainly does not fit.
- **The room of the others is 1 GiB.** A stand-in took a budget level by level, down to nothing
  left, beside a process that held 0 to 75 % of the memory
  (`bench/results/matrix/exploratory/20261229T*-default-*`). What was swapped out from the start
  of the run, but for less than 1 MB:

  | Machine | Runs | Nothing out with | One level down |
  |---|---|---|---|
  | macOS on arm64, 7.5 GB | 24 | 1,074 MB left | 805 MB: up to 230 MB in 3 runs. 537 MB: up to 856 MB in 17 |
  | Windows Server 2025, 17 GB | 48 on 4 machines | 537 MB left, but for the first run of each machine (below) | 403 MB: up to 626 MB in 11. 268 MB: up to 1.7 GB in all 44 later ones |
  | Linux on x86-64 and arm64, 17 GB | 72 | 403 MB left, but for 6 MB in the first run of one machine | 268 MB: up to 75 MB in 4 |
  | Linux on x86-64, 5.2, 6.2 and 8.6 GB | 36 | 134 MB left | 67 MB: up to 125 MB in 20 |

  - *The first run of a Windows machine* pushed out 211 to 401 MB with 1 GiB left, though nothing
    was held. Of it, 114 to 365 MB had gone with 2.1 GB still left, so no room of up to 2 GB keeps
    it in. In the 44 later runs on the same machines, with nothing held too, nothing went out down
    to 537 MB left: so the first run pushes out what was idle since the boot, once, and does not
    change the room.
  - With 21 to 25 MB left, the reserve, the system swapped out up to 3.0 GB on Linux, 2.6 GB on
    Windows and 1.3 GB on macOS. It killed no process.
  - *One figure for every size,* because on Linux the part that grows with the machine is already
    off: `MemAvailable` leaves out the watermarks of the kernel. With the watermarks of a machine
    of 64 GB, and of one of 1 TB, set by hand on one of 17 GB
    (`1e9380c24:.github/workflows/lane852.yml`), nothing was swapped out with 134 MB left. The
    machines of 5.2, 6.2 and 8.6 GB are hosted ones of 17 GB with blocks of memory taken offline
    (`96d49c73f:.github/workflows/lane852.yml`).
  - *One figure for the three systems:* that of the system that needs most.
  - *Half of what is available,* when less than 2 GiB is: a machine of 2 GB with 700 MB free gets
    350 MB, and not a refusal of every run. There the system can still swap. Of 24 builds that
    started with 0.4 to 1.6 GB available, some pushed out up to 0.8 GB. Of 24 runs of
    `communities --fast` that started with 0.9 to 1.1 GB, one on macOS pushed out 1.1 GB: the
    other process fell from 4.3 to 0.2 GB in memory. All ended.
- **Nothing comes off a limit,** because a run leaves its reserve unspent. In a control group of 2
  GB, shared with a process that took 0, 16 or 64 MB more during the run, with swap and without,
  6 runs of each kind on the two Linux machines
  (`bench/results/matrix/exploratory/20261229T060429Z-default-crowded-*`):

  | The other process takes | A stand-in with all that is left, to 1 MB | The same, less 24 MB | A build with all that is left | The same, less 24 MB |
  |---|---|---|---|---|
  | nothing more | runs, nothing swapped out | the same | the same | the same |
  | 16 MB | killed in 6 of 6; with swap, 17 to 44 MB out | runs, nothing out | runs, nothing out | runs, nothing out |
  | 64 MB | killed in 6 of 6; with swap, 85 to 209 MB out | killed in 6 of 6; with swap, 46 to 259 MB out | killed in 6 of 6; with swap, 194 to 460 MB out | killed in 5 of 6; with swap, 55 to 348 MB out |

  - Only a process that spends its whole reserve needs a second one, and no run did: in 92 builds
    and community runs on Linux under a limit of their own, the anonymous and kernel memory was at
    most 1.2 MB above the peak of the ledger, where the reserve is 21 to 25 MB. So a build with all
    that is left (128 MB here) stands what the stand-in stands with a reserve to spare. A second
    reserve does not help against 64 MB either.
  - A process that grows by more than the reserve in a full limit gets one of the two killed, or
    swapped where the limit allows swap. No default can know that: a person who runs such a
    process beside this one gives a budget.
  - In a job object of 2 GB on Windows, beside a process that did not grow, 48 runs ended 19
    to 20 MB below the limit, and none failed.
- **The share** is four fifths, the default of DuckDB. It decides only when more than the share and
  1 GiB is available. With nothing held that was so on the Linux machines of 17 GB, and not on
  those of Windows and macOS.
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
- The subset `default` of the matrix finds a machine that swaps with 1 GiB left after its first
  run: then the room grows, or becomes a share of the memory if it grows with the machine. No
  macOS above 7.5 GB and no Windows above 17 GB was measured.
- Short runs lose too much because the first pass is spent on measuring: then a stored profile of
  the measured rates enters, for each machine and drive, and goes when they change.
- To fill all the budget that is left is as good as the rule of the measured rates: then that
  rule goes.
