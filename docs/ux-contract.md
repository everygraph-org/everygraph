# The UX contract: preflight, progress, resume and messages

Status: specification for v0.1 (issue #13). Implemented by #40 (ingest preflight and
resume), #424 (the plan and `explain`), #425 (the command
line through the planner), #464 (Python) and #76 (Jupyter widget); every
other issue that runs for more than a moment obeys it.

**After the review of 2026-12** (`docs/research/review-2026-12/REPORT.md` § 6.7, § 6.8),
the plan holds exact memory, counted work and the choice made, never predicted time:
no machine probe, no time model, no seconds before the work starts. Time appears only
as measured: elapsed time, rates and the time left within a phase, from what this run
has done (§ 4.4), and the measured rates that `explain` shows after a run. The plan
also names its memory holders, its read mode and its resident share. § 9 items 29–33
record the departures from the approved previews.

This is the contract behind two of the product promises in `docs/DESIGN.md` § 2: the tool
says what it is about to do before it does it, and it survives being stopped. It covers
four things, the same on every surface: the **plan** shown before work starts, the
**progress** shown while it runs, what **stopping and running again** do, and the shape
of every **message**. Section 8 says how each rule is tested.

**Authority.** What is decided is in `design/DECISIONS.md`; the approved wording is in
`design/preview/cli.md` and `design/preview/api.md`; the approved layout is the typeset
form in `design/preview/style/terminal.html` and `notebook.html`, under the rules of
`design/preview/style/SPEC.md`. This document turns them into rules. Where the previews
were silent or disagreed, and where this document departs from their wording, the
choice and its reason are listed in § 9 "Decided here" and nowhere else.

**Every figure in a transcript is invented.** The sizes, counts, durations and rates
below are carried over from the approved previews, or made up in the same spirit for
cases the previews do not show (a 2.6 B-node graph, a byte count per edge record), to
show shape and arithmetic. None is
a measurement, an estimate of real performance or a target. The handful of thresholds
this document introduces are marked *placeholder*: the implementing issue sets the value,
the rule stays.

**Rule identifiers.** Rules are numbered (`S-1`, `P-3`, …) so that tests and reviews can
cite them. "Must" is a requirement on the implementation.

---

## 1. Terms

| Term | Meaning |
|---|---|
| surface | Where a person meets the engine: `cli` (the `everygraph` command), `python` (calls from a prompt or a script; text on standard error), `notebook` (Jupyter: cards and the map widget). |
| operation | One command or one API call, from start to its final message. |
| phase | A named, ordered part of an operation with its own progress line. An operation has one or more. |
| plan | What the engine decided before starting: what it detected, how it will run, what that costs. A value (`Plan` in Python, JSON on the command line), not only text. |
| long operation | One whose counted work reads at least `B_PLAN` = 1 GB (*placeholder*): input bytes for a build, edge bytes × passes for an operation on a graph. Counted from the file and the operation's registry entry, never predicted in seconds. |
| memory budget | The limit on memory the engine may own, set by `memory=` / `--memory`. "Budget" never means anything else (SPEC, last section). |
| scratch | Temporary files of a running operation, in the job's scratch directory `.everygraph-ID` (§ 5.3). The directory in which that one is created is the **scratch root**: `--temp-dir`, `temp_dir=` or `EVERYGRAPH_TEMP_DIR` when one is given (`design/DECISIONS.md`, "Where scratch goes"). When none is given, the scratch root is the directory of the output file; for an operation that writes no file, the directory of the graph file; for a graph held in memory, the system temporary directory, where scratch on a memory-backed file system counts against the memory budget. P-18 is that rule. The system temporary directory is never the default for an operation on a file. |
| job | The work an operation does, identified by its fingerprint (§ 5.3): running the same command again is the same job. |
| refusal | A plan that cannot be carried out inside the limits, reported before any work. |
| rendering | The form text takes on a stream: colour and Unicode, no colour, ASCII, or piped (§ 2.2). |

---

## 2. Streams, renderings and typography

These rules apply to everything in §§ 3–6.

### 2.1 What goes where

| | `cli` | `python` | `notebook` |
|---|---|---|---|
| The result as data (a table, a path, a file's description) | standard output | the returned object; its `repr` | the returned object; its card |
| A result's summary (the summary of communities that `run communities` prints, the lines of `query path`) | standard output: it is the result; with `--top N` the table follows it; with `--json` the document's `summary` holds it | the returned object's `repr` | the returned object's card |
| The summary of an input (§ 3.4), plan, progress, result line, hints | standard error | `sys.stderr` | one card in the cell's output, updated in place |
| Warnings of an operation (§ 6.2) | standard error | `sys.stderr`, through the progress channel | a notice card |
| A result cut short (§ 6.2) | standard error | a `warnings` warning of category `eg.TruncatedWarning` | the result's card carries the "Cut short." note of `notebook.html` cell 8, and the same warning is issued (M-12) |
| A result that did not converge (§ 6.2) | standard error | a `warnings` warning of category `eg.ConvergenceWarning` | the same warning (M-13) |
| Errors and refusals | standard error, and the exit code (§ 6.4) | an exception (§ 6.1) | the error card, traceback folded |
| A plan asked for on its own (`--dry-run`, `dry_run=True`, `explain`) | standard output, all of it — headline, summary, plan, `phases`, `result` and the closing `Dry run: nothing was written.` with its hint: the plan is the result | the returned `Plan`; nothing is printed | the returned `Plan`; its card |

- **S-1** Standard output of the command carries only what a program would consume: the
  result, and nothing else. `everygraph info`, `doctor`, `--help` and `--version` are
  results, and so is the summary a result prints above its table (the summary of
  communities). Everything about *how the work is going* is on standard error. Every
  command says when its standard output cannot be written, as a full disk cannot, and ends
  with exit status 1 (§ 6.4); a reader that closed the pipe asked for no more, and the
  command ends in silence with the status that it would have had.
- **S-2** With `--json`, standard output is exactly one JSON document in every outcome:
  the result — the result document of `docs/api-sketch.md` § 5.3 for a table, the
  file document of § 4.7 for an operation that makes a file (`ingest`, `map`,
  `export`); the plan with `--dry-run`; the error document of § 6.1 when the command
  fails or is refused, a usage error included; the stop document of § 5.4 when it is
  stopped (exit status 130 or 143). Standard error keeps the plan, progress and
  warnings; it does not repeat the final message. A plan asked for on its own
  (`--dry-run --json`, `explain --json`) is the document alone: standard error is
  empty.
- **S-3** A library call prints only through the progress channel, and only when
  `progress=True` (the default). `progress=False` prints nothing; `progress=f` sends
  the events of § 4.6 to `f` and prints nothing. Results never print themselves. The
  two exceptions are a result cut short and one that did not converge (§ 6.2): they are
  reported with Python's `warnings.warn(…, eg.TruncatedWarning)` and
  `eg.ConvergenceWarning`, so Python's own warning filters show them, silence them or
  turn them into errors, whatever `progress` says.
- **S-4** Nothing ever waits for an answer. There is no confirmation prompt and no
  `--yes`; standard input is not read except as data.
- **S-5** Text is English only in 0.1.

### 2.2 The four renderings

One source of text, rendered per stream. Colour and symbols are an enhancement; the other
forms are complete on their own.

| Rendering | When | What changes |
|---|---|---|
| Colour and Unicode | The stream is a terminal, its encoding is UTF-8, and colour is not turned off. | The full form. |
| No colour | `NO_COLOR` is set to a non-empty value, or `TERM=dumb`. | Colour, bold and dim are removed. Symbols and words carry the status. |
| ASCII only | The terminal's encoding is not UTF-8. | Every symbol is replaced as in § 2.3. Colour is decided separately. |
| Piped | The stream is not a terminal (a pipe, a file, a job log). | ASCII, no colour, nothing redrawn, no bars: one line per finished phase (§ 4.5). Tables on standard output become tab-separated (§ 2.6). |

- **S-6** The rendering is chosen per stream: standard output and standard error are
  examined separately.
- **S-7** Colour uses six instructions and nothing else: reset, bold, faint, green,
  yellow, red. No background is set, no exact colour value is sent, and "bright black"
  is never used for dim.
- **S-8** Colour goes on the symbol, never on the sentence: green on `✓`, red on `✗`,
  yellow on `!`. Bold marks the headline of a block (a file name, the sentence of an
  error or warning) and anything meant to be copied and run: the suggested next command,
  an option in "Ways forward", a URL. Dim marks labels, table headers, the prompt, the
  finished bar and secondary remarks.
- **S-10** Progress also takes the piped form — ASCII, nothing redrawn, no bars, one line
  per finished phase (§ 4.5) — on a terminal under `TERM=dumb`, and whenever
  `--progress=plain` is given. Redrawn bars are noise for a screen reader, and
  `TERM=dumb` alone only removed colour (added 2026-11-25, `docs/research/README.md`
  H6; `docs/research/sota-human-factors.md` § 3, challenge 6). The rest of the stream
  keeps the rendering the table above gives it: tables on standard output stay aligned
  on a terminal.

### 2.3 Symbols and fallbacks

| Unicode | ASCII | Meaning | Width change |
|---|---|---|---|
| `✓` | `ok` | Done; a check that passed. | +1 |
| `✗` | `error:` | Refused or failed. Always followed by one sentence. | +5 |
| `!` | `warning:` | It will go on, but there is something to know. | +7 |
| `█` | `#` | A filled cell of a progress bar. | 0 |
| `░` | `.` | A cell not yet filled. | 0 |
| `·` | `\|` | Separates facts on one line. | 0 |
| `—` | `-` | Joins a statement to its reason. | 0 |
| `→` | `->` | Becomes; leads to. | +1 |
| `…` | `...` | Something was shortened; a range. | +2 |
| `×` | `x` | Times, in arithmetic. | 0 |
| `≤` | `<=` | At most: a bound with no known least. | +1 |

The command prints no box-drawing characters: its tables are aligned with spaces. The
Python text forms of tables and paths (`docs/api-sketch.md` § 3) do use them, with these
fallbacks: `─` → `-`, `│` → `|`, every corner and junction → `+`, `▶` → `>`.

- **S-9** No other character outside ASCII is printed by the engine. Data (identifiers,
  column names, file names) is printed as it is.

### 2.4 Width

- **W-1** Nothing printed for a person is wider than 80 columns, in any rendering. A
  wider terminal changes nothing, so a transcript pasted into an issue looks the way it
  did on screen.
- **W-2** A line that is redrawn in place stops at column 78: a progress line that wraps
  cannot be redrawn.
- **W-3** Because some fallbacks are wider (§ 2.3), the Unicode form of a line may use at
  most the width that leaves room for them. Where a line cannot (a path of several
  identifiers), the ASCII form wraps before a `->`, never inside an identifier.
- **W-4** An identifier too long for its place is shortened in the middle on a terminal
  — the first six and the last four characters around `…`, as in `0x28c6…1d60` — and
  never in piped or machine output, nor in what a command accepts.
- **W-5** Machine output is exempt: tab-separated rows and JSON are as long as the data.
- **W-6** In a terminal narrower than 80 columns a progress line gives up its bar first,
  then its detail; other lines are left to the terminal to wrap.

### 2.5 Alignment

- Two spaces of indent under a headline, four under a sub-heading. No tabs.
- In label-and-value blocks the label is lowercase and dim; the summary, plan and stop
  blocks use a label field of 10 columns, so values start at column 13. The step-table
  form of an `explain` plan (§ 3.4) has its own grid, as typeset in `notebook.html`:
  labels `fits`, `why`, `reads`, `measured` in a field of 9 columns, values from column 12;
  step numbers at column 3, steps from column 6, then the place, the memory
  right-aligned, and the work, each separated by at least two spaces.
- Text is left-aligned; numbers are right-aligned so digits of the same weight sit under
  each other; a column of decimals shows the same number of decimals on every row.
- A table header aligns like its column, is dim, and is the column's real name, so it can
  be typed back. At least two spaces between columns; no rules, borders or stripes.

### 2.6 Numbers, sizes, times

| Kind | Rule | Examples |
|---|---|---|
| Count in a result | Exact, with thousands separators. | `1,830,397,917` |
| Count that is an estimate, in a label-and-value line | Rounded to three significant digits before the suffix is chosen, with a suffix `k`, `M`, `B` (10³, 10⁶, 10⁹), preceded by `~`: 999,960 is `~1.00 M`. | `~212 M distinct` |
| Any estimate, in a sentence | The word "about". | `about 60 GB` |
| Number meant to be copied | No separators. In Python code, `_` separators are allowed. | `--memory 6GB`, `transfers.csv:48211907`, `limit=100_000` |
| Size | `B` (bytes, below 1 kB, a whole number), then `kB`, `MB`, `GB`, `TB`, powers of 10 (`GB` = 10⁹ bytes). Exact sizes and budgets: one decimal below 100. Estimates and what the machine reports: two significant digits. | `28 B`, `38.2 GB`, `8.0 GB`; `61 GB scratch`, `44 GB free` |
| Duration | Below 1 s: `ms`. Below 1 min: whole seconds. Below 1 h: `M min S s`. From 1 h: `H h M min`. No zero padding; zero parts are left out. | `1.3 ms`, `38 s`, `1 min 41 s`, `2 h 5 min` |
| Time left in a running phase (§ 4.4, the only duration not yet measured) | Rounded to 5 s below 1 min, 10 s below 10 min, 1 min below 1 h, 5 min from 1 h. | `about 15 s left`, `about 2 min left` |
| Rate | The unit per second, sizes and counts as above. | `1.9 GB/s`, `5.6 M/s` |
| Percentage of progress | A whole number. | `61%` |
| Share in a result | Two decimals. | `8.57%` |
| Date and time | ISO 8601; a range uses ` … `. | `2024-01-01 … 2024-12-31` |
| Age | The largest unit only. | `6 min ago`, `3 days ago` |

In a terminal the space between a number and its unit is an ordinary space.

- **N-1** A number is never printed with more digits than are known. Before the input
  has been read in full, a count is either exact from the file's own metadata (the row
  count of a Parquet file) or an estimate marked with `~`. A sample that covers the
  whole file (a small text file) gives exact counts, with basis `exact` (P-7):
  `tiny.csv · 28 B · 6 rows`.
- **N-2** In piped tables and JSON, numbers are plain: no separators, no units; sizes
  are bytes and durations are seconds, and the key says so (`needs_bytes`,
  `elapsed_seconds`).

---

## 3. Preflight

### 3.1 When

- **P-1** Every operation is planned before it does any work. No scratch and no output
  byte is written until a plan exists and fits.
- **P-2** The plan is computed when the command or call starts, from four sources, none
  of which reads the whole input:

  | Source | Gives | Owner |
  |---|---|---|
  | The file's size and metadata, and a sample of its rows | format, columns, identifier type, estimated rows and distinct identifiers | #40 |
  | The graph file's table of contents and the headers of its sections (`docs/spec/eg-container.md` § 4, `docs/spec/eg-adjacency.md` § 3) | nodes, edges, direction, columns, what is already computed | #28, #39 |
  | The operation's registry entry and the graph's statistics section | memory per holder, passes or a bound on them, scratch, output size: formulas over counts, never machine constants | #418 (engine registry), #422 (graph stats) |
  | What the operating system reports now | cores, memory installed, free and limited by a container, free disk in the scratch and output directories, and whether the scratch root is on a memory-backed file system (`tmpfs`, `ramfs`) | #424 (planner v2) |

  Free memory and free disk are read at that moment, not cached. A figure the platform
  does not report is absent from the plan, never written as 0. Nothing is timed and no
  storage kind is guessed before the run: the read rate is measured in the first pass
  (§ 3.3).
- **P-3** The plan block and the progress lines are printed, without being asked,
  exactly when the operation is long (§ 1). A short operation prints neither: only its
  result. Three things do not depend on length: an operation that reads a file always
  prints its headline and summary (what it understood is worth four lines every time,
  and it is where a guessed direction is stated); a plan is always printed for
  `--dry-run`, and returned for `dry_run=True` and `explain`; a plan is always part of
  a refusal.
- **P-4** After the plan is printed the work starts at once (S-4).
- **P-5** Before starting, the engine checks, in this order, and refuses on the first
  failure (§ 3.5):
  1. what the plan holds until its checkpoint fits the memory budget (P-22) — and, when the scratch
     root is on a memory-backed file system, that memory plus the upper bound of the
     scratch estimate fits it (P-18);
  2. the scratch directory has room for the upper bound of the scratch estimate;
  3. the output directory has room for the upper bound of the output estimate, and the
     output can be created there.

  The result that an operation keeps in its graph file is no output that it refuses for:
  when the file cannot take it, for its disk or because it cannot be written, the run
  starts, one line before the work says that the result will not be kept, and the plan
  says it too (`output.unkept`, § 3.6; U4 of `design/preview/first-use.md`).
  When the output is on the disk of the graph file, by its device and not by its path, it
  goes first: the result is kept only if both fit.
- **P-16** A memory budget larger than the machine's memory in all (or than the
  container's limit, when that is lower) is refused before any work, as a usage error
  (exit status 2; in Python a `ValueError` with the same text): what was asked, what the
  machine has, and the ways forward. It is never silently lowered: only one above the
  limit by less than a page is taken as the limit, because Linux cuts the limit of a
  container down to whole pages (`--memory 400MB` under a limit of 400,000,000 bytes). The
  two figures of the refusal never read alike. The way `what is
  free now` types what is free rounded down to a budget that can be typed, never more
  than is free; when less is free than the reserve of the process and one thread
  (P-21), which every budget that works holds, the way is the least a way offers
  (P-11), with `at least this; the whole run may need more`.
- **P-17** A budget above what is free now but within the machine's memory is honoured.
  The plan says so on a second `budget` line (§ 3.4), because the system may have to
  swap or evict other programs' memory to give it.
- **P-18** Scratch on a memory-backed file system is memory. When the scratch root is
  one, the preflight counts the scratch's upper bound against the memory budget; if the
  two together do not fit, the refusal offers `--temp-dir` (`temp_dir=`) with a
  directory on a disk, and a larger budget only if one would work (P-15). An ingest
  counts there, in every stage of its plan, the files that are there with it: the plain
  copy of a compressed input, the runs and the sections of the identifier dictionary, what
  a job keeps, and the items sent to their buckets. A plan counts an
  identifier that is read more than once by the most its runs or its tables take on the
  threads planned, whichever thread reads which part of the input, so the budget that a
  refusal names after the read holds for every run on those threads. During
  the run each file is reserved in the ledger before it is written, so a run that needs
  more is refused (P-22), never ended by the system.

### 3.2 Fields of a plan

| Field | What it holds | In text |
|---|---|---|
| `operation`, `parameters`, `call` | What was asked, with every default resolved; the call and the command that reproduce it. | — |
| `input` | For an operation that reads a file: path, size, format, compression, rows. | headline |
| `graph` | For an operation on a graph: path, size, nodes, edges, direction; and `hints`, the counts that only the file's kept results give, each with the result it came from, or `null` when no kept result gives it: the nodes of the largest component and their share, and the levels of a breadth-first search (its hops and one; a search cut by `max_hops` gives none). | headline |
| `detected` | What was understood from the input: identifier type and distinct count; direction and where it came from (the caller, a comment at the head of the file, the column names, the default); how repeated edges and self-loops are treated; whether two columns that may be two types of node are read as one set; each column and its role, the first 100 of those that are not read included; the comments at the head that were passed over. | `ids`, `edges`, `nodes`, `columns`, `comments` |
| `machine` | Physical cores and hardware threads; memory installed and free, and a container limit if there is one; free disk. | `machine` |
| `budget` | The memory budget and where it came from (the argument, the environment, the default); threads. | `budget` |
| `regime` | How the operation will run, as one of four names, and the reason with its arithmetic; the read mode and the resident share. | `plan`; `reads` in `explain` |
| `holders` | Each holder of memory (per-node state, buffers, indexes, a resident share of the edges), the stage of the run it belongs to, the bytes it needs at the least and the bytes it can reach, and whether it can work in less. The holders of a stage add up to it; the largest stage is the peak. | the step table |
| `steps` | For `explain`: each step, where its data is, the memory it holds, the work it does (passes, or a bound on them). | the step table |
| `phases` | The phases in order, each with its counted work and whether it will be reused from an earlier run. | `phases` (dry run); the progress lines |
| `estimate` | Peak memory, scratch disk, output size. Each is a value with a range and a basis (§ 3.3). No time. | `needs` |
| `measured` | Absent before a run. After one: passes, bytes read, the measured read rate and compute per byte, the elapsed time, and each change made at a pass boundary (§ 3.3). | `measured` in `explain` |
| `scratch`, `output` | Where scratch goes, where that choice came from, whether it is memory-backed, and how much is free there; what will be written and where. | `needs`, `result` |
| `fits`, `refusal` | Whether the plan can run inside the limits; if not, why and the ways forward (§ 3.5). | the refusal |

