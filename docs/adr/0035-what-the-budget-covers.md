# ADR 0035: what the budget covers: exact inside, bounded outside, and where it is verified

- **Status:** accepted
- **Open:** #1028, a run that stops with its cause when the system is about to kill it
- **Open:** #298, what a kernel holds that its registry entry does not count yet
- **Open:** #525, the validation matrix on graphs of 2^29 nodes and on a slow drive
- **Open:** #852, the default budget, measured on Linux, macOS and Windows

## Context

The first guarantee of the product is that a run stays within its budget, or is refused before it
starts with a budget that works. A ledger counts what the engine reserves (ADR 0031).
But the operating system also holds memory for a process that no ledger sees: page tables, the
index of the page cache, the stacks of the threads. A limit on the process counts them, and kills
a run that forgot them. How much they are changes with the system, and nobody can list every
structure of every kernel.

## Decision

**The memory of the engine is exact. The memory that the system holds for the process is bounded
by two terms and a margin, checked as a whole by a run under a tight limit, and verified on named
systems.** The part of the budget kept for it is the **reserve**. `docs/ux-contract.md` P-21 holds
its formula and the table of systems; `everygraph_core::reserve` is the one function that computes
it, for a run and for a build.

The ten decisions below are cited by number.

**1. Exact inside.** Every allocation of the engine is in the ledger or in the count of its
allocator, on every platform. A holder is declared and reserved when it grows with the nodes, the
entries, the threads or the window of a reader. A holder of a fixed size below 1 MiB is not: the
fixed part of the reserve is its room, and a test bounds the sum of such holders. A finding about
memory is judged by this rule first.

**2. A term of the reserve needs a measured kill.** A kind of the system's memory gets a formula
only when it grows with the data and has caused a kill: a run ended by the kernel under a limit
equal to its budget, or under its tight limit, with the figure of that kind in the record. Two
kinds have:

- **the page tables,** the mapped bytes and the ledger over 511;
- **the index of the page cache,** the bytes read through the cache over 435.

Each is a bound, not a count, and the constants are the same on every platform. Every other kind
is in the margin (decision 5).

**3. A term counts what the plan holds.** The page tables count the files that the plan maps. The
index counts the files that it reads through the page cache, mapped or buffered. A part read
direct counts in neither.

- What a run holds of a file stays held while the process keeps the file open. So every later plan
  of a session counts at least the most that its earlier runs held in each term. It ends when the
  graph is closed.
- A kept result reads no edges: its plan counts the rest of the file, and the bytes of the result
  in the index.
- A graph that was never written is memory of the process: it counts in the page tables alone.
- A build counts no index of the files it reads and writes, because the kernel drops that index
  under a limit. It counts the page tables of the dictionary that it maps, in its ledger beside
  the rest of the dictionary: before its read for the most that the sample gives, and exactly at
  its cut.
- Page tables that a reader outside a session leaves (a query on a node, an export) are not
  counted. They have killed no run.

**4. Avoid before you count.** A new charge of the system is first removed by the way the engine
reads or writes, when that costs no time. It becomes a term only when it cannot be removed. So a
build reads with positional reads every file that it reads in order, and maps only the kept copy
of its identifier dictionary, whose records it looks up in any order.

**5. The fixed part is a margin.** It is 16 MiB for the process and 2 MiB for each thread. It
covers everything else: stacks, the records of the file system, the rounding of huge pages, what
the system allocator keeps, page tables beyond the ledger. None of these is checked by itself. Two
checks cover the margin: the tight-limit run (decision 6) for what the kernel holds, and the
no-OOM suite for the anonymous memory of the process beyond the ledger.

Freed blocks that the engine keeps for reuse are inside the budget less the reserve. A kept block
counts with its page tables, and the blocks leave room for the whole reserve of each call: its
threads and its two terms from its admission, and what it holds of the file until its result is
dropped.

**6. Checked as a whole, and watched.** On Linux:

- **The tight-limit run.** The validation matrix (ADR 0030) runs each cold cell of the planner's
  choice a second time, with the same budget and plan, under a hard limit equal to the peak of the
  first run plus the reserve of the plan. The slack is then gone, and a bound that the reserve
  lacks gets the run killed. A cell passes with no kill, with the process within its budget, and
  with a run that ends under its tight limit. A cell that no run checked is listed in the report.
  A build has no second run: its budget is already within 1 % of the least it accepts.
- **Facts, not checks.** A run records the peaks of the kernel's memory, of the page tables and of
  the slab. They are for who reads a failed run. No check compares one of them with a term.
