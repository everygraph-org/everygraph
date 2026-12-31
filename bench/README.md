# Benchmarks

What Everygraph says about its speed and its memory is measured here, with
`everygraph-bench` (`crates/everygraph-bench`). This page is the protocol, the form of the
specs and of the results, and the rules of the validation matrix. The rules for a number in
a document or an issue are in [CONTRIBUTING.md](../CONTRIBUTING.md#numbers).

| Path | What | In git |
|---|---|---|
| `specs/*.toml` | What to run, on what, under which limits | yes |
| `matrix.toml` | The subsets, machine shapes and graphs of [the validation matrix](#the-validation-matrix) | yes |
| `results/` | The rows of official runs, and the exploratory rows that a document or an issue cites ([results/README.md](results/README.md)) | yes |
| `exploratory/` | The rows of the other runs | no |
| `runners/` | A `uv` project, locked, that runs one task of one other tool | yes, without `.venv/` |
| `references/` | What the `references` spec builds and runs ([references/README.md](references/README.md)) | yes |

The **work directory** holds builds, decompressed inputs, private copies and logs: tens of
gigabytes after the specs that use Friendster. It is `--work`, else
`$EVERYGRAPH_BENCH_WORK`, else `$EVERYGRAPH_SCRATCH/bench-work`, else `bench/work/`, which
git ignores. It must be on a disk: on tmpfs its files would sit in memory outside every
limit and could not be evicted, so the harness refuses it. `everygraph-bench clean` deletes
it, and only a directory that the harness marked as its own (`--spec NAME` for the part of
one spec, `--dry-run` for the size).

## Running

```sh
everygraph-bench check                       # every spec parses and passes the lint; list the cases
everygraph-bench check references --commands # the commands of a spec, for this machine
everygraph-bench selftest                    # on an idle machine, before official runs
everygraph-bench run views --only identity --repetitions 1   # exploratory
everygraph-bench run references --official   # an official run
everygraph-bench report bench/results/references/*.jsonl --json chart.json
everygraph-bench run SPEC --interleave --seed 1 --compare-by build=main   # an A/B: the gate
everygraph-bench report ROWS.jsonl --compare build=main --delta 0.01      # the gate on rows
everygraph-bench clean
```

`--data`, else `$EVERYGRAPH_DATA`, is the data root. Progress goes to standard error, the
report to standard output. The exit status is 0; 1 for a failure, a row that did not
complete, a reference that is off or unchecked, a verdict *slower* or *not comparable*, or a
failed self-test; 2 for a wrong command line; 3 when a run refuses to start.

**The out-of-core lint.** `check` fails a case whose memory limit is below the size of its
dataset unless it is cold (`cache = "cold"`): when it is warm, the page cache may hold the
data, nothing is read from storage, and the case is not out of core. A benchmark that is
right when it is warm says why in `warm_ok` (it reads with `O_DIRECT`, or reads other files
than its dataset). For a dataset that is not on the machine, the lint uses the size that the
registry implies, so it also runs in CI. A dataset in the work directory is checked after
the preparation steps, which make it.

## Inputs

A spec reads a graph file, `<data>/<dataset>/<dataset>.eg`, which `everygraph ingest` makes
with the options of `matrix.toml`, or the raw CSR that the harness writes from one with the
product's reader. A tool that needs another format converts the export
(`runners/run.py convert`), so every tool starts from the same adjacency.

```sh
everygraph-bench export lj orkut     # <data>/export/lj, <data>/export/orkut
```

An export is a directory: `offsets.u64` (n + 1 little-endian u64), `targets.u32` (the lists,
each strictly increasing, without self-loops) and `meta.json`, written last. `meta.json`
holds `format = "everygraph-bench-csr"`, `n`, `entries`, `directed`, `symmetric`, the lists,
the self-loops and isolated nodes that were dropped, and `adjacency_sha256`, a digest of the
adjacency of the graph file. The node ids are those of the graph file. An export of the same
adjacency is kept, another one is replaced. A name stands for one graph file and one choice
of lists (`NAMED` in `crates/everygraph-bench/src/export.rs`):

| Lists | Exports |
|---|---|
| Out-lists, which are symmetric for an undirected graph | `lj`, `orkut`, `friendster`, `roadnet-ca`, `forest-20`, `rmat-20-a570`, `europe-osm`; `twitter-dir` (twitter-2010), `web-google-out`, `sx-stackoverflow-out` |
| In-lists | `twitter-dir-in` (twitter-2010) |
| The union of out- and in-lists | `twitter-sym` (twitter-2010), `sk-2005-sym`, `web-google`; `uk-2005`, without the nodes that have no entry (the others keep their order) |

A spec that reads an export makes it in its first preparation step:
`{everygraph_bench} --data {data} export NAME…`.

## Official measurements

A run is exploratory unless `--official` is given. An official run comes before a number
goes into the documentation, a paper or a release. Official runs happen
once per milestone, in one planned window, one at a time, on an idle machine.

An official run does this, in this order:

1. It takes the lock `/run/user/<uid>/everygraph-bench-official.lock`, the only one of the
   harness, and does not wait for it. A second official run, also one that a benchmark
   command starts, stops at once with exit status 3 and names the holder: a nested run that
   waits would never end. The kernel releases the lock however the holder ends. Builds with
   the feature `test-hooks`, which only the tests of the crate enable, can use another path.
2. It refuses a working tree with uncommitted changes (`--allow-dirty` allows them, and
   every row then says `dirty`). It refuses a spec that is not in git or differs from its
   version at `HEAD`, whatever the options say.
3. It refuses a `--max-load` above that of the spec: the option can make the check
   stricter, never looser.
4. It refuses to start when the 1-minute load average is above the threshold (1.0 unless the
   spec says another), or when the available memory is below what the run needs: its largest
   memory limit, or `min_mem_available` of the spec. Each row records the thresholds and the
   readings.
5. It writes its rows to `results/`, to be committed.

An exploratory run skips the five and writes to `exploratory/`. Its rows hold the same
readings, and its report says not to quote them.

**On a shared machine or a free runner,** the results are counts, memory peaks, result
hashes, refusals, ratios between cases that one run interleaves, and rates that the run
measured. An absolute time from there is never a result.

**A search from a node** (breadth-first search, shortest paths) uses at least 16 sources
drawn from a seed that is written down before the run: on one graph, three sources gave the
opposite answer to 16.

## Protocol

### Every repetition

Before each repetition the harness empties the work directory of the case and calls `sync`,
since the write-back of an earlier ingest would otherwise run during the next measurement.
It then waits through a settle window (1 s, `settle`), in which it counts the cores that
other processes keep busy (`/proc/stat`) and the storage traffic of the machine
(`/proc/diskstats`, physical devices only). The command runs as

```
systemd-run --user --scope -p MemoryMax=<limit + 64 MiB> -p MemorySwapMax=0 \
    -p OOMPolicy=continue -p Delegate=yes \
    -- everygraph-bench measure --memory-max-bytes <limit> --report … -- <command>
```

With another `OOMPolicy`, systemd would stop the whole scope when the kernel kills one of
its processes, and nothing would record the kill. A run shorter than 1 s gets a second
settle window after it, since nothing can be measured during it.

**Every run has a hard memory limit.** A benchmark without `memory_limit` is an error, and
the limit that the kernel applied is recorded beside the one asked for. `measure` is the
first process of the scope. It makes two control groups: `run`, with the limit and no swap,
for the command, and `helper`, for itself, with the 64 MiB above the limit. The helper has
its own group because the memory of a killed command is freed after the kill, and in one
group the helper could be the next victim, which loses the report.

`measure` samples `memory.stat` of `run` every 20 ms. When the command ends it reads, from
that group, `memory.peak` (the exact peak of anonymous, file and kernel memory),
`memory.events` (limit hits and kills) and `cpu.stat`, and from its own `/proc/self/io` the
bytes that the command and its descendants read and wrote. The peaks of anonymous and file
memory are kept apart, because the pages of a mapped graph count as resident but the kernel
can take them back. They are sampled, so a spike shorter than the interval can be missed;
`memory.peak` cannot miss one. `--readings FILE` also writes, at each sample, what the
memory monitor of the product reads of the group (`everygraph_io::Reading`), one JSON line
each.

The bytes of a process are added to `/proc/self/io` only when its parent reaps it. So
`measure` makes itself the reaper of orphans (`PR_SET_CHILD_SUBREAPER`) and reaps every one
before it reads the counters. When it cannot, `io.unknown` in the row says why, and the byte
counts are a lower bound and no metric. The `io.stat` of the group would avoid this, but
systemd does not delegate the io controller to user scopes.

**Processes left behind.** When the command exits, any other process still in `run` is
killed by its id, and the row lists it: its status is `left_processes`, not `ok`, because
such a process would have disturbed the next case.

**Others while it ran.** For a run of 1 s or more, the user time of the machine less that of
`run` gives the cores that others used, and the storage traffic of the machine less that of
the run gives theirs. Only user time counts, because the kernel's work for the run
(write-back, reclaim) is charged outside the scope. `everygraph-bench selftest` checks this
accounting: a busy loop on every processor must find others at 0.25 cores or less, and a
synced write of 1 GiB must find their traffic at 10 MB/s or less.

**Disturbed rows.** In an official run, a repetition is `disturbed` when, in a settle window
beside it or while it ran, others kept more than 0.5 cores busy
(`disturbed_above_cores`) or moved more than 50 MB/s (`disturbed_above_io_mb_s`). The row
says which reading crossed which threshold. It is kept, listed, and left out of every
summary.

### Warm and cold cache

A warm case runs once untimed first (`warmup`, 1 by default). A warm-up that fails ends the
case: its row has the whole measurement, `repetition` 0 and the number of the warm-up, and
never counts.

A cold case (`cache = "cold"`) reads a private copy of its dataset under `work/copies/`,
made by reading and writing, not by `copy_file_range`, which may share blocks. The copy is
private because a page that another process maps cannot be evicted. Before each repetition
the copy is synced and evicted (`posix_fadvise(POSIX_FADV_DONTNEED)`); `fincore` must then
find at most 1 % of it in memory, or the repetition does not run and its row says
`not_cold`. There are at least two copies (`cold_copies`), and consecutive repetitions take
them in turn, also across cases and runs: a drive that reads the same blocks twice in a row
answers from its own cache. Nothing needs `sudo` or `drop_caches`. A cold dataset on tmpfs
is refused.

**Cases that write much.** A solid-state drive writes its first gigabytes after an idle
spell much faster than the rest: about 5 GB/s for the first 10 GB, then 1.5 GB/s, on the
machine of the [findings](../docs/FINDINGS.md#the-machine-and-the-graphs). A case that
writes tens of gigabytes has a warm-up, so that every repetition starts from the same state
of the drive.

### Order of the cases

By default the repetitions of a case run back to back, in the order of the spec.
`--interleave [--seed S]` runs in rounds: round *r* runs once every case that has at least
*r* repetitions. Odd rounds take a new random order from the seed, and each even round
reverses the one before it, so two cases run A B B A or B A A B and a slow drift weighs on
both alike. Each row records `seed`, `round` and `position`. The warm-ups of a case run just
before its first repetition. A spec with cold cases must allow it with `interleave = true`,
since the order changes the state of the drive; `interleave = false` forbids it.

Interleave every comparison of two variants: put the two binaries or settings in a matrix
variable, and add `--compare-by VAR=BASELINE` for the verdicts of
[the gate](#the-regression-gate).

### Repetitions and intervals

The report gives each median with an exact rank interval `[x(j), x(n+1-j)]`, at the largest
`j` whose confidence `1 - 2 P(Binomial(n, 1/2) < j)` is at least 95 % (Le Boudec, 2010,
Theorem 2.1). It holds for any continuous distribution. Below 6 repetitions no interval
reaches 95 %: the report then shows `[min, max]`, its confidence (75 % for 3) and "no 95%
interval". So the default is 6 repetitions.

The column `n for ±2%` (`--target` changes it) estimates how many repetitions put the 95 %
interval within 2 % of the median: `(1.96 · sqrt(π/2) · σ / (h · median))²`, with σ = 1.4826
× the median absolute deviation, and at least 6. It assumes normal samples;
`tests/all/stats.rs` checks the three statistics on normal, lognormal and exponential ones.

### What a row ran

A row records the SHA-256 and the path of the spec, the SHA-256 of each binary that the spec
declares and of the program of the command, and a digest of the listing of its dataset
(path, size and time of every file). Equal digests mean the same files, without hashing
gigabytes.

**A stop** (rule C-4 of the [ux contract](../docs/ux-contract.md)). `interrupt = { after =
"1s" }` sends SIGINT, or `TERM`, to every process of the run after the delay, and records
the time to the exit as `stop_seconds`. The stop is clean only with exit status 128 plus the
signal (`expect_exit` changes it); any other end makes the row `failed`.

**A plan against its run** (rules P-7 and P-9). A benchmark with `plan = {}` reads the object
`estimate` of the last JSON line of the command: `peak_memory_bytes`, `scratch_bytes` and
`output_bytes`, each with `value`, `low`, `high` and `basis`. It records the actual of each
(by default `memory.peak` and the metrics of the same names), the relative error
`(actual − value) / actual`, the absolute one, and whether the actual is in the interval;
the report gives the share of rows inside. No spec uses `plan` or `interrupt`: the tests of
the crate do.

## Spec format

A spec is `specs/<name>.toml`, and `name` equals the name of the file.

```toml
schema = 1
name = "demo"
description = "what it measures"
reference = "the issue or the document that uses it"   # optional
interleave = true          # optional: allow --interleave with cold cases; false forbids it
binaries = ["{bench}"]     # hashed into every row (top-level keys come before tables)

[defaults]                 # inherited by every benchmark
memory_limit = "8G"        # required here or in each benchmark; systemd syntax, 1024-based
repetitions = 6            # default 6: the fewest with a 95 % median interval
warmup = 1                 # default 1 for warm cache, 0 for cold
cache = "warm"             # or "cold"
cold_copies = 2
threads = [32]             # each count makes a case
timeout = "10m"
settle = "1s"
sample_interval = "20ms"
clean_work = true

[gate]                     # official runs
max_load = 1.0
disturbed_above_cores = 0.5
disturbed_above_io_mb_s = 50
min_mem_available = "16G"  # default: the largest memory limit selected

[vars]                     # placeholders for every command
bench = "{repo}/target/release/examples/view_bench"

[[prepare]]                # untimed, before the benchmarks, under a memory limit
name = "build"
cwd = "{repo}"
command = ["cargo", "build", "--release", "--offline", "--locked", "-p", "everygraph-query", "--example", "view_bench"]
creates = "{work}/x"       # skipped when it exists
needed_by = ["k"]          # skipped unless a selected case belongs to these benchmarks

[[benchmark]]
name = "k"
group = "kernels"          # one table of the report per group
dataset_path = "export/orkut" # under the data root, or absolute, or "{work}/…"; or dataset = "<registry name>"
matrix = { algo = ["pr32", "wcc"] }          # cartesian product, with threads
exclude = [{ algo = "wcc", threads = 1 }]
memory_limit = "8G"        # limits and dataset names may use matrix values
command = ["{bench}", "run", "--graph", "{dataset}", "--kernel", "{algo}", "--threads", "{threads}"]
# or: shell = "…"  (run with sh -c)
cwd = "{case_work}"        # the default
env = { OMP_NUM_THREADS = "{threads}" }
conditions = { graph = "orkut", precision = "integer" }   # printed with every number
when = [{ match = { algo = "pr32" }, conditions = { precision = "f32" } }]
metric = [
  { name = "seconds", json = "/seconds_all", reduce = "median", unit = "s" },  # JSON pointer, last JSON line of stdout
  { name = "seconds_min", json = "/seconds_all", reduce = "min", unit = "s" },
  { name = "load_seconds", json = "/load_seconds", unit = "s" },
  { name = "rss", json = "/peak_rss_gb", scale = 1073741824, unit = "B" },
  { name = "ms", regex = 'took ([0-9.]+) ms', from = "stderr", optional = true },
]
primary = "seconds"        # default: the first metric
reference = [{ match = { algo = "pr32", threads = 32 }, metric = "seconds", value = 0.38, tolerance = 0.10, source = "…" }]   # or max = 2.0
interrupt = { after = "1s", signal = "INT" }               # expect_exit defaults to 130
plan = { estimate = "/estimate", actual = { peak_memory_bytes = "anon_peak_bytes" } }
runner = "networkit"       # a comparison runner: it must record what ran, below
record_json = { tool = "/tool", version = "/version", algorithm = "/algorithm", options = "/options" }
# or record = { tool = "GVE-Leiden", … }  (literal templates, for tools that print no JSON)
binaries = ["{repo}/bench/runners/run.py"]
unavailable = "why it cannot run here"   # recorded as a skipped row, never dropped
warm_ok = "why warm is right"            # silences the out-of-core lint
```

**Placeholders:** `{repo}`, `{data}`, `{work}`, `{spec}` and `{everygraph_bench}` (the
harness itself) everywhere; in a benchmark also `{case_work}`, `{dataset}` (the resolved
path; the private copy when it is cold), `{threads}`, `{rep}`, `{benchmark}` and the matrix
keys. `{{` and `}}` are literal braces. The patterns of a metric are not templates.

**Metrics of every row:** `wall_seconds`, `user_seconds`, `system_seconds`, `cpu_seconds`,
`gib_seconds` (the memory of the group integrated over the run: how much was held and for
how long), `memory_peak_bytes`, `anon_peak_bytes`, `file_peak_bytes`, `pgmajfault`,
`refaults` (pages read again after their eviction), `read_bytes`, `write_bytes`, and
`stop_seconds` for an interrupted run.

**Levels.** A row is one process. A program that times its work several times in one process
prints every iteration as an array (`seconds_all`), and the spec reduces it: `reduce =
"median"` for the metric, `reduce = "min"` for a second one, `seconds_min`. Each metric has
a level, which the row records and the report names in every column: `per process` or
`<reduce> of iterations`. `check` refuses a best-of metric whose name does not say so, and
no spec reads a best-of number that the program computed.

## Rows

One JSON object per line, one line per repetition, written as each finishes
(`harness::row::Row`; `schema` is 1). A field that an older row lacks is read with a default
that means what the older row meant.

- *Identity:* `run_id`, `spec`, `spec_sha256`, `spec_path`, `official`, `case`,
  `benchmark`, `group`, `vars`, `runner`, `repetition`, `repetitions`, `warmup` (the number
  of the failed warm-up, else `null`), `seed`, `round`, `position` (of an interleaved run,
  else `null`), `started_at`.
- *Outcome:* `status` (`ok`, `failed`, `timeout`, `oom`, `not_cold`, `left_processes`,
  `unavailable`, `harness_error`) and `error`.
- *Where:* `machine` (processor, cores, threads, memory, kernel, governors, boost,
  transparent huge pages, and an `id` hashed from the hardware), `git` (`revision`,
  `dirty`), `gate` (official runs: the lock, the thresholds, the readings).
- *What:* `command`, `wrapper` (the `systemd-run` and `measure` prefix), `binaries`, `cwd`,
  `env`, `dataset` (name, path, bytes, digest of the listing), `conditions`, `threads`,
  `memory_limit_bytes`, `cache` (mode, copy, bytes in memory after the eviction), `recorded`
  (what a runner says it ran).
- *The machine around it:* `load_start`, `load_end`, `mem_available_start_bytes`,
  `disturbance` (the readings before, during and after, the thresholds, the reasons and the
  verdict).
- *Measured:* `time`, `io` (`read`, `written`, `unknown`), `memory` (the limits applied,
  `peak_bytes`, `anon_peak_bytes`, `file_peak_bytes`, the samples, `gib_seconds`), `oom`
  (`max_events`, `oom_events`, `oom_kills`), `exit` (code, signal, timed out), `stop`,
  `left_processes`.
- *Read from the output:* `metrics`, `units`, `levels` (`"process"` or `{"iterations":
  "<reduce>"}`), `primary`, `references`.
- *A plan:* `estimate`, `actual`, `estimate_error`.

## Report

`everygraph-bench report FILES…` prints, per run, a head (official or exploratory, machine,
revision) and one table per group. A case has its conditions, threads, memory limit and
cache state, how many repetitions count and why the others do not, the confidence of its
intervals, the repetitions that ±2 % needs, then each metric as `median [low, high]` under a
head that names its level. `cpu_seconds` and `gib_seconds` are always there. Then come the
benchmarks that did not run, with their reasons, the rows that did not complete, the share
of estimates inside their intervals, and the references: `k within, j off, m unchecked`. A
reference whose case has no counted repetition is unchecked, never a pass. `--json FILE`
writes the same numbers as series for a chart.

## The regression gate

`run SPEC --interleave --compare-by VAR=BASE`, or `report ROWS --compare VAR=BASE` on the
rows of such a run, compares the cases with `VAR = BASE` with the cases that differ from
them only in `VAR`: two builds, or two settings. Both are always of one run. A number of
another run is no baseline, because the run itself is a source of variance: a threshold
fitted to one run of two equal builds raised an alarm on 47 % of the unchanged cases of
other runs.

- **Paired rounds.** Each round measured both sides once, so it gives one ratio of the
  primary metric, case over baseline (Bulej et al., "Duet benchmarking", 2020). A round in
  which one side did not count leaves the pair.
- **The interval** is the exact rank interval of the median of those ratios. Its level is
  shared over the pairs of the comparison (`1 - 0.05 / pairs` each), so the whole comparison
  holds with 95 %.
- **The verdict** uses δ, the change that matters (`--delta`, 1 % by default), which is
  chosen and not fitted to noise. *Slower*: the whole interval is above `1 + δ`. *Faster*:
  it is below `1 - δ`. Else *no detectable change*. So a change of at most δ gives a verdict
  in at most 5 % of the runs, whatever the number of rounds. *Not comparable*: the rounds
  are too few for the level of the pair, and the report names how many it needs (6 for one
  pair, 10 for 15 pairs).

The exit status is 1 when a pair is slower or not comparable. `tests/all/compare.rs` checks
the rule on simulated runs with drift and outliers (15 pairs, 20 rounds): no verdict on a
change of 0 or δ in at least 95 % of the runs, a change of 5 % found in at least 75 % of the
pairs, and one of 10 % in at least 99 %.

**Pooled code layouts** (`--pool VAR`). The place of the functions in a binary changes its
speed, in every round alike: with one source linked in another order, PageRank on an R-MAT
graph was 3.3 % slower, interval [1.018, 1.044] (exploratory, `gate.yml` run 47530956445).
More rounds only narrow the interval around that bias. So the gate links each build in 4
layouts (`--shuffle-sections` of lld, seeds 1 to 4). The cases that differ only in `VAR`
form one pair with the ratios of all of them, and a verdict needs every layout beyond δ
(Mytkowicz et al., ASPLOS 2009).

**The gate on `dev`.** `specs/gate.toml` runs a base revision (`EVERYGRAPH_GATE_BASE`,
`origin/dev` by default) against the working tree, through `everygraph-bench matrix cell`,
which runs the planner and the engine of the product. It has 4 graphs (social, web, road,
R-MAT) × PageRank, components and core numbers, the triangles of two of them and the strong
components of the web graph, on 4 threads, in 4 layouts of each build × 5 rounds. A case that
the base cannot run yet compares the head with itself. The workflow `gate.yml` runs it in the
nightly and weekly runs of `ci.yml`: `dev` against the last commit that passed, on one free
runner. A cost that a decision accepted has a line in `gate-accepted.txt`, with its cause and
its commit, which is the base from then on. When a download of a graph fails, the gate says so
and does not run. Only its verdicts are results, not its times. With
`EVERYGRAPH_GATE_BASE=HEAD` both builds are of one source, and the gate must find nothing.

## The check of growth

`everygraph-bench growth` finds an operation whose work grows faster than the graph. It
counts the user instructions of the whole call, `everygraph run`, over four sizes of three
families: R-MAT, planted groups and a long chain. The exponent is the slope of the logarithm
of the instructions over that of the edges, and 1 is work in proportion to the graph. What
the same call costs on a graph of one edge is taken off first.

- **The operations are those of the registry,** each at its defaults, and the build of the
  graph. `growth.toml` has the graphs and the limit of each exponent. A new operation without
  a limit is an error, which a test of the crate finds in the pull request that declares it.
- **A call has one thread,** and the least of five counts is taken when it is short: a thread
  that waits for another adds to the count. From run to run, on a busy machine, an exponent
  then moves by at most 0.016 (components), and most by 0.001 or less. With 8 or 16 threads
  (`--threads`) it differs by up to 0.021.
- **A call that needs more than `cpu_seconds`** counts as one that does not end, and is red.
- **A defect that an open issue holds** is a `[[known]]` case: the check names the issue and
  is not red for it. When the case is within its limit, the check is red until the entry is
  removed.
- **It needs the counter of the processor** (`perf stat -e instructions:u`). A machine without
  one, as most hosted runners, is an error and never a pass. So the long-run queue of the
  maintainer's machine runs it (`tools/longrun.sh`).

## The validation matrix

A default, a constant or a planner rule enters the product only after it passes the matrix
([ADR 0030](../docs/adr/0030-validation-matrix.md)): graph families × sizes × budgets ×
machine shapes × operations.

| Axis | Values |
|---|---|
| Graph families | social and skewed (lj, orkut, twitter-sym, Friendster); web in crawl order (web-google, uk-2005, the WDC 2012 host graph); road (roadNet-CA, europe-osm); bipartite; citation, nearly acyclic (cit-Patents, OpenAlex); natural weights (an OpenStreetMap extract); Kronecker and R-MAT with several skews; uniform random; lattice and path; many components with none giant; temporal multigraphs |
| Sizes | 10^3 to 10^5 edges, 10^6 to 10^7, 10^8, 10^9; above 2^27 nodes; above 2^32 nodes when the format has 64-bit ids (#114) |
| Budgets | from the smallest that works to twice the in-memory need: 1 % apart for estimates, which cost no run; runs on both sides of each change of plan; 2, 4, 8 and 16 GiB |
| Machine shapes | [below](#machine-shapes) |

**The rules of a choice:**

- Name the calibration graphs before the run and judge the choice on the others. A model
  fitted on three graphs failed on the next ones.
- A fixed constant (a segment, a block, a window, a grain) is right only where the result is
  flat across the matrix. Else the value comes from counts, or from rates that the run
  measures.

**What a cell checks and records:**

- *Guarantees, in every cell:* no kill for memory; a refusal names a budget that is
  enough, the smallest where its plan knows it, and that budget then works; the same bits for
  a deterministic operation on every machine, budget and thread count; estimates of memory
  that never grow with the budget; a view never needs more than its parent.
- *Comparisons, in the timed cells:* the time of the chosen plan over the best alternative
  (the regret), the steps between neighbouring budgets, and the gap to the best known
  implementation. There is no numeric target. A large regret, a step or a gap is a finding
  with an issue and a named cause.

```sh
python3 -I tools/matrix.py run validation --jobs 8 --limit 32G  # the guarantees at the thresholds
python3 -I tools/matrix.py run calibration --limit 16G       # one subset on this machine
python3 -I tools/matrix.py run runner --ingest --only web-google
python3 -I tools/matrix.py run validation --cell "host com-orkut pagerank t=1 plan 3000000000"  # one cell
python3 -I tools/matrix.py laptop                            # build, fetch, ingest, run `runner`, report
everygraph-bench matrix report ROWS.jsonl… [--references bench/results/references/*.jsonl] [--matrix bench/matrix.toml]
```

### Subsets

`matrix.toml` holds them. A graph moves between `calibration` and `validation` only with a
reason in the commit.

| Subset | What it is for |
|---|---|
| `runner` | The small graphs, for the free runners, a laptop and CI |
| `calibration` | What a constant or a rule is fitted on |
| `validation` | Where it is judged: the guarantees at the thresholds of the planner, one run per cell, and the build of each graph. A milestone closes on it |
| `communities` | The guarantees of an operation that takes its plan at a checkpoint |
| `default` | What the default budget leaves to the rest of the machine. It takes the free memory of the machine that it runs on, so it runs by hand, on a machine with no other work |
| `timing` | The regret and the steps, on a quiet machine |
| `scale` | Generated graphs of 2^29 node ids, 10 to 80 GB of text each |

### Machine shapes

| Shape | What it is |
|---|---|
| `host` | The machine as it is |
| `laptop` | The machine with fewer threads, a `CPUQuota` and a smaller largest budget |
| `slow-drive` | The data part of a streamed plan is read through a rate limiter (`matrix::throttle`), which counts the bytes and lets them through no faster than the rate, all threads together |
| The free runners | x86-64 and arm64 Linux, macOS on arm64 with 16 KiB pages, and Windows (`.github/workflows/matrix.yml`) |
| A laptop | `tools/matrix.py laptop`, one command |

The limiter does not slow mapped reads: a page fault cannot be slowed without a copy of the
file in memory, which the budget would count. So every cell of `slow-drive` starts cold, and
a mapped read has the speed of the drive itself. A machine with many cores, several memory
nodes or several drives is not in the matrix.

### A run

`tools/matrix.py` needs only the standard library of Python and runs on Linux, macOS and
Windows. For each graph, operation, thread cap and machine shape of the subset:

1. **The sweep.** `everygraph-bench matrix sweep` plans the operation at budgets 1 % apart,
   from the smallest that fits to twice the in-memory need, and runs nothing. It plans each
   budget as a process limited to that budget would. It checks that the smallest budget fits
   and one byte less does not, for the chosen plan and for each regime forced (an operation
   that takes its plan at a checkpoint names there the most that it can need, and can run in
   less); that a plan that fits still fits at a larger budget; that no estimated peak is
   above its budget; that the bytes to read do not grow with the budget; and that two views
   of the graph need no larger smallest budget and fit wherever the graph fits. It finds
   each change of regime or thread count to the byte.
2. **The thresholds** are the budgets where the guarantees can break (ADR 0030): the
   smallest budget of the chosen plan and of each regime forced; for each regime that the
   chosen plan changes to, the change on the fewest threads and on the most; and, at the
   change into memory on the most threads, both regimes forced. The sweep checks that the
   plan at each is the one it names and that one byte below it is another. A thread count
   that falls as the budget grows is a finding.
3. **A subset of kind `thresholds`** runs one process per cell, each once: one byte below
   each smallest budget that a plan knows, where a refusal must name it; at each threshold, where the run must
   complete; each other thread count once at the largest threshold of the first; and one
   cell at the default budget. PageRank runs 2 iterations, since its memory does not depend
   on their number. Nothing is timed. A cell above `--limit` is a `skipped` row, which the
   report counts.
4. **A subset of kind `grid`** measures one byte below the smallest budget, the thresholds
   of the chosen plan, the in-memory need and twice it, points spaced evenly in ratio
   between them up to the count of the subset, and its fixed budgets. At each, it runs the
   plan of the planner and, with `forced`, every regime forced, in rounds whose order
   alternates. PageRank runs 20 iterations. Each run is a process, which plans and runs the
   operation as the Python package does, `repetitions` times, each timed and hashed. It
   never serves or keeps a stored result.
5. **The cell at the default budget** runs the default of the planner while another process
   holds a share of the limit (`default` of the subset).
6. **The operation `build`** runs `everygraph ingest` on the registry file of the graph, or
   on what `datasets/to_edge_list.py` writes of it, with the options of `[graphs.NAME]`,
   under a limit equal to its budget, with its input out of the page cache. A refusal of a
   build names the least it needs, not a smallest budget, so a bisection of runs finds the
   smallest budget that the build accepts, within 1 %. Each run is a row. A graph that the
   run cannot build says why (`unbuilt`) in a `skipped` row. `communities-fast` runs
   `everygraph communities --fast` and finds its smallest budget in the same way.
7. **A subset of kind `default`** shows what happens when a run uses all of its default
   budget. No run of the product does that by chance, so a stand-in does it: beside another
   process, which holds a share of the memory (`held`), it takes the default budget of
   `everygraph explain`, and as much as leaves each figure of `left`, in rising order, for
   4 seconds at each. What both hold is noise, because a system compresses memory of one
   value to nothing. A row (`kind` `default`) has, at each level, what the system says is
   available and what it has swapped out since it booted (`beside.start` has the same at
   the start of the run); and of the other process, what it held, what of it stayed in
   memory, and what came back from the drive when it read all of it again. With
   `--whole-machine` the two take the memory of the machine; without it, that of a limit
   (`limits`), on Windows. On Linux the limit is full to its last MiB instead, with swap
   and without, while the other process grows (`grow`): beside a stand-in and beside a
   build (`crowd`), each with all that the limit leaves and with that less a reserve
   (`less`). The product then runs each operation at its default, beside a process that
   leaves about what the operation needs (`leave`), and at multiples (`times`) of its
   smallest budget under a hard limit equal to its budget. The report judges the last kind
   of row alone.

`--cell "NAME"` runs one cell alone, by the name that the report prints
(`[MACHINE] SHAPE GRAPH OP t=THREADS READ BUDGET [ROLE]`), then the report: a finding is
reproduced without the rest of the subset.

### Cells at once

`--jobs N` (1 by default) runs up to N lanes at once, the largest files first. A lane is one
graph on one machine shape, and runs one process at a time, in order. A process starts only
when its budget, `--slack` and the 64 MiB of `measure` fit in `--limit` beside those of the
running ones. A cell at the default budget has the whole limit, so it runs alone. So no two
processes compete for memory, and each runs as it would alone. `--limit` is by default the
free memory at the start less a sixteenth of it (at least 1 GiB), which is for the tool, the
sweeps and the system. Two cold cells of one file never run at once, since one would evict
the pages that the other reads. Cells at once share the cores and the drive, so their times
compare nothing: a timed subset runs with `--jobs 1`, and the report times no other rows.

### Cold and warm cells

On Linux each lane makes a private copy of its graph file under `--work` and deletes it
after its last cell. A run locks `--work`, removes the copies that a stopped run left, and
removes its own when it is stopped. A copy that cannot be made is a `skipped` row.

A cell that checks a memory bound on the edges it reads starts cold on that copy: the choice
of the planner at each threshold on the first thread count, with its tight-limit run; the
mapped and the streamed regime forced there; every cell at the smallest budget of a grid but
the in-memory regime forced; and every cell of `slow-drive`. The cell drops the file from
the page cache before it opens it, because the planner reads what is cached, and again
before each further run, and records how much stayed. So its own control group reads each
page first and pays for the index that the kernel keeps of it. A run that did not start with
at most 1 % of the file cached is a broken check.

The other cells read the graph's own file as the page cache holds it, and say `cold: false`:
a refusal, which reads no edges; the in-memory regime forced; the other thread counts; the
cell at the default budget; and the larger budgets of a grid. Where the system cannot drop a
file (not Linux), every cell is warm.

### The tight-limit run

A cell runs under a hard limit equal to its budget, and the budget can be above what the
cell holds, because an estimate counts the holders at their most. So a missing part of the
reserve could stay hidden. On Linux a cold cell of the planner's choice therefore runs a
second time (role `tight`) at the same budget, under a limit equal to its peak plus the
reserve of its plan (ADR 0035). The regime, the threads and the read mode of the first run
are forced. What the system holds for the process beyond the reserve has no room there, and
the kernel kills the run, whatever kernel structure it is.

The peak is the larger of the sampled anonymous peak and the ledger's own, since a short run
ends between two samples. The report computes the limit again from the row of the first run
and does not trust the tool for it. A build has no such run: its command refuses a budget
above the limit of its group, and the bisection puts the budget within 1 % of the least.

### The peak of a process

| System | Hard limit | The peak that the budget covers |
|---|---|---|
| Linux, with `systemd-run --user` | `MemoryMax` = the budget (plus `--slack`, 0 by default), through `everygraph-bench measure` | the anonymous peak of the control group |
| macOS | none | the peak footprint (`proc_pid_rusage`) |
| Windows | a job object whose limit on the commit charge is the budget (plus `--slack`) | the peak commit charge (`GetProcessMemoryInfo`) |

Where the parent measured no peak, the report uses the one that the cell read of itself
(`everygraph_io::process_peak`).

On Linux the row also has `memory.peak` with its parts, and the peaks of the kernel's
memory, of the page tables and of the reclaimable slab. The cell adds the peak of its
ledger, the estimate of its plan, the reserve and its terms, its own readings of its control
group, and the system it ran on: the kernel, the file systems of its data and scratch, the
page size, the version of control groups, its hard limit, and whether it was alone there. In
a `thresholds` subset it also samples the freed blocks that the allocator of pages keeps. The
kernel's figures are for the reader of a failed run: the report checks none of them.

### The rows of a run

One JSON object per line, in `exploratory/matrix/` unless `--out` says otherwise:

- `kind`: `sweep`, `cell`, `default`, `skipped` or `absent`;
- `machine`: an id hashed from the host name, the processor and the memory; the system, the
  architecture, the page size, the shape;
- `matrix`: the subset and its kind, the shape, graph, family, operation, iterations, `jobs`,
  thread cap, read mode, budget, whether the budget bounds the process and whether the cell
  is cold; in a `thresholds` subset also the threshold, what the cell must do there
  (`refused` or `runs`) and the plan that the sweep found;
- `role`: `chosen`, `forced:<regime>`, `default` or `tight`; and `round`;
- `cell` or `sweep`: what the command printed;
- `beside`, in a row of kind `default`: the other process;
- `process`: the peak and its kind, the kills, the exit.

### The report of a run

`everygraph-bench matrix report` reads the rows of one machine or of several and prints:

- **Every cell** with its status, regime, threads, budget, hard limit, estimate, peaks,
  reserve and bytes read.
- **The guarantees,** each with how often it was checked, then the broken ones: a kill for
  memory; an exit that is neither a result nor a refusal; a refusal whose smallest budget
  did not then run; a cell that did not do what its threshold says; two hashes for one
  graph, operation and iteration count, across budgets, threads, regimes, read modes and
  machines; a sweep that is not monotone, or a view that needs more than its parent; a peak
  above the budget; a cold cell that did not start cold; a cell that does not run under its
  tight limit. It lists the cold cells that no tight run checked, and counts the cells that
  did not run, that ran another plan than their threshold names, or that reached their
  timeout.
- **The system of each machine,** as a row of the table of the ux contract (P-21): the first
  `[[system]]` of `matrix.toml` whose fields hold what the cells recorded.
- **The comparisons,** from the timed rows only: the regret, paired by round as in
  [the gate](#the-regression-gate), against the forced plan where it is largest; the largest
  step in time between neighbouring budgets; and, with `--references`, the gap to the best
  known implementation in the rows of the `references` spec (same algorithm, precision,
  threads, storage and level).

A timeout is `--timeout` (1,800 s), or `--timeout-per-gib` (900 s) for each GiB of the graph
file when that is longer: a cold cell at its smallest budget reads its file many times.

The exit status is 1 when a guarantee is broken; `tools/matrix.py` passes it on with
`--check`. With `--matrix bench/matrix.toml`, a broken cell of the list `[[known]]` names the
issue that holds its cause and does not fail the report. The matrix does not vary the share
of a graph that stays in memory (#434), does not run views (the sweep checks their
estimates), and does not sweep the fixed constants, which no setting changes.

### A new number of the format

A version opens graph files of one number (`docs/spec/eg-container.md` § 10). After a change of
the number, one command builds the graph files of every subset again:

```sh
cargo build --release --locked -p everygraph-cli -p everygraph-bench
python3 -I tools/matrix.py rebuild --data "$EVERYGRAPH_DATA"
```

It leaves each file that this version opens, and builds each one that has another number from its
input, by its recipe in `bench/matrix.toml`. A file that does not open for another reason, such as
damage, stays as it is and counts as a failure. The new file is beside the old one until `verify
--deep` finds it whole and its nodes, edges and pairs are the `counts` of the recipe; then a
rename puts it in place. So a stop leaves each file whole, and the same command goes on. At the
end it names every file with what happened: what has no reader (`unbuilt` in `bench/matrix.toml`),
and what no subset has, stays as it was. It ends with status 1 when a build or a file failed. The
largest input is 9.4 GB, and a file takes the disk of the old and the new one while it is built.

## Comparison runners

`runners/run.py TOOL TASK --graph DIR …` runs one task of one tool and prints one JSON line
with what it called (`algorithm`, `options`) and the version of the tool; the specs store
those fields in every row. `seconds` is the call of the tool alone: loading is
`load_seconds`, and the work on the answer comes after the clock stops. The environment is
`runners/uv.lock`, which the specs install with `uv sync --frozen --project bench/runners`
(this needs the network the first time). The `engines` spec runs its tools on cores 0 to 2.

| Tool | Specs | Version |
|---|---|---|
| NetworKit | `baselines`, `references` | 11.3 |
| python-igraph | `baselines`, `engines`, `references` | 1.0.0 |
| GVE-Louvain, GVE-Leiden | `baselines`, `references` | commits pinned in the specs, built from source |
| GAP, GBBS, ConnectIt, Parallel-KCore, PASGAL, COST | `references` | pinned in [`references/`](references/README.md), built from source |
| DuckDB | `baselines` (ingest) | 2.0.1 |
| rustworkx | `engines` | 0.18.1 |
| LadybugDB | `engines` | 0.22.3 (`ladybug` on PyPI) |
| GFQL (graphistry and polars) | `engines` | 0.62.2 and 2.1.0 |
| DuckPGQ | `engines` | does not run: it needs DuckDB 1.3.2 (#1030) |
| Neo4j with GDS | `engines` | does not run: it needs a server beside the harness (#1030) |

`runners/run.py validate` runs each tool of `references` once, with its result written out,
and compares it with that of Everygraph before anything is timed. What the runners take care
of:

- PageRank of igraph is an exact solution (PRPACK), not 20 iterations.
- PageRank of GBBS returns zeros when it stops at its iteration cap; `references/build.sh`
  patches the return.
- Shortest paths of PASGAL on a graph marked symmetric assume that (u, v) and (v, u) cost
  the same, so every tool gets one cost per undirected pair.
- The triangle count of NetworKit is the sum of `TriangleEdgeScore` over 3, not
  `LocalClusteringCoefficient`.
- The 2-hop query of rustworkx is a Python loop over its native `neighbors()`.
- GFQL has no operator for shortest paths.
