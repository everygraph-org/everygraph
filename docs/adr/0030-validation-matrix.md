# ADR 0030: every graph, every machine: a default enters only after the validation matrix

- **Status:** accepted
- **Open:** #525, views run beside their parent, sweeps of the fixed constants, more file
  systems and graphs
- **Open:** #434, the ways to use memory that a stream leaves, compared in the timing subset
- **Open:** #451, the official comparisons with the best known implementations
- **Open:** #114, graphs with more than 2^32 nodes

## Context

Everygraph is for every graph and every machine. A default that is chosen on a few social graphs
and one host is wrong elsewhere. A fixed target ("within 1.35 times") says nothing about a graph
that nobody measured.

## Decision

**A default, a constant or a rule of the planner enters the product only after it passes the
validation matrix.** There are no numeric targets: a result is judged by the guarantees, and by
a like-for-like comparison with the best known implementation.

| Axis | Values |
|---|---|
| Graph families | social and skewed; web in crawl order; road; bipartite; citation; natural weights; R-MAT with several skews; uniform random; lattice and path; many components; temporal multigraphs |
| Sizes | 10^3 to 10^9 edges, and more than 2^27 nodes |
| Budgets | from the smallest that fits to twice the need in memory |
| Machines | this host with fewer threads and less memory; a slow drive, made by a limit on the reads; free hosted runners: Linux on x86-64 and arm64, macOS, Windows |

**What every cell checks.**

- No run ends out of memory. Every refusal names a budget that works, and that budget then runs.
- A deterministic operation gives the same bits on every machine, budget, regime and thread
  count ([ADR 0014](0014-deterministic-by-default.md)).
- A plan that fits a budget fits every larger one, and reads no more bytes there. A view never
  needs more memory than its parent.

**The thresholds.** The guarantees are checked where they can break: at the budgets where the
plan changes. The sweep plans each operation at budgets 1 % apart, without a run, and finds each
change to the byte. Then each of these cells runs once:

| Cell | What it proves |
|---|---|
| One byte below each smallest budget that a plan knows | the refusal comes before any work and names that budget |
| Each change of regime, and the smallest budget of each regime when forced | the run stays within its budget where that is tightest |
| The planner's choice, again under a hard limit of its peak plus its reserve | the system holds no more for the process than the reserve says ([ADR 0035](0035-what-the-budget-covers.md)) |
| The regime below memory, forced, at the change into memory | the same with the largest buffers of a stream |
| Each other thread count, once | the same bits |
| The default budget, with another process that holds half the limit | the default leaves room for others |

**What the budget bounds** is the engine's memory, not the clean pages of a mapped graph file,
which the system drops when it needs them. So a cell compares with its budget the anonymous peak
of its control group on Linux, the peak footprint on macOS, and the peak commit charge on
Windows. It records the peak resident memory too.

**Cells that check a bound of memory start cold.** Linux charges a page of a file, and its entry
in the index of the page cache, to the group that reads it first. A run on a file that another
group read holds less, and proves less. So such a cell reads a private copy, dropped from the
page cache before the run.

**Iterations.** PageRank runs 2 iterations in a cell that checks guarantees and 20 in one that
is timed. Its memory does not depend on the count, and 2 run every stage.

**Cells at once.** A process starts only when its limit fits beside those of the running ones,
and two cells of one graph never run at once. Times are taken only from a run with one cell at a
time.

**The subsets** (`bench/matrix.toml`): `calibration`, on which a constant or a rule is chosen;
`validation`, on which it is judged; `communities`; `timing`, a grid of budgets on a quiet
machine; `runner`, for hosted runners and small machines; `scale`, above 2^27 nodes. A choice
names its calibration graphs before the run, and is checked on the others.

**Fixed constants.** A segment, a block, a window or a grain stays fixed only where the result
is flat across the matrix. Otherwise it comes from counts of the graph, or from rates measured
in the run.

**On hosted runners** the results are counts, peaks, bits, refusals and ratios inside one job.
An absolute time from a shared runner is never a result.

**A large regret, a step in time or a gap to the best known implementation** is a finding with a
cause and an issue. It is not a failed target, and it is not accepted in silence.

## Why

- **The thresholds suffice for memory.** The ledger never exceeds the budget. What it does not
  count depends mostly on the threads and the graph, so the margin is least where the estimate
  is closest to the budget, and that is at a threshold. A stream's buffers do grow with the
  budget, and the cell at the change into memory runs them at their largest. A full grid took
  about 16,000 processes for each machine shape, most of them repetitions of one plan.
- **Cold matters.** PageRank on com-friendster at its smallest budget was killed cold and passed
  warm.
- **Bits, peaks and refusals carry across machines, and times do not.** On five machines two
  operations gave one hash in every regime, and peaks within 0.1 MB; every estimate of time
  failed.
- **The footprint, not the resident memory, on macOS.** In 912 runs the footprint was within the
  budget in all, and the resident memory above it in 175, by the size of the mapped file.
- **Rules that are fitted on three graphs fail on others:** hence the two subsets.

All exploratory.

## Consequences

- The tools are `tools/matrix.py`, `everygraph-bench matrix cell|sweep|report` and
  `.github/workflows/matrix.yml`. `bench/README.md` says how a run goes; `docs/WORK.md` § 6 and
  `tools/longrun.sh` say when each subset runs.
- The criteria of an issue are guarantees and recorded comparisons, never a fixed ratio, size or
  time.
- Public numbers come from an idle machine, and name the family, the machine and the case.
- Machines with several sockets and real slow drives are not measured: they need hardware that
  the project does not have.

## What would change it

- A guarantee breaks between two thresholds: the budgets of that kind join the thresholds. An
  operation that fills all the room it is given would need cells between them.
- A rule passes on the calibration graphs and fails on most of the others: it is replaced by
  counts or measured rates, not fitted again.
- The matrix costs more than the free hours of the runners: the subset that runs often shrinks.