The four regimes. The planner (#424) chooses in the three steps of REPORT
§ 6.8 (exact feasibility, the obvious choice, adaptation at pass boundaries); this
contract fixes the names and the words.

| `regime.name` | Printed as | Chosen when |
|---|---|---|
| `in_memory` | `in memory` (ingest: `build in memory`) | Every holder fits the budget, and the graph's edges are in memory: a graph that was never written, or edges the page cache can keep beside the run (below). |
| `mapped` | `edges on disk, read as needed` | Every holder fits, the edges are not in memory, and the operation reads lists at random (point queries, frontier kernels), reads a directed graph's in-lists, or scans with readers that do not fit as a stream's. |
| `streamed` | `edges on disk, read in passes` | The operation scans the edges, every holder of its stream fits, and it does not run in memory: the edges are not in memory, or the holders fit only on a stream, whose reserve counts no page tables for the edges, which it does not read through the map (P-21). |
| `on_disk` | `build on disk` | A build (ingest, tiles) whose working data does not fit. |

The edges are in memory when their bytes S are no more than M, the memory the operating
system could give the page cache beside the run: M = min(machine available, limit
available) − what the process's ledger holds for other calls − the plan's peak. Each
figure counts the page cache the system can reclaim, the bytes of the data part it holds
(`cached`) among them, once: the machine's available memory (Linux `MemAvailable`) counts
it, and what a control group's limit leaves is the limit less the group's usage without
its file pages. So edges the page cache holds are in memory only when S ≤ M: beside a
larger peak the run would evict them. Under a limit equal to the budget, M is what the
budget leaves beside the plan. Where the platform reports no memory figure, the budget
stands for that memory, and the default budget is the smallest that fits (P-11), which
leaves the page cache none: at the default, edges that were written stay on disk. The
regime never changes the thread count.

`regime.read_mode` is how the operation reads the edges, chosen per run. `mapped`: in
place, through the graph file's memory map or from memory; every regime but `streamed`
reads so, and so does a graph that was never written. A streamed operation reads the
data part `direct` (around the page cache) in two cases. The page cache can neither keep
it nor already holds it: M, beside the peak of the stream that reads through the page
cache, is less than the edge bytes, and the page cache (`cachestat` or `mincore` on
Linux) does not hold them all. Or no plan fits on the fewest threads the operation
takes, and the budget does not hold that stream there: its reserve counts the page
cache's index of the edges (the edge bytes / 435, P-21) and a direct stream's does not,
so the smallest budget of a stream is the direct one's, the same whatever memory is free
(ADR 0035, decision 7). From the smallest budget of the stream that reads through the
page cache on the fewest threads the operation takes, the threads fall before a stream
reads direct; below that budget, the direct stream runs on the fewest threads the
operation takes, so that threads never fall as the budget grows. Where the earlier calls
on the graph left the index of the edges charged (P-21), a direct stream counts it too
and needs no less: the stream stays `buffered`. A few cached pages, such as the read-ahead of opening the file's index, do not
decide. It reads `buffered` otherwise, because the page cache then serves the repeated
passes and the repeated calls; the number of passes does not decide. Direct reads are
used on Linux only: macOS, Windows, a graph file on a file system held in memory (tmpfs,
ramfs), a file system that refuses a direct open or a direct read of one block, and a
system where the file cannot be opened again for direct reads read buffered, and the
reason says so; the smallest budget of a stream is larger there by the index. Some file
systems take a direct open and serve it through the page cache: ext4 with
`data=journal`, fs-verity, inline data, or fscrypt without inline encryption, btrfs for
compressed extents, and f2fs for compressed, verity or inline-data files and fscrypt
without inline encryption. A stream there is planned `direct` and its reserve counts no
index of the edges, which the system holds: these file systems are not covered (P-21).
Where the page cache's figure is unknown (other platforms, a file of another user), it
counts as none. `regime.read_mode_reason` says why, in the words the `reads` line prints, and `regime.read_mode_because` by its code:

| Reason | Code | When |
|---|---|---|
| `in place, through the graph file's memory map` | `map` | not streamed |
| `in place, from memory` | `memory` | a graph that was never written |
| `the page cache can keep the edges: 12 GB free` | `fits` | buffered: M is at least the edge bytes |
| `the page cache holds 2.1 GB of the edges` | `cached` | buffered: the page cache can keep the edges only with the bytes it holds of them |
| `the free memory is not known` | `unknown` | buffered: the platform reports no memory figure |
| `the page cache cannot keep the edges: 1.2 GB free` | `too_small` | direct: M, its cached bytes of the edges included once, is less than the edge bytes |
| `the budget lacks 423 kB to read through the page cache` | `budget` | direct: the memory free does not ask for it, no plan fits on the fewest threads, and the budget lacks these bytes, rounded up, of the stream that reads through the page cache on them |
| `this platform reads through the page cache` | `platform` | buffered in place of direct: macOS, Windows |
| `the graph file is on a file system held in memory` | `memory_backed` | buffered in place of direct: tmpfs, ramfs |
| `the file system refuses direct reads` | `refused` | buffered in place of direct: the direct open, or the direct read of one block, failed |
| `the graph file cannot be opened for direct reads` | `unopened` | buffered in place of direct: the file could not be opened again (on Linux through `/proc/self/fd`) |
| `forced` | `forced` | an expert override (#424) |

The facts of the run (`meta.run.read_mode`, `docs/api-sketch.md` § 5.3) say how it
read, and `meta.run.bytes_read` the bytes a stream read, counted in its own read path.

`regime.resident_share` is the share of the edge bytes that a streamed operation holds
in memory across passes, from 0 to 1. It is 0 in the other regimes, whose `name` and
`read_mode` say where the edges are. It starts at 0 for a streamed
operation; after the first pass the executor may raise it, from the rates it measured,
when budget is left and the operation re-reads its data (REPORT § 6.8, step 3). Every
such change happens at a pass boundary, never changes a result (DESIGN D14), and is
listed in `measured.changes`.

- **P-6** The reason always carries its arithmetic: `the graph is 4.6× the memory
  budget`, `the graph fits the memory budget`, and for edges in memory beside the budget
  `the page cache can keep the graph: 12 GB free` (M) or `the page cache holds the
  graph`. At the default budget of a system that reports no memory figure (P-11),
  edges on disk have the reason `the system reports no memory figure`. Below 1× on
  disk, the reason says the cause: `the graph is 0.1× the memory budget, and the state
  leaves 1.9 MB of it`, and for a build `…, and the rest of the build leaves 23.9 MB of
  it` (E16, E17 of `design/preview/explain.md`). A choice of regime is never printed
  without one. The ratio is `regime.working_bytes / budget.memory_bytes`, printed with
  one decimal, where `working_bytes` is the graph as the operation must handle it:
  for an operation on a graph, the size of the edge data it reads (the map example
  below: 9.3 GB of edges against 8.0 GB, `1.2×`); for a build, the edge records the
  build sorts, rows × bytes per record (the ingest example: 1,830,402,118 rows ×
  20 bytes — two 4-byte node numbers, an 8-byte weight, a 4-byte time — is
  36.6 GB against 8.0 GB, `4.6×`; the record size is invented, like every figure here).

### 3.3 Estimates, counts and what is measured

- **P-7** Every estimate is a triple — `value`, `low`, `high` — with a `basis`:
  `exact` (known, `low` = `value` = `high`), `sampled` (from a sample of the input) or
  `model` (counted from the registry's formulas and the file's statistics). For peak
  memory, `high` is a bound: the memory ledger refuses any reservation past it, so a run
  never exceeds it. For a sampled quantity, `[low, high]` is the range the sample allows;
  an actual outside it is a finding with an issue, not a failed bar.
- **P-8** In text, the form follows the range:

  | Range | Form | Example |
  |---|---|---|
  | exact | the number | `1,830,402,118 rows` |
  | `low` and `high` within 30 % of `value` | the number, rounded as in § 2.6 | `peak 5.9 GB` |
  | wider | "about" and one or two significant digits | `about 60 GB scratch` |
  | open-ended (the operation runs until it converges) | the bound on passes, or the expected number with "about" | `about 12 passes` |

- **P-9** The actual figures are recorded next to the estimates when the operation ends:
  in the ingest report (#36, #40), in the run facts of every result (#419), in the
  `result` event (§ 4.6) and in the `--json` document. The relative error is
  `(actual − value) / actual` for each of the three quantities. When the actual is 0
  (an operation that used no scratch), the relative error is `0` if `value` is 0 too,
  and otherwise undefined: it is recorded as `null`, next to the absolute error
  `value − actual` in the quantity's unit. An estimate and its actual count the same
  memory: in the run facts of a result, the actual peak is the most the run's own
  budget held, and the estimate is what the plan counted for that budget, without the
  open graph's indexes, what the session kept before the run and the memory outside the
  ledger (P-21), which no ledger measures. The `result` event of a call compares the
  same two figures, also for a result that the graph file serves, whose figures are
  those of the lookup. The `result` event of a read compares the most the build's own
  budget held with what the build's plans counted for that budget. Until its cut a build
  has no bound, and may hold its whole budget; the plan made at a cut counts what the
  build holds from there on. So the estimate is the larger of what that budget held when
  the build reached its last cut and what the plan made there counts ahead, not the
  budget: a small read at a large budget is compared with what it builds. A read that
  its graph file serves compares what the opening of the graph held
  with what its plan counted for it, the same figure. The validation matrix
  (`everygraph-bench matrix report`) records these errors in every cell; no test depends on a
  wall time measured under load.
- **P-19** No time is predicted. A plan, a dry run and `explain` before a run show
  no duration, and no field of the plan holds seconds. Time appears only as measured:
  the elapsed time of each phase, the rate and the time left within a running phase
  (§ 4.4), and, after a run, the `measured` part of the plan. *Production planners
  (DuckDB, Neo4j GDS, Spark's adaptive execution) estimate memory, not time; our own
  time model was off by up to 7.8× out of sample (REPORT § 1, item 1).*
- **P-20** After a run, `explain` and the plan's `measured` part give: the passes made,
  the bytes read, the read rate and the compute time per byte the executor measured,
  the fixed cost, the elapsed time, and every change made at a pass boundary (a
  resident share raised, a read mode switched) with the pass it took effect. These are
  what the run did on this machine, not a forecast for another. The read rate is the
  bytes the stream read over the wall time during which at least one of its readers
  waited for a read. The compute per byte is the processor time, user and system, of
  the threads of the call's own pool, from the first phase to the end, over the bytes
  read: other work in the process (another call, the host's own threads) is not
  counted. Where the platform gives no processor time of a thread, it is null, never
  the process's; a processor time of 0 is below the clock's resolution (Windows counts
  it in ticks of about 15.6 ms), so no compute per byte is given for it. The call's
  time starts once it holds its graph, so a wait for another call on the same graph is
  not counted, and the user's progress function is left out of it. The fixed cost is
  the wall time from then to the first phase: the graph's parts opened, the plan made,
  the stream opened. The passes are the scans of the lists; a frontier step (a search,
  k-core) is not a pass, so for a kernel that reads by frontiers the bytes read over
  the passes are not the bytes of a pass. A figure that was not measured is null: a run
  in memory reads no bytes, so it has no read rate and no compute per byte. The run's
  facts hold the counts they come from (`meta.run.read_ns`, `cpu_ns`, `fixed_ns`,
  `bytes_read`), and nothing is kept between runs.

### 3.4 Text form

The plan is at most four blocks, in this order, separated by one empty line.

1. **Headline.** The file's name in bold, its size, its rows or its nodes and edges.
2. **Summary** — only for an operation that reads an input the engine has not seen
   (`ingest`, `eg.read`), and then always (P-3): `ids`, `edges`,
   `columns`, and where they have something to say `nodes` and `comments`.
3. **Plan block** — when the operation is long, always these four lines: `machine`,
   `budget`, `plan`, `needs`.
4. **Then** the progress lines (§ 4) for a run, or the two lines `phases` and `result`
   and a closing sentence for a dry run.

<!-- block: ingest-plan -->
```console
$ everygraph ingest transfers.parquet --source from --target to \
      --weight value --time block_time
transfers.parquet · 38.2 GB · 1,830,402,118 rows

  ids       hex addresses (20 bytes) · ~212 M distinct
  edges     directed · duplicates kept as events · self-loops dropped
  columns   value → weight · block_time → time · ignored: gas, nonce, input

  machine   16 cores · 61 GB RAM (16 GB free) · 1.4 TB free on disk
  budget    8.0 GB memory (default)
  plan      build on disk — the graph is 4.6× the memory budget
  needs     peak 5.9 GB · 61 GB scratch · result 9.3 GB
```

Rules for the lines:

| Line | Content, in order | Variants |
|---|---|---|
| headline | name · size · rows | `~1.83 B rows` when the count is sampled (a text file); `no valid row` when none that was looked at is one, and the `columns` line then says nothing of how a time is read; for a graph: name · size · nodes · edges |
| `ids` | kind of identifier (width) · distinct count | kinds: `integers`, `hex addresses (20 bytes)`, `text`; `text (negative and above 2^63 - 1: no 64-bit integer type holds both)` for decimal integers that no 64-bit integer type holds together; `text (00100 starts with a zero: as an integer it would be 100)` |
| `nodes` | `one set: user 1 and film 1 are the same node` | only when the names of the two columns are no known pair of a direction and the identifiers are integers or text, which two types of node may share; without a header `one set: 1 in column 1 and 1 in column 2 are the same node` |
| `edges` | direction · repeated edges · self-loops | repeated edges `duplicates kept as events`, `duplicates collapsed` or `duplicates summed`, for the options `duplicates="events"`, `"collapse"`, `"sum"` (#36); `self-loops dropped` or `self-loops kept`; `directed (from the column names)` or `undirected (the column names give no direction)` when the caller did not say; `directed (from the comment # Directed graph)`, `undirected (from the comment % sym)` when a comment at the head of the file says it; a second line, aligned with the first value, when one does not fit |
| `columns` | each used column `name → role` · `ignored:` the rest | `a → source · b → target` first when they were detected rather than given; more than three ignored columns are counted: `ignored: 12 columns`; without a header the names are `column 3`, and so is that of a column whose name is empty: `ignored: column 1 (it has no name)`; a time has its unit, `when → time (milliseconds)`, or `when → time (whole numbers, as written; a unit: --time-unit ms)` (in Python `time_unit="ms"`); as many as fit on a line, the next under the first; then `to choose: --source NAME --target NAME` (in Python `to choose: source="NAME", target="NAME"`) when the names of a header are no known pair (`from`/`to`, `source`/`target`, `src`/`dst`), neither end was asked for and a column with a name is left |
| `comments` | `4 lines at the head, the first: ` and the start of that line, cut with `…` | only when lines at the head were passed over; a second line, `if they are rows: --no-comments` (in Python `comments=False`), when one of them has as many fields as the first row and no blank after its `#` or `%` |
| `machine` | physical cores · memory installed (free) · free disk where scratch and output go | `(8.0 GB allowed by the container)` in place of the free figure when a limit is lower; a figure the platform does not report is left out, never shown as 0 |
| `budget` | size `memory` (where it came from) | `(default)`, `(--memory)`, `(memory=)`, `(EVERYGRAPH_MEMORY)`, `(set when the graph was opened)` for a default given to `eg.read` or `eg.open` (origin `graph`); when the budget is more than is free now (P-17), a second line aligned with the value: `more than the 16 GB free now: the system may swap`; at the default of a system that reports no memory figure (P-11), the second line `the smallest that fits: the system reports no memory figure`; at a default of 0 because less than the process's reserve is free (P-11), the second line `the 30 MB free now is less than the process's reserve` |
| `plan` | regime `—` reason | § 3.2; a line past 80 columns breaks between clauses, after a `,` or a `;`, and goes on under the value (E16, E17 of `design/preview/explain.md`) |
| `needs` | `peak` memory · scratch, and `in` its root when that is not the default (`61 GB scratch in /data/tmp`) · `result` size; never a time (P-19) | `no scratch` when none; `result 1.7 GB in transfers.eg` when the result is stored inside the graph file |

- **P-10** The summary states rules and estimates, never a count that needs the whole
  file (N-1). Exact counts of what was dropped appear in the result block (§ 4.4).
- **P-11** The default memory budget is the smaller of a share of the memory the
  process may use (the cgroup or job limit if set, else physical memory) and the memory
  the process can take when the run starts, less a reserve; on Windows it is also at
  most the commit charge available. The budget is the process's: every graph and every
  call of the process share it. The default of a call is read when the call starts, and
  is at most what the other graphs and calls of the process leave. So a default is never
  above what is free now (P-17 concerns a budget the user gives).
  - *The share* is four fifths. It is a *placeholder*, accepted only if no cell of the
    validation matrix (#426) runs out of memory at the default.
  - *What the process can take* is the least of the machine's available memory, what a
    limit leaves, and on Windows the commit charge left.
  - *The reserve* is that of P-21 for the process and its threads, with nothing mapped
    and nothing held: `16 MiB + t × 2 MiB`. It stays free beside the process, because
    the system's figure of what is available is an estimate. Taking only this reserve
    off what is available is a *placeholder*, accepted only if the validation matrix
    (#426) finds that the default leaves the other processes enough. When less than the
    reserve is free, the default is 0 and the `budget` line says why; a refusal for the
    process's own memory says it in its sentence: `Everygraph needs 50.3 MB for the
    process's reserve on 16 threads. The default budget is 0 B: the 19 MB free now is
    less than the process's reserve.` (E11 of `design/preview/explain.md`). No way
    forward offers a budget above the machine (P-16): on a machine with less than
    100 MB, the least a way offers is the reserve of the process and one thread
    (`--memory 19MB`), and below that the way is `a machine with at least 100 MB of
    memory`. A budget that does not hold the process itself (`It is what the process
    itself takes, whatever it does.`) is offered that reserve and 1 MiB, which opens a
    small graph: `--memory 20MB`, on both surfaces. A command that takes no `--memory`
    (`info`, `verify`) is offered the variable: `EVERYGRAPH_MEMORY=20MB`. The refusal of `run` and `explain` at a default
    that does not hold the process, or the open graph beside it, names the smallest
    budget of the call in one step: the call is planned, not run, in a ledger of what is
    free now, and the ways forward are those of its plan's refusal (`--memory 21MB  the
    smallest budget that works`). Where what is free does not hold the open graph, the
    way stays the least a budget holds. `info`, `export` and `verify` check their
    reserve first (the process, their threads, and the page tables and the page cache's
    index of the mapped file),
    and take their default on the threads they run on. A budget below the reserve is
    refused with that figure as a lower bound: these commands do not plan, so
    `smallest_budget_bytes` is null and the way says `at least this; the whole run may
    need more`. On one thread the sentence is that of the process's reserve; on several
    it says `Everygraph needs 50.3 MB for the process's reserve on 16 threads.`, and
    the first way is one thread where the machine has its reserve (`--memory 19MB
    --threads 1`, or `--threads 1` alone when the budget given holds it), then the
    budget for all the threads.
  - Linux, macOS and Windows report these figures. On a system that reports none, the
    default is the smallest budget that fits the plan on its threads, and the plan says
    why on its `budget` line; a graph file's edges then stay on disk. A read, whose
    smallest budget is not known before its input is read, has no default there and
    asks for a budget (`eg.read`, until #668 decides a build at its
    cut; the command line's `ingest`, `info`, `export` and `verify` take 8 GB until
    #425, while `run` plans).
  - The `budget` line always says where the figure came from. This is the one setting a
    user may give; nothing else needs configuring.
- **P-21** The budget bounds the process, and the ledger gets the budget less a
  **reserve** for the memory that no ledger counts. A plan's `peak` and its smallest
  budget include the reserve, so a run at its smallest budget fits under a hard limit
  equal to the budget (Linux `MemoryMax`). The reserve of a call on `t` threads that
  holds `m` bytes of files through the system and `l` bytes in its ledger is
  `16 MiB + t × 2 MiB + (m + l) / 511 + m / 435`:
  - *16 MiB, the process.* The runtime's data, the main thread's stack, the
    allocator's first arena and the kernel's memory for the process. A process holds
    it once, whatever number of calls it makes at a time.
  - *2 MiB a thread.* The touched pages of its stack, its kernel stack (16 KiB on
    Linux), and the heap it holds beyond the ledger.

  The heap beyond the ledger is a count. The command line and the Python module have
  one allocator (`everygraph_io::Heap`, ADR 0031): it maps every block of 128 KiB or
  more and, on Unix, serves the blocks from a page up from slabs of its own, so only
  blocks below a page of the engine reach the system allocator, and it counts the
  bytes it holds (mapped blocks and slots exactly, the system allocator's within
  128 KiB a live thread). The most bytes it held beyond the ledger during a run is the
  run fact `untracked_peak_bytes` (`meta.run`; `untracked_peak_bytes` of a Python read),
  absent where no allocator counts (wasm32, a Rust program with an allocator of its
  own). The ledger is every reservation of the process, a call's claim and the
  process's part of the reserve left out: that part is room for this heap, and counted
  as held it would hide up to 16 MiB of it. The figure is net: bytes reserved and not allocated anywhere in the process offset heap
  allocated beyond a reservation elsewhere. It is what the process holds beyond what
  its ledger allows, which is what the budget needs; it is not all the heap outside the
  ledger. The no-OOM suite fails a run whose count, less the input it keeps beside the
  operation, passes `16 MiB + t × 2 MiB` (`crates/everygraph-memtest/tests/cgroup.rs`):
  the whole reserve outside the terms of `m` and `l`, looser than the heap's own share
  of it.
  Measured (exploratory, #582): at most 2.2 MB in the suite's pull-request set;
  0.4–0.7 MB for `run pagerank`, `components` and `kcore` on com-orkut at 16 threads
  and 0.1–0.2 MB on com-livejournal, mostly the threads' uncounted part. In Python it
  read 0 for the ptwiki clickstream ×4 and its three kernels at 1 and 16 threads, and
  for pagerank on soc-Epinions1 where the command line reads 86 kB: the graph and the
  results a Python process keeps hold reservations larger than what they use.
  A freed slot of a slab is free for every thread, and the pages of freed slots go
  back to the system once they pass 2 MiB: what the allocator keeps of freed blocks
  from a page up is at most that, on every thread count. glibc kept them in each thread's heap
  below any small block made later: 39 to 57 MB beyond the ledger's peak in the build
  of dblp-author-paper on 8 threads, against 0 with the slabs (exploratory,
  `docs/FINDINGS.md`, "Memory and native I/O").
  In the command line, no block of a page or more reaches the system allocator, so
  glibc's thresholds stay at 128 KiB. In Python the host's own code frees large glibc
  blocks and raises them for the whole process. What the system allocator keeps of
  freed blocks below a page, and the 2 MiB of freed slots, are not in the count: the reserve
  covers them, and the matrix's anonymous peaks check them.
  - *`(m + l) / 511`, page tables, at the most.* An 8-byte entry for each 4 KiB page
    of a mapped graph file and of the ledger's memory, and for each table of 512
    entries an entry in the level above, up to the top (`1/512 + 1/512² + …`); fewer
    with larger pages. Measured (exploratory, PR #846): a map of 4 GiB read whole held
    8,404,992 bytes of page tables, 2,048 tables and the 4 above them, against
    8,405,025 in the term.
  - *`m / 435`, the page cache's index, at the most.* On Linux the page cache keeps a
    node for each 64 pages of a file that were read, and a node above each 64 nodes.
    The control group that reads a page first through the page cache is charged 592
    bytes for its node, as kernel memory. The charge stays when the kernel drops the
    page, until such nodes are many against the group's memory. The term is a bound:
    a run that reads its graph file cold through its map under a hard limit can hold
    the whole index beside its ledger; under a small limit the kernel frees part of
    it; a direct read, and a run on a file that another group read first, hold none
    (`docs/FINDINGS.md`, "Memory and native I/O"). Measured (exploratory, PR #846):
    PageRank on com-friendster, a file of 10.7 GB, on one thread under `MemoryMax` =
    budget held 24.0 MB of it beside 25.0 MB of page tables, and was killed at the
    smallest budget of its plan in 12 runs of 12 while the reserve counted the page
    tables alone.
  - *What `m` is.* For the page tables, the bytes of files that the plan maps. For the
    index, the bytes of files that the plan reads through the page cache, mapped or
    buffered. A part that the plan reads direct counts in neither. A build counts,
    with the same function, the page tables of what it maps and no index of the files
    it reads and writes (ADR 0035). A plan that reads the edges
    through the graph file's map counts the file in both terms. A plan that serves a
    kept result reads no edges: it counts the file less the data part in both terms,
    and the result's bytes in the index too, since a file read again for the results
    committed since it was opened serves them through the page cache. A graph that was
    never written is memory of the process: it counts in the page tables alone. A
    streamed plan does not read the data part through the map: it reads it by
    positional reads, and its page tables' term counts the rest of the file alone. Its index's term counts the
    whole file when those reads go through the page cache, and the rest of the file
    alone when they are direct (§ 3.2). Where direct reads are not possible, a stream
    counts the index of the data part at every budget. In a process that keeps a
    graph open, a plan counts at least what the earlier calls on that graph left held
    in each term: the page tables of what a call read through the map stay until the
    graph is closed, and the index of what it read through the page cache stays
    charged. So after a call on the map a stream counts the whole file in both terms,
    and after a stream through the page cache a direct stream counts the whole file
    in the index: its smallest budget is larger than in a new process by those terms.
    The index stays charged after the graph is closed, and a graph opened again starts
    with nothing left: a direct stream on a file that the same process read through the
    page cache under an earlier open can hold the index that its reserve does not count.
    Nor does a plan count the page tables of what a point query, an export or a view
    read through the map outside a call, or, after a kept result is served, the index
    of that result's bytes. The ledger holds what the calls on an open graph left held,
    once for all of them and until the graph is closed, so a call on another graph is
    never admitted into those bytes. A file system that serves a
    direct open through the page cache (ext4 with `data=journal`, fs-verity, inline
    data, or fscrypt without inline encryption; btrfs for compressed extents; f2fs for
    compressed, verity or inline-data files and fscrypt without inline encryption) is not
    covered: a direct stream there holds the index that its reserve does not count.
    Today a build does not count the page tables of the dictionary it maps
    (#851).
  - *What gets no term.* Everything else the system holds for the process. The 16 MiB
    and the 2 MiB a thread are its margin. A kind of the kernel's memory gets a term
    only when it grows with the data and has killed a run under a hard limit equal to
    its budget, or under its tight limit (ADR 0035, decision 2). Two checks cover the
    margin. The process's own anonymous memory beyond the ledger: in the no-OOM suite,
    against `16 MiB + t × 2 MiB`, the count of the heap beyond the ledger (above) and at
    each moment the process's anonymous memory beyond the ledger and the kept blocks;
    and the anonymous peak against the budget in every cell of the validation matrix. What the
    kernel holds for the process, and the file pages it cannot drop: on Linux the
    matrix runs each cold cell of the planner's choice again under a hard limit of the
    cell's peak plus its plan's reserve, where they have no room beyond the reserve
    (the tight-limit run; ADR 0035, decision 6). That limit starts from the anonymous
    peak, so it does not check the anonymous part. The kernel's figures of a run are
    facts in its record; none is checked against a term.

  Measured on the validation matrix's runner subset under `MemoryMax` = budget
  (exploratory; rows in `bench/results/matrix/exploratory/`, files
  `20261201T095800Z-runner-reserve-host-linux-x86_64` for this host and
  `20261201T103000Z-runner-reserve-*` for the GitHub runners):
  - no OOM kill at any budget the plan names: 0 in 3,340 cells on this host, 0 on the
    x86-64 and arm64 runners; no anonymous peak above its budget; on Windows no peak
    commit charge above it; on macOS no peak resident memory above it once the mapped
    graph file's pages, which the budget does not count, are taken off;
  - the rows test the rule; they do not fit its terms. The 16 MiB and the 2 MiB a
    thread are checked by the absence of kills and of anonymous peaks above the budget:
    at 1 to 16 threads on this host, and at 1 to 4 threads on the runners, so the term
    of a thread above 4 rests on this host alone. Every one of these rows reads its graph
    through the page cache (buffered), and no row reads a file whose index passes what its
    run leaves unused of the 16 MiB: a file of about 7 GB or more that no other group read
    before. The cold cells of the validation matrix (ADR 0030) plan as a cold process
    does, and their streamed plans read direct: their rows hold the bounce buffers.

  The process's ledger counts the freed blocks that the page backend keeps for reuse,
  each with its page tables (its bytes / 511, as in the term above), and after every
  reservation gives back what would take it above its limit. It counts
  the same way the bytes written to files and not yet on the drive, which on Linux are
  charged to the limit and cannot be dropped until the drive has them. They stay in the
  room the limit leaves beside the ledger and the whole reserve of each call: a write
  past that room waits until the files with the most such bytes are written back. The
  rest of a claim is room until the call uses it. A writeback that fails fails every later write and sync
  of its file, so no output is renamed as durable without its pages. With no limit,
  nothing is written back and nothing waits. Each write is cut into
  pieces of 256 KiB, so the count passes the room by at most one piece per thread that
  writes, which the thread's 2 MiB holds. In Python
  the budget is the engine's: what the host program allocates itself is not counted.
  The process's ledger holds the process's part of the reserve once, and a process
  budget smaller than that part is refused before any work; each call and each build
  claims the rest of its reserve with its plan while it runs, for the most that it can
  hold within its budget: the pairs of strong components take memory beyond the plan's
  peak when there is room. What a call read of the graph file through the system stays
  held after it: the freed blocks and the written bytes leave room for it until the
  call's result is dropped. The ledger does not count it for later claims: the next plan
  on the same graph does, and a plan on another graph does not (above).

  **What holds, and where it is verified** (ADR 0035). The promise is two statements.
  - *Everywhere:* the engine's own memory stays within the budget less the reserve, and
    a refusal names the smallest budget. The counting allocator's tests check it on
    every platform.
  - *On the systems of this table:* the process, as the system counts it, stays within
    the budget.

  | System | What holds for the process | Kind | Evidence (exploratory; rows under `bench/results/matrix/exploratory/`) |
  |---|---|---|---|
  | Linux on x86-64, kernel 6.12, cgroup v2, pages of 4 KiB, ext4; the process alone in a control group whose hard limit is the budget | No OOM kill at a budget that a plan names | enforced | This host: the no-OOM suite (`crates/everygraph-memtest/tests/cgroup.rs`); `20261201T095800Z-runner-reserve-host-linux-x86_64` (10 graphs, 1 to 16 threads); com-friendster, a file of 10.7 GB read cold, at its smallest budget on the map (PR #846); its stream read direct at 2,313,211,225 bytes, the smallest budget that the planner of PR #895 (600ac6366) named, which counted the whole file's index (`20261209T124652Z-stream-smallest-linux-x86_64`). The planner now names 2,289,484,998 bytes, not yet run (#851) |
  | Linux on the GitHub runners `ubuntu-24.04` (x86-64) and `ubuntu-24.04-arm`, kernel 7.0, cgroup v2, pages of 4 KiB; the same limit | The same | enforced | `20261201T103000Z-runner-reserve-ubuntu-24.04` and `-ubuntu-24.04-arm`: 10 small graphs, 1 to 4 threads, no file read cold; the file system is not recorded |
  | Windows Server 2025 (`windows-latest`); a job object whose memory limit is the budget | The peak commit charge within the budget, and no commit refused | enforced, in the matrix | `20261201T103000Z-runner-reserve-windows-latest` (10 small graphs, 1 to 4 threads, before the job object); matrix run 47655792111 (with it) |
  | macOS on arm64, Darwin 25.6, pages of 16 KiB (`macos-latest`) | The peak footprint within the budget; nothing enforces it | measured | `20261206T152248Z-runner-footprint-macos-latest`: 3 small graphs, 1 and 3 threads. The footprint beyond the ledger, 2 to 22 MiB, has no cause yet (#566) |
  | Any other Linux system under a hard limit: another kernel, file system or page size, cgroup v1 | The same reserve. The monitor stops a run that holds more than its reserve outside the ledger, with a refusal that names a budget (not built: #566) | watched | None |
  | A control group or a job shared with other processes; the engine inside Python or another program; a system that reports no memory figure | Nothing about the process: the first statement alone | the engine only | — |

  A system enters an enforced or a measured row only by a green run of the validation
  matrix on it, named in its row: no kill, no peak above its budget and, on an enforced
  row, every tight-limit run complete. A run's record names its system: the kernel, the file
  systems of the data and of the scratch, the page size, the cgroup version, the limit,
  and whether the process is alone in its group. A cell of the matrix records it, and
  the matrix report names the row of this table that each machine's cells belong to
  (`[[system]]` of `bench/matrix.toml`); the command line's `--json` does not yet
  (#832). What no row covers is the list of ADR 0035,
  decision 10.

A dry run prints the same blocks, then what would happen instead of doing it. All of it
is on standard output, because the plan is the result of a dry run (§ 2.1):

```console
$ everygraph ingest transfers.parquet --source from --target to \
      --weight value --time block_time --dry-run
transfers.parquet · 38.2 GB · 1,830,402,118 rows

  ids       hex addresses (20 bytes) · ~212 M distinct
  edges     directed · duplicates kept as events · self-loops dropped
  columns   value → weight · block_time → time · ignored: gas, nonce, input

  machine   16 cores · 61 GB RAM (16 GB free) · 1.4 TB free on disk
  budget    8.0 GB memory (default)
  plan      build on disk — the graph is 4.6× the memory budget
  needs     peak 5.9 GB · 61 GB scratch · result 9.3 GB

  phases    reading → identifiers → building → checking
  result    transfers.eg, beside the input

Dry run: nothing was written.
  to run it: the same command without --dry-run
```

In Python the last line reads `to run it: the same call without dry_run=True`.

An operation on a graph has no summary block:

```console
$ everygraph map transfers.eg
transfers.eg · 9.3 GB · 212,418,907 nodes · 1,830,397,917 edges

  machine   16 cores · 61 GB RAM (16 GB free) · 1.4 TB free on disk
  budget    8.0 GB memory (default)
  plan      edges on disk, read in passes — the graph is 1.2× the memory budget
  needs     peak 5.6 GB · 12 GB scratch · result 4.1 GB
```

The plan of an operation on a graph, **asked for on its own** — `g.explain("components")`
or `dry_run=True` in Python, `explain` or `--dry-run` on the command line — is the
step-table form typeset in `notebook.html` (`design/preview/explain.md`). It is the same
text on both surfaces, except that the origin of the budget and the ways forward of a
refusal are spelled as each interface takes them, and the command line ends with the
dry-run notice:

```text
Plan for components() on transfers.eg
  fits     peak 5.0 GB of 15.9 GB budget (default)
  plan     in memory — the graph fits the memory budget

  1  keep per-node state  memory  2.5 GB
  …  the steps

  stages
    opening, at its peak                                        5.0 GB
    components                                                  4.2 GB
      graph indexes                                             1.3 GB
      labels, sizes and numbers                                 2.5 GB
      partial values                                          ≤ 415 kB
      read buffers               16 × 16.2 MB                 ≤ 260 MB
      page rounding                                          ≤ 61.4 kB
      outside the ledger         reserve                       81.9 MB

  why      212,418,907 nodes × 12 bytes = 2.5 GB of state
           the edges (9.3 GB) fit the memory budget
  reads    mapped · in place, through the graph file's memory map
  threads  16 · reads: components read-ahead asked
```

- The headline names the operation, the graph, and the parameters set away from their
  defaults (`plan.given`), a node as it was typed and a flag by its name (`— strong`),
  and the weight column that is read, the default one too (`— weighted by value`);
  past 80 columns it breaks after a comma and goes on at column 3.
- `fits` gives the peak against the budget and where the budget came from, where it can
  be changed: `(default)`, `(memory=)` in Python, `(--memory)` on the command line,
  `(EVERYGRAPH_MEMORY)`, and in Python `(eg.open)` or `(eg.read)` for the budget given
  when the graph was obtained. A refused plan says `no — needs 238 MB, the budget is
  100 MB` and has no `plan` line; on the command line the refusal that follows gives
  its ways forward, and in Python the plan lists them as calls. A plan without a bound
  says `peak at least 41.1 MB of 6.9 GB budget (default): no bound`.
- `plan` gives the regime and its reason, in the words of the plan block (§ 3.2, P-6).
  An experimental operation whose entry declares each holder as an upper bound with no
  known least adds `note     experimental: these figures are upper bounds; a run holds
  far less`. A regime the caller forced says `forced` in place of its reason,
  as the `reads` line and the threads (`threads  4, forced · reads: …`) do.
- `known` follows `plan` when a result the file keeps gives a count of the graph:
  `largest component 1,957,027 nodes (99.58%), from components()`. No line without one.
- The step table's columns are as wide as their longest entry in the plan, two spaces
  apart; a row past 80 columns puts its work on the next line, under the step.
- `stages` lists every stage of the run in order with its figure, and marks the largest
  `at its peak`. Under each stage but the opening of the file are its holders, by the
  names of the registry: the count behind a figure that is one count times a size
  (`212,418,907 × 4 bytes`, `16 × 16.2 MB`), `≤` before a bound with no known least,
  `least … most` for a range, and last the reserve of P-21, `outside the ledger ·
  reserve`. Every figure ends at one column, also in ASCII (`<=`, `...`). A holder of no
  bound says `no bound`, and its stage `at least 41.1 MB`.
- `why` gives the state as `nodes × bytes`, or where the state grows with the entries
  or the threads, `2.5 GB of state, counted per holder above`.
- A `plan`, `why`, `reads` or `note` line past 80 columns breaks at a clause and goes on
  under its value; the `threads` line breaks after a comma and goes on under its first
  phase. A phase whose reads are advised ahead says `read-ahead asked`.

A plan decided after counting (P-22) says what counting holds and what it counts, then
the most after; the holder counted first says so:

```text
  fits     2.1 GB of 7.0 GB budget (memory=) to count the forward lists,
           then up to 9.0 GB: decided once they are counted
  …
  stages
    opening                                                     580 MB
    triangles, at its peak                             2.1 GB … 9.0 GB
      graph indexes                                             525 MB
      neighbours                 65,608,366 × 4 bytes           262 MB
      forward lists and counters, then the result
                                 counted first         1.3 GB … 8.1 GB
      counts per list position   1 × 481 kB                   ≤ 481 kB
      page rounding                                           ≤ 2.1 MB
      outside the ledger         reserve                       57.0 MB
```

The `reads` line gives the read mode and its reason (§ 3.2) and, for a streamed
operation, when the resident share is decided (#434): `· what to
hold in memory is decided after pass 1` on a line of its own, aligned with the reason. After the operation has run on this graph, `explain` adds what was
measured (P-20); the lines above it are unchanged:

```text
  measured 14 passes · 130 GB read at 1.9 GB/s · 0.4 core-s per GB
           core-s per GB: processor seconds for each GB read
  changes  from pass 2, kept 2.1 GB of the edges in memory, not re-read
  elapsed  2 min 6 s
```

- **P-12** When something already computed will be reused, the plan says so in place of
  the work: the phase is listed with `kept` (§ 4.3) and its counted work is zero.

In a notebook the plan is the top of the progress card (`notebook.html`, "While
`eg.read()` runs"): the same facts in the same order — what it understood, the plan, what
it needs — then one bar per phase. A `Plan` displayed on its own is the plan card (cell 3
of the same page). Text and card must agree fact for fact.

### 3.5 Refusal

A refusal is a plan with `fits = false`. It is decided at one of two points, and at both
its last line says that nothing happened to the user's files.

- **P-22** A refusal for memory comes **before any work** when what the plan holds
  until its checkpoint does not fit the budget (P-5), or **at a checkpoint** when it
  does but the plan's upper bound does not, or the plan has none (ADR 0031, step 1). A checkpoint is a point
  of the run where the planner computes the plan again from counts measured so far: the
  end of a counting pass, ingest's cut (where it has counted the input's distinct
  identifiers), a boundary between passes. It is not a point of resumption (§ 5.1).
  Until its checkpoint a run holds every holder at its upper bound, except the holders
  of the operation that are not exact, at their least: it reserves none of them before
  its checkpoint. A run whose budget holds its upper bound may keep, inside that bound,
  what its counting pass made for the pass after it; a refusal at the checkpoint gives
  that back too. From its checkpoint on it holds the plan of what it counted, and the
  rest of its budget is free for other calls of the process. An operation without a
  checkpoint holds its upper bound
  from the start, so every refusal of it for memory by its plan comes before any work.
  An ingest whose budget does not hold there what it counted, on the threads it has, goes
  on with fewer (P-14); what the threads that end gave back is in its budget from there on.
  A refusal at a checkpoint:
  - is the same error document as a refusal before any work (`InsufficientBudget`,
    § 6.1), with `when` set to `checkpoint` and `step` naming the step that would have
    gone past the budget;
  - names the **exact** smallest budget, computed from the measured counts, never
    `null` for a plan that has a bound (an ingest, below, counts in two steps);
  - leaves the graph file unchanged and writes no output file (`changed` is `false`),
    and gives back every reservation it made, also what the run built to keep for
    later calls (in-lists, a raw copy);
  - has the text form of the refusals below, after the progress lines already printed
    for the counting pass: the headline `Not enough memory to go on.`, the sentence
    `triangles needs 7.8 GB, now counted exactly. The budget is 7.0 GB.`, the way
    forward `the smallest budget that works for this graph`, beside it the budget for
    all the threads when that rounds to another value (P-14), and the last line
    `Nothing was changed.` (`Nothing was written.` for an ingest).

  An ingest has two checkpoints before it writes any output, and may be refused at each of
  them, at most one time. `cause.named` (§ 6.1) and the words say what the budget named
  promises:

  | Checkpoint | `cause.named` | The sentence | The budget named |
  |---|---|---|---|
  | its identifiers are read: it knows its nodes | `identifiers` | `ingest needs at least 34 MB, now its identifiers are read. The size of the largest lists is known only after them. The budget is 28 MB.` | completes, or reaches the cut: `smallest_budget_bytes` is null |
  | its cut: it knows the length of each list | `exact` | `ingest needs 55 MB, now counted exactly. The budget is 34 MB.` | completes: `smallest_budget_bytes` is it |

  Where the ingest stores an in-adjacency, the cut names the least of its out-adjacency
  (`out_adjacency`), and the in-adjacency has a cut of its own, which names the exact
  budget. A second refusal needs a list that no sample of the input shows, or a budget
  given to the byte: each run that goes on uses again the plain copy and the finished
  phases (C-8), and one that goes on from its identifiers is at the first checkpoint as
  soon as it holds them. A budget that does not hold them is refused before that.

  With the scratch held in memory (P-18), what the read writes there counts too, and no
  sample of the input bounds it: an ingest may also be refused in the middle of its read.
  It then knows no budget that completes, and names none: its way forward is a disk
  (`--temp-dir DIR`).

  When a reservation past the budget happens anyway (statistics in the file that do
  not match the data, an operation with no bound), the ledger refuses it (P-7), and the
  run ends with the same document, `when` set to `checkpoint`, at that point: `step`
  the operation, `needs_bytes` what the run held plus what it asked for, and
  `smallest_budget_bytes` null, since the run does not know the least that would work.
  Its text says what the run held against what its plan counted; a plan without a
  bound counted nothing to compare, and its sentence stops after the first figure
  (R1 of `design/preview/refusals.md`), with the decimals that tell it from the budget:

```console
✗ Not enough memory to go on.

  kcore needs at least 300 MB, more than its plan counted (271 MB): the graph's
  statistics do not match its data. The budget is 300 MB.

  Ways forward:
    --memory 310MB          at least this; the whole run may need more
    everygraph verify web.eg --deep  checks the statistics against the data

Nothing was changed.
```

  A read of a compressed input is planned on a guess of its plain text; once the
  plain copy is written, the build is planned again on a sample of the copy (G-16),
  and a refusal there is at a checkpoint. When the copy holds more than the guess,
  the refusal says so first, then the sentence of P-13 of the plan made on the copy;
  its `cause.copy` gives the input, the copy's `bytes` and the `guessed_bytes` (R2 of
  `design/preview/refusals.md`):

```text
InsufficientBudget: read() cannot go on: the plain copy of edges.csv.gz holds
1.2 GB, more than the 400 MB its plan guessed, so it needs 31.8 MB on 1 thread:
8.2 MB for the text blocks in flight, 14.1 MB for the memory outside the ledger
and 9.5 MB for the rest; the budget is 28.0 MB.
```

  The copy is written in the budget of the first plan, and is kept (C-8): the same command
  with a larger budget does not write it again. That plan counts what decompresses the
  start of the input. A zstd input of several frames may have a later one with a larger
  window, which only a read of the header of every block would show: the copy is then
  refused where that frame starts. The budget named there takes the copy past it, whatever
  the threads asked for, since none of them works yet; `at least this`, for a frame after it
  may have a larger window still. With the scratch held in memory the rest of the copy is
  not known either: no budget is named, and the way forward is a disk.

- **P-13** A refusal for memory states: the step; what it needs in all on the threads
  it would take, and of that its state and what the state is, with the arithmetic
  (count × bytes each), or where the state grows mostly with the entries or the threads,
  its two largest holders with their counts; the budget; what stays on disk regardless;
  the smallest budget that would work; and every other way forward the engine knows.
- **P-14** The smallest budget is the per-node state plus the fixed buffers of the plan,
  rounded **up** to a value that can be typed: two significant digits at every size
  (`2.9MB`, `110MB`, `6.6GB`, `84GB`), so it is at most a tenth above what the plan
  needs. A budget that is only a lower bound (`at least this; the whole run may need
  more`) follows the same rule from 100 MB, or for the process itself from 20 MB, the
  least it offers (P-11). The exact figure
  is in the machine-readable form. The smallest budget is the one of a single thread;
  when the budget for all the threads the call would take rounds to another value, and
  the machine has it, the refusal names both (`design/preview/cli.md` § 2):

```console
  Ways forward:
    --memory 150MB           the smallest budget that works (1 thread)
    --memory 240MB           the budget for all 16 threads
```

  Neither is a demand on the threads: `--threads` is the most to take. An ingest takes the
  most that its budget holds, before any work and again at each checkpoint, and is refused
  only when the budget does not hold one. So each budget that its refusal names is for the
  same command, whatever its `--threads`. Integer identifiers whose bitmap does not fit
  beside the text blocks of all the threads are read again, at the last on one: the ingest
  may then go on with fewer than the most. When an ingest takes fewer than asked for, its
  plan and one line under its result say so, with what all of them need (O8 of
  `design/preview/operations.md`):

```text
  threads   12 of 16 · all 16 need 118 MB
```

```text
  ran on 12 of 16 threads: all 16 need 118 MB
```
- **P-15** A way forward is listed only if it would work: an option the operation does
  not have, or a lower-memory variant that does not exist for it, is not offered.
  Community detection has no lower-memory variant in 0.1 (`design/DECISIONS.md`, "A
  low-memory variant of community detection"), so its refusal offers a budget only.
  When the smallest budget that would work is more than the machine's memory in all,
  the refusal says so in plain words and offers no `--memory` line: no budget on this
  machine would work.

```console
$ everygraph run communities com-orkut.eg --memory 300MB
✗ Not enough memory for this step.

  communities needs 4.3 GB on 16 threads: 3.9 GB for the quotient graphs, 178 MB
  for the level state and 199 MB for the rest. The budget is 300 MB. The edges
  stay on disk either way.

  Ways forward:
    --memory 4.3GB           the smallest budget that works

Nothing was changed.
```

The arithmetic, on com-orkut (3,072,441 nodes, 117,185,083 edges) and a machine of 16
cores: the state grows with the edges (the quotient graphs), so the sentence names its
two largest holders. On one thread the plan needs 4,236,805,669 bytes and on 16 threads
4,274,731,463, which both round up to `4.3GB`, so the refusal has one way (P-14). At a
budget between that and the 332 MB that the plan holds until its checkpoint, the run goes
to its checkpoint and is decided there (P-22).

When no budget on this machine is enough (an invented graph of 2.6 B nodes: 2.6 × 10⁹ ×
32 bytes = 83.2 GB, plus 500 MB of buffers, rounds up to 84 GB, more than 61 GB):

```console
$ everygraph run pagerank web.eg
✗ Not enough memory for this step.

  pagerank needs 83.7 GB on 16 threads: 83.2 GB for per-node state
  (2,600,000,000 nodes × 32 bytes), and 500 MB for buffers and the graph's
  indexes. The budget is 8.0 GB, and this machine has 61 GB of memory in all, so
  no budget on it is enough. The edges stay on disk either way.

  Ways forward:
    a machine with at least 84 GB of memory

Nothing was changed.
```

When the scratch root is on a memory-backed file system (P-18), here `/tmp` given with
`--temp-dir`; up to 70 GB of scratch and a peak of 5.9 GB are 75.9 GB, more than this
machine has, so no budget is offered:

```console
$ everygraph ingest transfers.parquet --source from --target to \
      --temp-dir /tmp
✗ Not enough memory for this step.

  /tmp is held in memory (tmpfs), so its scratch counts against the budget:
  up to 70 GB of scratch and a peak of 5.9 GB do not fit 8.0 GB.

  Ways forward:
    --temp-dir DIR          a directory on a disk with 70 GB free
    leave out --temp-dir    scratch goes beside the output (1.4 TB free)

Nothing was written.
```

A budget larger than the machine (P-16) is a usage error, before any plan:

```console
$ everygraph run communities transfers.eg --memory 80GB
✗ The memory budget is more than this machine has.

  --memory 80GB asks for 80.0 GB; this machine has 61 GB of memory in all.

  Ways forward:
    --memory 16GB           what is free now
    leave out --memory      the default: 8.0 GB now

Nothing was changed.
```

When the budget came from `EVERYGRAPH_MEMORY`, the ways change the variable, on the
command line and in Python alike (R3 of `design/preview/refusals.md`):

```console
$ EVERYGRAPH_MEMORY=80GB everygraph run pagerank web.eg
✗ The memory budget is more than this machine has.

  EVERYGRAPH_MEMORY=80GB asks for 80.0 GB; this machine has 61 GB of memory in
  all.

  Ways forward:
    EVERYGRAPH_MEMORY=16GB  what is free now
    leave out EVERYGRAPH_MEMORY  the default: 8.0 GB now

Nothing was changed.
```

A budget above what is free but within the machine (P-17) runs, and the plan says so:

```console
  machine   16 cores · 61 GB RAM (16 GB free) · 1.4 TB free on disk
  budget    40.0 GB memory (--memory)
            more than the 16 GB free now: the system may swap
```

The same refusal in Python is an exception (§ 6.1 gives the pattern) and in a notebook
the error card of `notebook.html`, cell 7. With `--dry-run`, `dry_run=True` or `explain`
a plan that does not fit is *returned*, not raised: the refusal is its content, and the
command exits with status 4.

### 3.6 Machine-readable form

`Plan.to_dict()` in Python, the `plan` event (§ 4.6), and the standard output of
`--dry-run --json` are the same document. A refusal inside a plan is the error document
of § 6.1, by reference: there is one definition of it.

**Compatibility.** Every document carries `schema`, and these rules hold for all the
schemas of this contract — plan, error, event, stop and file (§ 4.7) — and for the
result document of `docs/api-sketch.md` § 5.3:

- Within version 1 a later release may **add an optional key**. It never removes or
  renames a key, never changes a key's type or meaning, never makes an optional key
  required, and never adds a value to an enumeration. Any of those increments `schema`.
- A **reader of version 1** must tolerate keys it does not know, at any depth, and may
  rely on every required key being present with its stated type and on every
  enumeration being complete for version 1.
- The schemas below are **closed** (`additionalProperties: false`, or
  `unevaluatedProperties: false` where a definition is shared) wherever this document
  fixes the keys, so the engine's own tests catch a misspelt key. They describe what
  one release writes: a reader that checks a document from a newer release must not
  use them as they are (it drops the closing keyword first). The open places are
  `parameters`, which holds the operation's own arguments, `arithmetic`, `counts`
  and `dropped` in the `result` event and the file document, and `summary`, `meta`
  and the rows in the result document.
- The enumerations are complete for 0.1, including the choices that #36 builds
  (`self_loops`: `dropped`, `kept`; `duplicates`: `kept as events`, `collapsed`,
  `summed`) and every error class that 0.1 can produce (§ 6.1), even where the
  approved defaults use only one.

```json
{
  "$schema": "https://json-schema.org/draft/2020-12/schema",
  "$id": "urn:everygraph:schema:plan:1",
  "title": "Everygraph plan, version 1",
  "type": "object",
  "additionalProperties": false,
  "required": [
    "schema", "operation", "parameters", "machine", "budget", "regime",
    "holders", "phases", "estimate", "scratch", "output", "fits", "refusal"
  ],
  "properties": {
    "schema": {"const": 1},
    "operation": {"type": "string"},
    "parameters": {"type": "object"},
    "given": {"type": "array", "items": {"type": "string"}},
    "forced": {
      "type": "array",
      "items": {"enum": ["regime", "tier", "advice", "threads", "read_mode"]}
    },
    "call": {
      "type": "object",
      "additionalProperties": false,
      "required": ["python", "command"],
      "properties": {
        "python": {"type": "string"},
        "command": {"type": "string"}
      }
    },
    "input": {"oneOf": [{"type": "null"}, {"$ref": "#/$defs/input"}]},
    "graph": {"oneOf": [{"type": "null"}, {"$ref": "#/$defs/graph"}]},
    "detected": {"oneOf": [{"type": "null"}, {"$ref": "#/$defs/detected"}]},
    "machine": {"$ref": "#/$defs/machine"},
    "budget": {"$ref": "#/$defs/budget"},
    "regime": {"$ref": "#/$defs/regime"},
    "holders": {"type": "array", "items": {"$ref": "#/$defs/holder"}},
    "stages": {"type": "array", "items": {"$ref": "#/$defs/stage"}},
    "state": {
      "type": "object",
      "additionalProperties": false,
      "required": ["bytes", "per_node", "upper_bounds"],
      "properties": {
        "bytes": {"$ref": "#/$defs/count"},
        "per_node": {"type": "boolean"},
        "upper_bounds": {"type": "boolean"}
      }
    },
    "checkpoint": {
      "type": "object",
      "additionalProperties": false,
      "required": ["counts"],
      "properties": {"counts": {"type": "string"}}
    },
    "measured": {"oneOf": [{"type": "null"}, {"$ref": "#/$defs/measured"}]},
    "steps": {"type": "array", "items": {"$ref": "#/$defs/step"}},
    "phases": {
      "type": "array",
      "minItems": 1,
      "items": {"$ref": "#/$defs/phase"}
    },
    "estimate": {
      "type": "object",
      "additionalProperties": false,
      "required": ["peak_memory_bytes", "scratch_bytes", "output_bytes"],
      "properties": {
        "peak_memory_bytes": {"$ref": "#/$defs/estimate"},
        "scratch_bytes": {"$ref": "#/$defs/estimate"},
        "output_bytes": {"$ref": "#/$defs/estimate"}
      }
    },
    "scratch": {
      "type": "object",
      "additionalProperties": false,
      "required": ["path", "from", "memory_backed"],
      "properties": {
        "path": {"type": "string"},
        "from": {"$ref": "#/$defs/origin"},
        "memory_backed": {"type": "boolean"},
        "free_bytes": {"type": ["integer", "null"], "minimum": 0}
      }
    },
    "output": {
      "type": "object",
      "additionalProperties": false,
      "required": ["path", "kind"],
      "properties": {
        "path": {"type": ["string", "null"]},
        "kind": {"enum": ["graph", "map", "result", "file", "none"]},
        "free_bytes": {"type": ["integer", "null"], "minimum": 0},
        "unkept": {
          "type": "object",
          "additionalProperties": false,
          "required": ["code", "reason", "needs_bytes"],
          "properties": {
            "code": {"enum": ["no_room", "read_only"]},
            "reason": {"type": "string"},
            "needs_bytes": {"$ref": "#/$defs/count"},
            "available_bytes": {"$ref": "#/$defs/count"}
          }
        }
      }
    },
    "fits": {"type": "boolean"},
    "refusal": {
      "oneOf": [
        {"type": "null"},
        {"$ref": "urn:everygraph:schema:error:1"}
      ]
    }
  },
  "$defs": {
    "count": {"type": "integer", "minimum": 0},
    "origin": {
      "enum": ["argument", "graph", "environment", "default"]
    },
    "estimate": {
      "type": "object",
      "additionalProperties": false,
      "required": ["value", "low", "high", "basis"],
      "properties": {
        "value": {"type": "number", "minimum": 0},
        "low": {"type": "number", "minimum": 0},
        "high": {"type": "number", "minimum": 0},
        "basis": {"enum": ["exact", "sampled", "model"]}
      }
    },
    "input": {
      "type": "object",
      "additionalProperties": false,
      "required": ["path", "bytes", "format", "rows"],
      "properties": {
        "path": {"type": "string"},
        "bytes": {"$ref": "#/$defs/count"},
        "format": {"type": "string"},
        "compression": {"enum": ["none", "gzip", "zstd"]},
        "rows": {"$ref": "#/$defs/estimate"}
      }
    },
    "graph": {
      "type": "object",
      "additionalProperties": false,
      "required": ["path", "bytes", "nodes", "edges", "directed"],
      "properties": {
        "path": {"type": ["string", "null"]},
        "bytes": {"$ref": "#/$defs/count"},
        "nodes": {"$ref": "#/$defs/count"},
        "edges": {"$ref": "#/$defs/count"},
        "directed": {"type": "boolean"},
        "view": {"type": ["string", "null"]},
        "hints": {
          "type": "object",
          "additionalProperties": false,
          "required": ["largest_component", "levels"],
          "properties": {
            "largest_component": {
              "oneOf": [
                {"type": "null"},
                {
                  "type": "object",
                  "additionalProperties": false,
                  "required": ["nodes", "share", "from"],
                  "properties": {
                    "nodes": {"$ref": "#/$defs/count"},
                    "share": {"type": "number", "minimum": 0, "maximum": 1},
                    "from": {"type": "string"}
                  }
                }
              ]
            },
            "levels": {
              "oneOf": [
                {"type": "null"},
                {
                  "type": "object",
                  "additionalProperties": false,
                  "required": ["value", "from"],
                  "properties": {
                    "value": {"$ref": "#/$defs/count"},
                    "from": {"type": "string"}
                  }
                }
              ]
            }
          }
        }
      }
    },
    "detected": {
      "type": "object",
      "additionalProperties": false,
      "required": ["ids", "edges", "nodes", "columns", "comments"],
      "properties": {
        "ids": {
          "type": "object",
          "additionalProperties": false,
          "required": ["kind", "note", "distinct"],
          "properties": {
            "kind": {"enum": ["integer", "hex", "text"]},
            "width_bytes": {"type": ["integer", "null"]},
            "noun": {"type": "string"},
            "note": {"type": ["string", "null"]},
            "distinct": {"$ref": "#/$defs/estimate"}
          }
        },
        "nodes": {
          "type": ["object", "null"],
          "additionalProperties": false,
          "required": ["types", "columns"],
          "properties": {
            "types": {"type": "null"},
            "columns": {
              "type": "array",
              "items": {"type": "string"},
              "minItems": 2,
              "maxItems": 2
            }
          }
        },
        "comments": {
          "type": "object",
          "additionalProperties": false,
          "required": ["lines", "first", "may_be_rows"],
          "properties": {
            "lines": {"$ref": "#/$defs/count"},
            "first": {"type": ["string", "null"]},
            "may_be_rows": {"type": "boolean"}
          }
        },
        "edges": {
          "type": "object",
          "additionalProperties": false,
          "required": ["directed", "directed_from", "duplicates", "self_loops"],
          "properties": {
            "directed": {"type": "boolean"},
            "directed_from": {
              "enum": ["caller", "comment", "column names", "default"]
            },
            "duplicates": {
              "enum": ["kept as events", "collapsed", "summed"]
            },
            "self_loops": {"enum": ["dropped", "kept"]}
          }
        },
        "columns": {
          "type": "array",
          "items": {
            "type": "object",
            "additionalProperties": false,
            "required": ["name", "role"],
            "properties": {
              "name": {"type": "string"},
              "role": {
                "enum": ["source", "target", "weight", "time", "ignored"]
              },
              "type": {"type": "string"}
            }
          }
        }
      }
    },
    "machine": {
      "type": "object",
      "additionalProperties": false,
      "required": ["cores", "hardware_threads", "memory_limit_bytes"],
      "properties": {
        "cores": {"type": "integer", "minimum": 1},
        "hardware_threads": {"type": "integer", "minimum": 1},
        "memory_bytes": {"$ref": "#/$defs/count"},
        "memory_free_bytes": {"$ref": "#/$defs/count"},
        "memory_limit_bytes": {"type": ["integer", "null"]}
      }
    },
    "budget": {
      "type": "object",
      "additionalProperties": false,
      "required": [
        "memory_bytes", "memory_from", "above_free", "threads", "threads_from"
      ],
      "properties": {
        "memory_bytes": {"$ref": "#/$defs/count"},
        "memory_from": {"$ref": "#/$defs/origin"},
        "above_free": {"type": "boolean"},
        "threads": {"type": "integer", "minimum": 1},
        "threads_asked": {"type": "integer", "minimum": 1},
        "threads_asked_need_bytes": {"$ref": "#/$defs/count"},
        "threads_from": {"$ref": "#/$defs/origin"}
      }
    },
    "regime": {
      "type": "object",
      "additionalProperties": false,
      "required": [
        "name", "reason", "working_bytes", "ratio", "read_mode",
        "read_mode_reason", "resident_share"
      ],
      "properties": {
        "name": {"enum": ["in_memory", "mapped", "streamed", "on_disk"]},
        "reason": {"type": "string"},
        "because": {
          "type": "object",
          "additionalProperties": false,
          "required": ["code"],
          "properties": {
            "code": {
              "enum": [
                "no_figure", "fits", "build_fits", "cached", "cache_keeps",
                "ratio", "forced"
              ]
            },
            "bytes": {"$ref": "#/$defs/count"}
          }
        },
        "working_bytes": {"$ref": "#/$defs/count"},
        "ratio": {"type": "number", "minimum": 0},
        "read_mode": {"enum": ["mapped", "buffered", "direct", null]},
        "read_mode_reason": {"type": ["string", "null"]},
        "read_mode_because": {
          "oneOf": [
            {"type": "null"},
            {
              "type": "object",
              "additionalProperties": false,
              "required": ["code"],
              "properties": {
                "code": {
                  "enum": [
                    "map", "memory", "forced", "cached", "fits", "too_small",
                    "budget", "unknown", "platform", "memory_backed", "refused",
                    "unopened"
                  ]
                },
                "bytes": {"$ref": "#/$defs/count"}
              }
            }
          ]
        },
        "resident_share": {"type": "number", "minimum": 0, "maximum": 1},
        "resident": {"enum": ["budget", "page_cache"]},
        "window_bytes": {"$ref": "#/$defs/count"}
      }
    },
    "holder": {
      "type": "object",
      "additionalProperties": false,
      "required": [
        "name", "stage", "least_bytes", "most_bytes", "elastic", "reclaimable"
      ],
      "properties": {
        "name": {"type": "string"},
        "stage": {"type": "string"},
        "least_bytes": {"$ref": "#/$defs/count"},
        "most_bytes": {"type": ["integer", "null"], "minimum": 0},
        "elastic": {"type": "boolean"},
        "reclaimable": {"type": "boolean"},
        "counted": {"type": "boolean"},
        "count": {"$ref": "#/$defs/count"},
        "each_bytes": {"$ref": "#/$defs/count"}
      }
    },
    "stage": {
      "type": "object",
      "additionalProperties": false,
      "required": ["name", "bytes", "counting_bytes"],
      "properties": {
        "name": {"type": "string"},
        "bytes": {"$ref": "#/$defs/count"},
        "counting_bytes": {"$ref": "#/$defs/count"}
      }
    },
    "measured": {
      "type": "object",
      "additionalProperties": false,
      "required": [
        "passes", "bytes_read", "read_bytes_per_second",
        "compute_seconds_per_gb", "fixed_seconds", "elapsed_seconds", "changes"
      ],
      "properties": {
        "passes": {"type": ["integer", "null"], "minimum": 0},
        "bytes_read": {"type": ["integer", "null"], "minimum": 0},
        "read_bytes_per_second": {"type": ["number", "null"], "minimum": 0},
        "compute_seconds_per_gb": {"type": ["number", "null"], "minimum": 0},
        "fixed_seconds": {"type": ["number", "null"], "minimum": 0},
        "elapsed_seconds": {"type": "number", "minimum": 0},
        "changes": {
          "type": "array",
          "items": {
            "type": "object",
            "additionalProperties": false,
            "required": ["pass", "what"],
            "properties": {
              "pass": {"type": "integer", "minimum": 1},
              "what": {"type": "string"},
              "resident_share": {"type": "number", "minimum": 0, "maximum": 1},
              "read_mode": {"enum": ["mapped", "buffered", "direct"]}
            }
          }
        }
      }
    },
    "step": {
      "type": "object",
      "additionalProperties": false,
      "required": ["step", "where", "memory_bytes"],
      "properties": {
        "step": {"type": "string"},
        "where": {"enum": ["memory", "edges from disk", "disk"]},
        "memory_bytes": {"type": ["integer", "null"]},
        "work": {"type": ["string", "null"]},
        "how": {
          "oneOf": [
            {"type": "null"},
            {
              "type": "object",
              "additionalProperties": false,
              "required": ["code"],
              "properties": {
                "code": {
                  "enum": [
                    "unbounded", "grows", "built", "held", "passes", "open"
                  ]
                },
                "holder": {"type": "string"},
                "more_bytes": {"$ref": "#/$defs/count"},
                "scratch_bytes": {"$ref": "#/$defs/count"},
                "for": {"enum": ["calls", "searches"]},
                "low": {"$ref": "#/$defs/count"},
                "high": {"$ref": "#/$defs/count"},
                "words": {"type": "string"}
              }
            }
          ]
        }
      }
    },
    "phase": {
      "type": "object",
      "additionalProperties": false,
      "required": ["name", "kept"],
      "properties": {
        "name": {"type": "string", "pattern": "^[a-z]{1,11}$"},
        "kept": {"type": "boolean"},
        "passes": {"$ref": "#/$defs/estimate"},
        "bytes_read": {"$ref": "#/$defs/estimate"},
        "regime": {"enum": ["in_memory", "mapped", "streamed", "on_disk"]},
        "advice": {"enum": ["normal", "sequential", "random", "will_need"]}
      }
    }
  }
}
```

`parameters` holds every parameter of the call, a node as the caller gave it; `given`
names those set away from their defaults (the entry's flag, and each parameter a call
must give or gives another value than its default), which the headline of `explain`
shows. `forced` names the choices the caller forced (`docs/api-sketch.md` § 7), whose
lines in `explain` say `forced` in place of their reason (E12 of
`design/preview/explain.md`). `regime.ratio` is `working_bytes / budget.memory_bytes`
(P-6), unrounded; the text rounds it. `budget.above_free` is true when P-17 applies. `scratch.path` is the scratch
root; the job's own directory inside it is named in § 5.3. `holders` are what the
operation holds, stage by stage, the memory outside the ledger (P-21) among them. A
stage is a moment of the run whose holders are held together: the opening of the graph
file (`opening`), the build of a representation, each stage of the operation's own phase
(one, or more where its work says so: `triangles`, then `clustering`), and for a
command that prints rows, what is held once the run is done (`result`: the result and
the `rows` the command holds while it prints or writes them, a batch of the rows it
shows, without the run's working memory, which is free by then); `stage` names it, as
its phase is named where it is one. Stage names are distinct within a plan,
and the holders are listed stage by stage, in the order the run goes through them. A
holder needs `least_bytes` at the least and can reach `most_bytes`, which is null when
no bound is known before the run (only an experimental operation has such a holder); an
exact holder has the two equal. `elastic` is true for a holder that can work in less
than its `most_bytes`: it spills to scratch or shrinks. The memory outside the ledger is
the last holder of each stage; it grows with what the ledger holds, so its
`least_bytes` is the one for the other holders' `least_bytes` together, and its
`most_bytes` the one for their `most_bytes` (null when one of theirs is null).
`estimate.peak_memory_bytes` follows from the holders:
- `low` is the largest sum of `least_bytes` over the stages. An upper bound that does not
  say its least has `least_bytes` 0, so `low` is a weak lower bound where such holders
  are (the plan's partial values and read buffers, Leiden's holders);
- `value` is what the plan counts, and the smallest budget it runs in: the largest stage
  as the plan counts it, where each holder other than the memory outside the ledger
  counts its `most_bytes`, or its `least_bytes` when it is elastic or has no bound, and
  the memory outside the ledger counts what it holds for that sum, which lies between its
  `least_bytes` and its `most_bytes`;
- `high` is the largest sum of `most_bytes`, but at most the budget when that is more
  than `value`, and the budget when a holder has no bound: the ledger refuses a
  reservation past the budget (P-7).

`reclaimable` is true for an elastic holder and for a representation the session keeps
beside the call, which a later call that needs the room drops. `counted` is true for a
holder that the run holds at its `least_bytes` until its checkpoint, and `count` and
`each_bytes` say a holder's figure when it is one count times a size (`16 × 179 MB`).
`stages` gives each stage's figure as the plan counts it (`bytes`; the largest is
`estimate.peak_memory_bytes.value`, except for a plan admitted to its checkpoint) and
what it holds until the run's checkpoint (`counting_bytes`, equal to `bytes` without a
checkpoint ahead). `checkpoint` is present only for a plan admitted to its checkpoint:
`counts` says what its kernel counts there. `state` is the operation's own state
without the representations it reads, over the graph's `nodes`; `per_node` is true when that
state grows with the nodes alone, and `upper_bounds` when the figures of an
experimental operation are upper bounds that a run stays far below.
`regime.resident` says what holds the edges of a plan in memory: the budget, or the
page cache beside it. `regime.window_bytes` is the read window of a streamed plan, 0 in
the other regimes. A phase's `advice` is the access advice its reads get (ADR 0029). These
keys are the inputs of the text of § 3.4, which `everygraph-host` draws from the
document alone (H-0). The engine writes no words: `regime.because` says why the regime
is what it is, as a `code` with the figure it needs (`bytes`: what the page cache could
use for `cache_keeps`, what the state leaves of the budget for a `ratio` below 1, until
its checkpoint for a plan admitted to it, and for a build what the rest of the build
leaves for its items, what the build gives them, absent at 0; `forced` when the caller forced the regime),
`regime.read_mode_because` says so of the read mode (`bytes`: what the page cache holds
for `cached`, what it could use for `fits` and `too_small`, what the budget lacks for
`budget`; the four reasons that direct
reads cannot be used by their names), and a step's `how` says its work (the holder of
no bound, what the state may grow by and its scratch, a representation `built` or
`held` for later `calls` or `searches`, the bounds of its passes, or the words of an
open-ended one). `output.unkept` is there when a run has a result that its graph file
cannot take (P-5): `kind` is then `none`, `needs_bytes` the most that the file would grow
by, and with `no_room`, `available_bytes` what its disk has for it: its free bytes, less
those of an `--out` on the same disk. `everygraph-host` writes `regime.reason`,
`regime.read_mode_reason`, each step's `work` and `output.unkept.reason` from them.
`regime.read_mode` is null for a build that writes only, and `regime.read_mode_reason` and
`regime.read_mode_because` for every build: they say why an operation on a graph reads its
edges as it does (§ 3.2). `measured` is null before a run (P-20). A key whose value the
platform does not report (`memory_bytes`, `memory_free_bytes`, `free_bytes`) is absent,
never 0. `free_bytes` is null for a file system that does not say its size (a `tmpfs`
without a limit): the room there is unknown, and nothing is refused or left out for it.

The plan of the ingest above, as that document (shortened: `call`, `detected.columns`
and three of the four phases are left out here, not in the real output):

```json
{
  "schema": 1,
  "operation": "ingest",
  "parameters": {
    "source": "from", "target": "to", "weight": "value",
    "time": "block_time", "directed": true
  },
  "input": {
    "path": "transfers.parquet", "bytes": 38200000000,
    "format": "parquet", "compression": "none",
    "rows": {
      "value": 1830402118, "low": 1830402118, "high": 1830402118,
      "basis": "exact"
    }
  },
  "graph": null,
  "detected": {
    "ids": {
      "kind": "hex", "width_bytes": 20, "noun": "addresses",
      "note": null,
      "distinct": {
        "value": 212400000, "low": 201800000, "high": 223000000,
        "basis": "sampled"
      }
    },
    "edges": {
      "directed": true, "directed_from": "caller",
      "duplicates": "kept as events", "self_loops": "dropped"
    },
    "nodes": null,
    "columns": [
      {"name": "value", "role": "weight", "type": "decimal"}
    ],
    "comments": {"lines": 0, "first": null, "may_be_rows": false}
  },
  "machine": {
    "cores": 16, "hardware_threads": 32,
    "memory_bytes": 61000000000, "memory_free_bytes": 16000000000,
    "memory_limit_bytes": null
  },
  "budget": {
    "memory_bytes": 8000000000, "memory_from": "default",
    "above_free": false, "threads": 16, "threads_asked": 16,
    "threads_from": "default"
  },
  "regime": {
    "name": "on_disk",
    "reason": "the graph is 4.6× the memory budget",
    "because": {"code": "ratio"},
    "working_bytes": 36608042360,
    "ratio": 4.576,
    "read_mode": "buffered",
    "read_mode_reason": null,
    "read_mode_because": null,
    "resident_share": 0
  },
  "holders": [
    {"name": "sort buffers", "stage": "identifiers", "least_bytes": 4500000000,
     "most_bytes": 5100000000, "elastic": true, "reclaimable": true,
     "counted": false},
    {"name": "identifier table", "stage": "identifiers",
     "least_bytes": 800000000, "most_bytes": 1400000000, "elastic": false,
     "reclaimable": false, "counted": false}
  ],
  "measured": null,
  "phases": [
    {
      "name": "reading", "kept": false, "regime": "on_disk",
      "bytes_read": {
        "value": 38200000000, "low": 38200000000, "high": 38200000000,
        "basis": "exact"
      }
    }
  ],
  "estimate": {
    "peak_memory_bytes": {
      "value": 5900000000, "low": 5300000000, "high": 6500000000,
      "basis": "model"
    },
    "scratch_bytes": {
      "value": 61000000000, "low": 52000000000, "high": 70000000000,
      "basis": "sampled"
    },
    "output_bytes": {
      "value": 9300000000, "low": 7900000000, "high": 10700000000,
      "basis": "sampled"
    }
  },
  "scratch": {
    "path": ".", "from": "default", "memory_backed": false,
    "free_bytes": 1400000000000
  },
  "output": {
    "path": "transfers.eg", "kind": "graph", "free_bytes": 1400000000000
  },
  "fits": true,
  "refusal": null
}
```

The `refusal` of § 3.5, inside a plan whose `fits` is `false`. It is the same document
that `--json` prints when the command is refused (§ 6.1), and it validates against the
error schema:

```json
{
  "schema": 1,
  "error": "InsufficientBudget",
  "message": "Not enough memory for this step.",
  "why": "communities needs 4.3 GB on 16 threads: 3.9 GB for the quotient …",
  "step": "communities",
  "needs_bytes": 4274731463,
  "budget_bytes": 300000000,
  "smallest_budget_bytes": 4236805669,
  "arithmetic": {"count": 3072441, "unit": "nodes", "bytes_each": 1363},
  "machine_memory_bytes": 61000000000,
  "ways_forward": [
    {
      "command": "--memory 4.3GB",
      "python": "g.communities(memory=\"4.3GB\")",
      "note": "the smallest budget that works",
      "needs_bytes": 4236805669
    }
  ],
  "changed": false
}
```

---

## 4. Progress

### 4.1 Phases

- **G-1** An operation's phases are fixed, named and ordered, and the plan lists them
  before the first one starts, so the whole job is visible from the beginning.
- **G-2** A phase name is one lowercase word of at most 11 letters, a noun or a gerund
  for what is being done or made.

| Operation | Phases, in order | Counts while running | Detail when finished |
|---|---|---|---|
| `ingest`, `eg.read` | `reading` | bytes of input | rows read |
| | `identifiers` | distinct identifiers (unit `identifiers`) | identifiers, with the user's noun: `212,418,907 addresses` |
| | `building` | parts | `2,048 parts` |
| | `checking` | sections of the file (unit `sections`) | the checks that passed: `sorted · symmetric counts` |
| `map`, `g.map()` | `communities` | passes over the edges | `31,960 · modularity 0.603` (the noun is dropped for width: `design/DECISIONS.md`, "The word for what community detection finds") |
| | `hierarchy` | levels (unit `levels`) | `6 zoom levels` |
| | `layout` | regions (unit `regions`) | (empty) |
| | `tiles` | tiles | `1,204,118 tiles` |
| `run NAME`, `g.NAME()` | one phase, named after the operation; before it, one for each set of lists that it reads and that the file and the session do not hold, such as `transposing` | passes over the edges (unit `passes`) | one or two exact facts about the result: `31,960 communities · modularity 0.603` where it fits |
| the first count of a view (`v.num_nodes`, `v.num_edges`) | `counting` | edges (unit `edges`) | the edges counted: `4,118,306 edges` (the nodes are in the view's headline) |
| `export`, `g.save()`, `t.write()`, `--out` | `writing` | rows (unit `rows`) | the rows written: `212,418,907 rows` |
| `compact` | `copying` | bytes | the sections copied: `9 sections` |

A whole-graph algorithm is a single phase: `communities`, `pagerank`, `components`,
`kcore`, `triangles`, `degrees`, `bfs`. Point queries (`neighbors`, `khop`, `path`,
`common_neighbors`, `edges_between`) have no phases and no progress; they have `limit`
(and `khop` and `path` a `timeout`) instead (§ 6.2, "cut short").

### 4.2 Anatomy of a progress line

```text
  identifiers  █████████░░░░░░░  61% · 5.6 M/s · about 15 s left          23 s
```

| Part | Columns | Rule |
|---|---|---|
| Indent | 1–2 | Phases belong to the command above them. |
| Name | 3–15 | 13 columns, left-aligned: the longest name plus two. |
| Bar | 16–31 | 16 cells. A cell fills when its sixteenth is complete. Whole cells only: no partial blocks, brackets, spinners or colour. |
| Detail | 34–65 | Up to 32 columns, after two spaces. |
| Elapsed | ends at 78 | Right-aligned, at most 11 columns, units written out. At least two spaces after the detail. |

### 4.3 States

<!-- block: states -->
```text
  reading      ████████████████  1,830,402,118 rows                 1 min 41 s
  identifiers  █████████░░░░░░░  61% · 5.6 M/s · about 15 s left          23 s
  building     ░░░░░░░░░░░░░░░░
  checking     ░░░░░░░░░░░░░░░░
```

| State | Bar | Detail | Elapsed column | Colour |
|---|---|---|---|---|
| waiting | empty | none | none | the whole line dim |
| running | filled in proportion | § 4.4 | time since the phase began | filled cells in the text colour, empty cells dim |
| done | full | the exact count of what was made (§ 4.1) | the phase's time | the bar dim; the numbers stay |
| kept | full | the same detail as when it was done | the word `kept` | as done |
| stopped | as it was | as it was | as it was | followed by the stop block (§ 5.4) |

- **G-3** `kept` marks a phase whose result already exists and is valid: from the run
  that was stopped (§ 5.3), or from an earlier operation (communities already computed
  when `map` is asked for).
- **G-4** Progress fills are ink, not accent, and never coloured by state.

### 4.4 What a running line may claim

The detail of a running phase is up to three parts joined by ` · `, in this order:

1. the percentage, when the total of the phase's unit is known;
2. the rate (`1.9 GB/s`, `5.6 M/s`), or for a phase of more than one pass
   `pass 2 of 3`;
3. the time left: `about 15 s left`. A phase of more than one pass claims none: its
   passes do not cost the same.

If the three do not fit 32 columns the second part is dropped, then the third.

- **G-5** The percentage is `floor(100 × done / total)` in the phase's own unit. It never
  goes down, and it does not reach 100 while the phase is running. With no known total
  the detail is the count so far and the rate, with no percentage and no time left.
- **G-6** The time left is for the current phase only; no time is claimed for later
  phases (P-19). It is always worded `about … left` and rounded as a time left
  (§ 2.6).
- **G-7** A time left is shown only once the phase has run for 3 s and completed 2 % of
  its work (*placeholders*). It is computed from the rate observed in this phase, not
  from the plan.
- **G-8** For a phase that runs until it converges, the total number of passes is not
  known: the detail is `pass 7 · 5.6 M/s` and no time left is claimed. The rate of a
  phase of passes counts the entries of the lists that it reads, not passes.
- **G-9** When the phase finishes, the detail is replaced by exact figures, never
  rounded.
- **G-10** On a terminal the running line is redrawn in place at most 4 times a second
  and at least once a second, and the lines above it never move. Nothing else is
  redrawn.
- **G-21** Every phase reports progress to its end, the last one included: writing,
  checking, merging and committing count their own units, so no line stays at a full
  bar or a frozen percentage while work goes on (r12 T20, Harrison et al. 2007).

When the last phase finishes, the result block follows after one empty line:

<!-- block: ingest-done -->
```console
  reading      ████████████████  1,830,402,118 rows                 1 min 41 s
  identifiers  ████████████████  212,418,907 addresses                    38 s
  building     ████████████████  2,048 parts                              59 s
  checking     ████████████████  sorted · symmetric counts                12 s

✓ transfers.eg · 9.3 GB · 212,418,907 nodes · 1,830,397,917 edges · 3 min 30 s
  dropped: 4,201 self-loops
  next: everygraph map transfers.eg
```

- **G-11** An operation that makes a file ends with the result block. Its first line
  is `✓`, what was made (bold), its size, its exact counts (for a graph, nodes and
  edges; a map has none beyond its phase lines) and, always, the total time — the
  `map` example below, `4 min 12 s`, is the sum of its four phases; it is the only
  place the total of a file-making operation appears. A graph held in memory is named
  by its input and says `in memory` where the size would be
  (`✓ friends.csv · in memory · 68,304 nodes · 999,962 edges · 2 s`). An operation
  that returns a table or an object has no result block: its last phase line is the
  record, and the result follows on its own channel (§ 2.1).
  A table that `run` writes with `--out` ends its line with `also kept in g.eg` when the
  graph's file holds the result too.
- **G-12** `dropped:` follows when rows of the input did not become edges, with the
  exact count of each kind. It is left out when nothing was dropped. The kinds, in
  this order, joined by ` · `: `N invalid rows` (`skip_invalid=True`, key
  `dropped.rejected`), `N self-loops` (`self_loops="drop"`, key `dropped.self_loops`) and `N duplicates` (`duplicates="collapse"`, the repeated
  rows dropped, key `dropped.duplicates`). Under `duplicates="sum"` the repeated rows
  are not dropped but merged into their pair's edge: a line `merged:` follows
  `dropped:` (or takes its place) with `N duplicates, summed into their pairs` (key
  `counts.merged`), left out when it is 0. With the edges of the `✓` line the two
  lines add up to the rows read (`docs/spec/graph-semantics.md` § 2.8).

```console
✓ transfers.eg · 8.1 GB · 212,418,907 nodes · 1,604,551,209 edges · 3 min 22 s
  dropped: 4,201 self-loops · 225,846,708 duplicates
  next: everygraph map transfers.eg
```

```console
✓ transfers.eg · 8.4 GB · 212,418,907 nodes · 1,604,551,209 edges · 3 min 25 s
  dropped: 4,201 self-loops
  merged: 225,846,708 duplicates, summed into their pairs
  next: everygraph map transfers.eg
```

- **G-23** `left out:` follows the `✓` line of an `export` when the graph has something that
  the file does not hold. `dropped` is what a read left out of its input; `left out` is what
  is still in the graph. In this order, joined by ` · `: `columns amount, when` (`column
  amount` for one), the weight and the time declared at the read; `N nodes without an edge`,
  which a file of edges cannot hold; and `N repeated rows`, those that `duplicates="sum"`
  merged into their pair or that `--topology-only` writes once. The file document has them
  always, as `left_out` (§ 4.7).

- **G-22** What the read changed or cannot show follows, a line each, only when its count
  is not 0 (D7 of `design/preview/own-data.md`). Nothing is refused for it.

  | Line | Key |
  |---|---|
  | `ids: 12 start with a zero and were read as the integers without it` (`--ids uint64` or `int64`) | `counts.leading_zeros` |
  | `weights: 1,204 of value are above 2^53 in size and were rounded to the nearest number` | `counts.rounded_weights` |
  | `times: 12 of when have a digit beyond a microsecond, which was not kept` (a nanosecond with `--time-unit ns`) | `counts.truncated_times` |
  | `names: 12 are not UTF-8, the first at line 48; to convert: iconv -f LATIN1 -t UTF-8 FILE > NEW` (for a compressed file `gunzip -c < FILE \| iconv -f LATIN1 -t UTF-8 > NEW`, `zstd -d -c < FILE \| …`: its first bytes say so, not its name) | `counts.not_utf8` |

- **G-13** At most two hints follow, each a label and something that can be run, the
  runnable part in bold: `next:` on the command line; in Python the hint is a call
  (`reopen later: eg.open("transfers.eg")`). A hint is never a sentence of advice.
  After an `export` to CSV, `next:` is the shortest command that reads the file as the
  same graph, and it is left out when an ingest without options does.

```console
$ everygraph map transfers.eg
transfers.eg · 9.3 GB · 212,418,907 nodes · 1,830,397,917 edges

  machine   16 cores · 61 GB RAM (16 GB free) · 1.4 TB free on disk
  budget    8.0 GB memory (default)
  plan      edges on disk, read in passes — the graph is 1.2× the memory budget
  needs     peak 5.6 GB · 12 GB scratch · result 4.1 GB

  communities  ████████████████  31,960 · modularity 0.603          2 min 11 s
  hierarchy    ████████████████  6 zoom levels                            18 s
  layout       ████████████████                                           41 s
  tiles        ████████████████  1,204,118 tiles                     1 min 2 s

✓ transfers.egmap · 4.1 GB · 4 min 12 s
  open it:   everygraph open transfers.eg
  share it:  everygraph map transfers.eg --out shared.egmap --reveal summary
```

The working map `transfers.egmap` is full, so the `share it:` hint is the command that
writes a copy for sharing (`docs/api-sketch.md` § 3.8). It suggests `--reveal summary`,
regions and counts only; `--reveal full`, every identifier, is the other value, and
`--reveal` has no default (`design/DECISIONS.md`, "What a shared map reveals"). In
Python the hint is `share it: m.export("shared.egmap", reveal="summary")`.

### 4.5 The other renderings

**ASCII only.** The same lines through the table of § 2.3:

<!-- rendering: ascii of states -->
```text
  reading      ################  1,830,402,118 rows                 1 min 41 s
  identifiers  #########.......  61% | 5.6 M/s | about 15 s left          23 s
  building     ................
  checking     ................
```

**Piped.** Nothing is redrawn. The headline, summary and plan block are printed as they
are (in ASCII), then each phase prints one line when it finishes, without a bar, its
time ending at column 60; then the result block.

<!-- rendering: piped of ingest-plan + ingest-done -->
```text
transfers.parquet | 38.2 GB | 1,830,402,118 rows

  ids       hex addresses (20 bytes) | ~212 M distinct
  edges     directed | duplicates kept as events | self-loops dropped
  columns   value -> weight | block_time -> time | ignored: gas, nonce, input

  machine   16 cores | 61 GB RAM (16 GB free) | 1.4 TB free on disk
  budget    8.0 GB memory (default)
  plan      build on disk - the graph is 4.6x the memory budget
  needs     peak 5.9 GB | 61 GB scratch | result 9.3 GB

  reading      1,830,402,118 rows                 1 min 41 s
  identifiers  212,418,907 addresses                    38 s
  building     2,048 parts                              59 s
  checking     sorted | symmetric counts                12 s

ok transfers.eg | 9.3 GB | 212,418,907 nodes | 1,830,397,917 edges | 3 min 30 s
  dropped: 4,201 self-loops
  next: everygraph map transfers.eg
```

- **G-14** A log keeps thousands separators in counts: it is read by people.

**Narrow terminal.** At 60 columns the bars are gone and the numbers are not (W-6):

<!-- rendering: narrow of states -->
```text
  reading      1,830,402,118 rows                 1 min 41 s
  identifiers  61% · 5.6 M/s · about 15 s left          23 s
  building
  checking
```

**Notebook.** One card for the operation, updated in place (`notebook.html`, "States
and details"): the headline and state (`reading · 48%`), the summary and plan, then one
row per phase with a bar in the text colour, the same detail, and `waiting` for phases
not begun. A finished phase shows a tick, the word `done` and its time; the card may add
the peak memory against the budget (`peak 5.6 GB of 8.0 GB`). The card is driven by the
events of § 4.6 and must not show a fact the text form lacks, except that one.

**Python at a prompt or in a script.** The terminal form, on `sys.stderr`, by the same
renderer: redrawn in place when `sys.stderr` is a terminal, the piped form otherwise.

### 4.6 The event stream

The renderings above are views of one stream of events. Python receives it through
`progress=` (S-3); the notebook widget receives the same objects.

- **G-15** `progress=f` calls `f(event)` with a `dict`, on the thread that made the
  call, never concurrently and never re-entrantly. Events arrive in order.
- **G-16** Every operation emits exactly one `plan` event first — also when it is short
  and prints nothing — and exactly one of `result`, `stopped` or `error` last. A run
  takes its memory before it emits its plan, so the event is the plan the run was
  admitted with, or the plan that is refused, also when another call of the process
  took memory since the call was made (§ 3.6: the event and `meta["plan"]` are one
  document). A read is an operation like any other: a compressed input is admitted on
  the model's guess of its plain text, and that plan is its `plan` event, before the
  `reading` phase that writes the plain copy. Where its graph goes is decided before
  that plan, from the same guess, and kept whatever the plain text turns out to be:
  the plan names the output the read makes. The build is then admitted again on the
  sample of the copy, and a refusal there ends the events with `error`, at a checkpoint
  (`when: "checkpoint"`, P-22). A read that its graph file serves emits the plan of the
  build with every phase kept, each phase as `kept` (G-17), and its `result`: no phase
  runs, so that plan fits at every budget that opens the file, and its estimates are
  exact, those of the opening. An operation that fails before it has a plan (an
  argument the engine refuses, an output in the way) emits only its `error` event, and
  one that is stopped before it (while it waits for another call of its graph) only its
  `stopped` event. One that fails before it has a job (an argument the package refuses,
  an input whose columns cannot be found) raises its exception and emits no event.
- **G-17** Each phase emits one `phase` event with state `running` when it begins, then
  `running` events at most 4 times a second, then exactly one with a final state:
  `done`, `kept` or `stopped`. A kept phase emits only its `kept` event. The last
  count of a calculation is one more `running` event, before the final one.
- **G-18** An exception raised by `f` cancels the operation exactly as `Ctrl-C` does
  (§ 5.2) and then propagates to the caller.
- **G-19** `job` is the first 16 hexadecimal digits of the job's fingerprint (R-4), and
  the scratch directory's `ID` is a prefix of it. It is the same for every event of one
  job, and two runs of the same job share it: a run that continues a stopped one
  carries the same `job`, and so does a later run of the same command, even after the
  input changed (the fingerprint leaves out the input's identity). `job` names the
  work, not the run.

Every event has these keys:

| Key | Type | Meaning |
|---|---|---|
| `event` | string | `plan`, `phase`, `warning`, `result`, `stopped` or `error` |
| `schema` | integer | `1` |
| `job` | string | 16 hexadecimal digits of the fingerprint: the same for every event of one job, and shared by every run of that job (G-19) |
| `operation` | string | as in the plan |
| `t` | number | seconds since this run of the operation started |

and, by kind:

| Event | Key | Type | Meaning |
|---|---|---|---|
| `plan` | `plan` | object | the plan document of § 3.6 |
| `phase` | `name` | string | the phase |
| | `index`, `count` | integer | position from 0, and the number of phases |
| | `state` | string | `running`, `done`, `kept` or `stopped` |
| | `unit` | string | `bytes`, `rows`, `identifiers`, `nodes`, `edges`, `parts`, `sections`, `passes`, `levels`, `regions`, `tiles`, `items` (§ 4.1) |
| | `done`, `total` | number; number or null | progress in that unit; the total if known |
| | `fraction` | number or null | `done / total`, from 0 to 1 |
| | `pass` | object or null | `{"index": 2, "of": 3}`; `of` is null when open-ended |
| | `rate` | number or null | units per second; for `passes`, entries read per second (G-8) |
| | `eta_seconds` | number or null | time left, when G-7 allows a claim |
| | `elapsed_seconds` | number | time in this phase |
| | `detail` | string or null | the finished detail of § 4.1, for final states |
| | `peak_memory_bytes` | integer | peak so far in this phase |
| `warning` | `code` | string | a stable identifier: `slow-gzip`, `read-only`, `old-scratch` (§ 6.2, R-10) |
| | `message` | string | the headline sentence |
| | `why` | string or null | the consequence, with its numbers |
| | `ways_forward` | array | ways, as in § 6.1 |
| | `continuing` | string or null | what happens now |
| `result` | `output` | object | `path`, `kind`, `bytes` |
| | `counts` | object | exact counts: `nodes`, `edges`, `rows`, `merged` (G-12), and those of the lines under the result (G-22): `comments`, `leading_zeros`, `rounded_weights`, `truncated_times`, `not_utf8`, … |
| | `dropped` | object | exact counts by kind: `rejected`, `self_loops`, `duplicates` (G-12) |
| | `elapsed_seconds`, `peak_memory_bytes`, `scratch_bytes` | number | the actual figures |
| | `estimate_error` | object | for each of the three estimates, `relative` (number or null) and `absolute`; the peak's two figures are those of the operation's own budget (P-9), not `peak_memory_bytes` against the plan's estimate |
| | `measured` | object | the `measured` part of the plan (P-20) |
| | `next` | array | hints: `label`, `python`, `command` |
| `stopped` | `stopped` | object | the stop object of § 5.4: also what `--json` prints after a stop |
| `error` | `error` | object | the error document of § 6.1 |

The same, as a schema. The stop object is defined here and used by the stop document
of § 5.4:

```json
{
  "$schema": "https://json-schema.org/draft/2020-12/schema",
  "$id": "urn:everygraph:schema:event:1",
  "title": "Everygraph progress event, version 1",
  "type": "object",
  "required": ["event", "schema", "job", "operation", "t"],
  "properties": {
    "event": {
      "enum": ["plan", "phase", "warning", "result", "stopped", "error"]
    },
    "schema": {"const": 1},
    "job": {"type": "string", "pattern": "^[0-9a-f]{16}$"},
    "operation": {"type": "string"},
    "t": {"type": "number", "minimum": 0}
  },
  "oneOf": [
    {"$ref": "#/$defs/plan_event"},
    {"$ref": "#/$defs/phase_event"},
    {"$ref": "#/$defs/warning_event"},
    {"$ref": "#/$defs/result_event"},
    {"$ref": "#/$defs/stopped_event"},
    {"$ref": "#/$defs/error_event"}
  ],
  "unevaluatedProperties": false,
  "$defs": {
    "count": {"type": "integer", "minimum": 0},
    "rate": {"type": ["number", "null"], "minimum": 0},
    "plan_event": {
      "properties": {
        "event": {"const": "plan"},
        "plan": {"$ref": "urn:everygraph:schema:plan:1"}
      },
      "required": ["plan"]
    },
    "phase_event": {
      "properties": {
        "event": {"const": "phase"},
        "name": {"type": "string", "pattern": "^[a-z]{1,11}$"},
        "index": {"$ref": "#/$defs/count"},
        "count": {"type": "integer", "minimum": 1},
        "state": {"enum": ["running", "done", "kept", "stopped"]},
        "unit": {
          "enum": [
            "bytes", "rows", "identifiers", "nodes", "edges", "parts",
            "sections", "passes", "levels", "regions", "tiles", "items"
          ]
        },
        "done": {"type": "number", "minimum": 0},
        "total": {"type": ["number", "null"], "minimum": 0},
        "fraction": {"type": ["number", "null"], "minimum": 0, "maximum": 1},
        "pass": {
          "oneOf": [
            {"type": "null"},
            {
              "type": "object",
              "additionalProperties": false,
              "required": ["index", "of"],
              "properties": {
                "index": {"type": "integer", "minimum": 1},
                "of": {"type": ["integer", "null"], "minimum": 1}
              }
            }
          ]
        },
        "rate": {"$ref": "#/$defs/rate"},
        "eta_seconds": {"$ref": "#/$defs/rate"},
        "elapsed_seconds": {"type": "number", "minimum": 0},
        "detail": {"type": ["string", "null"]},
        "peak_memory_bytes": {"$ref": "#/$defs/count"}
      },
      "required": [
        "name", "index", "count", "state", "unit", "done", "total",
        "fraction", "pass", "rate", "eta_seconds", "elapsed_seconds",
        "detail", "peak_memory_bytes"
      ]
    },
    "warning_event": {
      "properties": {
        "event": {"const": "warning"},
        "code": {"enum": ["slow-gzip", "read-only", "old-scratch"]},
        "message": {"type": "string"},
        "why": {"type": ["string", "null"]},
        "ways_forward": {
          "type": "array",
          "items": {"$ref": "urn:everygraph:schema:error:1#/$defs/way"}
        },
        "continuing": {"type": ["string", "null"]}
      },
      "required": ["code", "message", "why", "ways_forward", "continuing"]
    },
    "result_event": {
      "properties": {
        "event": {"const": "result"},
        "output": {
          "type": "object",
          "additionalProperties": false,
          "required": ["path", "kind", "bytes"],
          "properties": {
            "path": {"type": ["string", "null"]},
            "kind": {"enum": ["graph", "map", "result", "file", "none"]},
            "bytes": {"type": ["integer", "null"], "minimum": 0}
          }
        },
        "counts": {
          "type": "object",
          "additionalProperties": {"$ref": "#/$defs/count"}
        },
        "dropped": {
          "type": "object",
          "additionalProperties": {"$ref": "#/$defs/count"}
        },
        "elapsed_seconds": {"type": "number", "minimum": 0},
        "peak_memory_bytes": {"$ref": "#/$defs/count"},
        "scratch_bytes": {"$ref": "#/$defs/count"},
        "estimate_error": {
          "type": "object",
          "additionalProperties": false,
          "required": ["peak_memory_bytes", "scratch_bytes", "output_bytes"],
          "properties": {
            "peak_memory_bytes": {"$ref": "#/$defs/error_of"},
            "scratch_bytes": {"$ref": "#/$defs/error_of"},
            "output_bytes": {"$ref": "#/$defs/error_of"}
          }
        },
        "measured": {"$ref": "urn:everygraph:schema:plan:1#/$defs/measured"},
        "next": {
          "type": "array",
          "maxItems": 2,
          "items": {
            "type": "object",
            "additionalProperties": false,
            "required": ["label", "python", "command"],
            "properties": {
              "label": {"type": "string"},
              "python": {"type": "string"},
              "command": {"type": "string"}
            }
          }
        }
      },
      "required": [
        "output", "counts", "dropped", "elapsed_seconds", "peak_memory_bytes",
        "scratch_bytes", "estimate_error", "next"
      ]
    },
    "error_of": {
      "type": "object",
      "additionalProperties": false,
      "required": ["relative", "absolute"],
      "properties": {
        "relative": {"type": ["number", "null"]},
        "absolute": {"type": "number"}
      }
    },
    "stopped_event": {
      "properties": {
        "event": {"const": "stopped"},
        "stopped": {"$ref": "#/$defs/stopped"}
      },
      "required": ["stopped"]
    },
    "error_event": {
      "properties": {
        "event": {"const": "error"},
        "error": {"$ref": "urn:everygraph:schema:error:1"}
      },
      "required": ["error"]
    },
    "stopped": {
      "type": "object",
      "additionalProperties": false,
      "required": [
        "reason", "during", "fraction", "kept", "dropped", "scratch",
        "partial", "written", "resume", "discard"
      ],
      "properties": {
        "reason": {"enum": ["interrupt", "terminate", "exception"]},
        "during": {"type": "string"},
        "fraction": {"type": ["number", "null"], "minimum": 0, "maximum": 1},
        "kept": {"type": "array", "items": {"type": "string"}},
        "dropped": {"type": "array", "items": {"type": "string"}},
        "scratch": {
          "oneOf": [
            {"type": "null"},
            {
              "type": "object",
              "additionalProperties": false,
              "required": ["path", "bytes"],
              "properties": {
                "path": {"type": "string"},
                "bytes": {"$ref": "#/$defs/count"}
              }
            }
          ]
        },
        "partial": {"type": ["string", "null"]},
        "written": {"type": "array", "items": {"type": "string"}},
        "resume": {
          "type": "object",
          "additionalProperties": false,
          "required": ["python", "command"],
          "properties": {
            "python": {"type": "string"},
            "command": {"type": "string"}
          }
        },
        "discard": {"type": "array", "items": {"type": "string"}}
      }
    }
  }
}
```

A running phase, as `f` receives it:

```json
{
  "event": "phase", "schema": 1, "job": "7c1e04b9a2f35d68",
  "operation": "ingest", "t": 124.2,
  "name": "identifiers", "index": 1, "count": 4, "state": "running",
  "unit": "identifiers", "done": 129600000, "total": 212400000,
  "fraction": 0.61, "pass": null, "rate": 5600000, "eta_seconds": 15,
  "elapsed_seconds": 23, "detail": null, "peak_memory_bytes": 4100000000
}
```

In that event `total` is the sampled estimate of distinct identifiers; the percentage
of G-5 is taken against it and held below 100 until the phase ends.

### 4.7 The file document

- **G-20** With `--json`, an operation that makes a file — `ingest`, `map`, `export` —
  prints on success one **file document** on standard output: the result block (G-11)
  as data. It says what was made (path, kind, size in bytes, and for a shared map what
  it reveals), its exact counts, what was dropped, which phases were kept from an
  earlier run or the graph file, and the time this run took. An operation whose result
  is a table (`run`, `query`, with or without `--out`) prints the result document of
  `docs/api-sketch.md` § 5.3 instead; `--out` is then named in its `stored_in`.

The continued ingest of § 5.4, with `--json`:

```json
{
  "schema": 1,
  "job": "7c1e04b9a2f35d68",
  "operation": "ingest",
  "made": {"path": "transfers.eg", "kind": "graph", "bytes": 9300000000},
  "counts": {"nodes": 212418907, "edges": 1830397917},
  "dropped": {"self_loops": 4201},
  "kept": ["reading", "identifiers"],
  "elapsed_seconds": 71
}
```

```json
{
  "$schema": "https://json-schema.org/draft/2020-12/schema",
  "$id": "urn:everygraph:schema:file:1",
  "title": "Everygraph file document, version 1",
  "type": "object",
  "additionalProperties": false,
  "required": [
    "schema", "job", "operation", "made", "counts", "dropped", "kept",
    "elapsed_seconds"
  ],
  "properties": {
    "schema": {"const": 1},
    "job": {"type": "string", "pattern": "^[0-9a-f]{16}$"},
    "operation": {"type": "string"},
    "made": {
      "type": "object",
      "additionalProperties": false,
      "required": ["path", "kind", "bytes"],
      "properties": {
        "path": {"type": "string"},
        "kind": {"enum": ["graph", "map", "file"]},
        "bytes": {"$ref": "#/$defs/count"},
        "reveal": {"enum": ["full", "summary"]}
      }
    },
    "counts": {
      "type": "object",
      "additionalProperties": {"$ref": "#/$defs/count"}
    },
    "dropped": {
      "type": "object",
      "additionalProperties": {"$ref": "#/$defs/count"}
    },
    "left_out": {
      "type": "object",
      "additionalProperties": false,
      "required": ["columns", "nodes", "rows"],
      "properties": {
        "columns": {"type": "array", "items": {"type": "string"}},
        "nodes": {"$ref": "#/$defs/count"},
        "rows": {"$ref": "#/$defs/count"}
      }
    },
    "kept": {"type": "array", "items": {"type": "string"}},
    "elapsed_seconds": {"type": "number", "minimum": 0},
    "run": {"type": "object"},
    "written": {
      "type": "object",
      "additionalProperties": false,
      "required": ["bytes", "bytes_per_edge", "phases"],
      "properties": {
        "bytes": {"$ref": "#/$defs/count"},
        "bytes_per_edge": {"type": ["number", "null"], "minimum": 0},
        "phases": {
          "type": "array",
          "items": {
            "type": "object",
            "additionalProperties": false,
            "required": ["phase", "bytes", "seconds", "bytes_per_second"],
            "properties": {
              "phase": {"type": "string"},
              "bytes": {"$ref": "#/$defs/count"},
              "seconds": {"type": "number", "minimum": 0},
              "bytes_per_second": {"type": ["number", "null"], "minimum": 0}
            }
          }
        }
      }
    }
  },
  "$defs": {
    "count": {"type": "integer", "minimum": 0}
  }
}
```

`made.kind` is `graph` for a `.eg`, `map` for a `.egmap` (with `reveal` when it was
written for sharing), `file` for anything `export` writes in another format. `kept` is
empty when every phase ran; a graph that was up to date and only opened (§ 6.3) has
every phase in it and the time of the opening. `written`, for `ingest`, says what the
build wrote and how fast, as measured when each phase ran: the bytes in all (the files
each phase keeps, the dictionary and the graph, and what it spilled), the bytes per
stored edge, and for each phase that wrote, its bytes, its seconds and its write rate,
the one over the other (null when no time was measured). Nothing is kept between runs:
the next ingest measures again. `run`, for an `ingest` that built the graph, holds what
was measured of this run with the keys of a result's `meta.run` (`docs/api-sketch.md`
§ 5.3): `threads`, `peak_memory_bytes` (the most the build's budget held),
`untracked_peak_bytes`, `reserved_bytes` and `wall_ns`, each absent when it was not
measured, and where it ran: `system` and `kernel_start`, as a result's.

---

## 5. Stopping and continuing

### 5.1 What checkpoints

- **R-1** The unit of resumption is the phase. A finished phase is kept; a phase that was
  interrupted starts again from its beginning. There is no finer checkpoint in 0.1.
- **R-2** This is one behaviour on every surface: the command line, a Python script, a
  notebook cell. Running the same thing again continues from the last finished phase.
  An operation with a single phase therefore begins that phase again — which is said in
  the same words (§ 5.4), not as "start over".

| Operation | Checkpoint after | Kept where | Notes |
|---|---|---|---|
| `ingest`, `eg.read` of a file | `identifiers` (with `reading`), `building` | the job's scratch directory: the identifier dictionary, a digest of each block's identifiers, and the plain copy of a compressed input; the unfinished output as `NAME.eg.partial` beside its destination | #40 |
| `map`, `g.map()` | `communities`, `hierarchy`, `layout` | committed to the graph file as cached results when each phase finishes (#39, by the protocol of C-1): a later run finds them like any cached result | `tiles` writes `NAME.egmap.partial`, removed if interrupted; the phase starts again |
| a whole-graph algorithm (one phase) | — | nothing | The result is stored when the phase ends, or not at all. |
| point queries, `info`, `doctor`, `verify` | — | nothing | They write nothing. |

What `reading` makes is the identifier dictionary's input, which only the dictionary
keeps: `reading` is kept together with `identifiers`, and a stop during `identifiers`
keeps no phase. The plain copy of a compressed input is part of `reading`: once it is whole,
a failure for lack of room (C-8) and a stop, clean or hard, keep it without the phase, one
that the run made and one that it found.

- **R-3** Only work that will be asked for again in the same form is kept. A phase's
  kept output is valid for any number of threads. Where the layout of a phase's kept
  output depends on the memory budget — the number of parts or buckets it was cut
  into — the manifest records that layout, and a run under another budget either
  reuses it, when the following phases can still work with it inside the new budget,
  or runs that phase again and says so (R-7). The result does not depend on the
  budget either way (`design/DECISIONS.md`, "What 'repeatable' promises").

### 5.2 What stopping leaves behind

Stopping means `Ctrl-C` (SIGINT), SIGTERM sent to the command, a `KeyboardInterrupt` in
Python (including "interrupt the kernel" in a notebook), or an exception from a progress
callback (G-18). These are *clean* stops. SIGKILL, a power cut and a kill by the
operating system are *hard* stops: nothing can be printed, and the guarantees must hold
anyway.

- **C-1** **A graph file is never left corrupt.** At every instant a file named
  `NAME.eg` either does not exist or is complete and passes `everygraph verify`.
  - A new graph is written as `NAME.eg.partial` in the destination directory, made
    durable, then renamed to `NAME.eg` in one step.
  - A result added to an existing graph is appended; the file's table of contents is
    switched to include it only once the result is durable (the protocol of #28,
    `docs/spec/eg-container.md` § 8). Until that switch the file reads exactly as before.
  - The same holds for `NAME.egmap`.
- **C-2** **A stop never changes what an existing graph file already held.** After a
  clean or a hard stop, every section the file had before the operation is unchanged
  and the file is valid. What a finished phase committed as a cached result (the first
  three phases of `map`) stays in it, and the stop block names it on its `written`
  line; nothing else is added. After a hard stop, bytes appended but never referenced
  may remain at the file's end until the next write removes them.
- **C-3** After a clean stop the only things left are the ones the stop block names
  (§ 5.4): cached results committed by finished phases, the job's scratch directory
  holding finished phases and the whole plain copy of a compressed input only, and possibly
  `NAME.eg.partial`. The interrupted phase's
  files are removed.
- **C-4** A clean stop is prompt: workers check for cancellation at chunk boundaries, at
  least every 64 MiB of input or 10⁶ items of work (*placeholders*; the entries that a
  node's calculation compares are its work, not the node), and the stop block
  is printed within 2 s of the signal on an idle machine (*placeholder*). This is the
  one rule for interrupt checks, on every surface.
- **C-5** A second `Ctrl-C` while the first is being handled ends the process at once,
  with no message. It is a hard stop.
- **C-6** In Python the engine installs **no signal handler**. Python's own handler turns
  `Ctrl-C` into `KeyboardInterrupt`; the thread that made a long call asks Python every
  100 ms (*placeholder*) whether a signal has arrived, while the workers calculate, and,
  when that raises, stops the workers at their next boundary of C-4, cleans up, prints the
  stop block and re-raises that same exception — a plain `KeyboardInterrupt`, never a
  wrapped one. An exception raised by a signal handler the program installed itself is
  handled the same way (reason `exception`). SIGTERM is not handled by the library: a
  Python process that receives it with no handler of its own ends as a hard stop. The
  Python process and any graph object in it remain usable after a clean stop.
- **C-7** The command handles SIGINT and SIGTERM itself and exits with status 130 after
  SIGINT and 143 after SIGTERM. With `--json` its standard output is then the stop
  document of § 5.4 (S-2).
- **C-8** A failure is not a stop. When an operation fails (§ 6), its scratch is removed
  unless finished phases, or the whole plain copy of a compressed input, can still be used
  by the same command once the cause is fixed (the disk filled up during `building`, or a
  refusal for memory at a checkpoint); the error's last line says what is kept, the plain
  copy first, on both surfaces (O9 of `design/preview/operations.md`):
  `Kept the plain copy, reading in DIR: once there is room, run the same command again.`, or
  in Python `… make the same call again.` With nothing kept it stays `Nothing was written.`
- **C-9** On success the scratch directory is removed.

### 5.3 The scratch directory, the manifest and staleness

The scratch directory of a job is `.everygraph-ID` inside the scratch root (§ 1): by
default the directory of the output, so the final rename of C-1 stays on one file
system and nothing of an operation on a file is left in the system temporary
directory. `ID` is the first four
hexadecimal digits of the job's fingerprint (more digits if that name is taken by a
different job, which the manifest's full fingerprint shows). The leading dot hides it
on Unix; on Windows the directory is given the hidden attribute. "The same command
again" finds it by computing the same fingerprint: there is no registry. A job that
writes no file (a graph kept in memory) keeps its scratch in a directory of its user
only: `everygraph` in the user's cache directory, else `everygraph-UID` in the system
temporary directory, private to the user. A name that is a link or another user's
directory is passed over like a name taken by another job: a run never empties or
removes what it does not own. On Unix a job directory is made private (0700); on
Windows the owner is not checked, so a scratch root in a folder other users can write
is the user's choice.

- **R-4** The fingerprint is a hash of: the operation; every parameter that changes what
  a phase writes, the input's path included (so not the memory budget, not the thread
  count, not `progress`); and the output path. It does **not** include the identity of
  the input or the versions of the phases' algorithms: those are recorded in the
  manifest and checked against it (R-7), so that a changed input or a newer Everygraph
  finds the old directory, says why it cannot be used, and removes it.
- **R-5** The directory holds `manifest.json`, rewritten atomically at each phase
  boundary, and the kept files it lists.

| Manifest key | Meaning |
|---|---|
| `schema` | `1` |
| `fingerprint` | the full job fingerprint |
| `operation`, `parameters`, `call` | as in the plan; `call` is what the R-10 warning and the stop block quote |
| `engine`, `phase_versions` | the Everygraph version that wrote it; the algorithm version of each phase |
| `input` | `path`, `bytes`, `modified` (nanoseconds), `sample_hash` |
| `output` | the destination path and the `.partial` file, if any |
| `phases` | for each phase: `name`, `state` (`done` or absent), `finished`, `elapsed_seconds`, `detail`, `layout` (what of its output depends on the budget, such as `{"parts": 2048}`, and the memory the following phases need to read it), and `files`: name, bytes and content hash of each kept file |
| `plain` | the plain copy of a compressed input, as a file of `phases`, from when it is whole until `identifiers` lists it; else null |
| `budget_bytes`, `threads`, `deterministic` | what the run that wrote it used; recorded, never compared except through `layout` |
| `started`, `stopped` | timestamps of the first start and of the last stop |
| `owner` | host name and process id of the run that holds the directory, while it runs |

- **R-6** The identity of an input file is its size, its modification time and the hash
  of a fixed sample of its bytes (the first and last 1 MiB — *placeholder*). The whole
  file is not hashed again to decide.
- **R-7** A kept phase is used only if all of these hold, checked in this order;
  otherwise it and every later phase run again:

  | Check | If it fails |
  |---|---|
  | A directory whose manifest has this fingerprint exists | A new run. Nothing is said. |
  | No live process owns the directory | Error: `Another run of this job is in progress.` (exit 1). Nothing is touched. |
  | The input's identity matches the manifest's | The kept work is stale: the directory is removed, a line says so, the run starts from the first phase. |
  | Each phase's algorithm version matches the manifest's | That phase and the later ones run again; a line says so. |
  | Each phase's recorded `layout` can be read by the following phases within the new budget | That phase and the later ones run again; a line says so. |
  | Every kept file exists with the recorded size and hash | That phase and the later ones run again; a line says so. |

- **R-8** A deterministic run that continues produces a result byte for byte equal to an
  uninterrupted deterministic run with the same parameters (the acceptance test of #40),
  whatever the budget and thread count of either. Ingest is always deterministic. A run
  with `deterministic=False` that continues produces a valid result of the same
  operation, not necessarily the same bytes.
- **R-9** Kept scratch is never removed by time. It is removed by a successful run, by a
  run that finds it stale, or by the person, who deletes the directory the stop block
  names.
- **R-10** Scratch that no run will find again is still reported. A long operation that
  is about to write scratch looks in its scratch root for other `.everygraph-*`
  directories with no live owner, and prints the warning of § 6.2 (`old-scratch`) for
  each, at most three (*placeholder*), then `and N more`. It never removes them: the
  command that made one may still be run again. This includes the resumable scratch
  of stopped runs of *other* commands in the same scratch root, on every long run that
  writes scratch there: that is intended — it is the only reminder that the space is
  held — and is not to be filtered out (#98).

### 5.4 The words

**On a clean stop**, after the terminal's own `^C`. Stopping is not an error and gets no
symbol.

```console
  reading      ████████████████  1,830,402,118 rows                 1 min 41 s
  identifiers  ████████████████  212,418,907 addresses                    38 s
  building     █████████░░░░░░░  61% · 3 of 5 rounds · about 40 s left    36 s
^C
Stopped at your request, during building.

  kept      reading, identifiers · 31 GB of scratch in .everygraph-7c1e
  dropped   building at 61% — that phase starts again from its beginning
  written   nothing: there is no transfers.eg yet

  continue:  run the same command again
  discard:   delete the directory .everygraph-7c1e
```

| Line | Rule |
|---|---|
| first | `Stopped at your request, during PHASE.` After SIGTERM to the command: `Stopped by a signal, during PHASE.` |
| `kept` | The whole plain copy of a compressed input, as `the plain copy`, and the finished phases; then, for those kept as scratch, the size and place of the scratch. `nothing` when there is neither. |
| `dropped` | The interrupted phase and how far it was, and always the words `that phase starts again from its beginning`. `nothing` when the stop came once the result was kept. |
| `written` | What exists of the output. `nothing: there is no NAME.eg yet`; for an operation on an existing graph `nothing: NAME.eg is unchanged`; when finished phases were committed to the graph file as cached results, their names: `communities, hierarchy kept in NAME.eg; no NAME.egmap yet`. |
| `continue:` | `run the same command again`; in Python `run the same call again`; in a notebook `run the cell again`. |
| `discard:` | What can be deleted to throw the kept work away: `delete the directory .everygraph-7c1e`, and `and NAME.eg.partial` when there is one. Paths are relative to the working directory when they are inside it, absolute otherwise. Left out when no scratch and no `.partial` file was kept; cached results in the graph file are not discarded from here. |

The `discard:` line names what to delete rather than a shell command, so it is right on
every platform (`choices.md` D6); no command of 0.1 lists or removes scratch (§ 10).

A `map` stopped during its third phase keeps the first two in the graph file:

```console
$ everygraph map transfers.eg
  communities  ████████████████  31,960 · modularity 0.603          2 min 11 s
  hierarchy    ████████████████  6 zoom levels                            18 s
  layout       ██████░░░░░░░░░░  40% · about 25 s left                    16 s
^C
Stopped at your request, during layout.

  kept      communities, hierarchy
  dropped   layout at 40% — that phase starts again from its beginning
  written   communities, hierarchy kept in transfers.eg; no transfers.egmap yet

  continue:  run the same command again
```

(Shown from the phase lines onward; the headline and plan block of § 4.4 come before
them.) Running it again shows `communities` and `hierarchy` as `kept` (G-3) and runs
`layout` and `tiles`.

A single-phase operation uses the same block:

```console
$ everygraph run triangles transfers.eg
  triangles    ███████░░░░░░░░░  48% · pass 2 of 3                  1 min 44 s
^C
Stopped at your request, during triangles.

  kept      nothing
  dropped   triangles at 48% — that phase starts again from its beginning
  written   nothing: transfers.eg is unchanged

  continue:  run the same command again
```

In a notebook the progress card's row reads `stopped at 48%` and the same four facts
follow as text in the card. The sentence in `notebook.html` ("run the cell again to
start over") is replaced by this block (§ 9).

**With `--json`**, the block above is still printed on standard error, and standard
output carries the stop document; the exit status is 130 or 143. For the ingest
stopped above (the two strings of `resume` are shortened here with `…`; the real ones
are the whole call and the whole command):

```json
{
  "schema": 1,
  "job": "7c1e04b9a2f35d68",
  "operation": "ingest",
  "stopped": {
    "reason": "interrupt",
    "during": "building",
    "fraction": 0.61,
    "kept": ["reading", "identifiers"],
    "dropped": ["building"],
    "scratch": {"path": ".everygraph-7c1e", "bytes": 31000000000},
    "partial": null,
    "written": [],
    "resume": {
      "python": "eg.read(\"transfers.parquet\", source=\"from\", …)",
      "command": "everygraph ingest transfers.parquet --source from …"
    },
    "discard": [".everygraph-7c1e"]
  }
}
```

Its schema; the stop object itself is the one of the event schema (§ 4.6):

```json
{
  "$schema": "https://json-schema.org/draft/2020-12/schema",
  "$id": "urn:everygraph:schema:stop:1",
  "title": "Everygraph stop document, version 1",
  "type": "object",
  "additionalProperties": false,
  "required": ["schema", "job", "operation", "stopped"],
  "properties": {
    "schema": {"const": 1},
    "job": {"type": "string", "pattern": "^[0-9a-f]{16}$"},
    "operation": {"type": "string"},
    "stopped": {"$ref": "urn:everygraph:schema:event:1#/$defs/stopped"}
  }
}
```

A stop is not an error on any surface. In Rust a planned function returns an outcome
that is either its result or `Stopped`, carrying the reason the cancellation handle was
given (`interrupt`, `terminate`, `exception`; `docs/api-sketch.md` § 4); its JSON form is
this document. In Python the reason decides what is raised after the clean stop: a
plain `KeyboardInterrupt` for `interrupt`, and for `exception` the very exception that
the progress callback or the program's own signal handler raised (G-18, C-6).

**On continuing.** The headline, then one line that says it is continuing and why it
may; then the phases, with `kept` for the ones not repeated. The summary and plan block
are not printed again. The time on the result line is this run's.

```console
$ everygraph ingest transfers.parquet --source from --target to \
      --weight value --time block_time
transfers.parquet · 38.2 GB · 1,830,402,118 rows
  Continuing the run stopped 6 min ago: the file has not changed since.

  reading      ████████████████  1,830,402,118 rows                       kept
  identifiers  ████████████████  212,418,907 addresses                    kept
  building     ████████████████  2,048 parts                              59 s
  checking     ████████████████  sorted · symmetric counts                12 s

✓ transfers.eg · 9.3 GB · 212,418,907 nodes · 1,830,397,917 edges · 1 min 11 s
  dropped: 4,201 self-loops
  next: everygraph map transfers.eg
```

When kept work cannot be used, the line says so instead (one line per case, in the
order of R-7, wrapped at 80 columns), and a full run follows with its summary and plan;
phases that could be kept still show `kept`:

```console
  The file has changed since the run stopped 6 min ago: starting again.
  Everygraph has changed since the run stopped 3 days ago: starting again
  from identifiers.
  The kept reading was laid out for a larger memory budget: starting again
  from reading.
  Part of the scratch from the run stopped 6 min ago is missing: starting
  again from identifiers.
```

The four cases, in that order: the input changed (the directory is removed); a phase's
algorithm changed; a phase's layout does not fit the new budget (R-3); a kept file is
missing or damaged. When the kept work is in the graph file (`map`), there is no
manifest to check: the cached results are found like any other (#39) and their phases
show `kept`.

---

## 6. Messages

Three patterns, and no others.

| Pattern | Symbol | Use | Ends with |
|---|---|---|---|
| Error | `✗` red | The operation was refused or failed. | What state things were left in. |
| Warning | `!` yellow | The operation goes on, or has finished, and there is something to know. | What happens now, when work continues. |
| Notice | none | A plain statement of fact: stopped, continuing, dry run. | — |

### 6.1 Errors

- **M-1** An error is: one sentence of *what* (bold, after the symbol); an empty line;
  *why*, in at most three lines, with the arithmetic when there is one; an empty line;
  `Ways forward:` and, under it, things that can be copied; an empty line; and a last
  line, flush left, that says what state things were left in — `Nothing was changed.`
  when an existing file was involved, `Nothing was written.` when a new one was to be
  made, or what was kept and how to continue (C-8).
- **M-2** Under `Ways forward:` each line is indented four spaces. An option of the same
  command is shown alone (`--memory 6GB`), with its consequence in a second column
  starting at column 29; a different command is shown in full; a way that is not a
  command is a short phrase. A consequence too long for its line breaks between
  clauses, after a `,` or a `;`, when each clause fits, else between words, and goes on
  under itself (E18 of `design/preview/explain.md`). A command, here and in every other
  text, can be pasted: a name is one word of the shell, quoted where it needs it, a path
  that starts with `-` is `./-…`, a value that does is `--weight=-w`, and a name with a
  control character is `$'…'`, which bash, zsh and ksh read.
- **M-3** In Python the same error is an exception. The class name stands where the
  headline stands, the ways forward are calls, and `str()` of the exception is the whole
  text, so a log or a traceback carries everything:

```text
InsufficientBudget: communities() needs 4.3 GB on 16 threads: 3.9 GB for the
quotient graphs, 178 MB for the level state and 199 MB for the rest; the budget
is 300 MB.
The edges stay on disk either way.

  Ways forward:
    g.communities(memory="4.3GB")     the smallest budget that works

Nothing was changed.
```

- **M-4** In a notebook the error is a card with the explanation first and the traceback
  folded beneath it (`notebook.html`, cell 7 and "The error card with the traceback
  unfolded"); each way forward has a copy button. The card is 0.2's (§ 7); in 0.1 the
  error prints in its text form.
- **M-5** With `--json` the error is one document on standard output. This is the only
  definition of an error or a refusal: the plan's `refusal` (§ 3.6), the `error` event
  (§ 4.6) and `to_dict()` of every Python exception are this document. Its key names
  are fixed: `budget_bytes` is the memory budget; `needs_bytes` all the step needs (its state, its buffers and what the open graph holds), so never less than the budget it was refused;
  `when`, for `InsufficientBudget`, whether the refusal came before any work
  (`before`) or at a checkpoint of the run (`checkpoint`, P-22), and `before` when the
  key is absent;
  `smallest_budget_bytes` the exact smallest budget that would work (P-14), also when
  it is more than this machine has (`machine_memory_bytes` says how much it has), or
  null when it is not known: the step has no bound, or it does not go through the
  planner (#45) yet, which gives the exact value for the operations it plans; `available_bytes` only ever free disk (for
  `InsufficientDisk`) or free machine memory; `machine_memory_bytes` the machine's
  memory in all; `holds`, for `OutputExists`, what the file in the way holds (`other
  graph`, `not ours`; `the input`, the file that the call reads, which no option
  replaces; or `a file`, in the way of a result, whose contents are not looked at); `column`, for an `InvalidInput` about a column rather than
  rows, or an `Unsupported` for a column that the graph does not hold, the column's name.
  Every way forward has the same three keys in every document:
  `command` (what the command line shows under `Ways forward:` — an option alone, a
  whole command, or a phrase, as in M-2), `python` (the same for Python) and `note`
  (its consequence, possibly empty), and may carry `needs_bytes`. In Python
  `ways_forward` is a list of objects with these same fields (`docs/api-sketch.md`
  § 3.10). The `error` key names one of the classes of the table below; that list is
  complete for 0.1. A refusal of the engine also carries `cause`: the same refusal as
  data, from which `everygraph-host` writes `message`, `why`, `reason` and
  `ways_forward` (the engine writes no words). Its `code` says why: `budget` (with the
  `threads` it needs `needs_bytes` on, what that is made of before any work as `parts`,
  the per-node state with the representation held beside it or the largest holders,
  what the budgets of a build's checkpoint promise as `named` (`exact`: the build
  completes; `identifiers` and `out_adjacency`: it completes, or is refused at the next
  checkpoint, P-22), `on_disk`,
  `beyond_machine`, what the plain copy of a read showed as `copy`, P-22, and
  `scratch_in_memory` where its scratch counts against the budget, P-18),
  `above_machine` (P-16: `asked_bytes`, `free_bytes`,
  `default_bytes`), `cannot` (`Unsupported`: the entry's own `reason`, `declared`, or
  the engine's reason by name, with `no_property` the graph's `columns` that the call could
  read in place of `column`, the nearest name first; `InvalidInput`: what the weight
  column `column` holds that
  no weight may be, `negative_weights`, `nan_weights`, `infinite_weights`,
  `weights_too_large` or `weights_too_small`, a total out of range, or
  `weights_too_far_apart`, found by the run; `docs/spec/graph-semantics.md` § 2.7) and
  `not_kept`. Its `ways` are the ways forward in the order of `ways_forward`: what each
  `change`s (a budget, threads or both, a machine, the default, a parameter's lighter
  value, other parameters), what it gives (`note`) and what the run may still need beyond
  it (`then`).

```json
{
  "$schema": "https://json-schema.org/draft/2020-12/schema",
  "$id": "urn:everygraph:schema:error:1",
  "title": "Everygraph error, version 1",
  "type": "object",
  "additionalProperties": false,
  "required": ["schema", "error", "message", "ways_forward", "changed"],
  "properties": {
    "schema": {"const": 1},
    "error": {
      "enum": [
        "InsufficientBudget", "InsufficientDisk", "InvalidInput",
        "InvalidExpression", "UnknownNode", "Unsupported", "OutputExists",
        "CorruptFile", "IoError", "UsageError", "EverygraphError"
      ]
    },
    "message": {"type": "string"},
    "why": {"type": "string"},
    "step": {"type": "string"},
    "needs_bytes": {"$ref": "#/$defs/count"},
    "budget_bytes": {"$ref": "#/$defs/count"},
    "smallest_budget_bytes": {"type": ["integer", "null"], "minimum": 0},
    "when": {"enum": ["before", "checkpoint"]},
    "available_bytes": {"$ref": "#/$defs/count"},
    "machine_memory_bytes": {"$ref": "#/$defs/count"},
    "arithmetic": {
      "type": "object",
      "required": ["count", "unit", "bytes_each"],
      "properties": {
        "count": {"$ref": "#/$defs/count"},
        "unit": {"type": "string"},
        "bytes_each": {"$ref": "#/$defs/count"}
      }
    },
    "path": {"type": "string"},
    "holds": {"enum": ["other graph", "not ours", "the input", "a file"]},
    "section": {"type": ["string", "null"]},
    "column": {"type": "string"},
    "node": {"type": "string"},
    "operation": {"type": "string"},
    "reason": {"type": "string"},
    "expression": {"type": "string"},
    "position": {"type": ["integer", "null"], "minimum": 0},
    "problems": {
      "type": "array",
      "items": {
        "type": "object",
        "additionalProperties": false,
        "required": ["file", "line", "problem"],
        "properties": {
          "file": {"type": "string"},
          "line": {"type": "integer", "minimum": 1},
          "problem": {"type": "string"},
          "column": {"type": ["string", "null"]},
          "excerpt": {"type": "string"}
        }
      }
    },
    "invalid_rows": {"$ref": "#/$defs/count"},
    "rows_checked": {"$ref": "#/$defs/count"},
    "ways_forward": {
      "type": "array",
      "items": {"$ref": "#/$defs/way"}
    },
    "cause": {"$ref": "#/$defs/cause"},
    "changed": {"type": "boolean"},
    "kept": {
      "oneOf": [
        {"type": "null"},
        {
          "type": "object",
          "additionalProperties": false,
          "required": ["phases", "path", "bytes"],
          "properties": {
            "phases": {"type": "array", "items": {"type": "string"}},
            "path": {"type": "string"},
            "bytes": {"$ref": "#/$defs/count"}
          }
        }
      ]
    }
  },
  "allOf": [
    {
      "if": {"properties": {"error": {"const": "InsufficientBudget"}}},
      "then": {
        "required": [
          "step", "needs_bytes", "budget_bytes", "smallest_budget_bytes"
        ]
      }
    },
    {
      "if": {"properties": {"error": {"const": "InsufficientDisk"}}},
      "then": {"required": ["step", "needs_bytes", "available_bytes", "path"]}
    },
    {
      "if": {"properties": {"error": {"const": "InvalidInput"}}},
      "then": {
        "anyOf": [
          {"required": ["problems", "invalid_rows", "rows_checked"]},
          {"required": ["column"]},
          {"required": ["reason"]}
        ]
      }
    },
    {
      "if": {"properties": {"error": {"const": "UnknownNode"}}},
      "then": {"required": ["node"]}
    },
    {
      "if": {"properties": {"error": {"const": "OutputExists"}}},
      "then": {"required": ["path", "holds"]}
    },
    {
      "if": {"properties": {"error": {"const": "IoError"}}},
      "then": {"required": ["path"]}
    }
  ],
  "$defs": {
    "count": {"type": "integer", "minimum": 0},
    "way": {
      "type": "object",
      "additionalProperties": false,
      "required": ["command", "python", "note"],
      "properties": {
        "command": {"type": "string"},
        "python": {"type": "string"},
        "note": {"type": "string"},
        "needs_bytes": {"$ref": "#/$defs/count"}
      }
    },
    "cause": {
      "type": "object",
      "additionalProperties": false,
      "required": ["code", "ways"],
      "properties": {
        "code": {"enum": ["budget", "above_machine", "cannot", "not_kept"]},
        "threads": {"type": "integer", "minimum": 1},
        "parts": {
          "oneOf": [
            {
              "type": "object",
              "additionalProperties": false,
              "required": ["state_bytes", "with"],
              "properties": {
                "state_bytes": {"$ref": "#/$defs/count"},
                "with": {"enum": ["raw", "projection", "in_lists", null]}
              }
            },
            {
              "type": "object",
              "additionalProperties": false,
              "required": ["holders"],
              "properties": {
                "holders": {
                  "type": "array",
                  "items": {
                    "type": "object",
                    "additionalProperties": false,
                    "required": ["name", "bytes"],
                    "properties": {
                      "name": {"type": "string"},
                      "bytes": {"$ref": "#/$defs/count"},
                      "count": {"$ref": "#/$defs/count"},
                      "each_bytes": {"$ref": "#/$defs/count"}
                    }
                  }
                }
              }
            }
          ]
        },
        "named": {"enum": ["exact", "out_adjacency", "identifiers"]},
        "counted": {
          "type": "object",
          "additionalProperties": false,
          "required": ["lists", "nodes", "entries"],
          "properties": {
            "lists": {"type": "string"},
            "nodes": {"$ref": "#/$defs/count"},
            "entries": {"$ref": "#/$defs/count"}
          }
        },
        "on_disk": {"type": "boolean"},
        "beyond_machine": {"type": "boolean"},
        "copy": {
          "type": "object",
          "additionalProperties": false,
          "required": ["input", "bytes", "guessed_bytes"],
          "properties": {
            "input": {"type": "string"},
            "bytes": {"$ref": "#/$defs/count"},
            "guessed_bytes": {"$ref": "#/$defs/count"}
          }
        },
        "scratch_in_memory": {"type": "boolean"},
        "asked_bytes": {"$ref": "#/$defs/count"},
        "free_bytes": {"$ref": "#/$defs/count"},
        "default_bytes": {"$ref": "#/$defs/count"},
        "cannot": {
          "enum": [
            "declared", "segmented", "no_bound", "no_property", "no_raw_copy",
            "no_raw_in", "raw_streamed", "no_stream_in", "no_regime",
            "no_transpose", "no_built_weights", "negative_weights",
            "nan_weights", "infinite_weights", "weights_too_large",
            "weights_too_small", "weights_too_far_apart",
            "lacks_in_lists", "lacks_projection", "lacks_property"
          ]
        },
        "columns": {"type": "array", "items": {"type": "string"}},
        "ways": {"type": "array", "items": {"$ref": "#/$defs/way_data"}}
      }
    },
    "way_data": {
      "type": "object",
      "additionalProperties": false,
      "required": ["change", "note"],
      "properties": {
        "change": {
          "type": "object",
          "additionalProperties": false,
          "required": ["kind"],
          "properties": {
            "kind": {
              "enum": ["budget", "machine", "default", "lighter", "parameters"]
            },
            "memory_bytes": {"$ref": "#/$defs/count"},
            "threads": {"type": "integer", "minimum": 1},
            "parameter": {"type": "string"},
            "value": {},
            "parameters": {"type": "object"}
          }
        },
        "note": {
          "type": "object",
          "additionalProperties": false,
          "required": ["kind"],
          "properties": {
            "kind": {
              "enum": [
                "none", "free", "default", "least", "least_for_all",
                "smallest", "works", "for_all", "gives"
              ]
            },
            "bytes": {"$ref": "#/$defs/count"},
            "threads": {"type": "integer", "minimum": 1},
            "counted": {"type": "boolean"},
            "words": {"type": "string"}
          }
        },
        "then": {
          "type": "object",
          "additionalProperties": false,
          "required": ["kind"],
          "properties": {
            "kind": {
              "enum": ["unbounded", "per_node", "in_adjacency", "largest_lists"]
            },
            "holder": {"type": ["string", "null"]}
          }
        },
        "needs_bytes": {"$ref": "#/$defs/count"}
      }
    }
  }
}
```

The refusal of § 3.5 with `--json` is the document shown at the end of § 3.6. The one
where no budget on the machine is enough:

```json
{
  "schema": 1,
  "error": "InsufficientBudget",
  "message": "Not enough memory for this step.",
  "why": "pagerank needs 83.7 GB on 16 threads: 83.2 GB for per-node state …",
  "step": "pagerank",
  "needs_bytes": 83700000000,
  "budget_bytes": 8000000000,
  "smallest_budget_bytes": 83300000000,
  "machine_memory_bytes": 61000000000,
  "arithmetic": {"count": 2600000000, "unit": "nodes", "bytes_each": 32},
  "cause": {
    "code": "budget",
    "threads": 16,
    "parts": {"state_bytes": 83200000000, "with": null},
    "on_disk": true,
    "beyond_machine": true,
    "ways": [
      {
        "change": {"kind": "machine", "memory_bytes": 83300000000},
        "note": {"kind": "none"},
        "needs_bytes": 83300000000
      }
    ]
  },
  "ways_forward": [
    {
      "command": "a machine with at least 84 GB of memory",
      "python": "a machine with at least 84 GB of memory",
      "note": "",
      "needs_bytes": 83300000000
    }
  ],
  "changed": false
}
```

An ingest whose `transfers.eg` already holds a graph built from another input
(`docs/api-sketch.md` § 2.7, "Files that exist"), exit status 1:

```json
{
  "schema": 1,
  "error": "OutputExists",
  "message": "transfers.eg exists and holds another graph.",
  "path": "transfers.eg",
  "holds": "other graph",
  "ways_forward": [
    {
      "command": "--out FILE",
      "python": "eg.read(\"transfers.parquet\", out=\"FILE\", …)",
      "note": "write the graph under another name"
    },
    {
      "command": "--overwrite",
      "python": "eg.read(\"transfers.parquet\", overwrite=True, …)",
      "note": "replace the other graph"
    }
  ],
  "changed": false
}
```

The headline sentence of each kind of error, and its exception (the taxonomy itself is
in `docs/api-sketch.md` § 2.7):

| Exception | Headline on the command line |
|---|---|
| `InsufficientBudget` | `Not enough memory for this step.` |
| `InsufficientDisk` | `Not enough disk space for this step.` |
| `InvalidInput` | `Cannot read FILE: N lines are not valid rows.`, or the one thing that is wrong: `it is a zip archive`, `it is empty: there is no header and no row to read`, `it does not look like a table of edges: 97 of its first 100 lines are not valid rows`, `it has 3 columns, so there is no column 7`, `when has numbers with a fraction, and no unit` (D3 and D6 of `design/preview/own-data.md`); for a weight column that cannot be used, `Cannot use COLUMN as a weight: it has negative values.` (or `NaN values`, `infinite values`, `a total too large to sum`, `a total too small to sum`, `values too far apart`) |
| `InvalidExpression` | `Cannot understand the filter.` |
| `UnknownNode` | `ID is not in FILE.` |
| `Unsupported` | `OPERATION cannot be done on FILE.` |
| `OutputExists` | `FILE exists and holds another graph.` or `FILE exists and was not written by Everygraph.`; for a result, `FILE exists.`; for an output that is the file that the call reads, by any path or link, `Cannot write FILE: it is the same file as the input, INPUT.`, or `Cannot write FILE: it is first written as FILE.partial, the same file as the input, INPUT.` |
| `CorruptFile` | `FILE is damaged: REASON.`; for one that was cut, `FILE is damaged: it ends at 1.0 MB, and its contents need 37.0 MB.`; for one that is none, `FILE is not a graph file.` |
| `IoError` (command line only; in Python the operating system's own `OSError` subclass — `FileNotFoundError`, `PermissionError`, … — with its own text) | `Cannot read FILE: REASON.` or `Cannot write FILE: REASON.`, the reason as the operating system gives it, or `it is a directory`, or `it is a pipe, and only a file can be read` |
| `UsageError` (command line only; in Python the same case is a `TypeError` or `ValueError` with the same text) | the one thing that is wrong: `Unknown option --memroy: did you mean --memory?` (the same for an algorithm and a command; without the question when no name is within one edit for each three characters), `The memory budget is more than this machine has.` (P-16), `EVERYGRAPH_MEMORY=X is not a size, such as 8GB.`, `run bfs takes the GRAPH first, then the NODE.` (when the graph named is not a file and the node is; its way forward is the command with the two swapped) |
| `EverygraphError` (no more specific class) | one sentence of what, for example `Another run of this job is in progress.` |

**Worked example: invalid input rows.** Each problem is located as `file:line`, the line
number without separators so it can be pasted into an editor; lines count from 1 and
include the header. For a format without lines the location is `file: row N`. The
excerpt shortens long fields in the middle (W-4) and the carets follow the shortened
text.

```console
$ everygraph ingest transfers.csv --source from --target to --weight value
✗ Cannot read transfers.csv: 2 lines are not valid rows.

  transfers.csv:48211907      5 fields where the header has 7
    0x4f3a…91bc,0x77e0…c1d4,12.400,2024-03-02T11:04:35Z,21000

  transfers.csv:1204877310    value is not a number
    0xb81c…5520,0x02fd…a9e3,n/a,2024-03-04T08:51:12Z,21000,7,0x
                            ^^^

  The whole file was checked: 1,830,402,119 lines, 2 of them invalid.

  Ways forward:
    correct those 2 lines, then run the same command again
    or leave out --weight value: line 1204877310 is then a valid edge
    --skip-invalid          leave them out: the graph has 2 rows fewer

Nothing was written.
```

- **M-6** Input is strict by default: one invalid row refuses the file. The whole file
  is checked before refusing, so every problem is reported in one run and the count is
  exact. At most 10 problems are shown (*placeholder*), then `and 1,204 more`.
  Where every invalid row has an identifier that starts with a zero, the file is right
  and its column is not of integers: the headline, the lines and the way (`--ids string`)
  are those of U1 of `design/preview/first-use.md`. `--skip-invalid`
  (`skip_invalid=True`) leaves the invalid rows out and counts them (G-12). It is not a
  way where fewer than 1 row in 10 is valid, nor in a file without a header whose rows
  differ in length: what is left would be another graph. That file gets `or, if each line
  is a node and its neighbours: write one edge in each row`. The other ways follow what is
  wrong: `--ids int64` for negative integers, `--ids string` for what is no integer or
  does not fit, `--time-unit s` for a time with a fraction, the column left out for a
  weight or a time that is none, a time with its unit. Each is the read that was asked for
  with one change, and in Python the whole call, `memory=` and `overwrite=` included. It is
  offered only where that read, tried on the first lines, has the same source, target and
  header, and says that a line is then a valid edge only where nothing else in it is wrong.
  An identifier longer than 65,536 bytes is said to be that, and `--ids string` is no way.
- **M-7** A way forward that changes the meaning of the data is offered only with its
  consequence stated (`line 1204877310 is then a valid edge`).

### 6.2 Warnings

- **M-8** A warning is: `!` and one sentence of what (bold); an empty line; the
  consequence, with numbers; an empty line; what would avoid it, as commands; an empty
  line; and what happens now. It never stops the work and never asks.
- **M-9** A warning is printed before the plan it affects, and its numbers agree with
  the plan's.

**Worked example: slow gzip input.** Printed when the input is gzip, which can only be
decompressed on one core, and the machine has more than one. No time is predicted
(P-19): the warning states the count of cores, which holds on any machine. It goes away
if the parallel gzip decoder of #439 (ingest product) is adopted. The faster way is
offered only if the disk has room for it, and the arithmetic is shown.

```console
$ everygraph ingest transfers.csv.gz --source from --target to
! transfers.csv.gz is gzip, which can only be read on one core.

  Reading it uses 1 of 16 cores; an uncompressed copy is read on all 16.

  Faster, if 71.4 GB of disk can be spared (1.4 TB are free):
    gunzip -k transfers.csv.gz
    everygraph ingest transfers.csv --source from --target to

  Continuing with the compressed file. Ctrl-C stops it safely.
```

**Worked example: scratch left by another run** (R-10). Printed, like every warning,
before the plan block (M-9) of a long operation that is about to write scratch in the
same place:

```console
! Another stopped run left 12 GB of scratch here, 3 days ago.

  It is .everygraph-31a0, from: everygraph ingest transfers.parquet --undirected

  Running that command again continues it; to free the space instead,
  delete the directory .everygraph-31a0

  Continuing with this run.
```

**Worked example: a result cut short.** A point query stops at its `limit` (a count
of the nodes or rows it returns; for `path`, of the nodes its search visits) or its
`timeout` (seconds) and returns what it has. The result itself is marked — that is the
rule (`design/preview/choices.md` E1) — and the warning says where it stopped and how
to go further. The point queries that can be cut short are `neighbors`, `khop`, `path`,
`common_neighbors` and `edges_between` (`docs/api-sketch.md` § 2.4).

- **M-12** In Python the warning is issued with `warnings.warn(text,
  eg.TruncatedWarning)`, where `eg.TruncatedWarning` derives from `UserWarning`, and is
  attributed to the caller's line. It is not printed by the progress renderer and does
  not depend on `progress=`. Python's filters therefore apply: by default it is shown
  once per calling line, so a loop of truncated calls prints it once;
  `warnings.simplefilter("ignore", eg.TruncatedWarning)` silences it, `"error"` makes it
  raise. Python's own formatting puts `FILE:LINE: TruncatedWarning: ` before the text,
  which therefore carries no `!` and no "cut short:" prefix of its own. The result's
  text form says it too, in its footer: `cut short at limit=10,000, in hop 2`
  (`docs/api-sketch.md` § 2.5). In a notebook (from 0.2, with the cards of § 7) the
  result's card carries the "Cut short." note of `notebook.html` cell 8 — the same
  sentence and the call to go further — and the warning is issued as well, so a loop or a
  script that never displays the result still hears of it.

```text
>>> near = g.khop("0x28c6…1d60", k=2, limit=10_000)
<stdin>:1: TruncatedWarning: khop() stopped at its limit of 10,000 nodes,
part of the way through hop 2. The result is partial and marked
truncated=True.
  to go further: g.khop("0x28c6…1d60", k=2, limit=100_000)
>>> near.truncated
True
```

On the command line the warning has the structure of M-8:

```console
$ everygraph query khop transfers.eg \
      0x28c6c06298d514db089934071355e5743bf21d60 --k 2 --limit 10000 --top 3
node                                        distance
0x21a31ee1afc51d94c2efccaa2092ad1028285549         1
0xdac17f958d2ee523a2206206994597c13d831ec7         1
0xa0b86991c6218b36c1d19d4a2e9eb0ce3606eb48         1

3 of 10,000 rows shown
! cut short: khop stopped at its limit of 10,000 nodes.

  It was part of the way through hop 2, so the result is partial.

  To go further:
    --limit 100000
```

The table is on standard output; the footer and the warning under it are on standard
error. The warning has no last line of what happens now: the query has finished.

- **M-10** "Cut short" means the answer is partial. It is never used for a table of
  which only some rows are displayed: that is said as `3 of 10,000 rows shown`.
- **M-11** A result that is cut short is still a success: exit status 0, and
  `"truncated"` in the JSON document (`docs/api-sketch.md` § 2.5).

**Worked example: a result that did not converge.** An iterative calculation that reaches
its most iterations before its values settle returns them as they are. The line of the
run says so with its count, `100 iterations, not converged`, and so do the line of a kept
result and `everygraph info` (§ 4.1). The warning is of every operation that declares
the fact `converged`; it comes after the result, also when the result is read from the
file, and with `--json` and `--out`:

```console
$ everygraph run pagerank three.eg --damping 1
node   pagerank
1         0.333
2         0.333
3         0.333

3 of 3 rows shown
full result: three.eg · export with --out pagerank.parquet
! pagerank: 100 iterations, not converged.

  The last iteration still changed the values by --tol (0.000001) or more: they
  are not the final ones.

  Ways forward:
    --damping 0.85          the default: the values always settle
```

The way is one with which this call converges. With a damping of 1 the values may swing
for ever, so it is the default damping. Below 1 it is `--max-iter N`, `enough for this
tolerance`: the change after an iteration is at most the damping times the change before
it, and `N` is the least number that is enough by that, rounded up to two digits. A run
in the 32-bit state, whose rounding can move the values for ever, gets `--precision
full` too. For a tolerance within the rounding of 64 bits there is none, and the warning
says `The tolerance is below what 64-bit numbers can reach here.` A
tolerance of 0 asks for a number of iterations and no more: every line says `100
iterations, as asked`, nothing warns, and the document keeps `"converged": false`.

- **M-13** A result that did not converge is a success: exit status 0, `"converged":
  false` in the `meta` of the JSON document. In Python it is `warnings.warn(text,
  eg.ConvergenceWarning)`, a `UserWarning`, under the rules of M-12: attributed to the
  caller's line, whatever `progress` says, for Python's filters to show, silence or
  raise. The table's footer says it too: `3 rows · in node order · not converged`.

```text
>>> ranks = g.pagerank(damping=1)
<stdin>:1: ConvergenceWarning: pagerank: 100 iterations, not converged.
The last iteration still changed the values by tol (0.000001) or more: they
are not the final ones. Ways forward: damping=0.85 (the default: the values
always settle).
```

Stable codes of the warnings of an operation in 0.1 (the `code` of the `warning` event):
`slow-gzip`, `read-only` (a result cannot be stored in the graph file, said before the work
when the plan knows it (P-5), else after it: it is returned
and computed again next time; from 0.2 it is kept for the session) and `old-scratch`
(R-10). A result cut short is not one of them:
point queries take no `progress=`, so they have no event stream; the mark is on the
result (`truncated`) and the warning is Python's (M-12). Nor is one that did not
converge: the mark is `converged` in its `meta`, and the warning is Python's (M-13). A direction
that was guessed is not a warning: the `edges` line of the summary states it (§ 3.4),
and the summary is always printed (P-3).

### 6.3 Notices

Plain sentences with no symbol, each fixed:

| When | Text |
|---|---|
| Clean stop | `Stopped at your request, during PHASE.` and its block (§ 5.4) |
| Continuing | `Continuing the run stopped AGE ago: the file has not changed since.` |
| Kept work cannot be used | the four lines of § 5.4, "When kept work cannot be used" |
| Dry run | `Dry run: nothing was written.` |
| A file was up to date | `transfers.eg is up to date with transfers.parquet: opened, not rebuilt.` |
| A result came from the file | `full result: transfers.eg (cached) · export with --out pagerank.parquet` (dim, under a table on a terminal) |
| The process peaked above its budget, as the system counts its resident pages, and the pages of the graph file that it holds are no less than the rest | `the process peaked at 9.4 GB resident: the run held 3.9 GB, within its 4.0 GB budget; the rest are pages of lj.eg that the system can drop` (dim, under the result on standard error, without `--json`). Never where the words would be false: of a graph file held in memory (tmpfs), whose pages the system cannot drop; where the system does not count the pages of the file (outside Linux); in Python, where the interpreter's memory is outside the ledger |
| Serving the map | `Serving on http://127.0.0.1:7461 (this computer only) — opening your browser.` then `Ctrl-C to stop.` (dim) |

### 6.4 Exit status

| Status | Meaning |
|---|---|
| 0 | Done. Includes a result cut short, one that did not converge, and a dry run whose plan fits. |
| 1 | Failed for a reason not listed below: an operating-system error reading or writing a file or standard output (`IoError`), an output file that may not be replaced (`OutputExists`), another run of the same job in progress or an internal error (`EverygraphError` with no more specific class). |
| 2 | Usage: the command line could not be understood or cannot be honoured — an unknown command or option, a missing argument such as `--reveal` with `map --out` (`UsageError`), a budget larger than the machine's memory, a filter that does not parse (`InvalidExpression`), an operation the graph does not support (`Unsupported`). |
| 3 | The input is not valid (`InvalidInput`): rows that cannot be read, a column the input lacks, or a weight column with negative, NaN or infinite values where an operation needs weights. |
| 4 | Refused before starting for lack of memory or disk (`InsufficientBudget`, `InsufficientDisk`), or the disk fills during a run (`InsufficientDisk`). Also a dry run whose plan does not fit. |
| 5 | A graph or map file is damaged (`CorruptFile`), or `everygraph verify` found a problem. |
| 6 | No such node: an identifier that is not in the graph or the view (`UnknownNode`; `design/DECISIONS.md`, "Exit status for 'no such node'"). |
| 130 | Stopped by `Ctrl-C` (SIGINT). |
| 143 | Stopped by SIGTERM. |

With `--json`, every one of these outcomes also puts exactly one document on standard
output (S-2): the result document or the file document, the plan, the error document,
or the stop document.

### 6.5 Tone

From `SPEC.md`, "Words", as rules that can be checked:

- **T-1** Plain, exact, unhurried. Say what happened, why — with the arithmetic when
  there is one — and what to do next.
- **T-2** No exclamation marks. (`!` appears only as the warning symbol in the first
  column.)
- **T-3** No "oops", no "simply", and no marketing adjectives. The lint starts from this
  list and grows: "blazing", "powerful", "seamless", "effortless", "amazing",
  "awesome", "lightning". A comparison that carries its number is not marketing
  (`1 of 16 cores`).
- **T-4** A sentence ends with a full stop. A label-and-value line and a hint do not.
- **T-5** Every error has its ways forward; an error with none is a defect.
- **T-6** The person is never blamed and never addressed by guesswork: say what the file
  contains, not what the person did.
- **T-7** The user's own nouns where the data reveals them (`addresses`), "nodes" and
  "edges" everywhere else and in every name that is typed.
- **T-8** One word, one meaning: "budget" is memory; "limit" is a count of nodes or
  rows a query returns (for `path`, the nodes its search visits), never memory or time;
  "timeout" is seconds; "scratch" is temporary disk; "kept" is finished work that will
  not be repeated; "cut short" is a partial answer.

---

## 7. Notebook specifics

The notebook is not a fourth design: each card is the text form with the same facts in
the same order (`notebook.html`, "Rules for outputs" and "Text equivalents"). The cards
come with the notebook widget in 0.2 (#76); in 0.1 a notebook shows the piped text form
of every output, and the rules below that name a card (M-4, M-12) apply from 0.2. What
this contract requires of #76:

- one card per operation, driven only by the events of § 4.6;
- cards follow the notebook's theme, never the operating system's;
- the plan card, the progress card and the error card show exactly the fields of § 3.2,
  § 4.3 and § 6.1; the error's traceback is folded, not removed;
- interrupting the kernel is a clean stop (C-6) and the card ends in the stop block;
- a result cut short is shown on the result's own card by the approved "Cut short."
  note of `notebook.html` cell 8, and Python's warning is issued as well (M-12), so a
  loop that never displays a result still hears of it;
- a display with no JavaScript (a notebook rendered as a static page, a log) falls back
  to the piped text form.

---

## 8. Test hooks

**H-0, the precondition.** All of this text is produced in one place by a renderer that
is a pure function: `render(events, surface, rendering, width) → text`, with no clock and
no probe of its own. The planner takes what the operating system reports and the clock
as inputs. Every
message string lives in one catalogue. Without this the tests below are not possible;
with it they need no real graph.

**No test depends on wall time measured under load.** Tests in the suite use a fake
clock or count work; figures in seconds are measured only by the benchmark harness (#4)
on an idle machine (`docs/WORKER.md` § 1).

| Rules | Mechanical test | Owner |
|---|---|---|
| S-1, S-2, G-20 | Run each command with standard output and standard error captured separately. With `--json`, standard output parses as exactly one JSON document in every outcome — a result (the file document for `ingest`, `map` and `export`, the result document for `run` and `query`), a plan, an error (a usage error included), and a stop: SIGINT and SIGTERM sent during a run give the stop document, valid against its schema, with exit status 130 and 143. Without `--json` and piped, standard output is the result in its piped form — a tab-separated table with a header, the lines of a result's summary or of `info`, a dry run's plan — or empty. Standard error never contains a result row; the summary of an input is on standard error and the summary of communities on standard output. | #98 |
| S-3, M-12 | A Python test with `progress=False` asserts nothing is written to either stream; with `progress=f`, that `f` received events and nothing was written. A `khop` stopped at its limit, inside `warnings.catch_warnings(record=True)`, records exactly one `eg.TruncatedWarning` attributed to the calling line, and the result's text form ends with the `cut short at limit=` footer; with `simplefilter("ignore", eg.TruncatedWarning)` nothing is written; with `"error"` it raises. In the widget's tests (#76) the result's card carries the "Cut short." note. | #440 |
| S-4, P-4 | Every command runs to completion with standard input closed. No message waits for an answer: one that suggests a name (`did you mean --memory?`) is part of a refusal, and the command has ended. | #467 |
| S-6 – S-9, W-1 – W-6, G-14 | **Golden transcripts.** Recorded event streams (one JSON object per line) are rendered for each surface in four renderings (`colour`, `plain`, `ascii`, `piped`) at widths 80 and 60 and compared with stored files, colour instructions included. A checker asserts for every golden file: no line over 80 columns; no redrawn line over 78; the `ascii` and `piped` files are pure ASCII; the `plain` file has no escape sequence; the `colour` file uses only the six instructions of S-7. | #467 |
| §§ 2.5, 2.6, N-1, N-2 | Unit tests of the formatters on a table of inputs and expected strings (every example in § 2.6 is a row). A property test: a value with basis `sampled` or `model` never renders without `~` or "about". | #98 |
| P-1, P-5, P-16 – P-18 | With the scratch and output directories on a file system that records writes, a refused operation performs none. Fault injection: each of the three checks of P-5 fails in turn and the matching refusal is produced. With a fake probe: a budget above the machine's memory is a usage error with exit status 2 before any plan, and one above it by less than a page is taken as the limit; a budget above the free memory runs and its plan has the second `budget` line; a scratch root reported as `tmpfs` adds the scratch's upper bound to the memory check and, when that fails, the refusal's ways forward start with `--temp-dir`; a smallest budget above the machine's memory gives a refusal with no `--memory` way, and `smallest_budget_bytes` still names it. With scratch in `/dev/shm`: an ingest of a compressed input followed through the budgets its refusals name completes, each refusal with a disk first, the copy in every plan and in the peak, on both surfaces with the same figures (`a_compressed_input_completes_at_the_budgets_named_with_scratch_in_memory`, `crates/everygraph-cli/tests/all/ingest.rs`; `test_a_read_with_scratch_in_memory_plans_the_same_on_both_surfaces`, `crates/everygraph-py/tests/test_surfaces.py`); its files never pass what the plan counts for them (`ids::tests`, `CountingScratch`). | #40, #45, #702 |
| P-2 | Planning an ingest reads no more than the sample: counted through the I/O layer's read counters (#29). | #40 |
| P-3 | One byte of counted work apart, just under and at `B_PLAN`: no plan block and no progress, respectively both; `export` and `compact`, which have no plan, are long by the bytes that they read. An ingest of a ten-line file prints its headline and summary. | #719 (progress and stop checks) |
| P-6 – P-8, P-10 – P-12 | Golden transcripts of the plan for: ingest of a Parquet file, of a text file (sampled row count), an operation on a graph, an `explain`, a plan with a kept phase. A unit test: the printed ratio is `working_bytes / budget.memory_bytes` rounded to one decimal. | #40, #45 |
| § 3.6, P-13 – P-15, M-5, G-15 – G-17 | **Schemas.** The plan, error, event, stop and file schemas, and the result schema of `docs/api-sketch.md` § 5.3, are kept as files beside the tests, identical to the ones in the two documents. Every plan, error, event, stop, file and result document produced in the test suite is validated against them, closed as they are; the examples in the two documents are validated by `docs/tools/check_schemas.py`. Every error class the code can raise or the command can report is in the enumeration of the error schema. A sequence check on recorded streams: `plan` first, exactly one final event, one final `phase` event per phase. A test that no refusal for `communities` offers anything but `--memory` or a phrase. | #45, #81, #98 |
| P-7, P-9 | **Estimates against actuals.** In the suite: the ingest report, each result's provenance and the `result` event record `estimate` and `actual` for peak memory, scratch and output size, and a table-driven test checks the relative error, including `actual` = 0 (P-9). The no-OOM suite asserts that the peak never passes `peak_memory_bytes.high`. The validation matrix (#426) records the errors in every cell. | #40, #424, #426 (validation matrix) |
| P-22 | With a fake registry entry whose upper bound is far above what it holds until its checkpoint, and with every entry of the registry that declares a checkpoint, at budgets between the two, also on a raw copy and on in-lists that the run builds first: the run goes to its checkpoint and continues when the measured counts fit, holding from there on the plan of what it counted, and is refused there when they do not, with `when: "checkpoint"`, the exact smallest budget, the ledger back at its baseline while the session lives, and the graph file byte-identical (`verify --deep` passes); a run at the budget the refusal names succeeds, and one byte less is refused there (`a_call_with_a_checkpoint_is_admitted_in_three_bands_and_refused_without_a_trace`, `crates/everygraph-engine/tests/planner/checkpoints.rs`). With a fake entry that has a holder of no bound: decided at its checkpoint at every budget, on a claim of its whole budget until it has counted (`a_call_without_a_bound_holds_its_whole_budget_until_it_has_counted`). With statistics that lie and a raw copy the session keeps beside the run: a run refused at its checkpoint drops the copy, the ledger holds what it held before the session kept anything, and the refusal names the smallest budget of the run alone, at which the same session runs the call; where the run alone fits the budget, the refusal names a budget that works and no smallest budget (`a_run_refused_at_its_checkpoint_drops_what_its_session_kept_beside_it`). With each reservation of a run refused in turn, for every call of the registry, and of a build: the memory error of that reservation, the ledger back at its start, the session with what it kept before, no result kept and no graph written; the last reservation of a run is the host's, for the result it hands out, and a run that panics leaves no trace either (`a_run_whose_kth_reservation_is_refused_leaves_no_trace`, `a_run_that_panics_leaves_no_trace`, `a_kept_result_whose_kth_reservation_is_refused_leaves_the_file_as_it_was`, `a_build_whose_kth_reservation_is_refused_writes_no_graph`). Two calls that hold their memory at once in a ledger that fits one: the second is refused before any work or runs in what is left, and neither fails during its run (`two_calls_in_a_ledger_that_fits_one_never_fail_during_their_run`). With `.stats` that lie, the statistics of another graph of the same nodes and entries: every call ends with its result, the same as with true statistics, or with a refusal or the memory error, the ledger back at its start (the fuzz target `stats`, `crates/everygraph-engine/fuzz`); a hub and a flat lie reach the kernels' own refused reservations. An ingest of nodes and a hub that no sample shows is refused once at each of its two checkpoints, before any output, with what each budget promises in its words and in `cause.named`, and completes at the last (`an_ingest_is_refused_once_at_each_checkpoint_and_says_what_each_budget_promises`, `crates/everygraph-cli/tests/all/ingest.rs`). The words of a reservation refused past the plan, with and without a bound, and of a read refused once its plain copy is written (`a_run_that_passes_its_plan_says_by_how_much`, `the_words_of_a_refusal_come_from_its_cause`, `crates/everygraph-host/tests/all/render.rs`; `test_a_refusal_at_a_checkpoint_says_when`, `crates/everygraph-py/tests/test_kernels.py`). A reservation refused during a build has that document on both surfaces, whatever error carries it (`memory_refused_to_an_ingest_has_the_document_of_a_refusal`, `crates/everygraph-cli/src/failure.rs`; `memory_refused_to_a_read_says_whether_its_work_had_begun`, `crates/everygraph-py/src/error.rs`; `test_a_reservation_refused_during_a_read_is_a_refusal_at_a_checkpoint`, `crates/everygraph-py/tests/test_read.py`). | #424 |
| P-11 | With a stubbed operating system reporting a given physical memory, container limit, free memory and (Windows) commit charge, and once reporting no memory figure, the default budget follows P-11 (`crates/everygraph-core/tests/all/system_memory.rs`; `the_default_budget_follows_the_figures_or_is_the_smallest_that_fits` and `without_a_memory_figure_the_default_budget_is_the_smallest_that_fits`, `crates/everygraph-engine/tests/planner/`); the Linux probe on fake cgroup trees (`memory_probe` unit tests: limits on a parent, on the root of a private namespace, `memory.high`, a file that may not be read); on the runners the system states its figures and the default follows the rule on them, on macOS against `sysctl` and `vm_stat` and on Windows against `GlobalMemoryStatusEx` (`crates/everygraph-io/tests/all/memory_query.rs`; macOS 15 and Linux arm64 green in run 47552707595, Windows not observed yet), and on Windows inside a job object with a limit on each process and with a limit on the whole job shared with a second process (`commit_limit.rs`, `job_memory_limit.rs`); two graphs opened in one process share it. | #424, #167 (allocator policy) |
| P-21 | The no-OOM suite runs each operation in a scope with `MemoryMax` equal to its budget, its ledger the budget less the reserve, on a claim inside a root as a Python call runs (`crates/everygraph-memtest/tests/cgroup.rs`); the validation matrix admits the plan of each cell into the process's ledger, as the command line does, and runs each cold cell of the planner's choice again under a hard limit of its peak plus its plan's reserve (`tools/matrix.py`, the role `tight`). Kept blocks are given back on both paths (`crates/everygraph-io/tests/pages.rs`), and leave room for the whole reserve of a call, of its result once it has ended, of a build and of calls alive together (`kept_blocks_leave_room_for_the_whole_reserve_of_a_call`, `kept_blocks_leave_room_for_the_whole_reserve_of_a_build` and `calls_alive_together_each_hold_their_whole_reserve`, `crates/everygraph-engine/tests/planner/`); their page tables stay within the budget as the kernel counts it (`the_page_tables_of_kept_blocks_stay_within_the_budget`, `crates/everygraph-memtest/tests/cgroup.rs`). Written bytes not yet on the drive stay within the room beside the ledger on every write path (`crates/everygraph-io/tests/written.rs`), and the suite fails a run in which the kernel's `file_dirty + file_writeback` passes the process's count of them by more than a piece per thread and the counters' lag. The allocator's count beyond the ledger, less the test's input, stays within `16 MiB + t × 2 MiB` in every run of that suite; the count is within 128 KiB a thread of the blocks held (`crates/everygraph-io/tests/heap.rs`). Two graphs and two calls in one Python process share one ledger, whether the second plans after the first claims or between its plan and its claim (`test_graphs_and_calls_of_a_process_share_one_ledger`). | #167, #582 (one counted allocator), #631 (written pages bounded) |
| P-19, P-20 | The plan schema has no key in seconds outside `measured`, and a lint over the message catalogue finds no duration in a plan, dry-run or `explain` text before a run. A run with a fake clock and fake read counters fills `measured` with the rates the counters give (`crates/everygraph-engine/tests/measured.rs`), and a forced change at a pass boundary appears in `measured.changes` with its pass. | #423 (measured rates), #424, #464 (python core) |
| G-1, G-2 | Every phase name in the registry matches `^[a-z]{1,11}$`; every operation's emitted phases equal its plan's. | #45 |
| G-5 – G-9 | Property tests on recorded streams: percentages never decrease and never reach 100 before the final event; no `eta_seconds` before the thresholds of G-7; none when `total` is null; a final event's detail contains no `~`. | #1028 (a stop's cause and bound) |
| G-22 | A file with one of each: the lines on each surface and the counts in the file document, the `result` event and `info` (`a_file_is_read_and_refused_in_the_words_of_the_previews`, `what_a_read_left_out_is_kept_with_its_graph`, `test_a_table_is_read_in_the_same_words_on_both_surfaces`). | #632 |
| G-23 | Six graphs, exported: the line, and `left_out` in the file document against its schema; an export that leaves nothing out has no line, and its `left_out` is empty (`an_export_says_what_is_not_in_the_file`, `crates/everygraph-cli/tests/all/export.rs`). | #837 |
| G-21 | In every phase of every entry of the registry, a `done` is between its start and its end: the count that a run shows while it calculates is stopped inside each phase and read there. In the recorded streams `done` never goes down, in the unit of the phase, and reaches the total before the final event. A writing or checking phase counts in its own unit: the rows of `--out` and `export` and the bytes of `compact`, as they are written. | #719; the phases of an ingest: #1022 |
| G-10 | A fake clock drives 1,000 updates in one second; the renderer emits at most 4 redraws, and one when a second passes with no update. | #1028 |
| G-18, G-19, C-6 | A callback that raises on its third call: the exception propagates, a `stopped` event with reason `exception` precedes it, and the conditions of C-2 and C-3 hold. `signal.getsignal` returns the same handlers before, during and after a long call. `_thread.interrupt_main()` during a call yields the stop block and a plain `KeyboardInterrupt`, after which the graph object still answers a query. Every event's `job` is the first 16 digits of the fingerprint the manifest records, the same in every event of the run and in a second run of the same job. | #719 |
| R-1 – R-3, R-7, R-8, C-1 – C-3 | **Interruption tests.** For `ingest` (#40) and for `map` (#98, with #39 for the cached results), at each phase: send SIGINT at a random moment inside the phase; assert exit status 130, the stop block (compared with numbers masked), `everygraph verify` on any `.eg` present, and that the directory listing and the graph file's table of contents equal what the block named — for `map`, every section the file had before is unchanged and the finished phases are committed. Run the same command again with a different `--threads`; assert the `kept` lines and that the output of a deterministic run equals, byte for byte, the output of an uninterrupted one. Run it again under a smaller `--memory` than a kept layout needs; assert the R-7 line and that the phase runs again. | #40, #98 |
| C-1, C-2, R-8 | **Hard stops.** `kill -9` at ten random points of an ingest (#40) and of a `map` (#98); every following run completes, a deterministic result is byte-identical to an uninterrupted run, and a graph file that existed before still has every section it had, unchanged, and passes `verify`. Crash injection between every write step of the container (#28). | #40, #98, #28 |
| C-4, C-5, C-7 | An instrumented run counts the work done between two cancellation checks and asserts it never exceeds the bounds of C-4; two SIGINTs 10 ms apart leave the conditions of C-1 true; exit statuses are 130 and 143. The 2 s bound is measured by the harness on the tier-1 datasets on an idle machine, not asserted in the suite. | #1028; C-5 and C-7: #719 |
| R-4 – R-7, R-10 | Unit tests of the fingerprint: changing `--memory`, `--threads`, `progress`, the input's bytes or a phase's algorithm version does not change it; changing any other parameter, the input's path or the output path does. Table-driven tests of R-7, one per row, each asserting the line printed and, for a changed input, that the old directory is gone. A scratch root holding a directory of another fingerprint with no live owner — another command's stopped job included — gives the `old-scratch` warning and leaves the directory in place. | #40 |
| M-1 – M-4, M-6 – M-10, § 6.3 | Golden transcripts of every worked example in § 6, on each surface. The corpus of malformed inputs (#32) produces `file:line` locations that are checked against the corpus's own index. | #32, #98, #81 |
| S-1, § 6.1, M-13 | `crates/everygraph-cli/tests/all/output.rs`: each command with standard output on `/dev/full`, in text and in JSON, has exit status 1 and says so, and on a closed pipe says nothing; each command that reads a file refuses it as its output, by path, link and temporary name; a run that did not converge says so in its line, its warning and `info`. A test over the registry asks the words of every operation that declares `converged`. | #833, #837, #1024 |
| § 6.4, M-11 | A table-driven test: each exception class raised inside the command, and each usage error, yields its exit status. A query stopped at its limit exits with 0 and has a non-null `"truncated"` in its `--json` document. | #467 |
| G-3, G-4, G-11 – G-13 | Golden transcripts of: a run that continues (a `kept` phase); `map` when communities exist already; a result block with and without `dropped:`, with `duplicates` under `"collapse"` and with `merged:` under `"sum"`, whose counts add up to the rows read; a graph kept in memory; an operation that returns a table (no result block). Every `✓` line ends with a duration. In the `colour` files a bar contains no instruction other than faint. A check on the registry of hints: no operation has more than two. | #98, #81 |
| C-8, C-9, R-9 | **Clean-up tests.** After a successful run the scratch root holds no `.everygraph-*` directory. With a failure injected in each phase in turn (invalid row, disk full, a budget refused at a checkpoint), the scratch is gone, or holds exactly the finished phases when the error's last line says they were kept, or the plain copy, which the next run reads without decompressing its input and a clean stop keeps too (`the_plain_copy_is_kept_as_soon_as_it_is_whole`, `every_crash_state_of_a_job_continues_to_the_same_graph`, `crates/everygraph-ingest/tests/all/`). A scratch directory with an old modification time is still there after an unrelated run. | #40 |
| S-5 | The same command under two locales (`LANG=C.UTF-8`, `LANG=it_IT.UTF-8`) prints identical bytes. | #467 |
| S-10 | A long command run in a pseudo-terminal with `TERM=dumb`, and again with `--progress=plain`, writes progress on standard error with no carriage return, no cursor movement and no bar: one line per finished phase, as in the piped rendering. | #98 |
| T-7, T-8 | A vocabulary lint over the catalogue and over the public names: "budget" never appears in an entry about nodes or seconds, "limit" never in one about memory, "groups" never appears; a user's noun reaches a message only through the one function that derives it; no public name contains one. | #467 |
| T-1, T-6 | Not mechanical. Every new or changed catalogue entry appears in a golden file, so it is visible in the diff and is read against these two rules in review. | reviewer |
| T-2 – T-5 | A lint over the message catalogue: forbidden words, exclamation marks, a full stop at the end of each sentence, every error entry has at least one way forward. | #467 |
| this document | `python3 docs/tools/check_transcripts.py docs/ux-contract.md`: every code block within 80 columns; the ASCII rendering of every transcript pure ASCII and within 80; redrawn lines within 78; the JSON blocks parse; every numbered rule is cited in this table; and each ASCII, piped and narrow block of § 4.5 equals the rendering the checker computes from the Unicode blocks it is marked as derived from. `docs/tools/check_schemas.py docs/ux-contract.md` (and `docs/api-sketch.md`): the five schemas of this document and the result and verify schemas of the sketch are valid, the cross-references between them resolve, every example validates, and negative controls (a missing key, an unknown error class, a misspelt key, a `way` without `python`, an `OutputExists` without `holds`, a file document, a result document and a verify report with a misspelt key) are rejected. | #13 |

---

## 9. Decided here

Choices this document had to make because the previews were silent or disagreed, and
the places where it departs from their wording. Each is one behaviour, with one line of
reasoning. This list is part of `design/DECISIONS.md` by reference (the row "Choices
made while writing the two M0 specifications"); none changes an answer recorded there,
and items 14 – 17 follow rows that settle a question this document had raised. Items
2, 6, 14, 22 and 29 – 32 follow the review of 2026-12 (REPORT § 6.7, § 6.8), which
changes the approved "half of free RAM" and the printed time estimates; `design/DECISIONS.md`
records that change in its row of 2026-11-30.

1. **Stopping and running again behaves the same everywhere: finished phases are kept,
   the interrupted phase starts again.** `notebook.html` said "run the cell again to
   start over" while the command line resumed per phase. A single-phase operation does
   begin again, and says so with the same block. *One rule is easier to trust than two,
   and the notebook is where long jobs get interrupted most.*
2. **The default budget is printed as `(default)`.** `terminal.html` was typeset with
   "a fifth of free RAM, at least 2 GB", and `cli.md` Choice 4 approved half of free
   RAM. The review of 2026-12 replaced the rule with the smaller of a share of the memory
   the process may use and what is available at run start (P-11), whose share the matrix
   sets; the label names the origin, not the
   rule, so it stays true when the share changes. *The decision wins over the mockup.*
3. **The summary shown before the run never contains a count that needs the whole
   file.** The previews print `4,201 self-loops dropped` before reading and, in `api.md`,
   `212,418,907 distinct (estimated)`. The first becomes `self-loops dropped` in the
   summary and `dropped: 4,201 self-loops` in the result block; the second is
   `~212 M distinct`. *A preflight that samples cannot know them, and exact-looking
   estimates are how numbers stop being trusted.*
4. **One text renderer for the command and for Python.** `api.md` and the text
   equivalents in `notebook.html` drew a 20-cell bar in brackets and a different plan
   layout that overflowed 80 columns; the typeset `terminal.html` form (16 cells, bar
   after the name) is used on both. *The contract is "shared by CLI, Python and the
   widget"; two layouts would need two sets of tests.*
5. **Everything `terminal.html` sets in the accent is bold instead.** `SPEC.md` settled
   that the suggested command is bold, not blue, because blue was unreadable on stock
   terminals; the same measurement applies to the URL and the options under "Ways
   forward". *So the command emits six instructions and no blue.*
6. **`map` and the single-phase algorithms print the four-line plan block when they are
   long; reading a file always prints its summary.** `cli.md` shows `everygraph map`
   going straight to its phases, but the decision is that long operations print their
   plan. "Long" is counted work, `B_PLAN` = 1 GB read, a placeholder; it was a
   predicted time, `T_PLAN` = 5 s, until P-19. *The rule has no exception to remember, and
   `choices.md` A4 needs the summary line to say when a direction was guessed.*
7. **Standard output is for results, standard error for everything else** (§ 2.1), and
   `--json` puts exactly one document on standard output in every outcome: result,
   plan, error (a usage error included, as `UsageError`), or the stop document after
   `Ctrl-C` or SIGTERM. The previews did not say. *It is what makes
   `everygraph run … | other-tool` and `> file` safe, and a script never has to guess
   whether to parse.*
8. **Exit statuses 0 – 6, 130, 143** (§ 6.4), shared with `docs/api-sketch.md`; 6 is "no
   such node" (`design/DECISIONS.md`). #98 asks for "meaningful exit codes" without
   listing them. *Refusal (4), invalid input (3) and a missing node (6) are the ones a
   script must tell apart from a crash or a typo.*
9. **A Python exception's text uses the `Ways forward:` list**, as on the command line
   and in `api.md`, not the bullets of the text equivalent in `notebook.html`. *One
   pattern for errors on every surface.*
10. **"Cut short" is reserved for partial answers.** The notebook cards also tag a table
    of which a few rows are displayed as "cut short"; that case says `N of M rows shown`.
    *T-8: one word, one meaning, and this one is a warning about the data.*
11. **The time left is always worded `about … left` and is per phase.** `api.md` wrote
    `1 min 52 s left`; `terminal.html` wrote `about 15 s left`. *An ETA is an estimate
    and should read like one.*
12. **When piped, the command prints the approved plain log; machine-readable progress
    is the Python event stream.** #98 mentions "structured logs" for non-terminals; the
    approved piped form is the ASCII log, and `--json` gives one final document.
    *The approved form wins; nothing is lost that a script can use.*
13. **Names of what is left on disk**: the scratch directory `.everygraph-ID`,
    `manifest.json` inside it, and `NAME.eg.partial` beside the destination.
    *A person will see these in a listing; they should explain themselves.*
14. **Scratch goes beside the output, not in `/tmp`** (`design/DECISIONS.md`, "Where
    scratch goes"). Departs from `cli.md` and `terminal.html`, which show `61 GB scratch
    in /tmp` and `/tmp/everygraph-7c1e`: the directory is `.everygraph-7c1e` beside the
    output, and the `needs` line names the scratch root only when it is not the
    default (`61 GB scratch`, the form `api.md` already printed). A memory-backed
    scratch root counts against the budget (P-18). *`/tmp` is memory on many systems,
    and the output's file system is where the final rename is atomic.*
15. **"Communities", never "groups"** (`design/DECISIONS.md`, "The word for what
    community detection finds"). Departs from `terminal.html` and `notebook.html`: the
    `map` phase line reads `31,960 · modularity 0.603` (the noun dropped, because
    `31,960 communities · modularity 0.603` is 36 columns and the detail has 32); the
    `explain` steps read `move nodes between communities` and `merge communities and
    repeat`, with the step column widened to fit; the `communities` line of
    `everygraph info` reads `31,960 · 2 min 11 s · 2026-11-24`, because with
    "deterministic" in its label (`docs/api-sketch.md` § 9) `cli.md`'s
    `31,960 communities · 2 min 11 s · 2026-11-24` makes the line 85 columns, and the
    decision drops the noun where a line has no room. *Golden files freeze whatever is
    merged.*
16. **No `--precision low` way forward for communities** (`design/DECISIONS.md`, "A
    low-memory variant of community detection"). Departs from `cli.md` § 2,
    `api.md` § 6, `terminal.html` and `notebook.html` cell 7, whose refusals offered it:
    the refusal offers `--memory 6GB` only. *Nothing in the plan builds the variant
    (#57 needs f64 weights), and P-15 forbids offering what does not exist.*
17. **Every `✓` line carries the total time** (G-11). Departs from `cli.md` and
    `terminal.html`, whose `map` result line was `✓ transfers.egmap · 4.1 GB`; it is
    now `✓ transfers.egmap · 4.1 GB · 4 min 12 s`. *One rule for every result line, and
    the total is the one figure the phase lines do not give.*
18. **`discard:` names what to delete instead of `rm -r`.** Departs from `terminal.html`
    (`discard: rm -r /tmp/everygraph-7c1e`): the line reads `delete the directory
    .everygraph-7c1e`. *`rm -r` is wrong on Windows (`choices.md` D6), and no issue
    builds a clean-up command to name instead.*
19. **In Python a result cut short is also a `warnings` warning** (`eg.TruncatedWarning`,
    M-12). At a prompt this departs from `api.md`, which printed
    `! cut short: khop() stopped …`: Python's own formatting shows
    `FILE:LINE: TruncatedWarning: khop() stopped …`. In a notebook the approved
    "Cut short." note of `notebook.html` cell 8 stays on the result's card, and the
    warning is issued as well. The command line keeps the approved form, laid out as
    every warning is (M-8). *Point queries take no `progress=`, so only Python's
    filters can silence or deduplicate a warning in a loop, and a script that never
    displays the result must still hear of it.*
20. **A finished phase of `map` is committed to the graph file.** C-2 used to promise a
    byte-for-byte unchanged file after any stop; it now promises that what the file held
    before is unchanged and valid, and the stop block names the cached results a stop
    leaves (`written   communities, hierarchy kept in transfers.eg; …`). *Throwing away
    two minutes of communities because the tiles were interrupted would contradict
    R-1.*
21. **Budgets the machine cannot give** (P-16, P-17). A budget above the machine's
    memory in all is a usage error before any work; one above the free memory is
    honoured, with a second `budget` line; a refusal whose smallest budget is above the
    machine's memory says so and offers no `--memory`. The previews were silent. *A
    budget is a promise the engine keeps, so it must not accept one it cannot.*
22. **What the plan's numbers mean.** `regime.ratio` is the working data over the budget
    (P-6); `[low, high]` of peak memory is a bound the ledger enforces, and of a
    sampled quantity the range the sample allows (P-7); the relative error is defined
    when the actual is 0 (P-9). The previews printed the figures without saying. *A number
    that a test or a user will compare against must have a definition.*
23. **`job` names the work, not the run** (G-19): it is the fingerprint's first 16
    digits, so a continued run has the same `job` as the one that stopped. *It lets a
    log reader join a stop and its continuation without a registry.*
24. **The map's `share it:` hint is the export command**, `everygraph map
    transfers.eg --out shared.egmap --reveal summary` (`m.export("shared.egmap",
    reveal="summary")` in Python), with `--reveal full` named as the other value in
    the text. Departs from `cli.md` § 1 and `terminal.html`, whose hint was
    `upload transfers.egmap and viewer.html to any static host`. *The working map is
    full (`design/DECISIONS.md`, "What a shared map reveals"): uploading it would
    share every identifier; the old hint was also not runnable (G-13).*
25. **Every error class 0.1 can produce is in the closed enumeration** (§ 6.1):
    `OutputExists` (exit status 1, with `path` and `holds`) and `IoError`, the
    command line's class for an error of the operating system (exit status 1, with
    `path`; Python keeps the operating system's own `OSError` subclasses), join the
    others. A negative, NaN or infinite weight is `InvalidInput` (exit status 3): it
    is a property of the data. *Adding a value to an enumeration later would change
    the schema's version.*
26. **`--json` of an operation that makes a file** is the file document of § 4.7, and
    a result's summary (the summary of communities) is the result, on standard
    output, while the summary of an input stays on standard error (§ 2.1). A dry
    run's plan, its closing notice included, is on standard output. *The previews
    did not say; one document per outcome needs a document for this outcome too.*
27. **Where scratch goes when there is no output file**: beside the graph file; for a
    graph held in memory, in the system temporary directory, where P-18 applies.
    *There is no file of the user's to put it beside, and the memory-backed case is
    already counted against the budget.*
28. **The result block's words for repeated rows** (G-12): `dropped: … · N
    duplicates` under `duplicates="collapse"` and a `merged: N duplicates, summed
    into their pairs` line under `"sum"`, keys `dropped.duplicates` and
    `counts.merged` of `docs/spec/graph-semantics.md` § 2.8 (its § 9, item 9). The
    previews show only `dropped: N self-loops`. *Merged rows are not lost — their
    weights and times are in the summed edge — so they are not called dropped; and
    every row read is accounted for on the screen, as the report's identity says.*

29. **No predicted time anywhere before a run** (P-19). Departs from `cli.md`,
    `api.md`, `terminal.html` and `notebook.html`, whose plans printed `estimate  3 min
    40 s · …` and `estimate about 2 min`: the plan block's fourth line is `needs` with
    memory, scratch and output only, and the `explain` step table ends with `reads`.
    *The review of 2026-12 found the time model off by up to 7.8× out of sample and a
    guessed storage kind that moved one estimate 23×; production planners estimate
    memory and adapt from measured rates instead (REPORT § 6.7, § 6.8).*
30. **The `machine` line names no storage kind** (`NVMe` in the previews). The kind
    was guessed from the device name, wrongly on the GitHub runners; the read rate is
    measured in the first pass instead (P-2, P-20). *A label that can be wrong on the
    user's machine should not be printed.*
31. **The plan names its holders, its read mode and its resident share**, and after a
    run `explain` shows what was measured (P-20; § 3.2). The previews had no place for
    them. *`explain` must say why, and these are the choices the planner now makes.*
32. **Every phase reports progress to its end** (G-21). The previews were silent. *A
    bar that sits full while the file is written reads as a hang (r12 T20).* A phase of
    more than one pass claims no time left (§ 4.4), as the transcript of § 5.4 shows.
    *A pass over the few nodes still active costs a small part of a full one.*
33. **A memory refusal can come at a checkpoint of the run** (P-22), with `when` in its
    document. The previews show only refusals before any work. *A bound computed before
    the run is either safe or tight, not both, for sizes known only after reading
    (Leiden's quotients, ingest's distinct identifiers); refusing on the upper bound
    refuses runs that fit (ADR 0031, Context).*

## 10. Open points and obligations for other issues

**Obligations.** This contract's duties for other issues (§ 8, and C-1, C-2 and C-3 for
the tile builder, #69) are written in those issues.

**Open points.** Found while writing; none blocks this contract.

| Point | Where it shows | Suggested owner |
|---|---|---|
| `terminal.html` still describes seven colour instructions and keeps blue "until that is decided"; `SPEC.md` has decided. It also still shows "a fifth of free RAM", "groups", `--precision low`, `/tmp/everygraph-7c1e`, `rm -r`, and a `map` result line without its time (§ 9, items 2, 14 – 18). | `design/preview/style/terminal.html` | #292 (previews follow contract) |
| The previews still print predicted times (`estimate  3 min 40 s`, `about 2 min`), `NVMe` on the `machine` line and `half of free RAM` (§ 9, items 2, 29, 30). | `design/preview/` | #292, with a `design/DECISIONS.md` row from #424 |
| `notebook.html` uses `budget=10_000` for `khop` (now `limit=`), "start over" on interruption, bullets in the exception text, "cut short" for display, "groups" in the step table and `precision="low"` in the error card. | `design/preview/style/notebook.html` | #292, #76 |
| A phase that lasts hours prints nothing in a job log until it ends (the approved piped form has no heartbeat). | § 4.5 | #247 |
| No command lists or removes scratch left by stopped runs; the stop block's `discard:` line and the `old-scratch` warning (R-10) are the only pointers. `everygraph doctor` could list them. | § 5.3 | #247 |
