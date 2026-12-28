# Benchmarks

Everything Everygraph says about speed and memory is measured here, with
`everygraph-bench` (crate `crates/everygraph-bench`), on an idle machine
(docs/WORKER.md § 1). This file is the measurement protocol and the reference for the spec
and result formats.

| Path | What | In git |
|---|---|---|
| `specs/*.toml` | Benchmark specs: what to run, on what, under which limits | yes |
| `results/<spec>/<timestamp>-<revision>.jsonl` | Rows of **official** runs; [`results/README.md`](results/README.md) says how they are named and read | yes: every number quoted in a document cites one of these files |
| `results/<spec>/<timestamp>-<revision>.program.jsonl` | What the program under test logged during an official run, collected next to its rows (`9f0476a5d069:lab/m1-02-ooc-leiden/collect_program.py`) | yes |
| `results/<spec>/exploratory/…` | Exploratory rows that a pull request, an issue or an ADR cites as evidence | yes, only the cited ones |
| `exploratory/<spec>/…` | Rows of exploratory runs | no (ignored) |
| `matrix.toml` | The validation matrix: its subsets, machine shapes and graphs ([below](#the-validation-matrix)) | yes |
| `runners/` | Comparison runners for other tools: a `uv`-locked Python project | yes (not `.venv/`) |
| `references/` | What the `references` spec builds and runs: `build.sh` (the C++ tools from pinned sources), drivers for GAP, GBBS and ConnectIt, Parallel-KCore and PASGAL, `eg-driver` (Everygraph's kernels), `cost-line` (the COST line) and `pin.sh` | yes |

The **work directory** holds builds, decompressed inputs, cold-cache copies and logs
(tens of GB after the specs that use Friendster). It is `--work`, else `$EVERYGRAPH_BENCH_WORK`, else
`$EVERYGRAPH_SCRATCH/bench-work`, else `bench/work/` in the checkout (ignored by git).
It must be on a disk: a work directory on tmpfs or ramfs is refused before anything is
written, because what the harness puts there would sit in RAM outside every memory
limit, and eviction cannot work there. `everygraph-bench clean` deletes it (only a
directory the harness has marked as its own; `--spec NAME` for one spec's part,
`--dry-run` to see the size).

## Retired specs

A spec is deleted when it measures a lab prototype where the product now does the work
(`lab/README.md`), or a format that the product no longer reads. Its result files stay where
a document cites them; each row records the command and the SHA-256 of the binary it ran, and
git holds the spec: the last commit that holds `codec` is `af90ff49ec6f`, and that of the
others, deleted together, is `79446ebc88b2`.

| Spec | What it measured | Where the question went |
|---|---|---|
| `headline` | the first lab's `glab` (`79446ebc88b2:lab/b1-core`): ingest, in-RAM kernels, larger than RAM | `build`, `kernels`, `components-kcore`, `semi-external` and `references` measure the product |
| `tracer` | text to a map on Friendster through `glab`, `b2` and `gmap` (#15) | the map pipeline in the product is #1034 |
| `det-leiden` | the sub-round rule of deterministic Leiden on `b2` and `m102` (#18) | the rule is in the product; `leiden` measures it |
| `ooc-leiden` | out-of-core Leiden in `9f0476a5d069:lab/m1-02-ooc-leiden` (#16) | the product version is #60 |
| `mmap-hints` | madvise hints on `gmap`, `pq`, `b2` and `m102` (#172) | ADR 0029; the product reads with `MADV_RANDOM` |
| `hierarchy-order` | node orders against `b2` and the lab codec (#23) | BP ordering is #179 |
| `codec` | size, scan and random reads of version 1 of the adjacency, through `af90ff49ec6f:lab/m2-03-codec` (#30) | `tools/check_list_cost.py` counts the instructions of a list each night; `docs/spec/eg-adjacency.md` § 7 has the sizes |
| `hierarchy-shaping` | the map hierarchy in `m102` and `gmap` (#19) | the product's map hierarchy (#62); its Friendster run is #1034 |

## Inputs

A spec reads a graph file (`<data>/<dataset>/<dataset>.eg`, which `everygraph ingest`
makes with the options of `matrix.toml`), or the raw CSR that `everygraph-bench export`
writes from one with the product's reader. Reference tools and lab harnesses that need
another format convert the export (`runners/run.py convert`), as LDBC Graphalytics and GAP
prepare every tool's input from one store.

```sh
everygraph-bench export lj orkut     # <data>/export/lj, <data>/export/orkut
```

An export is a directory: `offsets.u64` (n + 1 little-endian u64), `targets.u32` (the
lists, each strictly increasing, without self-loops) and `meta.json`, written last
(`format = "everygraph-bench-csr"`, `n`, `entries`, `directed`, `symmetric`, the lists it
holds, the self-loops and isolated nodes it dropped, and `adjacency_sha256`, a digest of
the graph file's adjacency sections). Node ids are the graph file's. An export made from
the same adjacency is kept; another one replaces it. Each name maps to one graph file
and one choice of lists (`crates/everygraph-bench/src/export.rs`, `NAMED`):

| Lists | Exports |
|---|---|
| out-lists (symmetric for an undirected graph) | `lj`, `orkut`, `friendster`, `roadnet-ca`, `forest-20`, `rmat-20-a570`, `europe-osm`; `twitter-dir` (twitter-2010) |
| in-lists | `twitter-dir-in` (twitter-2010) |
| union of out- and in-lists | `twitter-sym` (twitter-2010), `web-google`; `uk-2005`, without the nodes left without an entry (the others keep their order) |

Each spec that reads an export makes it in its first preparation step:
`{everygraph_bench} --data {data} export NAME…`.

## Running

```sh
everygraph-bench check                       # every spec parses and passes the lint; list the cases
everygraph-bench check kernels --commands     # the expanded commands, for this machine
everygraph-bench selftest                    # on an idle machine, before official runs
everygraph-bench run kernels --only pagerank --repetitions 1   # exploratory
everygraph-bench run kernels --official      # an official run (see below)
everygraph-bench report bench/results/references/*.jsonl --json chart.json
everygraph-bench run SPEC --interleave --seed 1 --compare-by build=main   # an A/B: the gate
everygraph-bench report ROWS.jsonl --compare build=main --delta 0.01      # the gate on rows
everygraph-bench clean
```

**The out-of-core lint.** `check` fails a case whose memory limit is below the size of
its dataset unless it is cold (`cache = "cold"`): warm, the page cache may hold the data
and nothing is read from storage, so the case is not out of core (#265). A benchmark
that is right warm says why in `warm_ok` (it reads with `O_DIRECT`, or reads other files
than its dataset). A dataset absent from the machine is checked with the size the
registry implies (its files, or for `export/<name>` the arrays its counts imply), so the lint
also runs in CI. A dataset in the work directory (`{work}/…`) is checked to exist after the
preparation steps, which make it.

`--data` (or `$EVERYGRAPH_DATA`) is the data root (`.env.local.example` lists the
host's paths). Progress goes to standard error, the report of the run to
standard output. Exit status: 0; 1 (failure, a row that did not complete, a report
with a reference off or unchecked, a gate verdict *slower* or *not comparable*, a
failed self-test); 2 (usage); 3 (an official run refused to start).

## Protocol

**Official and exploratory runs.** A run is exploratory unless `--official` is given.
Issues close on exploratory evidence; official runs happen once per milestone, in one
planned window, and before a number goes into README, DESIGN, a paper or a release
(docs/WORKER.md § 2). An official run, in this order:

1. takes **the** lock, `/run/user/<uid>/everygraph-bench-official.lock`, without
   waiting, before any other check. It is the only lock in the harness and is taken in
   one place (`harness::run::run`). A second official run, from another shell or
   nested in a benchmark command, fails at once (exit 3) and names the holder — it
   never queues, because a nested lock once deadlocked a lab run for half an hour. The
   lock is an `flock`: the kernel releases it however the holder ends. (Builds with
   the `test-hooks` feature, which only the crate's own tests enable, read another
   path from `$EVERYGRAPH_BENCH_LOCK`; release builds never do.)
2. refuses a working tree with uncommitted changes to tracked files (`--allow-dirty`
   overrides it and every row then says `dirty`), and refuses a spec file that is not
   tracked by git or differs from its version at `HEAD`, whatever `--allow-dirty` says;
3. refuses `--max-load` above the spec's `[gate] max_load` (it may make the gate
   stricter, never looser);
4. refuses to start when the 1-minute load average is above the threshold (default
   1.0) or `MemAvailable` is below what the run needs (its largest memory limit, or
   `[gate] min_mem_available`). Every row records the gate as applied: the lock path,
   both thresholds, the needed memory and the readings;
5. writes its rows to `results/`, to be committed.

Exploratory runs skip all five and go to `exploratory/`. Their rows record the same
readings; their report says not to quote them.

**Every repetition.** Before each repetition the harness empties the case's work
directory, writes back dirty pages (`sync`: an ingest leaves gigabytes whose write-back
would otherwise run during the next repetition), and sleeps through a settle window
(1 s, `[defaults] settle`) while it counts the cores other processes keep busy
(`/proc/stat`, user and system time) and the machine's storage traffic
(`/proc/diskstats`, physical devices only). The command then runs as

```
systemd-run --user --scope -p MemoryMax=<limit + 64 MiB> -p MemorySwapMax=0 \
    -p OOMPolicy=continue -p Delegate=yes \
    -- everygraph-bench measure --memory-max-bytes <limit> --report … -- <command>
```

(`OOMPolicy=continue`: otherwise systemd stops the whole scope when the OOM killer
ends one of its processes, and the OOM would go unrecorded.) `measure --readings FILE`
also writes, at each sample, what the product's memory monitor reads of the command's
cgroup (`everygraph_io::Reading`: `memory.current`, the anonymous, page-table, kernel and
shared memory, the refaults of file pages, the major faults and the time stalled on
memory), one JSON line each. A run shorter than 1 s
gets a second settle window just after it, since nothing can be measured during it.

**Every run is under a hard memory limit**: a spec whose benchmark has no
`memory_limit` (its own or `[defaults]`) is an error, and the limit the kernel applied
(`memory.max`, `memory.swap.max`) is recorded next to the one asked for. `measure` is
the first process of the scope. It makes two child cgroups: `run`, with the limit and
no swap, for the command, and `helper`, for itself. The helper must not share the
command's limit: when the OOM killer ends the command, its memory is freed after the
kill, and a page fault of the helper in between made the helper the next victim (on
GitHub's arm64 runners), so the run had no report. The 64 MiB above the limit are the
helper's. It starts the command in `run`, samples `memory.stat` every
20 ms, and when the command ends reads, from that still-living cgroup,
`memory.peak` (exact peak of anonymous + file-backed + kernel memory), `memory.events`
(limit hits, OOM kills), `cpu.stat` (user and system time of everything in `run`),
and its own `/proc/self/io` (bytes the command and its descendants read from and wrote
to storage). Those counters include a descendant only once it is reaped, and a
descendant whose parent ends first — on a timeout or a stop every process of `run`
is signalled at once; a command may also exit before its children — would be reaped by
init and its traffic lost (tracer row 27, `tiles-16g`, recorded 86,016 bytes read
after an hour of page faults). So `measure` makes itself a child subreaper
(`PR_SET_CHILD_SUBREAPER`): orphans become its children, and after `run` is empty
it reaps every one before it reads the counters. When that cannot be done (a descendant
moved itself to another cgroup and still runs 5 s later, or the `prctl` fails) the row's
`io.unknown` says why, the byte counts are a lower bound and no metric, and others'
storage traffic during the run is not computed. The cgroup's own `io.stat` would avoid
all this, but on the lab machine systemd does not delegate the io controller to user
scopes (`cgroup.controllers` of `user@1000.service`: `cpu memory pids`). Anonymous and file-backed peaks are kept apart because a memory-mapped
graph counts as RSS but is reclaimable page cache (FINDINGS § B1): RSS alone misleads.
They are sampled, so a spike shorter than the interval can be missed; `memory.peak` is
not sampled.

**Processes left behind.** When the command exits, any other process still in
`run` (a backgrounded child, a daemon) is killed with SIGKILL, by the ids of
`cgroup.procs`, until `run` is empty; the row lists them in `left_processes` and its
status is `left_processes`, not `ok`: they would have disturbed what came next.

**Others while it ran.** For runs of 1 s and more, the machine's user time minus the
user time of `run` gives the cores others used, and the machine's storage traffic minus the
run's own bytes gives their traffic. User time only, because the kernel's work for the
run (write-back, reclaim) is system time charged outside the scope; interrupt time is
left out of every window for the same reason. `everygraph-bench selftest` checks this
accounting on the machine: a busy loop on every CPU must find others at ≤ 0.25 cores
and its own cgroup at about threads × seconds, and a 1 GiB synced write must find
others' traffic at ≤ 10 MB/s.

**Disturbed rows.** In an official run, a repetition is marked `disturbed` when, in a
settle window around it or while it ran, others kept more than 0.5 cores busy (`[gate]
disturbed_above_cores`) or moved more than 50 MB/s to or from storage (`[gate]
disturbed_above_io_mb_s`). The row says which reading crossed which threshold
(`disturbance.reasons`); it is kept, left out of every summary, and listed at the end
of the run. One busy core skewed lab timings by 10–40%.

**Warm and cold cache.** A warm case runs once untimed first (`warmup`, default 1).
A warm-up that fails ends the case: its row carries the whole measurement — status
`oom`, `timeout` or `failed` as for a repetition, memory, I/O, OOM events, exit — with
`repetition` 0 and `warmup` set to its number, so it is never counted, and the
repetitions are not run. A
cold case (`cache = "cold"`) reads a private copy of its dataset, made once under
`work/copies/` by a read/write loop (not `copy_file_range`, which may share blocks on
a reflinking file system) and reused while the source is unchanged. Before each
repetition the copy is synced and evicted with `posix_fadvise(POSIX_FADV_DONTNEED)`;
then `mincore(2)`, through util-linux `fincore`, must find at most 1% of it resident,
or the repetition is not run and its row says `not_cold`. Private, because pages that
another process maps cannot be evicted. There are at least two copies
(`cold_copies`), and consecutive cold repetitions of a dataset — across cases and
across runs (the copies' directory keeps the index of the copy read last) — take them
in turn: reading the same blocks twice in a row measures the drive's own cache
(FINDINGS § F1). There is no `sudo` and no `drop_caches`. A cold dataset on tmpfs is
refused.

**Write-heavy cases.** A solid-state drive writes its first gigabytes after an idle
spell much faster than its sustained rate (on the lab machine: ~10 GB at ~5 GB/s after
5 idle minutes, then ~1.5 GB/s). A case that writes tens of gigabytes per repetition
therefore needs a warm-up run (`warmup = 1`), so that every measured repetition starts
from the same, sustained drive state; otherwise the first repetition is faster than the
others by a third (Friendster ingest, 2026-11-25).

**Order: consecutive or interleaved.** By default each case's repetitions run back to
back, the cases in spec order. `run --interleave [--seed S]` runs in rounds instead
(randomized multiple interleaved trials: Abedi and Brecht, ICPE'17): round *r* runs
every case with at least *r* repetitions once. Odd rounds take a new random order from
the seed; each even round reverses the round before it, so two cases run A B B A or
B A A B and slow drift weighs on both alike. Every row records `seed`, `round` and
`position`. A case's warm-ups run just before its first repetition; a case whose
warm-up fails leaves the later rounds. Interleaving changes the drive state and the
cold copy each repetition starts from: a spec with cold-cache cases must opt in with
`interleave = true`, and `interleave = false` forbids it (both refuse with exit 3).
Interleave every A/B (docs/WORKER.md § 2): put the two binaries or settings in a matrix
variable and add `--compare-by VAR=BASELINE` to get the gate's verdicts after the run
([below](#the-regression-gate)).

**Repetitions and intervals.** The report gives each median with an exact rank interval
`[x(j), x(n+1-j)]` at the largest `j` whose confidence, `1 - 2 P(Binomial(n, 1/2) < j)`,
is at least 95% (Le Boudec, 2010, Theorem 2.1; Hoefler and Belli, SC'15). It holds for
any continuous distribution. Below 6 counted repetitions no interval reaches 95%: the
report then shows `[min, max]` and its confidence (75% for 3) and says "no 95%
interval". The default is therefore 6 repetitions (`repetitions = 3` stays allowed).
The column `n for ±2%` (`--target` to change it) estimates the repetitions a 95%
interval within ±2% of the primary metric's median needs: `(1.96 · sqrt(π/2) · σ / (h ·
median))²`, with σ = 1.4826 × the median absolute deviation, at least 6. It is a
normal-theory estimate; `tests/all/stats.rs` checks all three statistics on normal,
lognormal and exponential samples.

**What a row ran.** Every row records the spec's SHA-256 and path, the SHA-256 of each
binary the spec declares (`binaries`) and of the program of an argument-list command,
and a digest of its dataset's listing (relative path, size and modification time of
every file): equal digests mean the same files, without hashing gigabytes.

**Stop latency (ux-contract C-4).** `interrupt = { after = "1s" }` sends SIGINT (or
`TERM`) to every process of the run's scope after the delay — what a terminal's Ctrl-C
does — and records the time to the exit as `stop_seconds`. The stop is clean only with
exit status 128 + the signal (130 for INT, 143 for TERM, C-7; `expect_exit` to change
it): any other ending makes the row `failed`. A reference with `max = 2.0` makes the
report check the bound.

**Estimates and actuals (ux-contract P-7, P-9).** A benchmark with `plan = {}` reads
the `estimate` object (`peak_memory_bytes`, `scratch_bytes`, `output_bytes`, each
`{value, low, high, basis}`; a plan predicts no time, P-19) from the command's last
JSON line, records the actual of each quantity (by default: `memory.peak`, and metrics
named `scratch_bytes` and `output_bytes`), and the P-9 error of each: relative
`(actual − value) / actual` (`0` when both are 0, `null` when only the actual is),
absolute `value − actual`, and whether the actual lies in `[low, high]`. The report
gives, per quantity, the share of rows inside the interval. No command produces a plan
yet; the report is tested on synthetic rows.

## Spec format

A spec is `specs/<name>.toml`; `name` must equal the file name. See `kernels.toml`
for a full example.

```toml
schema = 1
name = "demo"
description = "what it measures"
reference = "where the numbers it reproduces are published"   # optional
interleave = true          # optional: allow --interleave with cold cases; false forbids it
binaries = ["{bench}"]     # hashed into every row (top-level keys come before tables)

[defaults]                 # inherited by every benchmark
memory_limit = "8G"        # required here or in each benchmark; systemd syntax, 1024-based
repetitions = 6            # default 6: the fewest with a 95% median interval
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
bench = "{repo}/target/release/examples/edge_map_bench"

[[prepare]]                # untimed, before the benchmarks, under a memory limit
name = "build"
cwd = "{repo}"
command = ["cargo", "build", "--release", "--offline", "--locked", "-p", "everygraph-kernels", "--example", "edge_map_bench"]
creates = "{work}/x"       # skipped when it exists
needed_by = ["k"]          # skipped unless a selected case belongs to these benchmarks

[[benchmark]]
name = "k"
group = "kernels"          # one report table per group
dataset_path = "export/orkut" # under the data root, or absolute, or "{work}/…"; or dataset = "<registry name>"
matrix = { algo = ["pr32", "wcc"] }          # cartesian product, with threads
exclude = [{ algo = "wcc", threads = 1 }]
memory_limit = "{algo}"    # limits and dataset names may use matrix values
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
reference = [{ match = { algo = "pr32", threads = 32 }, metric = "seconds", value = 0.38, tolerance = 0.10, source = "…" }]
interrupt = { after = "1s", signal = "INT" }               # expect_exit defaults to 130
plan = { estimate = "/estimate", actual = { peak_memory_bytes = "anon_peak_bytes" } }
runner = "networkit"       # a comparison runner: it must record what ran, below
record_json = { tool = "/tool", version = "/version", algorithm = "/algorithm", options = "/options" }
# or record = { tool = "GVE-Leiden", … }  (literal templates, for tools that print no JSON)
binaries = ["{repo}/bench/runners/run.py"]
unavailable = "why it cannot run here"   # recorded as a skipped row, never dropped
warm_ok = "why warm is right"            # silences the out-of-core lint (above)
```

Placeholders: `{repo}`, `{data}`, `{work}`, `{spec}` and `{everygraph_bench}` (the
harness's own executable) everywhere; in benchmarks also
`{case_work}` (emptied before each repetition), `{dataset}` (the resolved path, the
private copy for cold cache), `{threads}`, `{rep}`, `{benchmark}` and the matrix
keys; `{{` and `}}` are literal braces. Metric patterns are not templates.

Metrics the harness measures for every row: `wall_seconds`, `user_seconds`,
`system_seconds`, `cpu_seconds` (user and system), `gib_seconds` (`memory.current` of
the command's cgroup, sampled with `memory.stat` and integrated over the run: the memory
held and for how long), `memory_peak_bytes`, `anon_peak_bytes`, `file_peak_bytes`,
`pgmajfault` and `refaults` (the scope's `memory.stat` at the end: major page faults,
and file and anonymous pages read again after their eviction), `read_bytes`,
`write_bytes`, and `stop_seconds` for interrupted runs.

**Levels** (Kalibera and Jones, ISMM'13). Every row is one process. A program that
times its work several times in one process prints every iteration as an array
(`seconds_all`), and the spec reduces the array: `reduce = "median"` for the metric and
`reduce = "min"` for a second one, `seconds_min`. A spec never reads a best-of number
that the program computed (Georges et al., OOPSLA'07). Each metric has a level, which
the row records (`levels`) and the report names in every column: `per process` (a
metric of the harness, or one number the command prints) or `<reduce> of iterations`.
`check` refuses a best-of metric (`reduce = "min"`, or a value the program calls `best`
or `min`) whose name does not say so.

## Rows

One JSON object per line, one line per repetition, written as each finishes. Schema
version 1 (`schema`); the fields, from `harness::row::Row`. A field added later is read
with a default from rows written before it, and keeps the version (so far: `warmup` and
`io.unknown`, #142; `seed`, `round` and `position`, #195; `levels` and
`memory.gib_seconds`, #286; all absent or `null` meaning what older rows meant, and the
report says "level not recorded"):

- identity: `run_id`, `spec`, `spec_sha256`, `spec_path`, `official`, `case`,
  `benchmark`, `group`, `vars`, `runner`, `repetition`, `repetitions`, `warmup` (the
  number of the failed warm-up a row records, with `repetition` 0; `null` otherwise),
  `seed`, `round`, `position` (of an interleaved run; `null` otherwise), `started_at`;
- outcome: `status` (`ok`, `failed`, `timeout`, `oom`, `not_cold`, `left_processes`,
  `unavailable`, `harness_error`) and `error`;
- where: `machine` (CPU model, cores, threads, SMT, memory, kernel, governors, boost,
  transparent huge pages, and an `id` hashed from the hardware), `git` (`revision`,
  `dirty`), `gate` (official runs: lock path, thresholds, readings);
- what: `command` (fully expanded), `wrapper` (the `systemd-run` and `measure`
  prefix), `binaries` (SHA-256 by path), `cwd`, `env`, `dataset` (name, path read,
  bytes, listing digest), `conditions`, `threads`, `memory_limit_bytes`, `cache` (mode,
  copy, resident bytes after eviction), `recorded` (what a runner says it ran);
- the machine around it: `load_start`, `load_end`, `mem_available_start_bytes`,
  `disturbance` (busy cores and storage traffic before, after, and of others during;
  thresholds; reasons; verdict);
- measured: `time` (wall, user, system), `io` (read, written, and `unknown`: why the
  run's own traffic could not be established, `null` when it was), `memory` (limit and
  swap limit applied, `peak_bytes`, `anon_peak_bytes`, `file_peak_bytes`, samples,
  `gib_seconds`),
  `oom` (`max_events`, `oom_events`, `oom_kills`), `exit` (code, signal, timed out),
  `stop`, `left_processes`;
- read from the output: `metrics`, `units`, `levels` (per metric: `"process"` or
  `{"iterations": "<reduce>"}`), `primary`, `references`;
- plans: `estimate`, `actual`, `estimate_error`.

## Report

`everygraph-bench report FILES…` prints, per run, a header (official or exploratory,
machine, revision) and one table per group: for each case its conditions, threads,
memory limit and cache state, how many repetitions count and why the others do not,
the confidence of their median intervals, the repetitions needed for ±2%, then each
metric as `median [low, high]` over the processes, under a header that names its level
(`seconds (median of iterations)`), with `cpu_seconds` and `gib_seconds` always among
them, and the reference check. Then the benchmarks
not run (with their reasons), the rows that did not complete, the estimate coverage,
and the verdict on the references: `k within, j off, m unchecked`. A reference whose
case has no counted repetition (all disturbed or failed) is unchecked, never a pass;
the report exits 1 if any reference is off or unchecked. `--json FILE` writes the same
numbers as chart-ready series (one per case and metric, with conditions, level, values,
interval, confidence and repetitions needed).

## The regression gate

`run SPEC --interleave --compare-by VAR=BASE` (or `report ROWS --compare VAR=BASE` on
the rows of such a run) compares, inside each run, the cases with `VAR = BASE` with the
cases that differ from them only in `VAR`: two builds, two settings. It never compares a
number with one of another run: across runs, the run itself is a source of variance
that a stored baseline cannot see (Kalibera and Jones, ISMM'13; review r7 E5: a δ fitted
to one A/A run alarmed on 47% of unchanged cases).

- **Paired rounds.** Each round of an interleaved run measured both sides of a pair
  once, so each round gives one ratio case / baseline of the primary metric (Bulej et
  al., "Duet benchmarking", 2020). Drift between rounds weighs on both sides alike.
  A round in which one side did not count leaves the pair.
- **The interval** is the exact rank interval of the median of the paired ratios (the
  sign-test interval: no assumption on their distribution). Its level is simultaneous
  over the pairs of the comparison (Bonferroni: `1 - 0.05 / pairs` each), so that the
  whole comparison holds with 95%.
- **Three verdicts**, with δ the change that matters (`--delta`, default 1%), chosen
  and not fitted to noise: *slower* when the whole interval lies above `1 + δ`;
  *faster* when it lies below `1 - δ`; *no detectable change* otherwise. A change of at
  most δ therefore gives a verdict in at most 5% of runs, at any number of rounds. A pair
  whose rounds are too few for its level is *not comparable* and names the rounds it
  needs: at least 6 for one pair, 10 for 12 pairs.
- **Pooled code layouts** (`--pool VAR`). The cases that differ only in `VAR` form one
  pair, whose paired ratios are those of all of them (each ratio still pairs two cases
  of the same value). The gate links each build in 4 code layouts (`VAR` = `layout`:
  lld's `--shuffle-sections`, seeds 1 to 4) and pools them. A layout alone moves a case
  steadily, in every round: in A/A runs on runners, the same source with its functions
  in another order was 3.3% slower on R-MAT PageRank, interval [1.018, 1.044] (`gate.yml`
  run 47530956445; also 47530958819 and 47530961979, and the true A/A 47530953759 with
  no verdict). The same effect flagged web-google/wcc 1.030× and 1.017× slower on PRs
  #590 and #592. Rounds cannot remove it: they only narrow the interval around the
  layout's bias. Pooled, a verdict needs every layout beyond δ (Mytkowicz et al.,
  "Producing wrong data without doing anything obviously wrong", ASPLOS'09).
- The exit status is 1 when a pair is slower or not comparable.

`tests/all/compare.rs` checks the rule on simulated runs with drift between rounds and
outliers (12 pairs, 20 rounds): no verdict on a change of 0 or δ in at least 95% of
runs; a change of 5% found in at least 75% of pairs and of 10% in at least 99%.

**The gate on `dev`.** `specs/gate.toml` runs the base revision
(`EVERYGRAPH_GATE_BASE`, default `origin/dev`, built from `git archive`) against the
working tree, through `everygraph-bench matrix cell` (the product's planner and
`run::execute`), on 4 graphs (social, web, road, R-MAT) × PageRank, components and core
numbers, 4 threads, 4 code layouts of each build × 5 rounds. The `gate` workflow runs it
in the nightly and weekly runs of `ci.yml`, `dev` against the last commit it passed, on
one free runner, with the two builds made in
parallel jobs. The downloads of the graphs come from an Actions cache keyed by
`datasets/datasets.toml` and the spec; the graph files are made in each run, each side's
by its own build. When a download fails, the gate is not run and says why; it does not fail.
Only its verdicts are results; its times are not (REPORT § 8.3). With
`EVERYGRAPH_GATE_BASE=HEAD` both builds are of one source: an A/A run.

## The validation matrix

ADR 0030: a default, a constant or a planner rule enters the product only after it passes
the matrix of graph families × sizes × budgets × machine shapes × operations. Every cell
checks the guarantees and records comparisons; there are no bars.

```sh
python3 -I tools/matrix.py run validation --jobs 8 --limit 32G  # the guarantees at the thresholds
python3 -I tools/matrix.py run calibration --limit 16G       # one subset on this machine
python3 -I tools/matrix.py run runner --ingest --only web-google
python3 -I tools/matrix.py run validation --cell "host com-orkut pagerank t=1 plan 3000000000"  # one cell, as the report names it
python3 -I tools/matrix.py laptop                            # build, fetch, ingest, run `runner`, report
everygraph-bench matrix report ROWS.jsonl… [--references bench/results/references/*.jsonl] [--matrix bench/matrix.toml]
```

**Subsets** (`matrix.toml`). `calibration` is what a constant or a rule is fitted on;
`validation` is where it is judged, and each milestone's close uses it: the guarantees at the
planner's thresholds, one run per cell, and each graph's build; `timing` is the regret and the steps, run in a
measurement window; `runner` is the tier-1 set
for the free runners, the owner's laptop and CI; `scale` is the cells above 2^27 nodes
(tier-3 generated graphs of 2^29 ids, which `--ingest` generates and ingests: about 10 to
80 GB of text each).
Calibration and validation were fixed before their first run; a graph moves between
them only with a reason in the commit.

**A run** (`tools/matrix.py`, standard-library Python, any of the three systems). For
each graph, operation, thread cap and machine shape of the subset:

1. `everygraph-bench matrix sweep` plans the operation at budgets 1% apart, from the
   smallest that fits to twice the in-memory need, and runs nothing. It plans the work
   of the subset's cells: PageRank's iterations (`--iterations`) change its time, and so
   where the planner's choice changes. Under `systemd-run`
   scopes (`--limited`) it plans each budget as a cell's process limited to that budget
   plans it: the limit sets what the page cache can keep beside the run, and so the
   regime. It checks that the smallest budget fits and one byte less does not, for the
   chosen plan and for each regime forced (an operation that is decided at a checkpoint,
   `communities`, names there the most that it can need, and can run in less); that a plan that fits still fits at a larger
   budget; that no estimated peak is above its budget; that the estimated bytes read do
   not grow with the budget; and that the estimates of two views of the graph (half its
   entries; half its nodes and a quarter of its entries) need no larger smallest budget
   and fit wherever the graph's fit. It lists every switch of regime or thread count, each found to the
   byte, and the thresholds (ADR 0030, "The thresholds"), each with the plan that starts
   there: the smallest budget of the chosen plan and of each regime forced; of each
   regime the chosen plan changes to, the change on the fewest threads and on the most;
   and at the change into memory on the most threads, the in-memory plan and the regime
   it changes from, both forced. It checks that the plan at each threshold is the one it
   names and one byte below it is not. A thread count that falls as the budget grows is
   a finding.
2. A `thresholds` subset (`validation`) runs one process per cell, each once: one byte
   below each smallest budget (a refusal that must name it; not where the operation has
   a checkpoint), at each threshold (a run),
   each other thread count once at the largest threshold of the first, and a
   default-budget cell (step 4). On Linux a cell of the planner's choice at a threshold
   then runs under its tight limit ("The tight-limit run" below). Nothing is timed. A cell above the run's `--limit` is
   written as a `skipped` row, which the report counts. PageRank runs 2 iterations
   (`matrix cell --iterations 2`): a complete run, every stage and the result kept and
   hashed, whose memory is the same as at 20 iterations, since PageRank's holders do not
   depend on the count (ADR 0030, "Iterations").
3. A `grid` subset (`timing`, `calibration`, `runner`, `scale`) measures one byte below
   the smallest (a refusal), the chosen plan's thresholds, the in-memory need and twice
   it, and points spaced evenly in ratio between them up to the subset's count; then the
   fixed budgets of the subset that the machine has.
   At each measured budget, `everygraph-bench matrix cell` runs the planner's choice and,
   with `forced`, every regime forced, in `rounds` rounds whose order alternates (a new
   seeded order, then its reverse). PageRank runs 20 iterations, as the runner probe ran
   it. Each run is a process of its own; the cell plans and
   runs the operation as the Python package does, with `repetitions` runs in the process,
   each timed and hashed (SHA-256 of the result columns). It never serves or keeps a
   stored result. The cells at the smallest budget start cold, and the planner's choice
   there runs once under its tight limit (below).
4. A default-budget cell: the planner's default budget, while another process holds the
   subset's `default` share of the limit.
5. The operation `build` (in `validation`, first in each graph's lane) builds the graph
   as a cell (ADR 0035): `everygraph ingest` of its registry file, or of what
   `datasets/to_edge_list.py` writes of it (`convert` under `[graphs.NAME]`), with the
   options of `[graphs.NAME]`, under `MemoryMax` = its budget, its input dropped from the
   page cache first (`matrix evict`, recorded as a cold cell's `cache`) and its scratch
   and output in a new directory. A build's refusal names the least it needs, not a
   smallest budget (P-16), so a bisection of runs finds the smallest budget it accepts:
   from the least its plan names at a budget of one byte (`--dry-run`), a refused run
   moves the budget to the least it names or to twice the budget, a run that completes
   moves it down, until the two are 1% apart; then each other thread count runs once at
   that budget. Each run is a row; a build has no tight-limit run (below). A graph that
   the run cannot build says why
   (`unbuilt`: BVGraph files, a `tar.zst` archive, a file with no header line) in a
   `skipped` row.

**One cell** (`--cell "NAME"`): the cell named as the report names it (`[MACHINE] SHAPE
GRAPH OP t=THREADS READ BUDGET [ROLE]`) runs alone, cold on its graph's private copy
unless its role is the in-memory regime forced, and the report follows: a finding is
reproduced without the graph's whole subset. The role `tight` names the cell of the
planner's choice, which runs with its tight-limit run.

**Cells at once** (`--jobs N`, 1 by default). A run is a set of lanes, one per graph and
machine shape: its private copy (below), its sweeps and its cells, one process at a time
and in order, the default cells last. Up to N lanes run at once, the largest graph files
first. A process starts only when the memory limits of the running processes and its own
(its budget plus `--slack`, and the 64 MiB of `measure` beside it) fit in `--limit`, in
the order the processes asked; a default cell runs under the whole limit, so its lane
waits for the others' running cells to end and none starts beside it. So no two
processes compete for memory, and each runs as it would alone: in its own scope, under
its own limit, on its own file. `--limit` is by default the memory the machine has free
at the start less a sixteenth of it (at least 1 GiB), the reserve of this tool, the
sweeps (one at a time, about a second each, at most 0.5 GiB on the largest graphs of
`validation`) and the system. Two cold cells of one file never run at once: one's eviction
would drop the pages the other reads, and a page one of them read first would be charged
to its group, not to the other's. Rows are written as cells end, in any order; the
report sorts them. Cells that run at once share the cores, the drive and the memory bus,
so their times compare nothing: a grid subset (timed) runs with `--jobs 1`, and the
report times only rows of a run with `--jobs 1`. Each row records `jobs`.

**Cold cells.** On Linux each graph has a private copy of its `.eg` file, made under
`--work` before the graph's sweep and deleted after its last cell: one copy per running
lane, each as large as its graph's file (11 GB for com-friendster). A run locks `--work`,
removes the copies a stopped run left there, and removes its own copy also when it is
stopped by `SIGTERM` or `SIGHUP`; a copy that cannot be made is a `skipped` row. A sweep
drops the copy from the page cache before it plans. A cell that checks a memory bound on
the edges it reads starts cold on the copy (`matrix cell --cold`): the planner's choice
at each threshold of a `thresholds` subset on its first thread count and its tight-limit run, the mapped and the
streamed regime forced there, every cell at a grid's smallest budget but the in-memory
regime forced, and every cell on the slow drive. The cell drops the file from the page
cache with `posix_fadvise(DONTNEED)` before it opens it, so that it plans as a cold
process does (the planner reads what is cached), and again before each further run with
its map closed; each time it records how much of the file the system still counts as
cached (`cachestat`, or `mincore` before Linux 6.5). So the cell's control group reads
the file first and holds what the kernel charges for it: the page cache's index of the
file is charged to the group that reads a page first (ADR 0030). The copy is private
because a page that another process maps is not dropped. The report counts a cold cell
whose runs did not each start with at most 1% of the file cached as a broken check. A
cell killed for memory prints no record; the end of its stderr in the row says how cold
it started.

**Warm cells.** The other cells read the graph's own file under `--data` as the page
cache holds it, and their rows say `cold: false`: a refusal, which reads no edges; the
in-memory regime forced, whose premise is data in memory; the other thread counts at the
largest threshold and the default-budget cell, which run above the thresholds; a grid's
cells above the smallest budget, for timing. Where the system cannot drop a file (not
Linux) every cell is warm and no file is copied.

**The tight-limit run** (ADR 0035, decision 6). A cell runs under `MemoryMax` = its
budget, and its budget can be above what it holds: a plan's estimate counts its holders
at their most. So on Linux, under scopes, a cold cell of the planner's choice that ran
gets its tight limit: its peak (the larger of the anonymous peak its parent sampled and
its ledger's own peak, since a short run ends between two samples) plus the reserve of
its plan, rounded up to a page. When its limit was above that, the
cell runs a second time (role `tight`) at the same budget under `MemoryMax` = the tight
limit, with the plan of its first run: `matrix cell --plan-limit` plans as under the
first run's limit, and the regime, the threads and the read mode of the first run are
forced, since at a change of regime a second process can choose the other plan. Under
that limit what the system holds for the process beyond the reserve has no room, and the
kernel kills the run: a bound that the reserve lacks is a kill, whatever kernel
structure it is. The limit starts from the anonymous peak, so the run checks the
kernel's memory and the file pages the kernel cannot drop; the anonymous peak against
the budget checks the rest. The report computes the tight limit again from the first
run's row and does not trust this tool for it. In a grid subset the first round's cell at the smallest budget has the
tight run. A build cell has none: the command line refuses a budget above the limit of
its group (P-16), and the bisection puts its budget within 1% of the least it accepts.

**Machine shapes.** `host` is the machine as it is; `laptop` caps the threads and the
budgets and, on Linux, sets `CPUQuota`; `slow-drive` reads a streamed plan's data part
through a rate limiter in the read path (`matrix::throttle`: a lab-only `ByteSource`
wrapper that counts the bytes and lets them through no faster than the rate, all threads
together). Mapped reads are not slowed: a page fault cannot be slowed from user space
without copying the file into anonymous memory, which the budget would count. Instead
every cell on the slow drive is cold, so a run that reads the map (every regime but a
streamed plan's buffered or direct reads) reads from the drive at the drive's own speed,
not at the limit. The free runners are machine shapes of their own
(`.github/workflows/matrix.yml`).

**The process's peak, as the operating system counts it.** On Linux, where
`systemd-run --user` works, each process runs under `MemoryMax` = its budget (plus
`--slack`, 0 by default) through `everygraph-bench measure`, as the harness runs a
repetition: the row has the cgroup's `memory.peak`, its anonymous and file parts, the
peaks of the kernel's memory, of the page tables and of the reclaimable slab (`kernel`,
`pagetables` and `slab_reclaimable` of `memory.stat`, each sampled on its own after a read
of `cpu.stat`, which makes the kernel add the counts it keeps per processor), and its
OOM kills. Elsewhere the run measures the child itself: on macOS its peak resident
memory (`wait4`) and the lifetime peak of its footprint (`proc_pid_rusage`, read once the
child has ended and before it is reaped); on Windows its peak commit charge
(`GetProcessMemoryInfo`). On Windows each process starts suspended and runs only once it
is in a job object whose limit on the commit charge of all its
processes (`JOB_OBJECT_LIMIT_JOB_MEMORY`) is its budget plus `--slack`: the system refuses
an allocation beyond it, as the kernel does beyond `MemoryMax`, and such a cell exits with
an error, a broken guarantee. A default cell's holder and its cell share one job, as
they share one scope on Linux. The cell adds the ledger's peak, the plan's estimate, and in
`cell.process`, the peak it read of itself at its end (`everygraph_io::process_peak`:
`VmHWM` on Linux, `task_info` on macOS, `PeakPagefileUsage` on Windows) and on Linux its
page tables (`VmPTE`); and on Linux the same three figures of its own control group at its
start and at the end of its run, its maps still open (`cell.kernel`), the reserve of its
plan (`cell.reserve`: the reserve, its page tables' term and its index's term, taken from
`everygraph_core::reserve`) and the system it ran on (`cell.system`: the
kernel's release, the file systems of its data and scratch, the page size, the cgroup
version, the hard limit on its group, and whether it is alone there). A cell of a
`thresholds` subset also samples, every millisecond, the peak of the freed blocks that the
page backend keeps (`cell.kept_peak_bytes`) and of the ledger and them at one moment
(`cell.held_peak_bytes`); a `grid` subset is timed, and nothing samples beside its runs. The kernel's
figures and the reserve's terms are run facts, for the reader of a failed run: the
report checks none against another. The report checks against the budget the part of the peak that
the budget covers (ADR 0030, "What the budget bounds"): the anonymous peak on Linux, the
peak footprint on macOS, the peak commit charge on Windows; else the parent's peak, and
the cell's own where the parent measured none.

**Rows.** One JSON object per line, in `exploratory/matrix/` unless `--out` says
otherwise: `kind` (`sweep`, `cell`, `skipped`, `absent`), `machine` (an id hashed from the host
name, the processor and the memory; the system, the architecture, the page size,
the shape), `matrix` (subset and its kind, shape, graph, family, operation, PageRank's
iterations, the run's `jobs`, thread cap, read mode, budget, whether the budget bounds the process, whether the cell is cold; in a `thresholds` subset the
threshold's name and bytes, what the cell must do there, `refused` or `runs`, and the
plan the sweep found there), `role` (`chosen`, `forced:<regime>`,
`default`, `tight`), `round`, `cell` or `sweep` (what the command printed: the plan document, the
regime, threads and budget, the status and refusal, the hash, the times, the ledger's
peak, the bytes read and their rate, in a cold cell what was cached after each
eviction, and the kernel's figures, the reserve's terms and the system above; a build's
row holds what `tools/matrix.py` read of the command line's document) and `process` (the peak and its kind, the OOM kills, the exit).

**The report** (`everygraph-bench matrix report`, exit status 1 when a guarantee is
broken outside the known list; `tools/matrix.py` passes that status on only with
`--check`) reads rows of one machine or of several and prints:

- every cell with its status, regime, threads, budget, hard limit, estimate, ledger
  peak, process peak, the kept blocks' peak and what the process's peak holds beyond the
  ledger and them, the kernel's peaks, its plan's reserve and terms, and bytes read;
- the guarantees, each with the number of times it was checked, then the broken ones:
  an OOM; an exit that is neither a result nor a refusal, or a signal; a refusal whose
  smallest budget did not then run; a cell one byte below a threshold that was not
  refused naming it, or a cell at a threshold that did not run; two result hashes for
  one graph, operation and iteration count, across budgets, thread counts, regimes, read modes and
  machines; a sweep that is not monotone, or a view whose estimate needs more than its
  parent's; an anonymous (or, where only that is known, total) peak above the budget;
  a cold cell with more than 1% of its file cached after an eviction; a cell that does
  not run under its peak plus its reserve: a second run that is killed, stopped at its
  timeout or not complete, whose limit is above the first run's peak plus its reserve,
  or whose regime, threads, read mode or estimate differ from the first run's (a first
  run whose limit was no more than its tight limit counts as checked). It lists the
  cold cells of the planner's choice that no run checked under their tight limit: the
  first run did not complete, or it ran above that limit and has no second run.
  It counts the
  cells at a threshold that ran another plan than the threshold's, the cells not run
  (above the run's limit, or no private copy), and the cells stopped at their timeout,
  which check no OOM up to it and nothing else. A process may run `--timeout` seconds
  (1800), or `--timeout-per-gib` seconds (900) for each GiB of the graph's file when
  that is longer: a cold cell at its smallest budget reads its file again and again. With `--matrix bench/matrix.toml`, a guarantee broken on a cell of
  the `[[known]]` list (a cause an issue tracks) names that issue and does not fail the
  report; `tools/matrix.py` and `matrix.yml` pass it;
- the row of the table of `docs/ux-contract.md` P-21 that each machine's cells belong to:
  the first `[[system]]` entry of `bench/matrix.toml` whose fields hold the system the
  cells recorded, and whether each ran alone in a group whose hard limit is its budget
  (a default cell, or a run with `--slack`, did not);
- from the timed rows only (a `grid` subset's, of a run with `--jobs 1`), the regret of each cell, paired by round as the regression gate pairs its cases: in
  each round the chosen plan's time over the time of a forced plan of the same round;
  the median of those ratios against the forced plan where it is largest, with its rank
  interval (95% from 6 rounds, else `[min, max]` at its confidence); the largest step
  in time between neighbouring budgets of each series (a cold and a warm run are not
  neighbours); the gap to the best known implementation
  from the `references` spec's rows (same algorithm, precision, threads, storage and
  measurement level), with `--references`;
- the default-budget cells; each cold cell with the most of its file still cached after
  an eviction; and the slow-drive runs: the bytes through the limiter and their measured
  rate.

Times are ratios inside one run; a matrix run is exploratory (docs/WORKER.md § 1). A large
regret, a step or a gap is a finding with an issue and a named cause.

Not built yet: the resident share's three ways (#447), a view's run
against its parent's (the sweep checks the planner's estimates only), and the sweeps of
fixed constants (no product setting overrides them yet).

## Comparison runners

`runners/run.py TOOL TASK --graph DIR …` runs one task of one tool and prints one JSON
line naming exactly what it called (`algorithm`, `options`) and the tool's version;
the specs store those fields in every row. `seconds` is the tool's call alone: loading
is `load_seconds`, and turning the answer into a result (summing scores, modularity)
happens after the clock stops. The environment is `runners/uv.lock`; the specs'
preparation step runs `uv sync --frozen --project bench/runners` (it needs the network
the first time). The engines of `specs/engines.toml` run on cores 0–2 (`taskset`), as the lab pinned them.

| Tool | Spec | Version | Status |
|---|---|---|---|
| NetworKit | `baselines`, `references` | 11.3 (FINDINGS § A) | runs |
| python-igraph | `baselines`, `engines`, `references` | 1.0.0 | runs |
| GVE-Louvain, GVE-Leiden | `baselines`, `references` | commits of 2025-04-08, pinned in the spec | built by the spec from source |
| GAP Benchmark Suite | `kernels`, `references` | commit 941462c (2026-11-26) | built from source (`references/build.sh`); PageRank with `ScoreT = double`, SSSP also with `WeightT = double` |
| GBBS, ConnectIt | `references` | GBBS commit b1a90f5 (2023-05-18), the last with makefiles | built from source, through `references/gbbs_driver.cc` |
| Parallel-KCore | `references` | commit b4966c8 | built from source, through `references/ucr_driver.cc`; **no licence**: downloaded and built on the machine only, never committed |
| PASGAL | `references` | commit f7817ba | built from source, through `references/ucr_driver.cc` |
| COST line | `references` | frankmcsherry/COST d5bef75 (MIT) | `references/cost-line`: its union-find and PageRank loops |
| DuckDB (ingest) | `baselines` | 2.0.1 | runs |
| rustworkx | `engines` | 0.18.1 | runs |
| LadybugDB | `engines` | 0.22.3 (PyPI `ladybug`) | runs |
| GFQL (graphistry + polars) | `engines` | 0.62.2 + 2.1.0 | runs |
| DuckDB + DuckPGQ | `engines` | — | **unavailable**: needs DuckDB 1.3.2 next to 2.0.1 |
| Neo4j 5.26 + GDS | `engines` | — | **unavailable**: a server lifecycle not written yet |

`runners/run.py validate` runs each reference tool once with its result written out
and compares it with Everygraph's (the `references` spec does so before timing); the
`references` spec says what each check is. Known traps, kept in the runners: igraph's
PageRank is an exact PRPACK solve, not 20 iterations; GBBS's PageRank returns a zeroed
buffer when it stops at its iteration cap (`references/build.sh` patches the return);
PASGAL's SSSP on a graph marked symmetric assumes that (u, v) and (v, u) cost the same
(the `references` spec gives every tool costs of the undirected pairs); NetworKit's triangle count is `TriangleEdgeScore` summed and divided by 3
(not `LocalClusteringCoefficient`); rustworkx's 2-hop is a Python loop over a native
`neighbors()`; GFQL has no shortest-path operator.