- **The stop rule.** When the process is alone in a control group with a hard limit, and the group
  holds more than the reserve outside the ledger, the monitor stops the run with its cause and
  names a budget that holds the excess. **This is not built** (#1028): the monitor of today gives
  back the kept blocks and what the system allocator keeps.

macOS and Windows have no monitor.

**7. No calibration, and no reset.** The engine measures no constant of the reserve on the machine
it runs on. The ledger is never set to the figure of the system. The smallest budget of a plan is
so the same on every machine, whatever memory is free. One thing follows for a stream, whose read
mode depends on the free memory (ADR 0011) and whose index term depends on the read mode:

- Let S be the smallest budget of the stream through the page cache, on the fewest threads the
  call takes. From S up, a plan that does not fit loses threads first.
- Below S, the stream reads direct, on those fewest threads. So the number of threads never falls
  as the budget grows.
- When an earlier run of the session left the index of the edges held, no budget below S runs.
- Where direct reads are not possible (macOS, Windows, tmpfs, a file system that refuses them), a
  stream reads through the page cache at every budget, and its smallest budget is larger by that
  index.

**8. Verified on named systems.** The guarantee is two statements:

- *everywhere,* the memory of the engine stays within the budget less the reserve, and a refusal
  names a budget that works, the smallest one where it is known;
- *on the systems of the table in P-21,* the process as the system counts it stays within the
  budget.

A row of the table is **enforced** (a hard limit equal to the budget, no kill), **measured** (the
figure of the system recorded beside the budget), **watched** (the same reserve, no evidence) or
**the engine only**. A system enters an enforced or a measured row only by a green run of the
validation matrix on it, named in the row. A run records the system it ran on.

**9. A slow run is said, never refused.** A run is refused when it does not fit the budget or
the disk. It is not refused or stopped because it reads its file again and again: the result is
right, and only the user knows whether it is worth the wait. The plan says before the run that
the file does not stay in memory, how much is read where the passes are known, and how much more
free memory would hold it; the progress says while the run goes how much it has read from the
disk (`docs/ux-contract.md` P-23, G-24). A run does not change its regime while it goes. **The
plan counts no room for the pages of the file:** they get what the run leaves unused, so what is
said names free memory and never a budget.

**10. Not covered, and said so:**

- file systems that keep file data outside the page cache or count it in another way: ZFS; and
  btrfs, NFS, FUSE and overlay until a run of the matrix includes them;
- a file system that takes a direct open and serves it through the page cache (P-21 lists them);
- a graph file, or scratch, on a file system that is memory (tmpfs);
- kernels built with debugging options that enlarge their objects, and the kernel-memory limit of
  cgroup v1;
- other processes in the control group or job of the run, and the host program when the engine is
  embedded;
- swap.

## Why

All figures are exploratory, on Linux 6.12, x86-64, ext4.

- **The two terms are real.** PageRank on Friendster was killed at its smallest budget by an index
  of 24.0 MB that had no term. The builds of Friendster and wdc-host-2012 were killed at 86.8 MB
  with 40 to 42 MB of page tables; with positional reads the first holds 0.26 MB.
- **A share of the budget cannot replace them.** They grow with the file, not with the budget: 2.0
  % of the smallest budget of Friendster, and 21 % for a file 50 times its budget. Spark's rule,
  the larger of 384 MiB and a tenth, is too small for the second and too large for a small run.
  The whole reserve of that Friendster run is 69 MB, 3.0 %.
- **A check of each kind fails on memory that kills nobody.** Page tables compared with their term
  gave 146 red results on 90 cells of builds, and none was a kill. The tight-limit run gives one
  answer for the whole, and it finds a real gap: with the margin cut to 64 KiB, 24 runs were
  killed.
- **The kept blocks must leave the whole reserve.** While they left only the part of the process,
  8 of 50 runs of PageRank on wdc-host-2012 were killed at a budget that the planner names; with
  the whole reserve, none of 50. Without their page tables, 3 of 3 runs were killed; with them,
  none.
- **Room for file pages would raise budgets that work.** A scan on a map reads its pages once a
  pass at its smallest budget. k-core on orkut reads its lists 198 times at 149 MB and 37 times at
  389 MB: slow, and right.

**Tried and lost:** a term for each structure of the kernel; a check of one figure against one
term; a constant for each platform; a calibration at the start; a tracker reset to the figure of
the system, as ClickHouse does; mapping every file of a build. With the dictionary of text read by
positional reads, one phase of a build took 35 to 63 s in place of 9 to 11 s, so that dictionary
stays mapped.

## Consequences

- A user can put a hard limit equal to the budget around the process, on the verified systems, and
  it is not killed.
- The smallest budget holds 18 MiB that the graph does not use, and more on more threads.
- What a run with a small budget needs most is free memory beside it, for the pages of the file.
  The engine says so and does not ask for it.
- Not measured: a file system other than ext4 at scale, pages above 4 KiB on Linux, a file above
  11 GB, a build under a tight limit.

## What would change it

- A run is killed at its budget or under its tight limit. If the kind that did it grows with the
  data, it is avoided (decision 4) or gets a term; if not, the margin changes.
- A run of the matrix on another kernel, file system or page size finds that a constant is not a
  bound there. The largest measured then holds everywhere.
- The kernel limits the index of the page cache by the memory of the control group. That term then
  becomes a share of the budget.
- The stop rule (#1028) stops a run on a verified system, or a kill comes before it: the cause
  gets a term, or the rule changes. If it stops runs that would have ended, it goes.
- Runs on the map read their file again, and a direct stream would have finished sooner: then a
  run can change its regime between two passes.
- A direct stream on more threads is no slower than the stream through the cache on fewer, also
  with the file in the cache and on a slow drive. A stream then reads direct before it loses
  threads.
- The holders below 1 MiB together pass the fixed part in the no-OOM suite. The size in decision 1
  then falls.
