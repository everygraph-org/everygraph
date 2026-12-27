# ADR 0031 — The planner: exact memory, the obvious choice, adaptation from measured rates

- **Status:** accepted, partly validated
- **Decision:** § 4 in [DESIGN.md](../DESIGN.md#4-decisions), row D27 (amends D11 and D13: how the regime and the thread count are chosen), and the wording of promise 2 in DESIGN § 2 (what the memory budget bounds, the default budget, the guarantee per platform)
- **Date:** 2026-11-30
- **Amended:** 2026-12-01, by the design review of the planner
  (`docs/research/planner-review-2026-12/review.md` § 1): admission in three bands with a
  checkpoint, holders per stage with a range, enforcement at allocation as the guarantee,
  no memory arbiter, and one formula for M. The same day, by
  #582 (review § 1.6): one counted allocator in the command
  line and the Python module, and the reserve checked as a count. On 2026-12-05, by the
  review of PR 625 (slice 2 of #424): M counts the page cache once, a data part the page
  cache holds is in memory only when S ≤ M, and the regime keeps the thread count
  (step 2). The same day, by slice 3 of #424: the share and the reserve of the default
  budget, the figures it reads on each platform, and the default where the system
  reports no memory figure (Decision, "Default budget"; step 2). The same day, by slice 5
  of #424: the bands are decided on what a run holds until its checkpoint, a call without
  a checkpoint has no band in between, a call takes all its plan counts from the ledger
  in one reservation and plans again in what is left when another call took it, and the
  default of a call is the system's when the call starts (Decision, "Promise 2"; step 1).
  The same day, by the review of slice 5 (PR 647): a plan with a checkpoint ahead and a
  holder of no bound goes to its checkpoint on its whole budget, a run that goes to its
  checkpoint keeps nothing beside it, the checkpoint lowers the run's reservation to the
  plan of what it counted, a refusal at a checkpoint gives back what the run built, and
  the holders at their `least` until the checkpoint are those of the entry that are not
  exact (Decision, "Promise 2"; step 1). On 2026-12-08, by a kill in the validation
  matrix (PR 846): the reserve counts the page cache's index of a mapped file
  (Context, "Linux"; Decision, "The reserve"). The same day, by ADR 0035: the reserve's
  terms count what the plan maps and what it reads through the page cache, one reserve
  serves every platform, the systems on which the guarantee is verified are a table
  of P-21, and a thrashing run is refused, not switched (Decision, "The reserve" and
  "The guarantee, per platform"; Consequences). On 2026-12-09, by
  #617 (written pages leftovers): what the count of written pages leaves out, and the
  edges of its bound (Context, "Linux"; Decision, "Written pages"). The same day, by
  the first slice of #851 (reserve counts what the plan holds): a stream counts no
  page tables for the data part, and the refused plan is the one that needs less
  (Decision, "The reserve"; step 2). The same day, by its slice of the index's term: a
  direct stream counts no index of the data part, and where no plan fits on the fewest
  threads a stream reads direct when its budget does not hold the stream that reads
  through the page cache (the same places). The same day, by its slice of a process
  that keeps a graph open: a plan counts at least what the earlier runs of its session
  left held of the graph file (Decision, "The reserve"). The same day, by
  #916 (freed small blocks held): the allocator serves the blocks from a page up to
  128 KiB from slabs of its own, whose freed pages go back to the system, and a fork
  holds the allocator's locks (Decision, "Allocators"; Evidence); a failed
  writeback is kept for its file, and the sealed map is gone (Decision, "Written
  pages"). On 2026-12-10, by ADR 0035's rule that a term of the reserve needs a
  measured kill: a build counts no index of the files it reads and writes (Decision,
  "The reserve"). On 2026-12-26, by ADR 0035, decision 9: a run that reads its file again
  is said and never refused, and no bound on the passes stops a frontier kernel (step 2;
  Consequences).

## Context

The planner of M3 (#45) chose once, by thresholds, from a time model: about 2,100 lines
in the planner module of `everygraph-kernels`, with rates fitted on orkut on this host
(`cost.rs`) and a storage kind guessed from the device name. The review of 2026-12
measured that model (`docs/research/review-2026-12/REPORT.md` § 1, § 6.7–6.8):

- Out of sample it is off by 0.36–7.8× (r11 E3). The per-entry cost of random-state
  kernels grows 11× from orkut to Friendster; two pass counts are wrong.
- It hides a measured 1.20× step at the streamed → in-memory switch where its estimate is
  smooth (r11 E4b).
- On free GitHub runners every time estimate failed; one moved 23× between two runs of
  the same runner label because the guessed storage kind changed; in-memory estimates
  were 4–22× low (runner probe).
- Its estimates never compared two plans (`planner/mod.rs`).

Production systems do not plan this way:

- **DuckDB** sets a memory limit by default (a share of RAM) and lets its operators spill
  when they reach it. It does not probe the hardware.
- **Spark's adaptive query execution** re-plans at stage boundaries from statistics
  measured while the query runs.
- **Neo4j GDS** estimates the memory of each algorithm (`.estimate`, a range from a
  lower to an upper bound) and refuses a run that does not fit.
- **Velox and DataFusion** run operators inside memory pools that refuse or spill.
- **PostgreSQL's** hand-set cost constants (`random_page_cost`, `seq_page_cost`) are the
  known anti-example: right on one machine, wrong on the next.

**What a memory budget can bound.** "The budget bounds the process" does not hold on
every platform and in every host (code read; runner probe; the operating systems'
documentation):

- **Linux.** A cgroup `MemoryMax` makes the budget enforceable for the command line when
  it is the only tenant of its cgroup. Memory outside the ledger remains: page tables of
  mapped files (about 2 MiB per GiB mapped with 4 KiB pages, so about 2 GB per TB, and
  a page for each GiB in the level above), the
  page cache's index of the files that the process is the first to read (a node of 592
  bytes for each 64 pages and a node above each 64 nodes, about 2.5 MB per GiB; it stays
  when the pages are dropped), the
  rounding of transparent huge pages, and the dirty pages of a direct (`O_DIRECT`) write
  that the file system silently routes through the page cache (ext4 with `data=journal`
  or inline data, some f2fs cases, ZFS before 2.3): such a write is not counted. On NFS
  a page written back stays held by the client until the server commits it, which
  `sync_file_range` does not ask for: such pages are not counted. Other written pages
  not yet on the drive are counted with the ledger (Decision, "Written pages").
- **macOS.** No limit can be set on a process, so the cgroup monitor (#566) has nothing
  to read. The runner probe compared the engine's own peak with its estimate; that peak
  does not see memory outside the ledger.
- **Windows.** The system does not overcommit. An allocation is charged against the
  commit limit (RAM plus page file) when it is made, and a Rust allocation that cannot
  fail by type aborts the process when the system refuses it. A budget above the commit
  charge available can end the run however exact the ledger is.
- **Embedded in Python.** The host's own allocations are outside the ledger. Today each
  graph object has its own budget (`crates/everygraph-py/src/graph.rs`, `budget()` per
  opened graph), so two graphs, or N worker processes, each take a full default share.
  A `mallopt` call from a library changes the allocator of the whole host process, is
  unsafe while other threads run, and does nothing on musl, macOS or Windows. Polars
  ships its allocator inside its extension module instead.

**What the default budget ignored.** A share of physical memory does not see what other
programs hold when the run starts. In a notebook or a container that is the common case.

**What the read mode ignored** (r11 G1, `docs/research/review-2026-12/r11-architecture/experiments/g1-generality.md` § 2, exploratory):

- "Direct when the operation reads the data once" is not supported. Cold, direct gains
  1.05–1.08× for components on sk-2005 on this NVMe and loses on slower drives (buffered
  0.97× of direct). Repeated in a session, a one-pass call reads the data once buffered
  and every time direct: buffered 0.009–0.34× of direct.
- With a budget below the data bytes S but S within the memory the page cache could
  hold, the plan streamed at 1.22–1.65× of in RAM while the page cache held every byte
  anyway: the 1.20× step of r11 E4b.
- The regret of the resident share is asymmetric. Too little residency costs up to
  142× of in RAM on a 150 MB/s drive (T(0)/ram, G1 § 2); too much costs only memory the
  user already granted. With buffered reads a resident share holds the same bytes twice.

**What the pass bound ignored.** Streamed with full scans, a frontier kernel reads the
data once per level: BFS 3 to more than 708 data parts, k-core 12–195 (G1 § 3). A pass
bound alone refuses BFS, k-core and SSSP on every graph of high diameter that does not
fit. Out-of-core graph systems read only the lists of active nodes, and choose sparse
reads or a dense scan per level by the bytes each reads (FlashGraph, Graphene,
GridGraph; papers, not production systems).

**What an estimate before the run can promise** (design review of the planner,
`docs/research/planner-review-2026-12/review.md` § 1.1–1.5, from reading the code and
documents, nothing run):

- **No OOM comes from enforcement, not from estimates.** DuckDB, Velox, ClickHouse and
  Spark all enforce memory at allocation and spill; none trusts a figure computed before
  the run. Neo4j GDS estimates a range and "only blocks executions that are certain to
  not fit" (its documentation). Here the ledger already refuses a reservation past the
  budget (`docs/ux-contract.md` P-7), and the graph statistics in `.stats` are not
  verified (`docs/spec/eg-adjacency.md` § 3.3), so a typed refusal during the run is a
  path the product must handle in every case, not an exception.
- **"The smallest budget, named" is exact only when the state is a function of counts in
  the file.** GDS gets this with arrays of a fixed size per node. Our loose bounds are
  growable containers: BFS declares 32 bytes a node, 24 of them for the doubling of a
  `SegVec`; k-core 36 bytes of doubling vectors. The review of pull request 578 measured the named
  budget at 1.9–2.3× the ledger's peak for BFS (exploratory).
- **Some sizes are known only after reading:** Leiden's quotient graphs, hub buckets,
  ingest's distinct identifiers, SCC's pairs. No figure before the run is both safe and
  tight for them. Refusing on the upper bound refuses runs that fit (Leiden's named
  budget is up to 3.95× its peak, exploratory); admitting on the lower bound gives up the
  named budget. The result hints and ingest's cut already compute the same figure again
  from counts measured so far.
- **The contract had one refusal point.** `docs/ux-contract.md` § 3.5 said every refusal
  comes before any work, while this ADR has decisions during the run (the frontier's pass
  bound, the thrash refusal #296, adaptation) and ingest refuses at its cut.
- **One ledger is enough for an embedded engine.** An atomic grant at admission and
  reclaimable holders that are dropped on demand (DuckDB evicts unpinned blocks) serve
  the calls of one process. Arbitration of memory between running queries (Velox) is for
  a server with many tenants.
- **The read mode's M was wrong with the new default budget.** M was "available minus
  the budget". When the default budget is "available minus the reserve", that M is about
  the reserve, so every cold graph would plan streamed and direct on a loaded machine.

## Decision

**Promise 2: the engine's memory stays within the budget.**

- **One ledger per process.** Every graph object, every call and every thread of the
  process reserves from it, as DuckDB's buffer manager and Velox's root pool serve every
  query of a process. A call plans against what the ledger has left. When that is less
  than the smallest budget at which the call runs, the call is refused before any work,
  and the refusal says how much the other calls hold.
- **Enforcement at allocation is the guarantee.** The ledger refuses every reservation
  past the budget, and the refusal is typed. The plan is admission: it decides whether a
  run starts and with which choices, and names the smallest budget. It is not the only
  defence against an OOM. There is no memory arbiter between calls. Reclaimable holders
  (a resident share, a raw copy) are dropped on demand.
- **A call is admitted by one atomic grant from the ledger**, in the engine
  (`Plan::admit`), as DuckDB's buffer manager reserves memory for an operator and
  Spark's memory manager grants execution memory to a task. The session first drops what
  the plan drops. Then the ledger reserves all that the plan counts and it does not hold
  yet, for the session what the run reads of the graph file through the system (its page
  tables and index stay until the file is closed), and for the run the rest: the plan's
  peak, or the whole budget when the run is decided at its checkpoint (step 1), where
  its need is not known before. At its checkpoint the run lowers the reservation to the
  plan of what it counted, in one step, and the ledger has the rest for other calls: a
  call decided at its checkpoint does not hold the process's memory to its end. So two
  calls admitted at once never both get memory that only one can have, and an admitted
  call is not refused later because another call took its memory. When the ledger does
  not have the reservation, another call took it since the plan was made: the call is
  planned again in what the ledger had left, and runs on that plan (on fewer threads) or
  is refused before any work with the smallest budget. The grant gives back what the run
  did not use when the call ends. Every caller admits this way; none computes a claim.
- **Default budget:** `min(share × limit, available − reserve)`.
  - *The limit* is the memory the process may use: the cgroup or job-object limit if
    one is set, else the physical memory. *The share* is four fifths, DuckDB's default.
  - *Available* is the memory the process can take when the default is taken: the
    least of what the machine has available, what the limit leaves, and on Windows the
    commit charge left, so that no allocation within the budget is refused by the system
    at that time.
  - *The reserve* is that of the process and its threads, with nothing mapped and
    nothing held (`docs/ux-contract.md` P-21). The budget is the process's and every
    plan's peak holds its own reserve inside it; the reserve taken off here stays free
    beside the process, because the system's figure of what is available is an estimate.
  - The share and the reserve taken off what is available are placeholders, accepted
    only through the validation matrix (ADR 0030, #426): no cell runs out of memory at
    the default, and the default leaves the other processes enough.
  - *The figures* are queries of the operating system, not probes of the hardware.
    Linux: `MemTotal` and `MemAvailable`, and the limits of the process's control group
    (cgroup v2 and v1, the tightest level; at a v2 level the tighter of `memory.max` and
    `memory.high`, above which the kernel throttles the group; what a limit leaves is
    the limit less the usage without the file pages; a cgroup file the process may not
    read is skipped). macOS: `hw.memsize`, and from `host_statistics64`
    the free pages and the pages the system can drop at once (those of files and the
    purgeable ones), which is the physical memory less what Activity Monitor shows as
    used; macOS sets no limit on a process. Windows: `GlobalMemoryStatusEx` (physical
    memory in all and available, the commit charge left) and the limits of the process's
    innermost job object: a limit on each process less what the process has committed,
    a limit on the whole job less the job's peak commit (`PeakJobMemoryUsed`; the
    current commit of the job is not in the documented API, and its peak is never below
    it, so a peak of a process that has ended lowers the default until the job ends). No
    public call reads an outer job, so a limit set only there is not seen. Elsewhere
    (iOS too) the system reports no figure.
  - *Where the system reports no figure* (wasm32, a platform with no memory query), the
    default is the smallest budget that fits the plan on its threads, and the plan says
    why. A process then has no limit of its own: no sum of budgets can be checked
    against a machine that states nothing. A build, whose smallest budget is not known
    before its input is read, asks for a budget until ingest plans through the same
    holders (#424).
  - The Python module sets the limit of the process's ledger when the package first
    needs it. The default of each call is the default of the figures the system states
    when the call starts, and at most what the ledger has left: a later call is bounded
    by what is available when it starts.
  - The user may set a budget; nothing else is required.
- **The reserve.** The budget bounds the process, so the ledger gets the budget less a
  reserve for the memory that no ledger counts: the process, its threads, the page
  tables of the mapped files and of the ledger, and the page cache's index of the mapped
  files (`docs/ux-contract.md` P-21 has the terms). The index is a term because a hard
  limit charges it to the group that reads a file first, and the kernel keeps it when it
  drops the pages. PageRank on com-friendster (a file of 10.7 GB) on one thread, at the
  smallest budget of its plan (2,308,595,324 bytes) under `MemoryMax` = budget, was
  killed in 12 runs of 12 that started with the file out of the page cache. At the kill
  the group held 2,259.2 MB of anonymous memory, 25.0 MB of page tables, 24.0 MB of the
  index and no file page; the reserve was 44.3 MB, with nothing for the index. With the
  terms the smallest budget is 2,333,330,682 bytes and one byte less is refused; 3 cold
  runs of 3 passed the point of the kill at 49,698 bytes less, the stricter case
  (exploratory, PR 846). The term is a bound of
  what the kernel charges, not a count of it: `m / 435` is the whole index of the file
  at 592 bytes a node. A run holds that much when it reads the whole file cold through
  its map and its limit is large against the index; it holds less when the kernel frees
  nodes under a smaller limit, and nothing for a part it reads direct or for a file that
  another group read first (`docs/FINDINGS.md`, "Memory and native I/O"). The plan
  counts the bound whether the file is cold or not: before a run nothing says which
  pages another group has read. Each term counts what the plan holds, not the file's
  size: the page tables the bytes it maps, the index the bytes it reads through the
  page cache, and a part read direct neither; a build uses the same function for what
  it maps, and counts no index of the files it reads and writes (ADR 0035, decision
  2: a kind of the kernel's memory gets a term only when it grows with the data and
  has killed a run). A plan on the graph file's map counts the file in both terms; a stream
  does not read the data part through the map, and counts page tables for the rest
  alone, and the index of the rest alone when it reads the data part direct. A plan
  counts at least what the earlier runs of its session left held in each term: the
  page tables of a map stay until the file is unmapped, and the index stays charged
  (ADR 0035, decision 3). On com-friendster the planner of pull request 895
  (600ac6366) named 2,313,211,225 bytes as the stream's smallest budget, 20.1 MB below
  the one on the map: it ran there streamed and direct on a cold copy under
  `MemoryMax` = budget, and one byte less was refused (exploratory, one run,
  `20261209T124652Z-stream-smallest-linux-x86_64`). That planner counted the whole
  file's index for a direct stream (24,685,660 bytes). The planner that counts the
  index by read mode names 2,289,484,998 bytes (a plan, pull request 948), and no cold
  run has checked that budget yet (#851). Today a
  build does not count the page tables of the dictionary it maps
  (#851). The page
  tables' term counts every level of
  them, `(m + l) / 511`: with the last level alone it was a page short for each GiB
  mapped (8,404,992 bytes held for a map of 4 GiB, 8,388,608 counted; same PR).
- **Allocators.** Large blocks come from the page backend on every platform. The command
  line and the Python module have one global allocator, `everygraph_io::Heap`, declared
  in each artifact; it sets no process-wide option (no `mallopt`), so the Python module
  changes nothing in its host. A block of 128 KiB or more is mapped on its own, as the
  page backend's blocks are, and unmapped when it is freed. On Unix a block from a page
  up to that size is a slot of a slab of 2 MiB that the allocator maps: a freed slot is
  free for every thread, and the pages of freed slots go back to the system once they
  pass 2 MiB, the oldest first (jemalloc and mimalloc give freed pages back by time;
  here by bytes, so that the bound needs no clock). One lock guards the slabs. It costs
  10 to 25 times glibc's time where threads do nothing but make and free such blocks;
  shards of the slabs with a lock and a bound each removed the waits, but each shard
  maps slabs of its own, a header page and a page of page tables for each, which no
  term of the reserve holds, and product runs were no faster (exploratory, Evidence).
  A fork holds the allocator's locks: handlers registered with `pthread_atfork` take
  them before it and release them in both processes after it, as glibc does for its
  arenas, so that the child of a process whose other threads allocate can allocate. A
  smaller block comes from the system allocator. The allocator counts the bytes it holds: mapped blocks and slots
  exactly, the system allocator's per thread, added to the total when a thread's count
  moves by 128 KiB (as Polars and ClickHouse count theirs). The most bytes it held beyond the ledger is a
  fact of each run (`untracked_peak_bytes`), net of bytes reserved and not allocated,
  and the no-OOM suite checks it against the reserve. In the command line no block of a
  page or more reaches the system allocator, so glibc's thresholds never move and its
  heaps hold only blocks below a page; in Python the host's own frees can still move
  the thresholds. The reserve covers what the system allocator keeps of blocks below
  a page.
- **Written pages.** Bytes written to a file and not yet on the drive are memory the
  process holds: on Linux they are charged to its cgroup, and the kernel cannot drop
  them until the drive has them. On a drive slower than the writes they filled 61 MB
  beside a full ledger at a budget of 191 MB, and builds were killed (the nightly no-OOM
  runs on the GitHub runners, #631). Every file that
  `everygraph-io` writes counts them, in one count for the process. The root budget
  counts them with the blocks the page backend keeps, so they live in the room the limit
  leaves beside the ledger and the whole reserve of each call, which the root holds from
  the call's claim on: a reservation that would take these and them above the
  limit has them written back first, and between reservations a write past the room
  waits until the files with the most bytes are written back (`sync_file_range`), as
  `RocksDB`'s `strict_bytes_per_sync` does. The rest of a claim is room
  until the call uses it. A write is cut into pieces of 256 KiB, so the count passes the
  room by at most one piece per thread that writes, whether the threads write one file
  or several: each counts its piece before it reads the room. The reserve's term for a
  thread holds it. A file that leaves `everygraph-io` (a spill file of a build, which
  reads it by positional reads), or is dropped under its name, is written back first. A
  writeback that fails, in whichever thread, is kept for its file, and the file's every
  later write, settle and sync fails: `sync_file_range` reports the error once for the
  handle, so a later `fsync` of it would pass, and a sink could be renamed as durable
  without its pages. A pipe, a FIFO, a socket or a character device
  has no page to write back, and its writes are not counted; a block device's are. With
  no limit, nothing is written back and nothing waits. The room is one for the process,
  as the count is. A root tells the pages its limit when it is made
  (`Budget::with_pages`), so its writes are held to its own room from the first,
  whatever limit a root that is gone told before, and when the limit is raised
  (`raise_to`). It tells each change of what it holds (what is reserved, in it or in a
  budget inside it, and the reserve of each call) as a change: an increase before its reservation returns, a decrease after
  its release; a root dropped frees what it still holds. The pages add the changes, with
  the kept blocks and their page tables, in one count, and a write reads the room as the
  limit less that count. Additions give the same sum in any order, and the limit only rises while a root
  lives, so with one root of the pages at a time a write never reads more room than the
  limit leaves beside the ledger and the kept blocks at the moment it reads what they
  hold. After the last root is dropped, its limit stays.
- **The guarantee, per platform.** ADR 0035 says on which systems each line is
  verified and what holds on the others; the table is in `docs/ux-contract.md` P-21.
  - *Linux:* enforced. The command line under a cgroup with `MemoryMax` equal to the
    budget runs without an OOM kill (the no-OOM suite, #53).
  - *macOS:* measured. The validation matrix records the process's peak footprint, the
    memory the budget covers, and its peak resident memory beside the ledger's peak in
    every cell (ADR 0030, "What the budget bounds").
  - *Windows:* measured, and safe from a refused commit because the budget is clamped to
    the commit charge available. The matrix records the peak commit charge beside the
    ledger's peak, and runs each cell in a job object whose memory limit is the budget.
  - *Embedded* (Python, a Rust host program): the engine's memory, not the host's.

**The planner has three steps, in this order.**

1. **Feasibility, from declared holders, with admission in three bands.**
   - *Holders belong to stages.* A run is a sequence of stages. Each holder belongs to
     one stage and declares `{least, most, elastic}` from the registry's counted work
     (ADR 0032) and the graph statistics stored in the file: `least` the bytes it needs
     at the least, `most` the bytes it can reach (`null` when no bound is known before
     the run), and `elastic` whether it can work in less than `most` (it spills or
     shrinks). An exact holder has `least` = `most`. The peak of a plan is the largest
     sum over its stages; `least` and `high` of the plan are that maximum taken over the
     holders' `least` and over their `most`.
   - *Admission.* When the plan's `high` is within the budget, the run starts. When
     what the run holds until its first checkpoint is above the budget, the call is
     refused before any work, with the smallest budget that fits. In between, the run
     goes to its checkpoint: the end of a counting pass whose own holders are exact.
     There the kernel says what it counted, the planner computes the same holders again
     from it, and the run continues or is refused with the exact smallest budget. A plan
     with a checkpoint ahead and a holder of no bound has no `high`: it goes to its
     checkpoint whenever what it holds until there is within the budget, because the
     bytes its plan counts are not a bound of the run.
   - *What a run holds until its checkpoint* is every holder at what the plan counts for
     it, except the holders of its registry entry that are not exact, which are at their
     `least`: the kernel reserves none of them before its checkpoint, whether it then
     says what it counted for each or not. Where the budget holds the plan's `high`, the
     kernel may keep, inside that bound, what its counting pass made for the pass after it:
     no true count refuses that run, and a refusal gives it back with the rest. The
     planner's own holders (the readers' buffers, the partial values, the rounding of
     blocks to pages) and the builds stay at their `most`: nothing counts them, and the
     counting pass uses them. So a run reaches its checkpoint as surely as an admitted
     plan runs. A count the kernel says is taken as no less than the holder's `least`,
     so what a run holds until its checkpoint is never more than the plan of what it
     counts, and a refusal before any work never refuses a run that would have fitted.
     A registry entry declares that its kernel has a checkpoint. A call whose
     entry declares none holds its whole peak from the start: it has no band in between
     and is refused before any work, because a refusal by the ledger at an arbitrary
     point of a run cannot name an exact budget.
   - *The run at its checkpoint.* A run under way drops nothing and changes nothing of
     how it runs. So a run that goes to its checkpoint keeps nothing beside it: before
     it starts, its session drops the representations the run does not read. The plan
     at the checkpoint is the plan of the run as it runs: on its threads, in its
     regime, on its tier, with the read window of its stream, beside all that its
     session keeps. When that plan fits and has a bound, the run's reservation in the
     ledger is lowered to it.
   - *Threads.* A plan takes fewer threads while its `high` is above the budget. Only
     when it is still above the budget on one thread is it admitted to its checkpoint,
     so the budget a checkpoint names is the smallest over every thread count. A plan
     without a bound keeps the threads the bytes it counts fit on: the budget its
     checkpoint names is the smallest on those threads.
   - *A refusal at a checkpoint* is typed, names the exact smallest budget, leaves
     the graph file unchanged (`docs/ux-contract.md` § 3.5), and gives back every
     reservation the run made, also the representations it built for its session to
     keep. The same planning function
     runs before the run and at every checkpoint; only the counts it reads differ.
2. **The obvious choice.**
   - *In memory* when every holder fits the budget and the graph's data is in memory: a
     graph never written, or one mapped and the page cache can keep it beside this run, that is its
     data bytes S are no more than M, the memory the operating system could give the page
     cache beside this run. M = min(machine available, limit available) − the ledger's
     use − this plan's peak, where "limit available" is what the cgroup or job-object
     limit leaves, if one is set. Each figure counts the page cache the system can
     reclaim, the bytes of the data part it holds among them, exactly once: `MemAvailable`
     counts it, a cgroup's figure is its limit less its usage without the file pages, and
     a job object's commit charge holds no page cache. So a data part the page cache
     already holds is in memory only when S ≤ M: with S > M the run's own peak would
     evict part of it on every pass. Under `MemoryMax` equal to the budget this is the
     old rule "data within the room the budget leaves", so one formula serves both
     cases. Where the system reports no memory figure, the budget stands for that memory
     (M = budget − the ledger's use − the peak), and the default budget is the smallest
     that fits the plan, which leaves the page cache none: at the default a graph that
     was written stays on disk, since nothing says that the machine can hold it. Mapped
     file pages are not holders: the system can drop them. A plan whose file does not
     stay in memory beside its state (S above M, step 2) says so before the run, with the
     memory that is missing (#1021).
   - *Streamed* otherwise. A stream does not read the data part through the map, so
     its reserve counts no page tables for it ("The reserve"). Where those are more
     than its readers, a scan's stream fits in a budget that no plan on the map fits
     in; when no plan fits, the refused plan is the one that needs less, so that its
     refusal names the smallest budget. The read mode: **direct when M < S and the page
     cache does not already hold the data part** (Linux asks with `cachestat`, or
     `mincore` where the kernel lacks it), **or when the budget does not hold the
     stream that reads through the page cache**, whose reserve counts the index of the
     data part (ADR 0035, decision 7); buffered otherwise; buffered on macOS, Windows
     and file systems that refuse direct I/O. The number of passes does not decide the
     mode.
   - *Frontier kernels* (BFS, SSSP, k-core) read the lists of active nodes. Each level
     reads them by their offsets or scans the data part, whichever reads fewer bytes, as
     the frontier's size and the graph statistics give them. The number of levels is
     open where nothing says it, and no bound on it stops the run: the plan and the
     progress say what is read.
   - Random access under a budget follows ADR 0029. The thread count is ADR 0013's
     default, lowered only while the plan's peak is above the budget; the regime never
     changes it. A scan whose stream does not fit on those threads reads the map on them
     rather than streaming on fewer. This is provisional: it rests on one time ratio, of
     PageRank on livejournal at a 190 MB budget, where a stream on 15 threads took 2.09×
     [1.46, 2.71] the time of the map on 16 with equal bytes read (exploratory, 3 rounds,
     load average 186, PR 625); the validation matrix (#426) checks it.
3. **Adaptation at pass boundaries.** During the first streamed pass the executor
   measures the read rate B, the compute time per pass C and the bytes per pass S, and
   the fixed cost of a call. A resident share exists only with direct reads (buffered
   reads already leave the bytes in the page cache). The policy fills the leftover budget
   with the most re-read data, and keeps less only when the measured rates show with
   margin that residency gains nothing: `f* = max(0, 1 − C·B / S)` holds residency back
   only when C·B / S exceeds 1 by more than the spread of the measurement. A switch
   happens only at a pass boundary, never changes the result (ADR 0014), and is recorded
   in the result's run facts. A one-pass operation needs no measured rate.

**No probe before the run, no stored machine profile, no machine constants, no predicted
seconds.** The planner knows of the machine only what the operating system states: the
memory the process may use and what is available now, the commit charge, its CPUs, the
page size, and which pages of a file are cached. Every rate comes from the run that uses
it.

**Explain** shows the stages and their holders with `least` and `most`, the regime, the
read mode and its reason, the resident share, and the counted bytes and passes; after a
run, the measured rates and any adaptation. It shows no predicted seconds.

**Expert overrides** (force a regime, a read mode, a tier) are off by default, always
shown by `explain`, and added only for a measured case where the default is wrong.

**Deleted:** the time model and its constants (`planner/cost.rs` rates; audit D-15), the
storage-kind guess, and choices made by comparing seconds.

**Kept as research, entered only with measured benefit:** a cost model across many plans,
a budget split across holders by an LP (r11 T4), a robust pick among near-best plans, a
cached machine profile. Each enters only if the validation matrix (ADR 0030) shows that
the three steps lose time against the best measured plan, and only in the form that
removes that loss.

## Evidence

- r11 E3 (`docs/research/review-2026-12/r11-architecture/experiments/e3.md`): the time
  model off 0.36–7.8× out of sample; pass counts wrong for PageRank (it counts
  iterations + 2; the kernel reads 11.005 parts for 10 iterations) and for components.
- r11 E4b (`…/e4b.md`, Friendster sweep): PageRank 1.20× slower from 10.75 to 11 GiB
  (streamed → in RAM) where the estimate's step is 1.13× like its neighbours; between 8
  and 10 GiB the estimate falls 1.76× and the measured time 1.08×. Peaks follow the plan.
- Runner probe (`…/runner-probe.md`): bits and peaks carry across five machines; time
  estimates do not. The storage kind cannot be guessed; the rate can be measured. The
  peaks compared are the engine's own (`peak_memory_bytes`), not the process's.
- r7 E4a (`docs/research/review-2026-12/r7-trust/experiments/e4a.md`): memory estimates
  are monotone in the budget over 48,384 steps. A planner oracle needs no timing.
- r11 E2 and r1 P1–P3 (ADR 0011): the read mode and the resident share are the levers,
  and f* separates the kernels that gain from residency from those that do not.
- r11 G1 (`docs/research/review-2026-12/r11-architecture/experiments/g1-generality.md`):
  on a web and a road graph and five machine shapes, f* from measured rates holds and its
  value changes with graph, drive and cores; direct wins only when the page cache cannot
  hold the data and the drive is fast; cold one-pass components gain 1.05–1.08× from direct on
  this NVMe and 0.97× on slower drives; a repeated one-pass run is 0.009–0.34× buffered
  against direct; T(0)/ram reaches 142 on a 150 MB/s drive; streamed BFS and k-core read
  the data once per level, 3 to more than 708 times; pass counts are PageRank
  iterations + 1 and 1–2 for sampled components; the time model is off 0.22–112× on
  seven graphs.
- r8 E1 (`docs/research/review-2026-12/r8-scale/experiments/e1.md`): with one large
  segment, engine peaks are within 0.3% of the planner's estimate for PageRank at 2^29
  nodes; for WCC the estimate is an upper bound, 12.54 GiB against 8.53 GiB used.
- The design review of the planner (`docs/research/planner-review-2026-12/review.md`,
  code and documents read at `main` ad89379f and pull request 578, nothing run): one mechanism per
  guarantee (§ 1.1), the three bands (§ 1.2), the checkpoint refusal (§ 1.3), no
  arbiter (§ 1.4), the formula for M (§ 1.5). Production references: DuckDB, Velox,
  ClickHouse and Spark enforce at allocation and spill; Neo4j GDS estimates a range and
  blocks only runs certain not to fit; DuckDB evicts unpinned blocks on demand. The
  bound factors are from the review of pull request 578 (58 Python calls on 11 graphs at their
  named budgets, under `MemoryMax`; exploratory): BFS 1.9–2.3×, communities up to 3.95×.
- Code read: one budget per opened graph in the Python module
  (`crates/everygraph-py/src/graph.rs`); allocator retention under glibc of 1.2–2.3× the
  ledger in dictionary builds, removed for large blocks by the page backend (#167's
  evidence; `design/DECISIONS.md`, "Large buffers get pages of their own").

- The allocator comparison of #582 (one counted allocator; the pull request
  holds the commands and every run): as global allocators, mimalloc and jemalloc were
  OOM-killed in 8 and 6 of 9 directed builds of the ptwiki clickstream ×4 at 16 threads
  and 250–298 MB, where glibc and the mapping allocator finished; their anonymous peaks
  at 4 threads were 207–261 MiB against 179–220 MiB. Polars ships jemalloc (Unix) or
  mimalloc (Windows) under a counting layer with a 4 MiB drift per thread; ClickHouse
  counts per thread the same way. The engine's own large blocks were already mapped,
  so the system allocator serves only small blocks, and in the command line its
  thresholds never move.
- The blocks from a page up (#916; exploratory, a loaded
  host; `docs/FINDINGS.md`, "Memory and native I/O", holds the runs). The build of
  dblp-author-paper on 8 threads held 39 to 57 MB of anonymous memory beyond its
  ledger's peak, in buffers of 16 to 32 KiB that its threads had freed, and was killed
  at its smallest budget. No setting of glibc removed it (its per-thread cache off, one
  arena, or both: 22 to 41 MB). Under the same allocator, jemalloc with no decay time
  left 4 MB or less and was killed with its default decay; mimalloc left 31 MB with no
  purge delay and 100 MB with its default. The slabs left none, with no detectable
  change of the processor time, and the build ran at its smallest budget under a limit
  equal to it. A bundled jemalloc was not taken: it is a C library with a build of its
  own on each platform, and its per-thread caches would be outside the allocator's
  count. With one lock and one bound of 2 MiB, threads that each made and freed blocks
  of 16 to 64 KiB took 0.2 s at 8 threads and 1.4 to 1.7 s at 32 against glibc's 0.02
  and 0.05 s, with 7 to 8 times glibc's page faults and most of the time in the system;
  with the bound at 32 MiB the faults fell to glibc's and 32 threads still took 0.84 s,
  waiting for the lock. In 64 shards with 2 MiB each: 0.04 and 0.22 s; with 1 MiB each,
  0.19 and 1.1 s, the faults of pages given back and taken again across slot sizes.
  Leiden on com-livejournal and the build of dblp-author-paper at 16 and 32 threads
  showed no change of time between one lock and the shards at 1 or 2 MiB; the shards
  held 6 to 10 MB more anonymous peak in Leiden and 11 MB more in the build at 16
  threads, and Leiden's page tables in the no-OOM suite passed their allowance (147 to
  156 KB against 139 to 147 KB). The slabs keep one lock.

- The default budget in production systems (their documentation, read 2026-12-05,
  nothing run): DuckDB's `memory_limit` is 80% of the physical memory, or of the cgroup
  limit when one is set. The JVM's heap is at most a quarter of the physical memory or
  of the container's limit (`MaxRAMPercentage`, with container support for cgroup v1
  and v2). The .NET runtime's heap is at most 75% of a container's limit, read from
  cgroups on Linux and from the job object on Windows. Spark takes fixed sizes from its
  configuration and keeps 300 MB beside a fraction of the heap. Polars sets no memory
  budget. None looks at what other programs hold when the run starts; the term
  `available − reserve` adds that.
- The memory query on the GitHub runners (`crates/everygraph-io/tests/all/memory_query.rs`,
  the `platforms` job dispatched on `-p everygraph-core -p everygraph-io`, run
  47552707595): on macOS 15 and Linux arm64 the system states its figures and the
  default follows the rule on them, and on macOS the figures are those of `sysctl` and
  `vm_stat`. On Windows that run failed in `tests/commit_limit.rs` on the test's own
  rounding of the share (fixed after the review of slice 3), and the memory query did not
  run: the Windows result is not observed yet. The `platforms` job of the pull request
  of slice 3 stopped before the memory tests on all three systems, on a test of another
  crate.

Labels: all exploratory, on the cases each file names. No official run. The behaviour of
macOS and Windows memory limits is from their documentation, not measured here.

## Consequences

- The planner is rebuilt as #424 (stages and holders, admission in three
  bands, the obvious choice, the default budget, admission in the engine, `explain`,
  ingest's plan through the same holders) on the registry (#418) and the sealed
  source (#421). Adaptation at pass boundaries is
  #447 (planner adaptation); the frontier regime is #448 (frontier out of core). The
  CLI plans through it (#425; audit D-14, D-16, D-17).
- Kernel state with a fixed capacity, filled by count-then-fill, makes more holders
  exact (#583).
- The plan and refusal schemas carry the holder shape `{least, most, elastic}` with no
  closed list of kinds, and a refusal carries `when` (before the run, or at a checkpoint).
- The process-wide ledger, the reserve and the allocators are #167; the cgroup monitor
  and the peaks of macOS and Windows as run facts are #566 (cgroup monitor).
  Python's process-wide budget (`eg.config`) is #464 (python core).
- The F0 rework deletes the time model and its constants (REPORT § 6.13).
- The executor measures every pass and writes the rates into the provenance and
  `explain`. The plan document of `docs/ux-contract.md` gains the read mode, the resident
  share and the holders, and shows seconds, if ever, only as a measured range.
- The no-OOM suite (#53) checks the guarantee on the product sources at
  `MemoryMax` = budget on Linux, and the matrix (ADR 0030) records the operating
  system's peaks on Linux, macOS and Windows, regret and steps. The monotone-estimate
  test stays.
- A run that reads its file again says so and goes on (#1021); the cgroup monitor stops
  only a run that the kernel is about to kill (#296). A run does not change its regime
  while it goes (ADR 0035).
- Machine-specific choices that remain (huge pages, NUMA placement) are taken from what
  the operating system states, never from a probe of rates.

## What would change our mind

- A checkpoint costs more than it saves: the matrix shows that runs admitted to a
  checkpoint are refused there in most cells, or that the counting pass is a large share
  of the run. Then the band between `least` and `high` is refused before any work, by an
  amendment.
- Calls in one process fail during their run because another call took the memory they
  were granted: an arbiter between calls enters, by an amendment.

- The matrix shows a clear regret of the three steps against the best measured plan on
  some cells, and the regret has one cause that a cost model would remove: that model
  enters, in the form the regret needs, by an amendment.
- The f* rule does not beat "always fill the leftover budget" on the matrix: the rule is
  deleted and the resident share always fills the leftover budget.
- Short runs lose too much because the first pass is spent measuring: a cached profile of
  measured rates enters, keyed by machine and drive, and invalidated on change.
- The allocator's count beyond the ledger passes the reserve in a cell of the matrix,
  or a kernel spends a measured share of its time in the system allocator's small
  blocks, or the copies of resized mapped blocks on macOS (no `mremap`) cost a measured
  share of a run: the small-block allocator, the resize or the reserve changes, by an
  amendment.
- On macOS or Windows the process's peak exceeds the budget in a cell of the matrix by
  more than the reserve: the default share or the reserve changes, by an amendment (one
  reserve serves every platform, ADR 0035), and the table of P-21 says what that
  platform guarantees.
- A cell of the matrix runs out of memory or swaps at the default budget, or a default
  run leaves other programs too little: the share falls, or the reserve taken off what
  is available grows, by an amendment.

## Closed by

#53 (no OOM on the product sources); #296 (the stop before a kill); #1021 (slow runs
said); #447 (adaptation at pass boundaries); #448 (frontier kernels out of core); the
matrix of ADR 0030.
