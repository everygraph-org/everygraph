# ADR 0035 — What the budget covers: exact inside, bounded outside, watched, and where it is verified

- **Status:** accepted, partly validated
- **Decision:** § 4 in [DESIGN.md](../DESIGN.md#4-decisions), row D30, and the wording of promise 2 in DESIGN § 2 (where the guarantee is verified). Amends ADR 0031 (what the reserve's terms count, the guarantee per platform) and ADR 0011 (a thrashing run)
- **Date:** 2026-12-08
- **Amended:** 2026-12-09, by the third slice of #851 (reserve counts what the plan holds): the plan counts no room for file pages (decision 9; Evidence, "A run on the map at its smallest budget"). The same day, by its slice of the index's term: where no plan fits on the fewest threads, a stream reads direct when its budget does not hold the stream that reads through the page cache, and what differs where direct reads are not possible or are served through the page cache (decision 7; Evidence, "A direct stream at its smallest budget"). The same day, by its slice of the build: a build maps only the kept copy of its identifier dictionary, and reads its other files by positional reads (decisions 3 and 4; Evidence, "A build's page tables"). The same day, by its slice of a
process that keeps a graph open: a plan counts what the earlier runs of its session left
held of the graph file, and a stream that reads direct for its budget runs on one thread
(decisions 3 and 7). 2026-12-10, by the planner's slice: a kept result and a graph that
was never written count what they hold (decision 3). The same day, by the owner's
decision that closes the model: a term of the reserve needs a measured kill, no figure
of the kernel is checked against a term, and a run under a tight limit checks the whole
(decisions 2, 3, 5, 6 and 8; Evidence, "The check of each term" and "The tight-limit
run"). 2026-12-24, by #916 (freed small blocks held): the no-OOM suite compares the
process's anonymous memory with the ledger and the kept blocks at the same moment
(decision 5). 2026-12-25, by the same issue: the kept blocks leave room for the whole
reserve of each call, not for the process's part alone (decision 5; Evidence, "The kept
blocks beside a call's reserve"); no term and no smallest budget changes. The same day,
by the same issue: a kept block counts with its page tables (decision 5; Evidence, "The
page tables of the kept blocks"); no term and no smallest budget changes. 2026-12-26: a
run is never refused or stopped because it reads its file again; the plan and the
progress say it (decision 9)

## Context

Promise 2 says that a run stays within its budget, or is refused before it starts with
the smallest budget that runs. ADR 0031 keeps it with a ledger that counts every
reservation of the engine, and a **reserve** inside the budget for the memory that no
ledger counts: `16 MiB + t × 2 MiB + (m + l) / 511 + m / 435` (`docs/ux-contract.md`
P-21).

**The engine's own memory caused the large failures.** glibc kept 1.2–2.3× the budget
in freed blocks, thread heaps held 64 MiB, written pages 61 MB (`docs/FINDINGS.md`,
"Memory and native I/O"). One counted allocator and reservations that own their buffers
removed them. That part is exact by construction, on every platform.

**The kernel's part was found three times by a failure, not by a check.**

- The validation matrix killed PageRank on com-friendster at its smallest budget: the
  page cache's index of a cold file, 24.0 MB, had no term (PR 846).
- The review of that fix found a node of the index charged 592 bytes, not 584, and the
  page tables' upper levels not counted (PR 846).
- A build counts none of the kernel's memory for the files it reads and writes: a
  friendster ingest held 200.7 MB of it against a reserve of about 33 MB, and ran only
  because about 1 GB of its budget stayed unused (the review of PR 846; one run).

No check ran a cell with its slack removed, so each gap showed only at a budget with no
slack, on a cold file.

**One term costs a full round.** PR 846 changed one term: 306 lines added and 36
removed in 14 files, 14,744 plan and `explain` lines of the baseline, a Tier-2 review
with a second round. It bought 24.7 MB, 1.07 % of that budget. Each further term costs
the same and ties the product to one more internal of one kernel.

**A check of each term failed on memory that killed no run.** The validation matrix and
the no-OOM suite first compared the page tables and the reclaimable slab of each run
with their terms of the reserve (PR 876). That check was red 146 times on the 90 build
cells of the validation subset, none of them a kill, and in 15 runs of the no-OOM
suite for page tables 41 to 410 kB above their term, where the kernel held 0.8 to
12.4 MB in all inside a reserve of 25 MB or more (Evidence). Each such red names a
structure of one kernel and asks for a term or a slack constant of its own.

**A flat margin cannot replace the two terms that grow with the data.** The page tables
and the index are `1/511 + 1/435`, 0.43 %, of the mapped bytes, not of the budget. On
com-friendster the file is 4.6 times the smallest budget, so they are 2.0 % of it; for a
file 50 times its budget they would be 21 % (arithmetic). Spark's default overhead, the
larger of 384 MiB and a tenth of the executor's memory
(`spark.executor.memoryOverhead`), is a share of the budget: it is too small for a
large file under a small budget and too large for a small one. DuckDB's limit covers
its buffer manager only; ClickHouse resets its tracker to the control group's figure
(`docs/research/sota-io-memory.md` § 3 and § 4, C3).

**The terms count more than a plan holds.** The planner passes the whole graph file as
`m` in every regime. A direct read charges no index (4,000 bytes against 9.8 MB for a
file of 4 GiB, PR 846), and a file that is not mapped has no page tables. For a graph
file of 1 TB the two terms are 4.26 GB (arithmetic), also for a plan that maps none of
it: a refusal of budgets that would run, at the sizes the product is for.

**One system is measured at scale.** Linux 6.12 on x86-64 with ext4 and pages of 4 KiB,
on this host. The GitHub runners add small graphs on Linux, macOS and Windows. macOS
and Windows define what a process holds in other ways (footprint, commit charge), and
neither charges a process for the page cache's index.

**The monitor reads the kernel's figures and uses one.** Every 100 ms it reads the
control group's memory, and acts only on anonymous memory beyond the ledger
(#566). A run that the kernel is about to kill gets no message.

## Decision

**The engine's memory is exact. The system's memory for the process is bounded by two
terms and a margin, checked as a whole by a run under a tight limit, watched while a run
goes, and verified on named systems.**

1. **Exact inside.** Every allocation of the engine is in the ledger or in the count of
   its allocator, on every platform (ADR 0031). A holder is declared and reserved when
   it grows with the nodes, the entries, the threads or the read window. A holder of a
   fixed size below 1 MiB is not: the process's part of the reserve is its room, and
   the no-OOM suite's count of the heap beyond the ledger bounds the sum of such
   holders.
2. **Bounded outside: a term of the reserve needs a measured kill.** A kind of the
   kernel's memory for the process enters the reserve as a formula only when both hold:
   - it grows with the data;
   - it has caused a measured kill: the kernel killed a run under a hard limit equal to
     its budget, or under its tight limit (decision 6), and the record of that run
     holds the kind's figure.

   Two kinds have: the page tables, `(m + l) / 511` (the builds of com-friendster and
   wdc-host-2012, Evidence), and the page cache's index, `m / 435` (PageRank on
   com-friendster, PR 846). Each is a bound, not a count. The constants are the same on
   every platform: pages of 4 KiB are the worst case, and a system that charges less
   stays within the bound. Every other kind is in the margin (decision 5), and the
   tight-limit run checks the whole (decision 6). A figure alone gives no term: the
   index of the files that a build reads and writes grows with the data, the kernel
   drops it under a limit (Evidence), and no build was killed by it.
3. **`m` is what the plan holds.** For the page tables, `m` is the bytes of files that
   the plan maps. For the index, `m` is the bytes of files that the plan reads through
   the page cache, mapped or buffered. A part read direct counts in neither. What a run
   holds of a file it does not give back while the process keeps the file open: Linux
   frees the page tables of a map when the file is unmapped, and the index stays charged
   to the control group that read the pages. So a session, the calls of a process on one
   open graph, keeps the most that its runs held in each term, and every later plan of
   the session counts at least that: a stream after a run on the map counts the whole
   file in both terms, and a direct stream after a stream through the page cache counts
   the whole file in the index. The session ends when the graph is closed, and the
   index outlives it: a graph opened again in the same process starts with nothing
   left (P-21 says what that does not cover). A refused plan reads no edges and leaves
   nothing. A plan that serves a kept result reads no edges: it counts the file less the
   data part, and in the index the result's bytes, which a file read again serves
   through the page cache. That index stays charged, and no later plan of the session
   counts it. Nor does a plan count the page tables that readers outside a session
   leave on the map (a point query, an export, a view: a page of tables for each 2 MiB
   they touch). No run was killed by either (decision 2).
   A graph that was never written is memory of the process: it counts in the page
   tables alone. A build uses the same function: it counts the page tables of what it
   maps, the kept copy of its identifier dictionary, and no index of the files it reads
   and writes (decision 2). There is no second formula.
4. **Avoid before count.** A new charge of the kernel is first removed by the way the
   engine reads or writes (a direct read, a positional read in place of a map), where
   that costs no time on a measurement. It becomes a term only when it cannot be
   removed. So a build reads by positional reads every file that it reads in order or
   by spans (its spill files, the scratch copy of its identifier dictionary, the plain
   copy of a compressed input, the files it hashes and checks), and maps only the kept
   copy of its identifier dictionary, whose records it looks up in any order: read by
   positional reads they made each lookup a system call (Evidence).
5. **The fixed part is a margin.** `16 MiB + t × 2 MiB` covers everything else the
   system holds for the process: a thread's kernel stack, buffer heads, extent records,
   inodes, mappings, per-CPU data, the rounding of huge pages, what the system allocator
   keeps, the page tables of the heap beyond the ledger, and each kind that decision 2
   gives no term. None of these gets a term, and none is audited by itself. Two checks
   cover the margin between them. What the kernel holds for the process, and the file
   pages it cannot drop, are checked by a run under its tight limit (decision 6). The
   process's own anonymous memory beyond the ledger (what the allocators keep, the
   stacks) is not: the tight limit starts from the anonymous peak that was measured.
   That part is checked by the no-OOM suite against the fixed part, twice: the heap
   that the allocator counts beyond the ledger, and at each moment the process's
   anonymous memory beyond the ledger and the freed blocks that the page backend keeps.
   Those blocks are inside the budget less the reserve: the root ledger holds the
   process's part of the reserve, and from a call's admission the rest of the call's
   (its threads and the two terms), and has blocks given back before what it holds and
   they would pass its limit. A block counts there with its page tables, by the function
   that the reserve's term uses: that term counts those of the call's own ledger, and
   under a budget far above it the blocks hold more. The term of the page tables counts
   the most that the call can hold within its budget, not the peak of its plan, where an
   elastic holder is at its least. When the call ends, its threads' part goes; what the file holds (decision
   3) stays held until the call's result is dropped. In every cell of the validation
   matrix it is checked by the anonymous peak against the budget ("the process within
   its budget").
6. **Checked as a whole, and watched.** On Linux:
   - *The tight-limit run.* The validation matrix runs each cold cell of the planner's
     choice (ADR 0030 says which cells are cold) a second time, at the same budget and
     with the same plan, under a hard limit of the cell's peak plus the reserve of its
     plan. The peak is the anonymous peak of its control group in the first run, or its
     ledger's peak when that is larger (a short run ends between two samples). A first
     run whose limit was no more than that sum is its own tight run. Under that limit
     the slack of the first run is gone (a budget above the estimate, an estimate above
     what the run holds): the kernel's memory for the process, and the file pages it
     cannot drop, have no room beyond the reserve, and the kernel kills the run. So a
     bound that the reserve lacks fails a check, and the check names no structure of
     the kernel. The limit starts from the anonymous peak, so this run says nothing of
     the anonymous memory beyond the ledger (decision 5). A cell is green by three
     things: no kill, the process within its budget, and a run that completes under
     its tight limit. A second run that is killed, stopped at its timeout or not
     complete, under a looser limit or with another plan, breaks the guarantee; a cell
     that no run checked is listed in the report. A build cell has no second run: the
     command line refuses a budget above the limit of its group (P-16), and the
     bisection of its cell puts its budget within 1 % of the least that the build
     accepts.
   - *Run facts.* A run's record holds the peaks of the kernel's memory, of the page
     tables and of the reclaimable slab of its control group. They are facts for the
     reader of a failed run: no check compares a figure with a term.
   - *One stop rule.* When the process is alone in a control group with a hard limit,
     and the group holds more than the plan's reserve outside the ledger (the kernel's
     memory, and anonymous memory beyond the ledger and its kept blocks), the monitor
     raises the run's stop, with its cause (#1028). The run ends with a
     refusal that names the excess and a budget that holds it, as a lower bound. The
     rule is best effort: a reading every 100 ms cannot promise to come before the
     kernel.

   macOS and Windows have no monitor: a run records the process's peak at its end.
7. **No calibration and no reset.** The engine measures no constant of the reserve on
   the machine it runs on, at start or in a stored profile: the smallest budget of a
   plan is the same on every machine (ADR 0031: no probe, no stored profile). The
   ledger is never set to the system's figure: it stays exact, and the monitor acts on
   the run. The matrix, run on each system, is the calibration, by observation.
   The read mode of a stream follows the memory that is free, and the index's term
   follows the read mode (decision 3). So that the smallest budget does not follow the
   free memory too, a stream reads direct where no plan fits on the fewest threads the
   call takes and its budget does not hold there the stream that reads through the
   page cache. Let S be the smallest budget of that stream, the one through the page
   cache on the fewest threads the call takes. From S on the threads fall first, as for
   any plan that does not fit: a direct read costs time where the page cache would
   serve the passes (decision 4). Below S the direct stream runs on the fewest threads
   the call takes, also where it fits on more (on a data part of 20 GB the index is
   46 MB, more than a thread costs: arithmetic). At S the plan is the stream through
   the page cache on the fewest threads, so a direct stream on more threads would lose
   them to a larger budget, and a budget that a refusal names, rounded up to a value
   that can be typed, could run on fewer threads than the budget named. Threads never
   fall as the budget grows. Where the session's earlier runs left the index of the
   data part charged (decision 3), a direct stream counts it too and needs no less: no
   budget below S runs then, and the plan refused there is the stream through the page
   cache. What
   differs is what the file allows, not what is free: where direct
   reads are not possible (macOS, Windows, a file system held in memory such as tmpfs,
   one that refuses them), a stream reads through the page cache at every budget, and
   its smallest budget is larger by the index of the data part, its bytes / 435. On
   macOS and Windows that term is a bound that the system does not charge to the
   process (Context). A file system that takes a direct open and serves it through the
   page cache (ext4 with `data=journal`, fs-verity, inline data, or fscrypt without
   inline encryption; btrfs for compressed extents; f2fs for compressed, verity or
   inline-data files and fscrypt without inline encryption) is not covered: a stream
   there is planned direct, and the system holds the index that its reserve does not
   count (P-21).
8. **Verified on named systems.** Promise 2 is two statements (P-21):
   - *everywhere*, the engine's own memory stays within the budget less the reserve,
     and a refusal names the smallest budget;
   - *the process as the system counts it* stays within the budget on the systems of
     the table of P-21, each with its evidence.

   A row is one of four kinds: **enforced** (a hard limit equal to the budget, no
   kill), **measured** (the system's figure recorded beside the budget, nothing
   enforces it), **watched** (the same reserve and the stop rule, no evidence), **the
   engine only** (nothing is said of the process). A system enters an enforced or a
   measured row only by a green run of the validation matrix on it, named in the row
   with its result file: no kill, no peak above its budget and, on an enforced row,
   every tight-limit run complete (decision 6). A run's record says the system it ran
   on (the kernel, the file systems of the data and of the scratch, the page size, the
   limit), so that a report from another system carries its evidence.
9. **A slow run is said, never refused.** A run is refused when it does not fit the
   budget or the disk, and stopped when the system is about to kill it (#296). It is
   not refused or stopped because it reads its file again and again: the pages of the
   file are the system's to drop, the result is right, and only the user knows whether
   the wait is worth it. The plan says before the run that the file does not stay in
   memory beside the state, what is read again, and how much more free memory holds it (the
   budget does not: it counts no file pages);
   the progress says it while the run goes (#1021). A run does not change its regime
   while it goes. **The plan counts no room for file pages:** they get what the
   run leaves unused of the limit. A scan on the map needs no more: at its smallest
   budget it read the pages of its lists once a pass (Evidence). A kernel that reads
   lists at random on the map, beside less room than its lists, reads its file many
   times over by design, and a k-core plan below its lists is not refused for those
   reads. Room short of the lists lowers them (com-orkut k-core read its lists again
   37 times at 388,555,006 bytes, 198 times at its smallest budget of 148,555,006), but
   a counted room would raise every smallest budget of a mapped plan, and a larger
   budget gives that room by itself. So the smallest budget stays the one that runs;
   what lowers its reads is how the kernel reads (ADR 0029).
10. **Not covered, and said so.** File systems that keep file data outside the page
    cache or account it in another way (ZFS; btrfs, NFS, FUSE and overlay file systems
    until a matrix run includes them); kernels built with debugging options that
    enlarge their objects; the kernel-memory limit of cgroup v1; other processes in the
    run's control group or job; the host program's memory when the engine is embedded;
    swap; a graph file on a file system that is memory (tmpfs), whose pages the
    system cannot drop. Scratch on such a file system counts as memory
    (`docs/ux-contract.md` P-18).

## Evidence

- **The terms.** A file of 2 GiB read cold through 4 maps: 4,912,984 to 4,928,968 bytes
  of index against 4,936,745 in the term, and 16,814,080 to 16,818,176 bytes of page
  tables against 16,810,049 (6 runs; the top tables add a page or two, which the
  process's part holds). com-friendster at its smallest budget, cold: 3 runs of 3
  passed the point of the kill (exploratory, PR 846, `docs/FINDINGS.md`, "Memory and
  native I/O").
- **The reserve against a flat share.** At com-friendster's smallest budget
  (2,333,330,682 bytes, one thread) the reserve is 69.0 MB, 3.0 % of the budget:
  16.8 MB for the process, 2.1 MB for the thread, 25.4 MB of page tables and 24.7 MB of
  index (arithmetic from the formula and PR 846's figures). Spark's rule gives 384 MiB.
- **The fixed part.** The allocator's count beyond the ledger is at most 2.2 MB in the
  no-OOM suite's pull-request set (P-21, exploratory). No kill and no anonymous peak
  above the budget in the runner subset of the matrix: this host at 1 to 16 threads,
  the Linux runners at 1 to 4 (rows under `bench/results/matrix/exploratory/`, named in
  P-21).
- **A run on the map at its smallest budget** (exploratory, PR 906 and its review; a
  loaded host; one process alone in a control group whose limit is the budget, the file
  out of the page cache, a read-ahead of 128 KiB). The count of pages read again is the
  group's `workingset_refault_file`, checked against `pgsteal` or the bytes read: it
  counts short when the kernel reclaims its shadow nodes (42 % short on a com-orkut
  scan in the review). PageRank, 2 iterations, read again only the pages of the passes
  after the first: on com-friendster on 1 thread 5,134,156 pages for 2 passes of
  2,519,753; on twitter-2010 693,678 on 1 thread and 698,706 on 16 for one of 693,430;
  on sk-2005 614,291 for one of 614,017; on europe-osm 97,356 for 2 of 48,632; with 9
  to 3,206 major faults a run, and 19 to 224 MB of file pages in the group at its end.
  K-core on 1 thread read again 91 to 204 times the pages of its lists (com-orkut,
  rmat-20-a450, europe-osm, ldbc-graph500-22), 22 to 37 pages for each major fault: the
  system reads 128 KiB around a miss. With no read-around (`MADV_RANDOM`) it still read
  them again 24, 34, 10 and 22 times. At 388,555,006 bytes, 240 MB above its smallest
  budget and short of its lists, com-orkut k-core kept 310 MB of file pages at its end
  and read again 4,345,066 pages, 37 times its lists, in 41 s, against 198 times and
  223 s at 148,555,006 (the review, one run each). K-core's cells on the map were 59 %
  of the time that the cells of the close's matrix ran (about 17,400 s), and streamed
  k-core another 29 % (`bench/results/matrix/20261208T150338Z-validation-close-linux-x86_64`).
  The tables are in `docs/FINDINGS.md`, "Memory and native I/O".
- **A direct stream at its smallest budget** (exploratory, PR 908; one run each, the
  host loaded). PageRank, 2 iterations, on com-orkut (a file of 500,310,016 bytes) on 1
  thread, alone in a control group whose limit is the budget, a private copy out of
  the page cache: at 125,908,355 bytes it ran streamed and direct, with 32,344 bytes of
  reclaimable slab against an index term of 44,639 (the file less its data part); at
  125,908,354 it was refused and named 125,908,355
  (`20261209T155533Z-stream-direct-smallest-linux-x86_64`). The sweep names the same
  smallest budget planned under that limit and under one of 8 GiB. A file of 2 GiB
  read cold left
  2,664 bytes of slab after a direct read and 4,924,848 after a buffered read, against
  4,936,745 in the term (PR 908).
- **A build's page tables** (exploratory, the pull request of the build's slice of
  #851; a loaded host, 8 threads, one process
  alone in a control group whose limit is the budget, its input out of the page cache).
  The validation matrix killed the builds of com-friendster and wdc-host-2012 at
  86.8 MB with 42.0 and 39.9 MB of page tables, those of the mapped plain copy of their
  compressed input (the long-run queue's build cells of 2026-12-09; PR 915). With the
  files that are read in order or by spans read by positional reads, the build of
  com-friendster at
  86,826,558 bytes held 262,144 bytes of page tables and went on to its first
  checkpoint, which refused it (one run). The build of com-orkut at 304,260,403 held
  0.60 MB against 6.5 MB (2 pairs), kron-25 at 684,265,136 held 1.34 to 1.37 MB against
  13.9 MB (3 pairs), and rmat-20-a450 at 104,726,079 held 323,584 bytes against 675,840
  (one pair). The processor time was 0.90 to 1.14 of the mapped build's on com-orkut and
  0.88 to 1.01 on kron-25 (3 pairs each); the wall time of a pair moves more than that
  on this host (0.72 to 1.53 on kron-25). With the kept dictionary of text identifiers
  read by positional reads too, the build of dblp-author-paper took 35 to 63 s in its
  `building` phase against 8.6 to 10.5 s (3 pairs); with it mapped the processor time
  was 0.91 and 1.09 of the mapped build's, and the build held 1.5 MB of page tables
  against 2.8 MB. These figures are of the first form of the change, which mapped the
  scratch copy of the dictionary too. No build looks a record up in that copy: read by
  positional reads it gave the same bytes, the same 1.5 MB of page tables on
  dblp-author-paper and 0.92 to 0.99 of the processor time (3 pairs; PR 915).
- **The check of each term** (the long-run queue on this host: each run alone in a
  control group whose limit is its budget). The build cells of the validation subset
  broke a check of one figure against one term 146 times on 90 cells, and 4 builds
  were killed (2026-12-09, b8f21ad01). The nightly sizes of the no-OOM suite failed
  that day on 11 records of 1,000, all builds and dictionaries of 2^20 text
  identifiers: 737,280 to 2,019,328 bytes of page tables against 381,675 to 1,837,601
  for the term and its slack, with 3.1 to 12.4 MB of the kernel's memory in all
  (75f6fb90b). On 2026-12-10 they failed on 4 of 1,000, Leiden on a path of 2^20 nodes:
  368,640 to 376,832 bytes against 313,777 to 331,460, with 0.78 to 0.79 MB in all
  (de491e212). No run of the 15 was killed, and each stayed within its budget, on 4
  to 16 threads: a reserve of 25 MB or more. Without that check the 22 records of the
  Leiden case pass (exploratory, PR 949).
- **The tight-limit run** (exploratory, PR 949; a loaded host; the build, PageRank and
  component cells of com-orkut and rmat-20-a450 in the validation subset, under
  `--limit 5G`). 88 cells in 209 s, none broken. Each of the 20 cold cells of the
  planner's choice ran under no more than its peak plus its reserve: 13 in their first
  run, 7 in a second run with the plan of the first. The limit fell from 658.9 to
  346.1 MB for PageRank on com-orkut at the change into memory and from 596.9 to
  108.4 MB for its components; the kernel held 0.3 to 2.9 MB in the second runs, in
  reserves of 18.9 to 52.6 MB. The 32 warm cells and the 21 builds passed
  (`20261210T004748Z-tight-limit-linux-x86_64`). With the reserve's fixed part seeded
  at 64 KiB and 16 KiB a thread, 24 first runs at thresholds were killed, where the
  estimate leaves no slack; the 4 cells at the change into memory passed at budgets of
  98.6 to 609.6 MB, and 3 of their 4 second runs were killed, with 1.1 to 3.1 MB of
  the kernel's memory against reserves of 0.7 to 2.7 MB
  (`20261210T004536Z-tight-limit-seeded-linux-x86_64`). On these files the two terms
  are 0.4 to 2.2 MB, inside the margin: on one thread a term that is missing shows only
  from a file of 4 to 8 GB up, and on 16 threads from 12 to 22 GB (arithmetic: a
  margin of 18.9 MB and of 50.3 MB against `m / 235` for both terms and `m / 435` for
  the index).
- **The kept blocks beside a call's reserve** (exploratory, PR 979; a loaded host; one
  process alone in a control group whose limit is the budget, the file out of the page
  cache). PageRank, 2 iterations, on wdc-host-2012 (a file of 10.9 GB) on the map on 8
  threads at 3,425,599,097 bytes, a threshold that the planner names, 50 runs of each
  version in turn. While the root held only the process's part of the reserve, the
  kernel killed 8 runs: the anonymous peak was 3,388.1 to 3,397.9 MB beside 29.3 to
  30.2 MB of the kernel's memory, where the budget less the call's reserve is
  3,339.2 MB. With the whole reserve held it killed none, and the anonymous peak was
  3,231.2 to 3,240.7 MB beside a ledger's peak of 3,229.0 to 3,238.2 MB.
- **The page tables of the kept blocks** (exploratory, PR 988; a loaded host; one process
  alone in a control group whose limit is the budget, 1 thread). A call fills a budget of
  12 GB with arrays of 50 MB and ends; the next, with a ledger of 1.7 GB, fills arrays 2
  MiB larger, which reuse none. While the blocks counted without their page tables, the
  kernel killed 3 runs of 3 at the second call's eighth array, with 11.55 GB kept,
  11,974 MB of anonymous memory and 23.8 MB of page tables; counted with them, none of 3
  (runs of the two in turn). With the process's 16 MiB and the thread's 2 MiB filled but
  1 MiB, a budget of 1.09 GB is enough: 166 of 166 killed, and none of 166
  (`crates/everygraph-memtest/tests/cgroup.rs`).
- **The monitor's readings come early.** On the tracer's Leiden case under 16 GiB the
  file refaults passed the file's size at 65.6 s and the kill came at 559.8 s
  (#566, the replay of 2026-12-06; one run).
- **Other platforms.** macOS, Darwin 25.6 on arm64 with pages of 16 KiB: no footprint
  peak above the budget in 846 cells that ran, 3 graphs, 1 and 3 threads
  (`20261206T152248Z-runner-footprint-macos-latest`). Windows Server 2025: no peak
  commit charge above the budget in 2,992 cells that ran, 10 graphs, 1 to 4 threads
  (`20261201T103000Z-runner-reserve-windows-latest`). Both exploratory, small graphs.

Not measured:

- Any file system but ext4, any Linux kernel but 6.12 at scale, pages above 4 KiB on
  Linux, a file above 10.7 GB.
- What a streamed plan still maps (its indexes), and the index that a buffered window
  leaves (about 1 MB of a file of 4 GiB in one run, PR 846).
- What a session's earlier runs left, against the kernel's figures: the page tables
  after a run on the map are about 20.2 MB on com-friendster and the index 23.7 MB
  (arithmetic); one buffered read of com-orkut left about 452 kB more slab than a cold
  direct stream (the review of PR 908, one run). The page tables that readers outside
  a session leave on the map (a point query, an export) are not counted.
- The page cache's index of the files that a build reads and writes, where the kernel
  does not drop it. Under a hard limit it dropped most of it: the build of
  com-friendster held at most 3.75 MB of reclaimable slab at 86.8 MB while it wrote and
  read the plain copy of its input (PR 915: one run, and 3.74 MB at the kill in the
  long-run queue's run of 2026-12-09). A build does not yet count the page tables of
  the dictionary it maps (#851).
- A tight-limit run where the two terms pass the margin: a cell of the planner's choice
  maps its file, or reads it through the page cache, from a budget above the bytes of
  its edges, so the terms pass the margin only in cells above about 8 GB (the
  long-run queue's run of the `validation` subset); and a build under a tight limit.
- The seal of a spill file on a slow write device. A build takes each spill file out
  of `everygraph-io` to read it by positional reads, and under a bounded room that
  writes back what the file still holds and waits (ADR 0031, "Written pages"); a map
  kept the count and did not wait. The pairs of the Evidence are on one NVMe drive. A
  positional source that keeps its count without the wait is a box of
  #617 (written pages leftovers).
- The runs file of the dictionary's pass, read by spans from its last run back, at a
  smallest budget that makes many runs.
- A scan on the map where the device's read-ahead is above 128 KiB, or on more than 16
  threads; a kernel that reads lists at random other than k-core.
- The stop rule. That a reading every 100 ms comes before the kernel is an estimate:
  the two terms grow by 0.43 % of the bytes read, 1.3 MB between two readings at
  3 GB/s (arithmetic), inside the process's part.
- The footprint beyond the ledger on macOS: 2 to 22 MiB on the matrix cells, moving by
  15 MiB across rounds in one cell (the review of PR 739), with no cause yet.

## Consequences

- `everygraph_core::reserve` stays the one function. It takes what the plan maps and
  what it reads through the page cache, in place of the file's size; a build calls it
  too. Every plan document of a stream changes, so the baseline changes with that pull
  request (#851).
- P-21 holds the two statements and the table; promise 2 of DESIGN § 2 cites it.
- The validation matrix runs its cells of the planner's choice on a cold file, each
  with its tight-limit run, and cells that build. It and the no-OOM suite record the
  kernel's figures and compare none with a term
  (#851).
- The monitor gains the run facts (#566) and the stop rule (#296). A run looks at a stop
  between its chunks (`par.rs`); the cause of a stop is #1028's. The refusal's words need a
  preview (`CLAUDE.md` § 8).
- Not built: a term for a kind of the kernel's memory that killed no run; a check of
  one figure of the kernel against one term; a count of what readers outside a session
  leave; a constant per platform; a calibration; a monitor on macOS or Windows; a change
  of regime while a run goes; room for file pages in a plan's peak.
- A finding about memory is judged by decision 1 before it becomes a box: a holder of a
  fixed size below 1 MiB is not a finding.

## What would change our mind

- A run is killed at its budget or under its tight limit, and its record shows a kind
  of the kernel's memory that grows with the data: the kind is avoided where the way
  the engine reads or writes removes it (decision 4), else it gets a term, by an
  amendment. Where the kind does not grow with the data and the margin does not hold
  it, the fixed part changes, by an amendment.
- The kernel caps the page cache's index by the memory of the control group, at files
  16 to 200 times the limit, on the verified systems: the index's term becomes a share
  of the budget, and the read mode no longer moves the smallest budget (decision 7; a
  line of the polish list).
- A matrix run on another kernel, file system or page size finds a constant that is not
  a bound there: the constant becomes the largest measured, for every platform. If the
  systems then differ by more than the fixed part on common graphs, constants per
  system are considered again.
- The stop rule stops a run on a verified system, or its test shows a kill before the
  stop: the cause gets a term or the rule changes; a rule that stops runs that would
  have ended is removed.
- The matrix records runs on the map that read their file again and that a direct
  stream would have finished sooner: the change of regime at a pass boundary enters
  (a line of the polish list).
- An interleaved A/B shows that a direct stream on the most threads it fits on is no
  slower than the stream through the page cache on the threads that fit, with the
  edges in the page cache and on a slow drive: a stream then reads direct before its
  threads fall, at every budget, and threads still never fall as the budget grows.
- A scan on the map reads the pages of its lists more than once a pass at a budget
  that its plan names, on a system of P-21's table: the plan of a scan beside that
  little room is the stream, whose reads the engine sizes.
- The sum of fixed holders below 1 MiB passes the process's part in a cell of the
  no-OOM suite: the size in decision 1 falls.

## Closed by

#851 (`m` for a run and a build, the
measurement of decision 9, and the tight-limit run on the validation subset); #879 (the build cells of every validation
graph); #525 (the hard limit in the matrix's cells); #566 (the run facts); #1028 (the
cause of a stop); #1021 (a run that reads its file again says so); #296 (the stop rule). The
footprint on macOS is a line of the polish list.
