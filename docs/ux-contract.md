# The UX contract: preflight, progress, resume and messages

Everygraph says what it is about to do before it does it, and it survives being stopped.
This document is the contract behind both. It has four parts, the same on every surface:
the **plan** shown before the work, the **progress** shown during it, what **stopping and
running again** do, and the shape of every **message**. § 8 says how each rule is tested.

It owns the words and the behaviour. The names, the options, the tables and the exit
statuses are in `docs/api-sketch.md`. How things look is in `design/system/SPEC.md`, and how the
map behaves in `design/DECISIONS.md`.

**What exists.** Everything in this document exists today, except what has the mark
`planned #N`. That part is designed and not built, and #N is the open issue that builds
it. When a heading or a table row has the mark, all that is inside is planned.

**Every figure in a transcript is invented** to show a shape and its arithmetic. None is a
measurement or a target. A threshold marked *placeholder* may change; its rule stays.

**Rule identifiers.** Rules are numbered (`S-1`, `P-3`, …) so that tests and reviews can
cite them. "Must" is a requirement on the implementation.

---

## 1. Terms

| Term | Meaning |
|---|---|
| surface | Where a person meets the engine: `cli` (the `everygraph` command), `python` (calls from a prompt or a script), `notebook` (Jupyter). |
| operation | One command or one call, from its start to its final message. |
| phase | A named, ordered part of an operation, with its own progress line. |
| plan | What the engine decided before it started: what it detected, how it will run, what that costs. It is a value (`Plan` in Python, JSON on the command line), not only text. |
| long operation | One whose counted work reads at least `B_PLAN` = 1 GB (*placeholder*): the bytes of the input for a build, edge bytes × passes for an operation on a graph. It is counted from the file and the operation's registry entry, never predicted in seconds. An operation that reads its graph file again (P-23) is long whatever it counts. |
| memory budget | The limit on the memory that the engine may own, set by `memory=` or `--memory`. "Budget" never means anything else. |
| scratch | Temporary files of a running operation, in the job's scratch directory `.everygraph-ID` (§ 5.3). |
| scratch root | The directory that holds the scratch directory: `--temp-dir`, `temp_dir=` or `EVERYGRAPH_TEMP_DIR` when one is given. Else the directory of the output file; for an operation that writes no file, the directory of the graph file; for a graph held in memory, a private directory of the user (§ 5.3). For an operation on a file it is never the system's temporary directory, which is memory on many systems, and is another file system than the one where the final rename must be atomic. |
| job | The work that an operation does, identified by its fingerprint (§ 5.3). The same command run again is the same job. |
| refusal | A plan that cannot be carried out inside the limits. |
| rendering | The form that text takes on a stream: colour and Unicode, no colour, ASCII, or piped (§ 2.2). |

---

## 2. Streams, renderings and typography

These rules apply to everything in §§ 3–6.

### 2.1 What goes where

| | `cli` | `python` | `notebook` |
|---|---|---|---|
| The result as data (a table, a file's description) | standard output | the returned object; its `repr` | the same; its card, planned #76 |
| A result's summary (the first line of `run bfs` or `run communities`) | standard output, above the table; the `summary` of the `--json` document | the returned object's `repr` | the same |
| The summary of an input (§ 3.4), plan, progress, result line, hints | standard error | `sys.stderr` | the piped text; one card updated in place, planned #76 |
| Warnings of an operation (§ 6.2) | standard error | `sys.stderr`, with the progress | the same |
| A result that did not converge, or that is cut short (§ 6.2) | standard error | a `warnings` warning: `eg.ConvergenceWarning`, `eg.TruncatedWarning` | the same warning |
| Errors and refusals | standard error, and the exit status (§ 6.4) | an exception (§ 6.1) | the same; the error card, planned #76 |
| A plan asked for on its own (`--dry-run`, `dry_run=True`, `explain`) | standard output, all of it, the closing notice too: the plan is the result | the returned `Plan`; nothing is printed | the same |

- **S-1** The command's standard output carries only what a program would consume: the
  result, and nothing else. `everygraph info`, `--help` and `--version` are results, and
  so is the summary above a result's table. How the work is going is on standard error.
  So `everygraph run … | other-tool` and `> file` are safe. When standard output cannot be
  written (a full disk), every command says so and ends with exit status 1. When a reader
  closed the pipe, the command ends in silence with the status that it would have had.
- **S-2** With `--json`, standard output is exactly one JSON document in every outcome:
  the result document of `docs/api-sketch.md` § 5.3 for a table, the file document of
  § 4.7 for an operation that makes a file, the plan with `--dry-run`, the error document
  of § 6.1 for a failure or a refusal (a usage error too), and the stop document of § 5.4
  after a stop. A script never has to guess whether to parse. Standard error keeps the
  plan, the progress and the warnings, and does not repeat the final message. For a plan
  asked for on its own, standard error is empty.
- **S-3** A library call prints only through the progress channel, and only with
  `progress=True` (the default). `progress=False` prints nothing. `progress=f` sends the
  events of § 4.6 to `f` and prints nothing. Results never print themselves. The two
  warnings of a result (§ 6.2) go through Python's `warnings`, whatever `progress` says:
  Python's own filters show them, silence them or turn them into errors.
- **S-4** Nothing ever waits for an answer. There is no confirmation prompt and no
  `--yes`. Standard input is not read except as data.
- **S-5** The text is English only.

### 2.2 The four renderings

There is one source of text, rendered per stream. Colour and symbols are an enhancement;
the other forms are complete on their own.

| Rendering | When | What changes |
|---|---|---|
| Colour and Unicode | The stream is a terminal, its encoding is UTF-8, and colour is not turned off. | The full form. |
| No colour | `NO_COLOR` is set to a non-empty value, or `TERM=dumb`. | Colour, bold and dim are removed. Symbols and words carry the status. |
| ASCII only | The terminal's encoding is not UTF-8. | Every symbol is replaced as in § 2.3. Colour is decided separately. |
| Piped | The stream is not a terminal (a pipe, a file, a job log). | ASCII, no colour, nothing redrawn, no bars: one line per finished phase (§ 4.5). Tables on standard output are tab-separated (§ 2.6). |

- **S-6** The rendering is chosen per stream: standard output and standard error are
  examined separately.
- **S-7** Colour uses six instructions and nothing else: reset, bold, faint, green,
  yellow, red. No background is set and no exact colour value is sent. "Bright black" is
  never used for dim, nor blue for anything: some stock terminals make them unreadable.
- **S-8** Colour goes on the symbol, never on the sentence: green on `✓`, red on `✗`,
  yellow on `!`. Bold marks the headline of a block and what is meant to be copied and
  run: the suggested command, an option under "Ways forward", a URL. Dim marks labels,
  table headers, the finished bar and secondary remarks.
- **S-10** Progress also takes the piped form on a terminal under `TERM=dumb`, and
  whenever `--progress=plain` is given: redrawn bars are noise for a screen reader. The
  rest of the stream keeps its rendering, so tables stay aligned on a terminal.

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
Python text forms (`docs/api-sketch.md` § 3) use them, with these fallbacks: `─` → `-`,
`│` → `|`, every corner and junction → `+`, `▶` → `>`.

- **S-9** The engine prints no other character outside ASCII. Data (identifiers, column
  names, file names) is printed as it is.

### 2.4 Width

- **W-1** Nothing printed for a person is wider than 80 columns, in any rendering. A wider
  terminal changes nothing, so a transcript pasted into an issue looks as it did on screen.
- **W-2** A line that is redrawn in place stops at column 78: a progress line that wraps
  cannot be redrawn.
- **W-3** Some fallbacks are wider (§ 2.3), so the Unicode form of a line leaves room for
  them. Where it cannot (a path of several identifiers), the ASCII form wraps before a
  `->`, never inside an identifier.
- **W-4** An identifier, or the name of a type, too long for its place is shortened in the
  middle on a terminal: as many of its first characters as fit, at least six, then `…` and its
  last four, as in `0x28c6…1d60`. It is never shortened in piped or machine output, nor in what a
  command accepts.
- **W-5** Machine output is exempt: tab-separated rows and JSON are as long as the data.
- **W-6** In a terminal narrower than 80 columns a progress line gives up its bar first,
  then its detail. The terminal wraps the other lines.

### 2.5 Alignment

- Two spaces of indent under a headline, four under a sub-heading. No tabs.
- In label-and-value blocks the label is lowercase and dim. The summary, plan and stop
  blocks have a label field of 10 columns, so values start at column 13. The step-table
  form of a plan (§ 3.4) has a label field of 9 columns, values from column 12; its step
  numbers are at column 3 and its steps from column 6, then the place, the memory
  right-aligned, and the work, each at least two spaces apart.
- Text is left-aligned. Numbers are right-aligned, and a column of decimals has the same
  number of decimals on every row.
- A table header aligns like its column, is dim, and is the column's real name, so it can
  be typed back. No rules, borders or stripes.

### 2.6 Numbers, sizes, times

| Kind | Rule | Examples |
|---|---|---|
| Count in a result | Exact, with thousands separators. | `1,830,397,917` |
| Count that is an estimate, in a label-and-value line | Rounded to three significant digits before the suffix is chosen, with a suffix `k`, `M`, `B` (10³, 10⁶, 10⁹), after a `~`: 999,960 is `~1.00 M`. | `~1.83 B rows` |
| Any estimate, in a sentence | The word "about". | `about 60 GB` |
| Number meant to be copied | No separators. In Python code, `_` separators are allowed. | `--memory 6GB`, `transfers.csv:48211907`, `limit=100_000` |
| Size | `B` (bytes, below 1 kB, a whole number), then `kB`, `MB`, `GB`, `TB`, powers of 10 (`GB` = 10⁹ bytes). Exact sizes and budgets: one decimal below 100. Estimates and what the machine reports: two significant digits. | `28 B`, `38.2 GB`, `8.0 GB`; `61 GB scratch`, `44 GB free` |
| Duration | Below 1 s: `ms`. Below 1 min: whole seconds. Below 1 h: `M min S s`. From 1 h: `H h M min`. No zero padding; zero parts are left out. | `1.3 ms`, `38 s`, `1 min 41 s`, `2 h 5 min` |
| Time left in a running phase (§ 4.4) | Rounded to 5 s below 1 min, 10 s below 10 min, 1 min below 1 h, 5 min from 1 h. | `about 15 s left`, `about 2 min left` |
| Rate | The unit per second, sizes and counts as above. | `1.9 GB/s`, `5.6 M/s` |
| Percentage of progress | A whole number. | `61%` |
| Share in a result | Two decimals. | `8.57%` |
| Date and time | ISO 8601; a range uses ` … `. | `2024-01-01 … 2024-12-31` |
| Age | The largest unit only. | `6 min ago`, `3 days ago` |

- **N-1** A number is never printed with more digits than are known. Before the input has
  been read in full, a count is either exact, because the file states it or the sample
  covers the whole file (P-7), or an estimate marked with `~`.
- **N-2** In piped tables and JSON, numbers are plain: no separators, no units. Sizes are
  bytes and durations are seconds, and the key says so (`needs_bytes`, `elapsed_seconds`).

---

## 3. Preflight

### 3.1 When

- **P-1** Every operation is planned before it does any work. No scratch and no output
  byte is written until a plan exists and fits.
- **P-2** The plan is computed when the command or call starts, from four sources, none
  of which reads the whole input:

  | Source | Gives |
  |---|---|
  | The input file's size and metadata, and a sample of its rows | format, columns, kind of identifier, rows (estimated when the sample does not cover the file) |
  | The graph file's table of contents and the headers of its sections (`docs/spec/eg-container.md` § 4, `docs/spec/eg-adjacency.md` § 3) | nodes, edges, direction, columns, what is already computed |
  | The operation's registry entry and the graph's statistics section | memory per holder, passes or a bound on them, scratch, output size: formulas over counts, never constants of a machine |
  | What the operating system reports now | cores; memory installed, free, and limited by a container; free disk in the scratch and output directories; whether the scratch root is held in memory (`tmpfs`, `ramfs`) |

  Free memory and free disk are read at that moment, not cached. A figure that the
  platform does not report is absent from the plan, never written as 0. Nothing is timed
  and no kind of storage is named: a kind guessed from a device's name is often wrong.
- **P-3** The plan block and the progress lines are printed, without being asked, exactly
  when the operation is long (§ 1). A short operation prints only its result; `--progress plain`
  asks for its progress lines, and then it prints them. Three things
  do not depend on length. An operation that reads a file always prints its headline and
  summary: that is where a guessed direction is stated. A plan is always given for
  `--dry-run`, `dry_run=True` and `explain`. A plan is always part of a refusal.
- **P-4** After the plan is printed the work starts at once (S-4). What costs only time, the
  planner lowers by itself, and says so. What would change the result it never changes by
  itself, and it never passes a limit that the user gave.
- **P-5** Before starting, the engine checks, in this order, and refuses on the first
  failure (§ 3.5):
  1. what the plan holds until its checkpoint fits the memory budget (P-22); when the
     scratch root is held in memory, the scratch counts too (P-18);
  2. the scratch directory has room for the scratch;
  3. the output directory has room for the output, and the output can be created there.

  **A refusal for the disk needs a certain least:** bytes that are written whatever the rest of the
  input is, by the rows that were read, the fewest bytes that each file can have, and nothing for
  what a buffer may hold. Every other figure is an estimate. Where that does not fit, the command
  warns and goes on (`low-disk`, § 6.2), and stops if the disk fills. An estimate is the likely size
  for an ingest, whose high end can be many times what it writes and is in the plan document alone,
  and the upper one for a table. `run --out`, `export` and `compact` compare their file before the
  work. An answer that is there is always written: the file of a `query`, that of a run which has
  ended, and that of `Table.write` only warn. On a file system that compresses what it holds
  (btrfs, ZFS, bcachefs, F2FS, or a directory of Windows that is set so) a file may take fewer
  bytes than it has: there every check warns, and none refuses.

  An ingest writes scratch and a graph file, and compares each with its own disk. On one disk it
  compares one figure, the most that the two have at once, which is less than their sum: scratch is
  given back while the graph grows. It checks three times, each time in the same way:
  - before it reads its input, in a dry run too, by the rows of its sample;
  - once the plain copy of a compressed input is written, by a sample of the copy;
  - at its cut (P-22), where it has counted its rows and its identifiers, for what it still writes.

  At the last two a disk with too little room ends the ingest with the headline `Not enough disk
  space to go on.` and what is missing as the way, and its finished work is kept for the same
  command (C-8). What a stopped run of the same job left on the disk counts as room for the files
  that take its place, and one that kept its identifiers is checked at its cut alone. Where the
  system does not say what is free, nothing is checked.

  ```text
  error: Not enough disk space for this step.

    ingest writes at least 9.2 GB of scratch in /tmp, and 8.0 GB are free there.

    Ways forward:
      --temp-dir DIR          a directory on a disk with at least 9.2 GB free

  Nothing was written.
  ```

  ```text
  error: Not enough disk space to go on.

    ingest still writes at least 8.1 GB of scratch in /tmp, and 3.0 GB are free
    there.

    Ways forward:
      free at least 5.1 GB there
                              to go on from here

  Kept reading, identifiers in /tmp/.everygraph-31a0: once there is room, run
  the same command again.
  ```

  Not `--temp-dir` at the second: another directory has none of the files that are kept. Both
  files on one disk are one figure: `ingest writes at least 38.4 GB of scratch and friendster.eg
  together, and 35.0 GB are free on their disk.` The way is another disk for one of them, where the
  other then has room, else for the two: `--temp-dir DIR --out FILE`, `both on another disk, with at
  least 38.4 GB free`.

  A disk that fills during the work, or a quota that is used up, gives the same exception and
  exit status, with the headline `Not enough disk space to go on.`: it is never an error of the
  system. `needs_bytes` is then absent, for what was left to write is not known.

  An operation is never refused for the result that it would keep in its graph file.
  When the file cannot take it, for its disk or because it cannot be written, the run
  starts, one line before the work says that the result will not be kept, and the plan
  says it too (`output.unkept`, § 3.6). When an `--out` file is on the same disk as the
  graph file, `--out` goes first: the result is kept only if both fit.
- **P-16** A memory budget larger than the machine's memory in all, or than the
  container's limit when that is lower, is refused before any work as a usage error (exit
  status 2; in Python a `ValueError` with the same text). A budget is a promise that the
  engine keeps, so it does not accept one that it cannot keep, and never lowers it in
  silence. One exception: a budget above the limit by less than a page is taken as the
  limit, because Linux cuts a container's limit down to whole pages. The way `what is free
  now` gives a budget that can be typed and is never more than what is free. When less is
  free than the reserve of the process and one thread (P-21), the way is the least that a
  way offers (P-11), with `at least this; the whole run may need more`.
- **P-17** A budget above what is free now but within the machine's memory is honoured.
  The plan says so on a second `budget` line (§ 3.4), because the system may have to swap
  or evict other programs' memory to give it.
- **P-18** Scratch on a file system held in memory is memory. The preflight counts it
  against the budget. If scratch and memory together do not fit, the refusal offers
  `--temp-dir` (`temp_dir=`) with a directory on a disk, and a larger budget only if one
  would work (P-15). An ingest counts there, in every stage of its plan, each file that
  is there with it: the plain copy of a compressed input, the runs and the sections of the
  identifier dictionary, what the job keeps, and the items sent to their buckets. Each file
  is reserved in the ledger before it is written, so a run that needs more is refused
  (P-22), never ended by the system.

### 3.2 Fields of a plan

| Field | What it holds | In text |
|---|---|---|
| `operation`, `parameters`, `call` | What was asked, with every default resolved; the call and the command that reproduce it. | — |
| `input` | For an operation that reads a file: path, size, format, compression, rows. | headline |
| `graph` | For an operation on a graph: path, size, nodes, edges, direction. Also `hints`: the counts that only a kept result gives, each with the result that it came from, else `null`: the nodes of the largest component and their share, and the levels of a breadth-first search (a search cut by `max_hops` gives none). | headline; `known` |
| `map` | For `map`, what is of the map and of no phase: the phase that the rest of the document plans (`planned`), the phases that the file has (`kept`) and those `to_run`, whether the graph's file can keep them (`can_keep`), about how many bytes it grows by for them at the most (`grows_bytes`: what a graph without any structure takes; 0 where it cannot keep them), and the `weight` that a pair counts, with `groups`, its words. Where no phase to run has a plan, `planned` is `null` and the document has only `graph` and `map`: each later phase is checked when it starts. | `groups`; `needs` |
| `detected` | What was understood from the input: of a text, whether its first line is a header, and how that is known (the caller, its words, a guess), and the warning `row-numbers` of § 6.2 (`header.note`); the kind of identifier; the decimal mark and the currency sign of the weight; the direction and where it came from (the caller, a comment at the head of the file, the column names, the default); how repeated edges and self-loops are treated; the two types of node of the two columns, the two columns that give the types of each row, or whether two that may be are read as one set; each column and its role, with the first 100 that are not read; the comments that were passed over. | `header`, `ids`, `edges`, `nodes`, `columns`, `numbers`, `comments` |
| `machine` | Physical cores and hardware threads; memory installed and free, and a container limit if there is one; free disk. | `machine` |
| `budget` | The memory budget and where it came from (the argument, the environment, the default); threads. | `budget`, `threads` |
| `regime` | How the operation will run, as one of four names, with the reason and its arithmetic; the read mode; the resident share. | `plan`; `reads` |
| `holders` | Each holder of memory (per-node state, buffers, indexes): the stage of the run that it belongs to, the bytes that it needs at the least and can reach, and whether it can work in less. The holders of a stage add up to it, and the largest stage is the peak. | `stages` |
| `steps` | Each step, where its data is, the memory that it holds, the work that it does (passes, or a bound on them). | the step table |
| `phases` | The phases in order, each with its counted work and whether it is reused from an earlier run. | `phases` (dry run); the progress lines |
| `estimate` | Peak memory, scratch disk, output size, each with a range and a basis (§ 3.3). No time. | `needs` |
| `measured` | Null before a run. After one, what the run did (P-20). | `measured`, `elapsed` |
| `scratch`, `output` | Where scratch goes, where that choice came from, whether it is held in memory, how much is free there; what will be written and where. | `needs`, `result` |
| `fits`, `refusal` | Whether the plan can run inside the limits; if not, why, and the ways forward (§ 3.5). | the refusal |

The planner chooses one of four regimes (ADR 0031):

| `regime.name` | Printed as | Chosen when |
|---|---|---|
| `in_memory` | `in memory` (ingest: `build in memory`) | Every holder fits the budget, and the edges are in memory: a graph that was never written, or edges that the page cache can keep beside the run. |
| `mapped` | `edges on disk, read as needed` | Every holder fits, the edges are not in memory, and the operation reads lists at random, reads a directed graph's in-lists, or scans with readers that do not fit as a stream's. |
| `streamed` | `edges on disk, read in passes` | The operation scans the edges, every holder of its stream fits, and it does not run in memory: the edges are not in memory, or the holders fit only on a stream, whose reserve counts no page tables for the edges (P-21). |
| `on_disk` | `build on disk` | A build whose working data does not fit. |

The edges are in memory when their bytes are no more than **M**, the memory that the
operating system could give the page cache beside the run: the least of what the machine and
a limit have available, less what the process's ledger holds for other calls, less the
plan's peak. What is available counts the page cache that the system can reclaim, once,
also the bytes of the edges that it already holds. Where the platform reports no memory
figure, the budget stands for that memory. The regime never changes the thread count.

`regime.read_mode` is how the operation reads the edges, chosen per run:

- `mapped`: in place, through the graph file's memory map or from memory. Every regime but
  `streamed` reads so.
- `buffered`: a stream through the page cache, which then serves the repeated passes and
  calls. A stream reads so unless one of the two cases of `direct` holds.
- `direct`: a stream around the page cache, on Linux only. Either the page cache can
  neither keep the edges nor holds them all already; or no buffered stream fits the budget
  on the fewest threads that the operation takes. The reserve of a buffered stream counts
  the page cache's index of the edges and that of a direct stream does not (P-21), so the
  smallest budget of a stream is the direct one's, whatever memory is free (ADR 0035,
  decision 7). The threads fall before a stream reads direct, so threads never fall as the
  budget grows. Where earlier calls on the graph left the index charged, direct needs no
  less, and the stream stays `buffered`.

Where direct reads are not possible, the stream is `buffered`, the reason says so, and its
smallest budget is larger by the index. A page cache whose content is not known (another
platform, a file of another user) counts as holding none. `regime.read_mode_reason` says
why in the words that the `reads` line prints, and `regime.read_mode_because` by its code:

| Reason | Code | When |
|---|---|---|
| `in place, through the graph file's memory map` | `map` | not streamed |
| `in place, from memory` | `memory` | a graph that was never written |
| `the page cache can keep the edges: 12 GB free` | `fits` | buffered: M is at least the edge bytes |
| `the page cache holds 2.1 GB of the edges` | `cached` | buffered: the page cache can keep the edges only with the bytes that it holds of them |
| `the free memory is not known` | `unknown` | buffered: the platform reports no memory figure |
| `the page cache cannot keep the edges: 1.2 GB free` | `too_small` | direct: M is less than the edge bytes |
| `the budget lacks 423 kB to read through the page cache` | `budget` | direct: the free memory does not ask for it, but the budget lacks these bytes, rounded up, of the buffered stream on the fewest threads |
| `this platform reads through the page cache` | `platform` | buffered in place of direct: macOS, Windows |
| `the graph file is on a file system held in memory` | `memory_backed` | buffered in place of direct: tmpfs, ramfs |
| `the file system refuses direct reads` | `refused` | buffered in place of direct: the direct open, or the direct read of one block, failed |
| `the graph file cannot be opened for direct reads` | `unopened` | buffered in place of direct: the file could not be opened again (on Linux through `/proc/self/fd`) |
| `forced` | `forced` | an expert override |

- **P-23** A run in the regime `mapped` whose edges are more than M reads its file again and
  again: the system drops the pages that it read, and the run asks for them once more. It is
  right and slow, so the plan says it before the work: in the `note` line (§ 3.4), in
  `regime.read_again` (§ 3.6) and in a warning (§ 6.2). While it runs, its line says how much
  was read (G-24).
  - *It says* what the run holds, the bytes of the edges that it reads, the bytes that are free
    for them, and how much more free memory holds them all. With that memory the run reads
    them once.
  - *How much more* is the bytes that are missing. Under the limit of a control group it is also
    an estimate of how far below this reading of the free memory the next one may be, so that the
    next plan finds nothing missing. Linux counts the memory of a group by processor: 222 pages
    for each one that is online, and at most the 16 MiB of the reserve of a process. That is
    3.6 MB on 4 processors with pages of 4 KiB, and 16.8 MB from 19 on. Measured: 0.5 MB apart
    on 4 processors, up to 2.8 MB on 32. The page cache's index of the file (P-21) is added to
    it. Whenever a byte is missing, the plan says so.
  - *It names no budget.* The pages of the file are not in the budget: they take what the
    machine or a limit leaves beside the run. A small budget with much free memory says
    nothing.
  - *The bytes in all* are there when the operation counts its passes over the lists of the
    file: the passes times the bytes of the edges, `at most` for a bound.
  - *It is not said* by a stream, whose plan says that it reads in passes; by a run that reads
    the edges once; on a system that reports no memory figure.

The facts of a run (`meta.run`, `docs/api-sketch.md` § 5.3) say how it read
(`read_mode`) and how many bytes its stream read (`bytes_read`).

`regime.resident_share` is the share of the edge bytes that a streamed operation holds in
memory across passes, from 0 to 1. It is 0 today. A share above 0, set after the first pass
from the rates measured in it, is `planned #435`: such a change happens only at a pass
boundary, never changes a result, and is listed in `measured.changes`.

- **P-6** The reason of a regime always carries its arithmetic: `the graph is 4.6× the
  memory budget`, `the graph fits the memory budget`, `the page cache can keep the graph:
  12 GB free` (M) or `the page cache holds the graph`. Below 1× on disk, it says the
  cause: `the graph is 0.1× the memory budget, and the state leaves 1.9 MB of it`, and for
  a build `…, and the rest of the build leaves 23.9 MB of it`. At the default budget of a
  system that reports no memory figure it is `the system reports no memory figure`. The
  ratio is `regime.working_bytes / budget.memory_bytes`, with one decimal.
  `working_bytes` is the graph as the operation must handle it: for an operation on a
  graph, the edge data that it reads (9.3 GB against 8.0 GB, `1.2×`); for a build, the
  records that it sorts, rows × bytes per record (1,830,402,118 rows × 20 bytes, 36.6 GB
  against 8.0 GB, `4.6×`).

### 3.3 Estimates, counts and what is measured

- **P-7** Every estimate is a triple, `value`, `low` and `high`, with a `basis`: `exact`
  (known: the three are equal), `sampled` (from a sample of the input) or `model` (counted
  from the registry's formulas and the file's statistics). The peak of a build that takes all of
  its memory budget has the basis `budget`. For peak memory `high` is a
  bound: the memory ledger refuses any reservation past it, so a run never exceeds it. For
  a sampled quantity, `[low, high]` is the range that the sample allows; an actual outside
  it is a defect to file, not a failed run.
- **P-8** In text, the form follows what is known:

  | What is known | Form | Example |
  |---|---|---|
  | exact | the number | `1,830,402,118 rows` |
  | a count from a sample | `~` and three significant digits | `~1.83 B rows` |
  | a size | two significant digits | `peak 5.9 GB`, `61 GB scratch` |
  | a peak that the run can pass | `about` and the size | `peak about 720 MB` |
  | passes, known or bounded | the number, or the bound | `2 passes`, `at most 101 passes` |
  | open-ended passes | the words of the operation | `a level at a time` |

- **P-9** When the operation ends, the actual figures are recorded next to the estimates:
  in the run facts of a result, in the `result` event (§ 4.6) and in the `--json` document.
  The relative error of each is `(actual − value) / actual`. When the actual is 0, the
  relative error is `0` if `value` is 0 too, else `null`, beside the absolute error
  `value − actual` in the quantity's unit. An estimate and its actual count the same
  memory: the most that the run's own budget held against what the plan counted for that
  budget, without the indexes of the open graph, what the session kept before the run and
  the memory outside the ledger (P-21). For a build, which has no bound before its cut
  (P-22), the estimate is the larger of what its budget held at the last cut and what the
  plan made there counts ahead.
- **P-19** No time is predicted. A plan, a dry run and `explain` before a run show no
  duration, and no field of the plan holds seconds. Time appears only as measured: the
  elapsed time of a phase, the rate and the time left within a running phase (§ 4.4), and
  after a run the `measured` part of the plan. Planners in production estimate memory, not
  time, and our own model of time was wrong by several times on graphs that it had not seen.
- **P-20** After a run, `explain` and the plan's `measured` part give the passes, the
  bytes read, the read rate, the compute time per byte, the fixed cost, the elapsed time,
  and every change made at a pass boundary with its pass. They say what the run did on this
  machine and forecast nothing for another. Nothing is kept between runs.

  | Figure | What it is |
  |---|---|
  | passes | The scans of the lists. A step of a frontier (a search, k-core) is not a pass. |
  | read rate | The bytes that the stream read over the wall time in which at least one of its readers waited for a read. |
  | compute per byte | The processor time, user and system, of the call's own threads, over the bytes read. Other work in the process is not counted. A processor time of 0 is below the clock's resolution, so none is given for it. |
  | elapsed | From when the call holds its graph, without the time in the user's progress function. A wait for another call on the same graph is not counted. |
  | fixed cost | The wall time from that moment to the first phase: the graph's parts opened, the plan made, the stream opened. |

  A figure that was not measured is null: a run in memory reads no bytes, so it has no read
  rate and no compute per byte. The counts behind them are in the run's facts
  (`meta.run.read_ns`, `cpu_ns`, `fixed_ns`, `bytes_read`).

### 3.4 Text form

The plan is at most four blocks, in this order, separated by one empty line.

1. **Headline.** The file's name in bold, its size, its rows or its nodes and edges.
2. **Summary**, only for an operation that reads an input (`ingest`, `eg.read`), and then
   always (P-3): of a text `header`; `ids`, `edges`, `columns`, and where they have something to
   say `nodes`, `numbers` and `comments`.
3. **Plan block**, when the operation is long, always these four lines: `machine`,
   `budget`, `plan`, `needs`.
4. **Then** the progress lines (§ 4) for a run, or the two lines `phases` and `result`
   and a closing sentence for a dry run.

<!-- block: ingest-plan -->
```console
$ everygraph ingest transfers.csv --source from --target to \
      --weight value --time block_time --memory 8GB
transfers.csv · 240 GB · ~1.83 B rows

  header    from, to, value, block_time, gas, nonce, input
  ids       text
  edges     directed (from the column names; to change: --undirected)
            duplicates kept as events · self-loops dropped
  columns   from → source · to → target · value → weight · block_time → time
            ignored: gas, nonce, input

  machine   16 cores · 61 GB RAM (16 GB free) · 1.4 TB free on disk
  budget    8.0 GB memory (--memory)
  plan      build on disk — the graph is 4.6× the memory budget
  needs     peak 8.0 GB · about 61 GB scratch · result about 9.3 GB
```

| Line | Content, in order | Variants |
|---|---|---|
| headline | name · size · rows | `~1.83 B rows` when the count is estimated from the sample; `no valid row` when none that was looked at is one. A Parquet file declares its rows, so they are exact. A folder or a pattern of them says how many files it has, with the size of all: `transfers · 366 Parquet files · 41 GB · 1,204,113,920 rows`. For a graph: name · size · nodes · edges |
| `header` | what the first line of a text was taken for | the names, `from, to, amount`, or `none: the first row is anna, bruno`. Where its words do not say which, a second line has the option for the opposite: `if this is a row: --header no`, `if this names the columns: --header yes`; with the two ends too where it needs them, and no line where the opposite gives no graph |
| `ids` | the kind of identifier | `integers`, `text`; `integers (10.0 is read as 10)`; `text (negative and above 2^63 - 1: no 64-bit integer type holds both)`; `text (00100 starts with a zero: as an integer it would be 100)`; `text (1,2,3 is one node, and no list of nodes)`. Where two types of node have two kinds, each: `user: integers; film: text` |
| `nodes` | `one set: user 1 and film 1 are the same node`, then `if they are two types of node: --node-types user,film` | only when two columns may be two types of node: the names of the columns are no known pair of a direction, and the identifiers are integers or text. Without a header `one set: 1 in column 1 and 1 in column 2 are the same node`; where the names of the columns cannot name a type, `--node-types NAME,NAME`. With two types `two types: user and film`; of a KONECT file that says so, `two types: left and right (the first line of the file says bip)`; of a header with two groups of identifiers, `two types: User and Film (from the column names)`. Where columns give the types of each row, `types of node from source_type and target_type`: their names are known once the rows are read, and the summary counts the nodes of each. No such line where the caller gave `--no-types`. With a table of nodes, the line is its rows, its name and the column of its identifiers: `68,310,442 rows of accounts.parquet · address → identifier`, then `ignored:` the rest |
| `edges` | direction · repeated edges · self-loops | the direction, when the caller did not say it, has its origin and the option for the opposite: `directed (from the column names; to change: --undirected)`, `undirected (nothing says a direction; to change: --directed)`, `directed (from the comment # Directed graph; to change: --undirected)`. Repeated edges: `duplicates kept as events`, `duplicates collapsed`, `duplicates summed`. `self-loops dropped` or `self-loops kept`. A second line when one does not fit |
| `columns` | each used column `name → role` · `ignored:` the rest | more than three ignored columns are counted: `ignored: 12 columns`. Without a header the names are `column 3`; a column with an empty name is `column 1 (it has no name)`, and one that is passed over for that says as what: `column 1 (it numbers the rows)`, `column 1 (it names the rows)`, `column 2 (it has no value)`. One that has an arrow in each value has it too, since the edges may be there: `column 3 (each value has ->)`. A time that is a number has its unit, `when → time (milliseconds)`, or `when → time (whole numbers, as written; a unit: --time-unit ms)`. As many as fit on a line, the next under the first. Then `to choose: --source NAME --target NAME`, when the names of a header are no known pair (`docs/spec/graph-semantics.md` § 2.2), neither end was asked for, and a column with a name is left |
| `numbers` | how the numbers of the weight are written | only when a program does not write them so: `1.234,56 € is 1234.56 · € is left out` |
| `comments` | `4 lines at the head, the first: ` and the start of that line, cut with `…` | only when lines at the head were passed over; a second line, `if they are rows: --no-comments`, when one of them has as many fields as the first row and no blank after its `#` or `%` |
| `machine` | physical cores · memory installed (free) · free disk where the output goes | with the scratch on another disk, `1.4 TB free for scratch, 220 GB free for the output`. A figure that the platform does not report is left out, never shown as 0 |
| `budget` | size `memory` (where it came from) | `(default)`, `(--memory)`, `(memory=)`, `(EVERYGRAPH_MEMORY)`, `(set when the graph was opened)`. A second line, aligned with the value: `more than the 16 GB free now: the system may swap` (P-17); `the smallest that fits: the system reports no memory figure`, for an ingest `what it is found to need: the system reports no memory figure`; `the 30 MB free now is less than the process's reserve` (P-11) |
| `threads` | `12 of 16 · all 16 need 118 MB` | only when an ingest takes fewer than asked for (P-14) |
| `plan` | regime `—` reason | § 3.2 |
| `needs` | `peak` memory · scratch · `result` size; never a time (P-19) | of a build `peak about 720 MB` where it takes less than its budget, as far as its sample shows, and always `about 61 GB scratch` and `result about 9.3 GB`; of a compressed input, which a plan does not read, with a second line, `a guess until the input is decompressed`, and once its plain copy is written the line again, with what a sample of that shows; `no scratch` when none; `result 1.7 GB in transfers.eg` when the graph file keeps the result; `result 1.7 GB, not kept` when it cannot (P-5) |

In Python an option is spelled as an argument: `time_unit="ms"`, `source="NAME"`,
`comments=False`. The label of the origin names where the budget came from, not the rule
that made it, so it stays true when the rule changes. A line past 80 columns breaks after
a `,` or a `;` and goes on under its value.

- **P-10** The summary states rules and estimates, never a count that needs the whole
  file (N-1). Exact counts of what was dropped are in the result block (§ 4.4).
- **P-11** The default memory budget is the smallest of three figures, read when the call
  starts. The budget is the process's: every graph and every call share it, and a call's
  default is at most what the other graphs and calls leave. So a default is never above
  what is free now. This is the one setting that a user may give.
  - *The share:* four fifths of the memory that the process may use (the limit of the
    container or the job if one is set, else the physical memory). It decides only when
    more than this share and 1 GiB is available.
  - *The room of the other programs:* what the machine has available, less 1 GiB, or less
    half of it when that is smaller. On Windows what is available is at most the commit
    charge left. A system swaps the memory of other programs before nothing is available:
    macOS with about 0.8 GB left, Windows with 0.4 GB, Linux with 0.3 GB (ADR 0031).
  - *The limit:* what the limit of the container or the job leaves. Nothing comes off it: the
    peak of a plan has its reserve already (P-21). A program in the same limit that then grows
    by more than that needs room that only a budget can leave (ADR 0031).
  - *Too little free.* When less than the reserve is free, the default is 0, and both the
    `budget` line and the refusal say why: `info needs 20.6 MB on 1 thread: … The default
    budget is 0 B: the 17 MB free now is less than the process's reserve.` The document has
    the free memory in `cause.free_bytes`.
  - *The least that a way offers.* A budget that is only a lower bound is offered from 100
    MB, with `at least this; the whole run may need more`. On a machine with less, it is the
    reserve of the process and one thread (`--memory 19MB`), and below that the way is
    `a machine with at least 100 MB of memory`.
  - *The opening of an input*, its header, its footer or its sample, comes before the plan of
    the read, and is refused as one: `ingest needs at least 57.4 MB to open its input: …`, with
    `cause.named` as `input`, `smallest_budget_bytes` null, and the way `at least this; opening
    the input may need more`: the figure is for what was read of the input until then.
  - *The opening of a graph* is refused before any of its pieces is read, for all of them
    together: `pagerank needs at least 20.8 MB to open the graph: …`. The run is planned once
    its graph is open, so `cause.named` is `opening` and `smallest_budget_bytes` is null. The
    way has what the run needs too, as the statistics of the file tell it before it is open:
    `opens the graph; the run needs about this`. A run that counts what it needs has two:
    `opens the graph; about enough for the run`, and the least, `opens the graph; the run may
    need more`. That is also the way of a file without statistics, with what the opening needs,
    and of a graph whose identifiers are text: how long the longest one is, only the open graph
    tells. A call that the graph cannot do, whatever the budget, is told that and no budget.
    In Python the nodes that a call is given come before its plan, on an open graph: `degrees()
    needs at least 23.0 MB for the nodes that it was given: …`, `cause.named` `nodes`, with the
    way `holds the nodes; the run may need more`.
  - *A table that Python writes* takes what its file is written from before the first row, in the
    budget that its graph was opened with, and is refused once, with the smallest that works.
  - *Commands that run no operation.* `info`, `export` and `verify` work on one thread, and
    what they hold is known before their work: their refusal names the smallest budget that
    works. An `export` that cannot open its graph is refused as a run is. What a check of `verify` cannot hold beside is in its report (`unchecked`).
    A command that takes no `--memory` (`info`, `verify`) is offered the variable:
    `EVERYGRAPH_MEMORY=21MB`.
  - *No memory figure.* Linux, macOS and Windows report these figures. On a system that
    reports none, the default is the smallest budget that fits the plan on its threads, the
    `budget` line says so, and a graph file's edges stay on disk. `ingest` finds what it needs
    as it goes: at each checkpoint it takes the least that all its threads need from there, so
    no budget refuses it. `eg.read` asks for a budget there, and `info`, `export` and `verify`
    take no limit.
- **P-21** The budget bounds the process, and the ledger gets the budget less a
  **reserve** for the memory that no ledger counts. A plan's `peak` and its smallest
  budget include the reserve, so a run at its smallest budget fits under a hard limit equal
  to the budget (Linux `MemoryMax`). The reserve of a call on `t` threads that holds `m`
  bytes of files through the system and `l` bytes in its ledger is
  `16 MiB + t × 2 MiB + (m + l) / 511 + m / 435`:

  | Term | What it is for |
  |---|---|
  | 16 MiB | The process: the runtime's data, the main thread's stack, the allocator's first arena, the kernel's memory for the process. A process holds it once, whatever number of calls it makes at a time. |
  | 2 MiB a thread | The touched pages of its stack, its kernel stack, and the heap that it holds beyond the ledger. |
  | `(m + l) / 511` | Page tables, at the most: 8 bytes for each 4 KiB page of a mapped file and of the ledger's memory, and the levels above. |
  | `m / 435` | The page cache's index, at the most. On Linux the page cache keeps a node of 592 bytes for each 64 pages of a file, charged to the control group that read them first, and the charge can stay when the kernel drops the pages. Without this term a run on a file of 10.7 GB was killed at the smallest budget of its plan. |

  - *What `m` is* (ADR 0035, decision 3). For the page tables, the bytes of files that the
    plan maps; for the index, the bytes that it reads through the page cache, mapped or
    buffered. What a plan reads direct counts in neither. A streamed plan reads the edges by
    position, so its page tables count the rest of the file alone. A graph that was never
    written counts in the page tables alone. In a process that keeps a graph open, a plan
    counts at least what the earlier calls on that graph left held, so its smallest budget
    can be larger there than in a new process.
    A build maps only the dictionary of its identifiers: the ledger holds its page tables with
    it, and its index has no term, because the kernel drops it under a limit.
  - *What `m` misses.* The index of a file that the same process read under an earlier open;
    what an export or a query read through the map outside a call. A direct stream on a file
    system that takes a direct open and serves it through the page cache: ext4 with
    `data=journal`, fs-verity, inline data, or fscrypt without inline encryption; btrfs for
    compressed extents; f2fs for compressed, verity or inline-data files and fscrypt without
    inline encryption.
  - *What gets no term.* Everything else that the system holds for the process: the fixed part
    is its margin. A kind of the kernel's memory gets a term only when it grows with the data
    and has killed a run under a hard limit (ADR 0035, decision 2).
  - *The heap beyond the ledger is counted.* The command and the Python module have one
    allocator (`everygraph_io::Heap`, ADR 0031). The most that it held beyond what the ledger
    allows is the run fact `untracked_peak_bytes`, net of what was reserved and not
    allocated. The no-OOM suite fails a run where it passes `16 MiB + t × 2 MiB`.
  - *Blocks and writes.* The ledger also counts the freed blocks that are kept for reuse, and
    the bytes written to files and not yet on the drive, which Linux charges to the limit: a
    write past the room beside the ledger waits until the drive has some. A writeback that
    fails fails every later write of its file, so no output is renamed as durable without its
    pages.
  - *One process, many calls.* The ledger holds the 16 MiB once. Each call claims the rest of
    its reserve while it runs. In Python the budget is the engine's: what the host program
    allocates itself is not counted.

  **What holds, and where it is verified** (ADR 0035). The promise is two statements.
  - *Everywhere:* the engine's own memory stays within the budget less the reserve, and a
    refusal names a budget that works, the smallest one where it is known. Tests of the
    counting allocator check it on every platform.
  - *On the systems of this table:* the process, as the system counts it, stays within the
    budget.

  | System | What holds for the process | Kind | Evidence (exploratory; rows in `3ee50142d:bench/results/matrix/exploratory/`) |
  |---|---|---|---|
  | Linux on x86-64, kernel 6.12, cgroup v2, pages of 4 KiB, ext4; the process alone in a control group whose hard limit is the budget | No OOM kill at a budget that a plan names | enforced | The no-OOM suite (`crates/everygraph-memtest/tests/cgroup.rs`); 10 graphs on 1 to 16 threads, `20261201T095800Z-runner-reserve-host-linux-x86_64`; com-friendster, a file of 10.7 GB read cold, `20261209T124652Z-stream-smallest-linux-x86_64` |
  | Linux on the GitHub runners `ubuntu-24.04` (x86-64) and `ubuntu-24.04-arm`, kernel 7.0, cgroup v2, pages of 4 KiB; the same limit | The same | enforced | 10 small graphs on 1 to 4 threads, no file read cold: `20261201T103000Z-runner-reserve-ubuntu-24.04` and `-ubuntu-24.04-arm` |
  | Windows Server 2025 (`windows-latest`); a job object whose memory limit is the budget | The peak commit charge within the budget, and no commit refused | enforced, in the matrix | 10 small graphs on 1 to 4 threads: `20261201T103000Z-runner-reserve-windows-latest` |
  | macOS on arm64, Darwin 25.6, pages of 16 KiB (`macos-latest`) | The peak footprint within the budget; nothing enforces it | measured | 3 small graphs on 1 and 3 threads: `20261206T152248Z-runner-footprint-macos-latest`. The footprint beyond the ledger, 2 to 22 MiB, has no known cause (#1227) |
  | Any other Linux system under a hard limit: another kernel, file system or page size, cgroup v1 | The same reserve. A monitor that stops a run which holds more than its reserve outside the ledger, with a refusal that names a budget, is `planned #1226` | watched | None; rows for more systems are #866 |
  | A control group or a job shared with other processes; the engine inside Python or another program; a system that reports no memory figure | Nothing about the process: the first statement alone | the engine only | — |

  A system enters an enforced or a measured row only by a green run of the validation
  matrix on it: no kill, no peak above its budget and, on an enforced row, every run under
  its tight limit complete. A run's record names its system (`meta.run.system`), and the
  matrix report names the row that each machine's cells belong to (`[[system]]` of
  `bench/matrix.toml`). What no row covers is the list of ADR 0035, decision 10.

A dry run prints the same blocks, then what would happen instead of doing it, all on
standard output (§ 2.1):

```console
$ everygraph ingest transfers.csv --source from --target to \
      --weight value --time block_time --memory 8GB --dry-run
transfers.csv · 240 GB · ~1.83 B rows

  header    from, to, value, block_time, gas, nonce, input
  ids       text
  edges     directed (from the column names; to change: --undirected)
            duplicates kept as events · self-loops dropped
  columns   from → source · to → target · value → weight · block_time → time
            ignored: gas, nonce, input

  machine   16 cores · 61 GB RAM (16 GB free) · 1.4 TB free on disk
  budget    8.0 GB memory (--memory)
  plan      build on disk — the graph is 4.6× the memory budget
  needs     peak 8.0 GB · about 61 GB scratch · result about 9.3 GB

  phases    reading → identifiers → building → checking
  result    transfers.eg

Dry run: nothing was written.
  to run it: the same command without --dry-run
```

The line is left out when the plan does not fit, for the command would be refused.
In Python the last line reads `to run it: the same call without dry_run=True`. The `peak`
of a build is one of two figures. Where its largest stage, as the sample shows it, takes less than
the budget, the line says that stage, `peak about 720 MB`: before its cut a build has no bound
(P-22), so the run can pass it, but never the budget, which is the `high` of the estimate. Where
the build takes all of its budget, the line says the budget, with no `about`. In the document
`basis` says which of the two it is: `budget`, or else `sampled` or `model`.

An operation on a graph has no summary block:

```console
$ everygraph run components transfers.eg --memory 8GB
transfers.eg · 9.3 GB · 212,418,907 nodes · 1,830,397,917 edges

  machine   16 cores · 61 GB RAM (16 GB free) · 1.4 TB free on disk
  budget    8.0 GB memory (--memory)
  plan      edges on disk, read in passes — the graph is 1.2× the memory budget
  needs     peak 2.9 GB · no scratch · result 1.7 GB in transfers.eg
```

The plan of an operation on a graph, **asked for on its own** (`g.explain("components")` or
`dry_run=True` in Python, `explain` or `--dry-run` on the command line), is a table of
steps and stages. It is the same text on both surfaces, except that the origin of the
budget and the ways forward of a refusal are spelled as each surface takes them, and that
the command line ends with the dry-run notice:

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
  and the weight column that is read, the default one too (`— weighted by value`). Past
  80 columns it breaks after a comma and goes on at column 3.
- `fits` gives the peak against the budget and where the budget came from: `(default)`,
  `(memory=)`, `(--memory)`, `(EVERYGRAPH_MEMORY)`, or in Python `(eg.open)` or
  `(eg.read)`. A refused plan says `no — needs 238 MB, the budget is 100 MB` and has no
  `plan` line; the ways forward follow. A plan without a bound says `peak at least 41.1 MB
  of 6.9 GB budget (default): no bound`.
- `plan` gives the regime and its reason (P-6), or `forced` when the caller forced it.
- `note` follows for what the run will not do as its user may expect, one for each: the file
  is read again (P-23), the result is not kept (P-5). They are the warnings of the run, in one
  sentence each: `g.eg does not fit in memory beside this run: it is read many times;
  with 515 MB more free, once`. Where the passes are known, `…: it is read 12 times, 7.7 GB;
  with …`, or for a bound `…: it is read up to 52 times, 33 GB at most; with …`.
- `known` follows when a result that the file keeps gives a count of the graph:
  `largest component 1,957,027 nodes (99.58%), from components()`.
- The step table's columns are as wide as their longest entry, two spaces apart. A row past
  80 columns puts its work on the next line, under the step.
- `stages` lists every stage of the run in order with its figure, and marks the largest
  `at its peak`. Under each stage but the opening are its holders, by the names of the
  registry: the count behind a figure that is one count times a size (`16 × 16.2 MB`), `≤`
  before a bound with no known least, `least … most` for a range, and last the reserve of
  P-21. Every figure ends at one column, also in ASCII. A holder of no bound says `no
  bound`, and its stage `at least 41.1 MB`.
- `why` gives the state as `nodes × bytes`, or, where the state grows with the entries or
  the threads, `2.5 GB of state, counted per holder above`.
- `reads` gives the read mode and its reason (§ 3.2). `threads` gives the threads and, by
  phase, whether reads are advised ahead.
- Two details are `planned #1027`: `it reads no edges` for a call that uses only what the
  session keeps (today it says that edges of 0 B fit), and `up to N more if the budget has
  room` for a holder that takes the room there is without scratch.

A plan that is decided after counting (P-22) says what counting holds and what it counts,
then the most after; the holder counted first says so. One with more counts ends with
`…: decided once it is counted, and again at the next quotient graphs`:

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

After the operation has run on this graph, `explain` adds what was measured (P-20). The
lines above it are unchanged:

```text
  measured 14 passes · 130 GB read at 1.9 GB/s · 0.4 core-s per GB
           core-s per GB: processor seconds for each GB read
  elapsed  2 min 6 s
```

A line `changes  from pass 2, kept 2.1 GB of the edges in memory, not re-read` comes with
the changes at a pass boundary: `planned #435`.

- **P-12** When something already computed will be reused, the plan says so in place of the
  work: the phase is listed with `kept` (§ 4.3) and its counted work is zero.

### 3.5 Refusal

A refusal is a plan with `fits = false`. Its last line says that nothing happened to the
user's files.

- **P-22** A refusal for memory comes at one of two points: **before any work**, when what
  the plan holds until its first checkpoint does not fit the budget (P-5), or **at a
  checkpoint**, when that fits but what it counted there does not. A checkpoint is a point of
  the run where the planner computes the plan again from counts measured so far: the end of a
  counting pass, ingest's cut (where it has counted the input), a boundary between passes. It
  is not a point of resumption (§ 5.1). It exists because some sizes are known only after
  reading, and a refusal on the upper bound would refuse runs that fit (ADR 0031).

  Until its next checkpoint a run holds every holder at its upper bound, except those that a
  count ahead decides, at their least. An operation without a checkpoint holds its upper bound
  from the start, so its plan refuses it only before any work. An operation may count more than
  once: `communities` counts its first quotient graph (the graph whose nodes are the
  communities), and later its second, which is at most as large as the first. At each count
  the run has two figures, **what it needs at least**, until the next count, and **what is
  enough**, whatever that count finds. At the last count they are one, and exact. The budget
  decides:

  | At a count, the budget holds | The run |
  |---|---|
  | what is enough | goes on, and holds the plan of what it counted; the rest of its budget is free for other calls |
  | what it needs at least, not what is enough | goes on, and says so at once: the warning `memory-open` (§ 6.2) |
  | neither as it runs, but either on fewer threads or without what its session keeps beside it | begins again in that, and says so: the warning `begins-again` (§ 6.2). Its phase is not told twice, and its time counts both |
  | neither | is refused |

  A budget that holds what is enough only on fewer threads is enough: the run goes on and says
  nothing, and the next count may begin it again on them. A run that begins again counts again,
  and says `memory-open` and `read-again` once in all. It begins again on the same threads only
  where the statistics of the graph file say less than its lists hold: a run that goes to its
  first count keeps nothing beside it by its plan.

  A refusal of a run that has a count ahead:
  - says **both figures**, and never calls the second the smallest budget that works, for a
    smaller one may do: `communities needs at least 31 GB, by what it has counted so
    far. The size of the next quotient graphs is known only late in the run. The budget is
    24 GB.`
    Before any work it is `communities needs at least 372 MB on 16 threads to count its first
    quotient graph: … Once it is counted, it needs at most 4.3 GB.`;
  - offers first the way that is enough, for who copies it comes to the end: `enough for
    sure`, or at a count `enough, whatever the size of the next quotient graphs`. What is
    enough is enough for the whole run, however many counts are left. Then the least: `at least
    this; it may be refused again once it has counted`, or `… at the next quotient graphs`.
    When what is enough is more than the machine has, the other way stands alone;
  - has `smallest_budget_bytes` null: no run knows it yet. `needs_bytes` is the least and
    `cause.at_most_bytes` what is enough; at a count, `cause.named` is `first_count`.

  **A call that is not deterministic** (`communities --fast`) counts otherwise at every run, so
  what one run counted binds no other. A refusal of it at any count:
  - says what this run needed, and what is enough for any, which is what its plan said before
    the first count: `communities needs 605 MB in this run. What it counts changes from run to
    run, and 1.9 GB is enough for any. The budget is 600 MB.`, or while a count is ahead
    `communities needs at least 440 MB in this run, by what it has counted so far. …`;
  - has the ways `enough for sure` and `at least this; it may be refused again once it has
    counted`, never the smallest budget: `smallest_budget_bytes` is null and `cause.named` is
    `this_run`.

  When such a run begins again it counts anew, so it holds its whole budget until it has, and
  says `memory-open` where that is less than what is enough for any.

  A refusal at a checkpoint:
  - is the same error document as a refusal before any work (`InsufficientBudget`, § 6.1),
    with `when` set to `checkpoint` and `step` naming the step that would have gone past
    the budget;
  - names, at the last count of a deterministic call, the **exact** smallest budget, computed
    from the measured counts, for a plan that has a bound (an ingest, below, counts in two
    steps);
  - leaves the graph file unchanged, writes no output file (`changed` is `false`), and gives
    back every reservation that it made, also what it built to keep for later calls;
  - has the text form of the refusals below, after the progress lines already printed: the
    headline `Not enough memory to go on.`, the sentence `triangles needs 7.8 GB, now
    counted exactly. The budget is 7.0 GB.`, the way `the smallest budget that works for
    this graph`, beside it the budget for all the threads when that rounds to another
    value, and the last line `Nothing was changed.` (`Nothing was written.` for an ingest).

  An ingest has two checkpoints before it writes any output, and may be refused at each of them,
  once at most. With types of node it comes to the first once for each type. At the first it is
  refused only for what it has counted: what it holds until its cut, with the identifiers and the
  rows that it read. The lists are not counted yet, so what follows the cut refuses nothing there:
  it is a part of what is enough, with one list as long as the rows can make it. `cause.named`
  (§ 6.1) and the words say what the named budget promises:

  | Checkpoint | `cause.named` | The sentence | The budget named |
  |---|---|---|---|
  | its identifiers are read: it knows its nodes | `identifiers` | `ingest needs at least 34 MB, now its identifiers are read. The size of the largest lists is known only after them. The budget is 28 MB.` | both figures, as above: `enough, whatever the size of the largest lists` completes, and `at least this; it may be refused again at the largest lists` reaches the cut. While a type of node is still to be read nothing is known to be enough, and the least alone is named: `… again at the next type of node`. Its sentence is then `Those of the next type of node are read after them.` |
  | its cut: it knows the length of each list | `exact` | `ingest needs 55 MB, now counted exactly. The budget is 34 MB.` | completes: `smallest_budget_bytes` is it |

  Where the ingest stores an in-adjacency, its cut has counted the lists of both directions,
  and its budget is exact too. Only with repeated edges made one (`--duplicates collapse` or
  `sum`) are the in-lists shorter than the rows that it counted: the cut then names the least of
  its out-adjacency (`out_adjacency`), and the in-adjacency has a cut of its own, which names
  the exact budget. A run that goes on after a refusal uses again the plain copy and the finished
  phases (C-8). With the scratch held in memory (P-18) no sample bounds what the read
  writes there, so an ingest may also be refused in the middle of its read. It then says why no
  budget is named (`ingest keeps its scratch in memory, and at this point it needs at least 31.2
  MB. What the rest of the input adds is not known.`), and its way forward is a disk
  (`--temp-dir DIR`).

  *A reservation past the plan.* When the file's statistics do not match its data, the
  operation has no bound, or its plan counts too little, the ledger refuses the reservation
  (P-7) and the run ends with the same document, `when` set to `checkpoint`: `step` is the
  operation, `needs_bytes` what the run held plus what it asked for, and
  `smallest_budget_bytes` null. The text compares what the run held with what its plan counted.
  It names the statistics, and offers `verify --deep`, only where a list of the file is longer
  than they say; else the plan is wrong, and the way forward is a report to us. For a plan
  without a bound there is nothing to compare, and the sentence stops after the first figure.
  At a checkpoint such a run gives back what it does not need only when the count bounds all
  that it holds; else it keeps its whole budget to its end (ADR 0032, "A holder without a
  bound"):

```console
✗ Not enough memory to go on.

  kcore needs at least 300 MB, more than its plan counted (271 MB): the graph's
  statistics do not match its data. The budget is 300 MB.

  Ways forward:
    --memory 310MB          at least this; the whole run may need more
    everygraph verify web.eg --deep  checks the statistics against the data

Nothing was changed.
```

  *Memory that the system does not give.* Within its budget a run can still be refused by the
  system: other programs took the memory, or a limit of the process is below the budget. The
  document is the same, with the bytes that the run asked for in `needs_bytes`:

```console
✗ Not enough memory to go on.

  pagerank asked for 1.2 GB for scores, within its budget of 8.0 GB, and the
  system did not give it.

  Ways forward:
    free some memory, or give a smaller budget

Nothing was changed.
```

  *A compressed input.* Its read is planned on a guess of its plain text. When the plain copy
  is written, the build is planned again on a sample of the copy, and a refusal there is at
  a checkpoint. A dry run does not decompress its input, and says that its plan is only a
  guess. When the copy holds more bytes than the guess, or more rows, the refusal says so
  first; else it begins with `on the plain copy of edges.csv.gz, which holds 680 kB,`.
  `cause.copy` has the input, the copy's `bytes` and `rows`, and those guessed:

```text
InsufficientBudget: read() cannot go on: the plain copy of edges.csv.gz holds
1.2 GB, more than the 400 MB its plan guessed, so it needs 31.8 MB on 1 thread:
8.2 MB for the text blocks in flight, 14.1 MB for the memory outside the ledger
and 9.5 MB for the rest; the budget is 28.0 MB.
```

  The copy is written in the budget of the first plan and is kept (C-8): the same command
  with a larger budget does not write it again. A zstd input of several frames may have a
  later one with a larger window; the copy is then refused where that frame starts, and the
  budget named takes the copy past it, with `at least this`, for a later frame may ask for
  more.

- **P-13** A refusal for memory states: the step; what it needs in all, on the threads that
  it would take; its parts, either the state with its arithmetic (count × bytes each) or,
  where the state grows with the entries or the threads, its two largest holders; the
  budget; what stays on disk regardless; the smallest budget that would work, or where that
  is not known yet, one that is enough and the least to try (P-22); and every other way
  forward that the engine knows.

  *What the other calls of a process hold.* The open graphs and the calls of a Python process
  share its budget. When a call is refused for what they leave it, not for a budget of its own,
  the refusal says both, and waiting is the first way. A budget given to a call goes above that
  of the process, so the second is what the call needs beside what the others hold, on a machine
  that has it:

```text
InsufficientBudget: read() needs at least 19.0 MB to open its input: 65.5 kB for
the first rows of the input and 18.9 MB for the memory outside the ledger;
16.8 MB are left for it. Other graphs and calls of this process hold 133 MB of
its budget of 150 MB.

  Ways forward:
    run it again when another call has ended, or with fewer graphs open
    eg.read("e.csv", memory="160MB")  at least this;
                                      opening the input may need more
```

- **P-14** The smallest budget is what the plan needs on one thread, rounded **up** to a
  value that can be typed: two significant digits at every size (`2.9MB`, `110MB`, `84GB`),
  so it is at most a tenth above the need. The exact figure is in the machine-readable form.
  When the budget for all the threads that the call would take rounds to another value, and
  the machine has it, the refusal names both:

```console
  Ways forward:
    --memory 150MB          the smallest budget that works (1 thread)
    --memory 240MB          the budget for all 16 threads
```

  Neither asks anything of the threads: `--threads` is the most to take. An ingest takes the
  most that its budget holds, before any work and again at each checkpoint, and is refused
  only when the budget does not hold one. When it takes fewer than asked for, its plan and
  one line under its result say so, with what all of them need. That figure holds them all.
  It is not called the smallest: at a checkpoint of an ingest it can be 0.1 % above it, and
  more where something is not counted yet. The first is the `threads` line of the plan
  block, the second:

```text
  ran on 12 of 16 threads: all 16 need 118 MB
```

  The same two lines for a run on a graph are `planned #1027`. An ingest that knows only the
  least of its stages says so in the note: `the least it needs (1 thread); the per-node state
  needs more, by the input`.

- **P-15** A way forward is listed only if it would work. An option that the operation does
  not have, or a lighter variant that does not exist for it, is not offered: community
  detection has none, so its refusal offers a budget only. When the smallest budget is more
  than the machine's memory in all, the refusal says so in plain words and offers no
  `--memory` line.

```console
$ everygraph run communities com-orkut.eg --memory 300MB
✗ Not enough memory for this step.

  communities needs at least 372 MB on 16 threads to count its first quotient
  graph: 299 MB for per-node state (3,072,441 nodes × 97 bytes), and 73.5 MB for
  buffers and the graph's indexes. Once it is counted, it needs at most 4.3 GB.
  The budget is 300 MB. The edges stay on disk either way.

  Ways forward:
    --memory 4.3GB          enough for sure
    --memory 340MB          at least this;
                            it may be refused again once it has counted

Nothing was changed.
```

When no budget on this machine is enough (2.6 × 10⁹ nodes × 32 bytes = 83.2 GB, and 500 MB
of buffers, round up to 84 GB, more than 61 GB):

```console
$ everygraph run pagerank web.eg --memory 8GB
✗ Not enough memory for this step.

  pagerank needs 83.7 GB on 16 threads: 83.2 GB for per-node state
  (2,600,000,000 nodes × 32 bytes), and 500 MB for buffers and the graph's
  indexes. The budget is 8.0 GB, and this machine has 61 GB of memory in all, so
  no budget on it is enough. The edges stay on disk either way.

  Ways forward:
    a machine with at least 84 GB of memory

Nothing was changed.
```

When the scratch is held in memory (P-18), here in `/dev/shm`:

```console
$ everygraph ingest edges.txt --memory 60MB --temp-dir /dev/shm
✗ Not enough memory for this step.

  ingest needs 197 MB on 16 threads: 85.3 MB for the text blocks in flight,
  48.1 MB for the spill files held in memory, 50.6 MB for the memory outside the
  ledger and 12.6 MB for the rest. The budget is 60.0 MB.

  Ways forward:
    --temp-dir DIR          scratch on a disk, not in memory
    --memory 92MB           the least it needs (1 thread);
                            the per-node state needs more, by the input
    --memory 200MB          the least for all 16 threads

Nothing was written.
```

A budget larger than the machine (P-16) is a usage error, before any plan:

```console
$ everygraph run communities transfers.eg --memory 80GB
✗ The memory budget is more than this machine has.

  --memory 80GB asks for 80.0 GB; this machine has 61 GB of memory in all.

  Ways forward:
    --memory 16GB           what is free now
    leave out --memory      the default: 15.9 GB now

Nothing was changed.
```

When the budget came from `EVERYGRAPH_MEMORY`, the ways change the variable, on the command
line and in Python alike:

```console
$ EVERYGRAPH_MEMORY=80GB everygraph run pagerank web.eg
✗ The memory budget is more than this machine has.

  EVERYGRAPH_MEMORY=80GB asks for 80.0 GB; this machine has 61 GB of memory in
  all.

  Ways forward:
    EVERYGRAPH_MEMORY=16GB  what is free now
    leave out EVERYGRAPH_MEMORY  the default: 15.9 GB now

Nothing was changed.
```

In Python the same refusal is an exception (§ 6.1). With `--dry-run`, `dry_run=True` or
`explain`, a plan that does not fit is *returned*, not raised: the refusal is its content,
and the command exits with status 4.

### 3.6 Machine-readable form

`Plan.to_dict()` in Python, the `plan` event (§ 4.6) and the standard output of
`--dry-run --json` are the same document. A refusal inside a plan is the error document of
§ 6.1, by reference: there is one definition of it.

**Compatibility.** Every document carries `schema`. These rules hold for all the schemas of
this contract (plan, error, event, stop, file) and for the result document of
`docs/api-sketch.md` § 5.3:

- Within version 1 a later release may **add an optional key**. It never removes or renames
  a key, never changes a key's type or meaning, never makes an optional key required, and
  never adds a value to an enumeration. Any of those increments `schema`.
- A **reader of version 1** must tolerate keys that it does not know, at any depth. It may
  rely on every required key being present with its stated type, and on every enumeration
  being complete.
- The schemas below are **closed** wherever this document fixes the keys, so the engine's own
  tests catch a misspelt key. They describe what one release writes: a reader that checks a
  document of a newer release drops the closing keyword first. The open places are
  `parameters`, `arithmetic`, `counts` and `dropped`, and `summary`, `meta` and the rows in
  the result document.

```json
{
  "$schema": "https://json-schema.org/draft/2020-12/schema",
  "$id": "urn:everygraph:schema:plan:1",
  "title": "Everygraph plan, version 1",
  "type": "object",
  "additionalProperties": false,
  "required": ["schema", "operation"],
  "anyOf": [
    {
      "required": [
        "parameters", "machine", "budget", "regime", "holders", "phases",
        "estimate", "scratch", "output", "fits", "refusal"
      ]
    },
    {"required": ["graph", "map"]}
  ],
  "properties": {
    "schema": {"const": 1},
    "operation": {"type": "string"},
    "map": {
      "type": "object",
      "additionalProperties": false,
      "required": [
        "planned", "kept", "to_run", "can_keep", "grows_bytes", "weight",
        "groups"
      ],
      "properties": {
        "planned": {"type": ["string", "null"]},
        "kept": {"type": "array", "items": {"type": "string"}},
        "to_run": {"type": "array", "items": {"type": "string"}},
        "can_keep": {"type": "boolean"},
        "grows_bytes": {"type": "integer", "minimum": 0},
        "weight": {"type": "string"},
        "groups": {"type": "string"}
      }
    },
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
      "required": ["bytes", "per_node"],
      "properties": {
        "bytes": {"$ref": "#/$defs/count"},
        "per_node": {"type": "boolean"}
      }
    },
    "checkpoint": {
      "type": "object",
      "additionalProperties": false,
      "required": ["counts"],
      "properties": {
        "counts": {"type": "string"},
        "then": {"type": "string"}
      }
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
        "free_bytes": {"type": ["integer", "null"], "minimum": 0},
        "on_output_disk": {"type": "boolean"}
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
    "reading_note": {
      "type": ["object", "null"],
      "additionalProperties": false,
      "required": ["code", "message", "why", "ways_forward", "continuing"],
      "properties": {
        "code": {"const": "row-numbers"},
        "message": {"type": "string"},
        "why": {"type": ["string", "null"]},
        "ways_forward": {
          "type": "array",
          "items": {"$ref": "urn:everygraph:schema:error:1#/$defs/way"}
        },
        "continuing": {"type": ["string", "null"]}
      }
    },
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
        "basis": {"enum": ["exact", "sampled", "model", "budget"]}
      }
    },
    "input": {
      "type": "object",
      "additionalProperties": false,
      "required": ["path", "bytes", "format", "rows"],
      "properties": {
        "path": {"type": "string"},
        "bytes": {"$ref": "#/$defs/count"},
        "format": {"enum": ["text", "parquet"]},
        "compression": {"enum": ["none", "gzip", "zstd"]},
        "rows": {"$ref": "#/$defs/estimate"},
        "files": {"$ref": "#/$defs/count"},
        "nodes": {
          "type": "object",
          "additionalProperties": false,
          "required": ["path", "rows", "column"],
          "properties": {
            "path": {"type": "string"},
            "rows": {"$ref": "#/$defs/count"},
            "column": {"type": "string"}
          }
        }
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
      "required": [
        "header", "ids", "edges", "nodes", "columns", "numbers", "comments"
      ],
      "properties": {
        "header": {
          "type": ["object", "null"],
          "additionalProperties": false,
          "required": ["names", "first_row", "from", "note"],
          "properties": {
            "names": {"type": ["array", "null"], "items": {"type": "string"}},
            "first_row": {"type": ["string", "null"]},
            "from": {"enum": ["caller", "words", "guess"]},
            "note": {"$ref": "#/$defs/reading_note"}
          }
        },
        "numbers": {
          "type": ["object", "null"],
          "additionalProperties": false,
          "required": ["decimal", "currency"],
          "properties": {
            "decimal": {"enum": [".", ",", null]},
            "currency": {"type": ["string", "null"]}
          }
        },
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
          "required": ["types", "types_from", "columns"],
          "properties": {
            "types": {
              "type": ["array", "null"],
              "items": {
                "type": "string",
                "pattern": "^[^\\u0000-\\u001f\\u007f-\\u009f:,]{1,255}$"
              },
              "minItems": 2,
              "maxItems": 2
            },
            "types_from": {
              "type": ["array", "null"],
              "items": {"type": "string"},
              "minItems": 2,
              "maxItems": 2
            },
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
                "enum": [
                  "source", "target", "source_type", "target_type", "weight",
                  "time", "ignored"
                ]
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
        "window_bytes": {"$ref": "#/$defs/count"},
        "read_again": {
          "type": "object",
          "additionalProperties": false,
          "required": [
            "reason", "holds_bytes", "edges_bytes", "free_bytes",
            "missing_bytes"
          ],
          "properties": {
            "reason": {"type": "string"},
            "holds_bytes": {"$ref": "#/$defs/count"},
            "edges_bytes": {"$ref": "#/$defs/count"},
            "free_bytes": {"$ref": "#/$defs/count"},
            "missing_bytes": {"$ref": "#/$defs/count"},
            "passes": {
              "type": "object",
              "additionalProperties": false,
              "required": ["low", "high", "bytes"],
              "properties": {
                "low": {"$ref": "#/$defs/count"},
                "high": {"$ref": "#/$defs/count"},
                "bytes": {"$ref": "#/$defs/count"}
              }
            }
          }
        }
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

What the keys say, where the name is not enough:

- `parameters` holds every parameter of the call, a node as the caller gave it. `given`
  names those set away from their defaults. `forced` names the choices that the caller
  forced: those lines of `explain` say `forced` in place of their reason.
- `scratch.path` is the scratch root; the job's own directory inside it is named in § 5.3.
- `holders` are what the operation holds, stage by stage, in the order the run goes
  through them, the memory outside the ledger (P-21) last in each. A stage is a moment of
  the run whose holders are held together: the opening of the graph file (`opening`), the
  build of a representation, each part of the operation's own phase, and for a command that
  prints rows what is held once the run is done (`result`). Stage names are distinct
  within a plan.
- A holder needs `least_bytes` at the least and can reach `most_bytes`, which is null when
  no bound is known before the run. An exact holder has the two equal. `elastic` is true for
  a holder that can work in less: it spills to scratch or shrinks. `reclaimable` is true for
  an elastic holder and for a representation that the session keeps, which a later call
  that needs the room drops. `counted` is true for a holder that the run holds at its
  `least_bytes` until its checkpoint. `count` and `each_bytes` are there when the figure is
  one count times a size.
- `estimate.peak_memory_bytes` follows from the holders. `low` is the largest sum of
  `least_bytes` over the stages; a holder that does not say its least counts 0. `value` is
  the smallest budget that the plan runs in: the largest stage, where each holder counts its
  `most_bytes`, or its `least_bytes` when it is elastic or has no bound. `high` is the
  largest sum of `most_bytes`, but at most the budget when that is more than `value`: the
  ledger refuses a reservation past it (P-7).
- `stages` gives each stage's figure (`bytes`) and what it holds until the run's next
  checkpoint (`counting_bytes`, the same without a checkpoint ahead). `checkpoint` is there
  only for a plan admitted to its checkpoint: `counts` says what is counted there, and `then`,
  in a run that counts twice, what is still open after it.
- `state` is the operation's own state over the graph's `nodes`; `per_node` is true when it
  grows with the nodes alone.
- `regime.ratio` is not rounded. `regime.resident` says what holds the edges of a plan in
  memory: the budget, or the page cache beside it. `regime.window_bytes` is the read window
  of a streamed plan, 0 in the other regimes. `regime.read_mode` is null for a build that
  writes only, and its reason for every build. A phase's `advice` is the access advice that
  its reads get (ADR 0011).
- `regime.because` says why the regime is what it is, as a `code` with the figure that it
  needs in `bytes`: what the page cache could use for `cache_keeps`, and for a `ratio` below
  1 what the state, or the rest of a build, leaves of the budget.
  `regime.read_mode_because` does the same for the read mode (§ 3.2), and a step's `how`
  for its work.
- `regime.read_again` is there when the run reads its file again (P-23): what the run holds
  (`holds_bytes`), the edges that it reads there (`edges_bytes`), what is free for them
  (`free_bytes`) and how much more must be free (`missing_bytes`); `passes`, from `low` to
  `high`, and the `bytes` that the most of them read, only when they are known. PageRank on a
  directed graph reads its in-lists alone, and a pass over lists that were built in memory reads
  no file.
- `output.unkept` is there when a run has a result that its graph file cannot take (P-5):
  `kind` is then `none`, `needs_bytes` the most that the file would grow by, and with
  `no_room`, `available_bytes` what its disk has for it, less an `--out` on the same disk.
- `scratch.on_output_disk` says of an ingest that writes a file whether its scratch and that file
  share the free bytes of one disk.
- `measured` is null before a run (P-20). A key whose value the platform does not report is
  absent, never 0. `free_bytes` is null for a file system that does not say its size (a
  `tmpfs` without a limit): nothing is refused or left out for it.

The engine writes no words. `everygraph-host` writes `regime.reason`,
`regime.read_mode_reason`, `regime.read_again.reason`, each step's `work` and `output.unkept.reason` from these codes,
and draws the text of § 3.4 from the document alone (H-0).

The plan of the ingest above, as that document (shortened: `call`, five of the seven
columns, three of the four phases and most holders are left out here, not in the real
output):

```json
{
  "schema": 1,
  "operation": "ingest",
  "parameters": {
    "source": "from", "target": "to", "weight": "value",
    "time": "block_time", "directed": true, "duplicates": "events",
    "self_loops": "drop"
  },
  "input": {
    "path": "transfers.csv", "bytes": 240000000000,
    "format": "text", "compression": "none",
    "rows": {
      "value": 1830402118, "low": 1740000000, "high": 1920000000,
      "basis": "sampled"
    }
  },
  "graph": null,
  "detected": {
    "header": {
      "names": ["from", "to", "value", "gas"], "first_row": null,
      "from": "words", "note": null
    },
    "ids": {
      "kind": "text", "note": null,
      "distinct": {
        "value": 212400000, "low": 201800000, "high": 223000000,
        "basis": "sampled"
      }
    },
    "edges": {
      "directed": true, "directed_from": "column names",
      "duplicates": "kept as events", "self_loops": "dropped"
    },
    "nodes": null,
    "columns": [
      {"name": "value", "role": "weight", "type": "float64"},
      {"name": "gas", "role": "ignored"}
    ],
    "numbers": {"decimal": ".", "currency": null},
    "comments": {"lines": 0, "first": null, "may_be_rows": false}
  },
  "machine": {
    "cores": 16, "hardware_threads": 32,
    "memory_bytes": 61000000000, "memory_free_bytes": 16000000000,
    "memory_limit_bytes": null
  },
  "budget": {
    "memory_bytes": 8000000000, "memory_from": "argument",
    "above_free": false, "threads": 16, "threads_asked": 16,
    "threads_from": "default"
  },
  "regime": {
    "name": "on_disk",
    "reason": "the graph is 4.6× the memory budget",
    "because": {"code": "ratio"},
    "working_bytes": 36608042360,
    "ratio": 4.576,
    "read_mode": null,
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
        "value": 240000000000, "low": 240000000000, "high": 240000000000,
        "basis": "exact"
      }
    }
  ],
  "estimate": {
    "peak_memory_bytes": {
      "value": 8000000000, "low": 5300000000, "high": 8000000000,
      "basis": "budget"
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
    "free_bytes": 1400000000000, "on_output_disk": true
  },
  "output": {
    "path": "transfers.eg", "kind": "graph", "free_bytes": 1400000000000
  },
  "fits": true,
  "refusal": null
}
```

The `refusal` of § 3.5, inside a plan whose `fits` is `false`. It is the document that
`--json` prints when the command is refused (§ 6.1):

```json
{
  "schema": 1,
  "error": "InsufficientBudget",
  "message": "Not enough memory for this step.",
  "why": "communities needs at least 372 MB on 16 threads to count its first …",
  "step": "communities",
  "needs_bytes": 372073076,
  "budget_bytes": 300000000,
  "smallest_budget_bytes": null,
  "arithmetic": {"count": 3072441, "unit": "nodes", "bytes_each": 97},
  "machine_memory_bytes": 61000000000,
  "cause": {
    "code": "budget",
    "threads": 16,
    "parts": {"state_bytes": 298621364, "with": null},
    "at_most_bytes": 4277099922,
    "checkpoint": {
      "counts": "the first quotient graph",
      "then": "the next quotient graphs"
    },
    "on_disk": true,
    "beyond_machine": false,
    "ways": [
      {
        "change": {"kind": "budget", "memory_bytes": 4240773131},
        "note": {"kind": "enough", "then": null},
        "needs_bytes": 4240773131
      },
      {
        "change": {"kind": "budget", "memory_bytes": 335746286},
        "note": {"kind": "at_least", "then": null},
        "needs_bytes": 335746286
      }
    ]
  },
  "ways_forward": [
    {
      "command": "--memory 4.3GB",
      "python": "g.communities(memory=\"4.3GB\")",
      "note": "enough for sure",
      "needs_bytes": 4240773131
    },
    {
      "command": "--memory 340MB",
      "python": "g.communities(memory=\"340MB\")",
      "note": "at least this; it may be refused again once it has counted",
      "needs_bytes": 335746286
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
- **G-2** A phase name is one lowercase word of at most 11 letters, a noun or a gerund for
  what is done or made.

| Operation | Phases, in order | Counts while running | Detail when finished |
|---|---|---|---|
| `ingest`, `eg.read` | `reading` | bytes of the input; of a compressed one its own bytes and those of its plain text, whose number is known once the plain copy is made | `1,830,402,118 rows` |
| | `identifiers` | distinct identifiers. Their number is known once they are read, for the last type of node where there are more; it may be a few percent above the count at the end. Integers in a bitmap have no count | `212,418,907 identifiers` |
| | `building` | parts | `2,048 parts` |
| | `checking` | bytes that it reads of the file, some of them twice: one of its sections may be most of it | `34 sections verified` |
| `run NAME`, `g.NAME()` | one phase, named after the operation; before it, one for each set of lists that it reads and that neither the file nor the session holds, such as `transposing` | passes over the edges | one or two exact facts of the result: `76 iterations`, `largest core 2` |
| `export`, `--out` | `writing` | rows | `212,418,907 rows` |
| `compact` | `copying` | bytes | `9 sections` |
| the first count of a view: `planned #1037` | `counting` | edges | `4,118,306 edges` |
| `map`; `g.map()`: `planned #1033` | `communities` | passes over the edges | `31,960 · modularity 0.603`: the noun does not fit |
| | `hierarchy` | levels | `6 zoom levels` |
| | `layout` | regions | (empty) |
| | `tiles` | tiles | `1,204,118 tiles` |

A whole-graph algorithm is a single phase. The queries on nodes have no
phases and no progress: they have a `limit` instead (§ 6.2, "cut short").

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

- **G-3** `kept` marks a phase whose result already exists and is valid: from the run that
  was stopped (§ 5.3), or from an earlier operation, such as a `pagerank` that the graph
  file keeps.
- **G-4** Progress fills are ink, not accent, and never coloured by state.

### 4.4 What a running line may claim

The detail of a running phase is up to three parts joined by ` · `, in this order:

1. the percentage, when the total of the phase's unit is known;
2. the rate (`1.9 GB/s`, `5.6 M/s`), or for a phase of more than one pass `pass 2 of 3`;
3. the time left: `about 15 s left`. A phase of more than one pass claims none: its passes
   do not cost the same.

If the three do not fit 32 columns the second part is dropped, then the third.

- **G-5** The percentage is `floor(100 × done / total)` in the phase's own unit. It never
  goes down, and it does not reach 100 while the phase is running. With no known total the
  detail is the count so far and the rate, with no percentage and no time left.
- **G-6** The time left is for the current phase only; no time is claimed for later phases
  (P-19). It is always worded `about … left` and rounded as in § 2.6.
- **G-7** A time left is shown only once the phase has run for 3 s and completed 2 % of its
  work (*placeholders*). It is computed from the rate observed in this phase, not from the
  plan.
- **G-8** For a phase that runs until it converges, the total number of passes is not
  known: the detail is `pass 7 · 5.6 M/s`. The rate of a phase of passes counts the entries
  of the lists that it reads, not passes.
- **G-24** A run that reads its graph file again (P-23) says so while it runs, for its rate
  explains nothing: the bytes that the process has read from the disk since the run said it,
  and from twice the edges on how many times the edges that is. Its line has no bar, for the
  detail is up to 50 columns: `kcore        pass 12 · 38 GB read, 59 times the edges`. The
  bytes are those that Linux counts for the process (`/proc/self/io`), also by other work in
  it; on another system the line is the ordinary one. A run whose edges fit never shows it.
- **G-9** When the phase finishes, the detail is replaced by exact figures, never rounded.
- **G-10** On a terminal the running line is redrawn in place at most 4 times a second and
  at least once a second, and the lines above it never move. Nothing else is redrawn.
- **G-21** Every phase reports progress to its end, the last one included. Writing,
  checking, merging and committing count their own units, so no line stays at a full bar or a
  frozen percentage while work goes on: that reads as a hang.

When the last phase finishes, the result block follows after one empty line:

<!-- block: ingest-done -->
```console
  reading      ████████████████  1,830,402,118 rows                 1 min 41 s
  identifiers  ████████████████  212,418,907 identifiers                  38 s
  building     ████████████████  2,048 parts                              59 s
  checking     ████████████████  34 sections verified                     12 s

✓ transfers.eg · 9.3 GB · 212,418,907 nodes · 1,830,397,917 edges · 3 min 30 s
  dropped: 4,201 self-loops
  next: everygraph map transfers.eg
```

- **G-11** An operation that makes a file ends with the result block. Its first line is
  `✓`, what was made (bold), its size, its exact counts and, always, the total time: the one
  figure that the phase lines do not give. A graph held in memory is named by its input and
  says `in memory` where the size would be (`✓ friends.csv · in memory · 68,304 nodes ·
  999,962 edges · 2 s`). An operation that returns a table has no result block: its last
  phase line is the record, and the result follows on its own channel (§ 2.1). A table that
  `run` writes with `--out` ends its line with `also kept in g.eg` when the graph file holds
  the result too.
- **G-12** `dropped:` follows when rows of the input did not become edges, with the exact
  count of each kind, in this order, joined by ` · `: `N invalid rows` (`--skip-invalid`,
  key `dropped.rejected`), `N self-loops` (`--self-loops drop`, key `dropped.self_loops`)
  and `N duplicates` (`--duplicates collapse`, key `dropped.duplicates`). Under
  `--duplicates sum` the repeated rows are not lost, for their weights are in the edge of
  their pair, so they are not called dropped: a line `merged:` follows, with `N duplicates,
  summed into their pairs` (key `counts.merged`). A count of 0 is left out, and so is a line
  with none. With the edges of the `✓` line the two lines add up to the rows read
  (`docs/spec/graph-semantics.md` § 2.8).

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
  always, as `left_out` (§ 4.7). A graph with names that are not UTF-8 is refused before the
  export writes: two such names could come out as one. Python refuses each of its tables that has such
  a graph's nodes and leaves as data: `write`, Arrow, pandas, and a library that takes the table. The way
  is what converts the input: `iconv -f CP1252 -t UTF-8 names.csv > NEW`, `if they are in CP1252, as most
  are; then read NEW`. In Python the first way is a command whose output has each name apart: `everygraph
  run degrees names.eg > FILE`, `in a shell, with the options of the call: every row, between tabs, with
  al\xff for that name`. Of a call that is given nodes the command says where they go, `everygraph query
  common-neighbors names.eg NODE... > FILE`, and the words are `with the nodes and the options of the
  call`.
- **G-25** `weight amount: sum 12,840,113.2, from 0.01 to 98,000` follows when the graph has a
  weight: a mark that was read wrongly is seen in it. The figures are those of the edges as they
  are stored, so of the sum of each pair with `--duplicates sum`. An undirected graph that kept
  loops has the range alone. The file document has them as `weight`.
- **G-22** What the read changed or cannot show follows, a line each, only when its count is
  not 0; but the cells of each value of `--missing` are said also when there is none, since that
  value may have a wrong letter. Nothing is refused for it.

  | Line | Key |
  |---|---|
  | `cells: 12 are NA and were read as empty`; `cells: 0 are Na, a value of --missing, in the columns that were read` (in Python `missing=`); a line for each value | `counts.missing_cells.NA` |
  | `lines: 1 only draws a rule, line 2, and was passed over`; `lines: 3 only draw a rule, the first at line 2, and were passed over` | `counts.rules` |
  | `ids: 12 start with a zero and were read as the integers without it` (`--ids uint64` or `int64`) | `counts.leading_zeros` |
  | `ids: read in lowercase: one address in two cases is one node` (some address or UUID has an uppercase letter) | `ids_lowered` |
  | `weights: 1,204 of value have more digits than the graph keeps and were rounded to the nearest number` (`docs/spec/graph-semantics.md` § 2.6 says which) | `counts.rounded_weights` |
  | `times: 12 of when have a digit beyond a microsecond, which was not kept` (a nanosecond with `--time-unit ns`) | `counts.truncated_times` |
  | `ids: 12 such as NA were read as nodes; if NA means that there is no value: --missing NA --skip-invalid` (in Python `missing="NA", skip_invalid=True`; with the values that the call has, `--missing=- --missing NA`, `missing=["-", "NA"]`) | `counts.missing_as_nodes` |
  | `names: 12 are not UTF-8, the first at line 48; to convert if they are in CP1252: iconv -f CP1252 -t UTF-8 FILE > NEW` (for a compressed file `gunzip -c < FILE \| iconv -f CP1252 -t UTF-8 > NEW`, `zstd -d -c < FILE \| …`: its first bytes say so, not its name). Of Parquet, `names: 12 are not UTF-8` | `counts.not_utf8` |

- **G-13** At most two hints follow, each a label and something that can be run, the
  runnable part in bold: `next:` on the command line; in Python a call (`reopen later:
  eg.open("transfers.eg")`). A hint is never a sentence of advice. After an `export` to CSV,
  `next:` is the shortest command that reads the file as the same graph, and it is left out
  when an ingest without options does: `everygraph ingest FILE --undirected`, for the reader
  takes the columns `source,target` as a direction, with `--self-loops keep` and `--ids` where
  they are needed, and another `--out` when the graph exists already. A hint is a command that
  runs: after an ingest it is `everygraph map NAME.eg`.

The result block of a map. The working map holds every identifier, so the `share it:` hint is
not the file but the command that writes a copy for sharing; it suggests regions and counts
only (`docs/api-sketch.md` § 3.8). That line comes with its option: `planned #75`.

```console
✓ transfers.egmap · 4.1 GB · 4 min 12 s
  open it:   everygraph open transfers.eg
  share it:  everygraph map transfers.eg --out shared.egmap --reveal summary
```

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
time ending at column 60; then the result block. A phase that lasts hours prints nothing
until it ends.

<!-- rendering: piped of ingest-plan + ingest-done -->
```text
transfers.csv | 240 GB | ~1.83 B rows

  header    from, to, value, block_time, gas, nonce, input
  ids       text
  edges     directed (from the column names; to change: --undirected)
            duplicates kept as events | self-loops dropped
  columns   from -> source | to -> target | value -> weight | block_time -> time
            ignored: gas, nonce, input

  machine   16 cores | 61 GB RAM (16 GB free) | 1.4 TB free on disk
  budget    8.0 GB memory (--memory)
  plan      build on disk - the graph is 4.6x the memory budget
  needs     peak 8.0 GB | about 61 GB scratch | result about 9.3 GB

  reading      1,830,402,118 rows                 1 min 41 s
  identifiers  212,418,907 identifiers                  38 s
  building     2,048 parts                              59 s
  checking     34 sections verified                     12 s

ok transfers.eg | 9.3 GB | 212,418,907 nodes | 1,830,397,917 edges | 3 min 30 s
  dropped: 4,201 self-loops
  next: everygraph map transfers.eg
```

- **G-14** A log keeps thousands separators in counts: it is read by people. What a program
  reads is the `--json` document, or in Python the events of § 4.6.

**Narrow terminal.** At 60 columns the bars are gone and the numbers are not (W-6):

<!-- rendering: narrow of states -->
```text
  reading      1,830,402,118 rows                 1 min 41 s
  identifiers  61% · 5.6 M/s · about 15 s left          23 s
  building
  checking
```

**Python at a prompt or in a script.** The terminal form, on `sys.stderr`, by the same
renderer: redrawn in place when `sys.stderr` is a terminal, the piped form otherwise. The
command and Python have one renderer, so one set of tests.

**Notebook.** The piped form today; one card for the operation is `planned #76` (§ 7).

### 4.6 The event stream

The renderings above are views of one stream of events, which Python receives through
`progress=` (S-3). On the command line the same events, one JSON line each on standard error
with `--events`, are `planned #247`.

- **G-15** `progress=f` calls `f(event)` with a `dict`, on the thread that made the call,
  never concurrently and never re-entrantly. Events arrive in order.
- **G-16** Every operation emits exactly one `plan` event first, also when it is short and
  prints nothing, and exactly one of `result`, `stopped` or `error` last.
  - The plan is the one that the run was admitted with, or the one that is refused: the
    event and `meta["plan"]` are one document.
  - A compressed input is admitted on the model's guess of its plain text, and that plan is
    its `plan` event. The plan made again on the copy (P-22) has no event of its own, and
    `progress=True` prints its `needs` line; a refusal there ends the events with `error`, and its
    `when` is `checkpoint`.
  - A read that its graph file serves emits the plan of the build with every phase kept,
    each phase as `kept`, and its `result`.
  - An operation that fails before it has a plan (an argument that the engine refuses, an
    output in the way) emits only its `error` event; one that is stopped before it, only its
    `stopped` event. One that fails before it has a job (an argument that the package
    refuses, an input whose columns cannot be found) raises its exception and emits nothing.
- **G-17** Each phase emits one `phase` event with state `running` when it begins, then
  `running` events at most 4 times a second, then exactly one with a final state: `done`,
  `kept` or `stopped`. A kept phase emits only its `kept` event. The last count of a
  calculation is one more `running` event, before the final one.
- **G-18** An exception raised by `f` cancels the operation exactly as `Ctrl-C` does (§ 5.2)
  and then propagates to the caller.
- **G-19** `job` is the first 16 hexadecimal digits of the job's fingerprint (R-4), and the
  scratch directory's `ID` is a prefix of it. It names the work, not the run: a run that
  continues a stopped one has the same `job`, and so does a later run of the same command,
  even after the input changed. So a reader of logs can join a stop and its continuation.

Every event has these keys:

| Key | Type | Meaning |
|---|---|---|
| `event` | string | `plan`, `phase`, `warning`, `result`, `stopped` or `error` |
| `schema` | integer | `1` |
| `job` | string | 16 hexadecimal digits of the fingerprint (G-19) |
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
| | `bytes_read` | integer | only in a run that reads its graph file again (P-23), on Linux: the bytes that the process has read from the disk since the run said so |
| `warning` | `code` | string | a stable identifier: `slow-gzip`, `read-only`, `low-disk`, `old-scratch`, `read-again`, `memory-open`, `begins-again`, `row-numbers` (§ 6.2) |
| | `message` | string | the headline sentence |
| | `why` | string or null | the consequence, with its numbers |
| | `ways_forward` | array | ways, as in § 6.1 |
| | `continuing` | string or null | what happens now |
| `result` | `output` | object | `path`, `kind`, `bytes` |
| | `counts` | object | exact counts: `nodes`, `edges`, `rows`, `merged` (G-12), and those of the lines under the result (G-22) |
| | `dropped` | object | exact counts by kind: `rejected`, `self_loops`, `duplicates` (G-12) |
| | `elapsed_seconds`, `peak_memory_bytes`, `scratch_bytes` | number | the actual figures |
| | `estimate_error` | object | for each of the three estimates, `relative` (number or null) and `absolute` (P-9) |
| | `measured` | object | the `measured` part of the plan (P-20) |
| | `next` | array | hints: `label`, `python`, `command`; empty today |
| `stopped` | `stopped` | object | the stop object of § 5.4: also what `--json` prints after a stop |
| `error` | `error` | object | the error document of § 6.1 |

The same, as a schema. The stop object is defined here and used by the stop document of
§ 5.4:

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
        "peak_memory_bytes": {"$ref": "#/$defs/count"},
        "bytes_read": {"$ref": "#/$defs/count"}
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
        "code": {
          "enum": [
            "slow-gzip", "read-only", "low-disk", "old-scratch",
            "read-again", "memory-open", "begins-again", "row-numbers"
          ]
        },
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
            "command": {"type": "string"},
            "without": {"type": "string"}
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
  "operation": "ingest", "t": 174.8,
  "name": "building", "index": 2, "count": 4, "state": "running",
  "unit": "parts", "done": 1250, "total": 2048,
  "fraction": 0.6103515625, "pass": null, "rate": 34.7, "eta_seconds": 25,
  "elapsed_seconds": 36, "detail": null, "peak_memory_bytes": 4100000000
}
```

### 4.7 The file document

- **G-20** With `--json`, an operation that makes a file prints on success one **file
  document** on standard output: the result block (G-11) as data. It says what was made, its
  exact counts, what was dropped or left out, which phases were kept from an earlier run, and
  the time that this run took. An operation whose result is a table prints the result
  document of `docs/api-sketch.md` § 5.3 instead, and `--out` is then named in its
  `stored_in`.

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
    "weight": {
      "type": ["object", "null"],
      "additionalProperties": false,
      "required": ["name", "sum", "min", "max"],
      "properties": {
        "name": {"type": "string"},
        "sum": {"type": ["number", "null"]},
        "min": {"type": ["number", "null"]},
        "max": {"type": ["number", "null"]}
      }
    },
    "read": {
      "type": "object",
      "additionalProperties": false,
      "required": [
        "header", "first_row", "header_from", "directed", "directed_from",
        "note"
      ],
      "properties": {
        "header": {"type": ["string", "null"]},
        "first_row": {"type": ["string", "null"]},
        "header_from": {"enum": ["caller", "words", "guess", null]},
        "directed": {"type": "boolean"},
        "directed_from": {
          "enum": ["caller", "comment", "column names", "default"]
        },
        "note": {
          "$ref": "urn:everygraph:schema:plan:1#/$defs/reading_note"
        }
      }
    },
    "kept": {"type": "array", "items": {"type": "string"}},
    "elapsed_seconds": {"type": "number", "minimum": 0},
    "map": {
      "type": "object",
      "additionalProperties": false,
      "required": ["name", "description", "credit", "weight"],
      "properties": {
        "name": {"type": "string"},
        "description": {"type": "string"},
        "credit": {"type": "string"},
        "weight": {"type": ["string", "null"]}
      }
    },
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

| Key | What it is |
|---|---|
| `made.kind` | `graph` for a `.eg`; `file` for what `export` writes; `map` for a `.egmap`, with `reveal` when it was written for sharing, planned #75 |
| `kept` | The phases kept from an earlier run: empty when every phase ran, every phase for a graph that was up to date and only opened (§ 6.3). |
| `written` | For `ingest`, as measured when each phase ran: the bytes that the build wrote in all, per stored edge, and for each phase that wrote, its bytes, its seconds and its write rate (null when no time was measured). |
| `read` | For `ingest`, how the table was read: the names in its `header` or its `first_row`, and who said which it is (`header_from`: `caller`, `words`, `guess`; the three are `null` for Parquet); `directed`, and what said it; `note`, the warning `row-numbers` (§ 6.2), `null` where there is none. |
| `weight` | For an `ingest` that built a graph with a weight, its `name`, `sum`, `min` and `max` (G-25), else `null`. |
| `run` | For an `ingest` that built the graph, what was measured of this run, with the keys of a result's `meta.run`: `threads`, `peak_memory_bytes`, `untracked_peak_bytes`, `reserved_bytes`, `wall_ns`, `system` and `kernel_start`, each absent when it was not measured. |
| `left_out` | For `export`, what the graph has and the file does not (G-23). |
| `map` | For `map`, what the map says of itself: its `name`, `description` and `credit`, and the `weight` that a pair counted in its groups: `edges`, `pairs`, or the name of a column. |

---

## 5. Stopping and continuing

### 5.1 What checkpoints

- **R-1** The unit of resumption is the phase. A finished phase is kept; a phase that was
  interrupted starts again from its beginning. There is no finer checkpoint.
- **R-2** This is one behaviour on every surface: the command line, a Python script, a
  notebook cell. Running the same thing again continues from the last finished phase. An
  operation with a single phase therefore begins that phase again, which is said in the same
  words (§ 5.4), not as "start over".

| Operation | Checkpoint after | Kept where |
|---|---|---|
| `ingest`, `eg.read` of a file | `identifiers` (with `reading`), `building` | the job's scratch directory: the identifier dictionary, a digest of each block's identifiers, and the plain copy of a compressed input; the unfinished output as `NAME.eg.partial` beside its destination |
| a whole-graph algorithm | none: it has one phase | the result is stored when the phase ends, or not at all |
| `info`, `verify`, the queries on nodes | none | they write nothing |
| `map`; `g.map()`: `planned #1033` | `communities`, `hierarchy`, `layout` | the graph file, as kept results, when each phase finishes; `tiles` writes `NAME.egmap.partial`, removed if interrupted |

What `reading` makes is the input of the identifier dictionary, which only the dictionary
keeps: `reading` is kept together with `identifiers`, and a stop during `identifiers` keeps
no phase. The plain copy of a compressed input is part of `reading`. Once it is whole, a
stop, clean or hard, and a failure (C-8) keep it, also without the phase.

- **R-3** A phase's kept output is valid for any number of threads. Where its layout depends
  on the memory budget (the number of parts that it was cut into), the manifest records the
  layout. A run under another budget reuses it when the following phases can work with it
  inside the new budget, or runs that phase again and says so (R-7). The result does not
  depend on the budget either way.

### 5.2 What stopping leaves behind

Stopping means `Ctrl-C` (SIGINT), SIGTERM sent to the command, a `KeyboardInterrupt` in
Python (interrupting the kernel of a notebook too), or an exception from a progress callback
(G-18). These are *clean* stops. SIGKILL, a power cut and a kill by the operating system are
*hard* stops: nothing can be printed, and the guarantees hold anyway.

- **C-1** **A graph file is never left corrupt.** At every instant a file named `NAME.eg`
  either does not exist or is complete and passes `everygraph verify`.
  - A new graph is written as `NAME.eg.partial` in the destination directory, made durable,
    then renamed to `NAME.eg` in one step.
  - A result added to a graph is appended. The file's table of contents is switched to
    include it only once the result is durable (`docs/spec/eg-container.md` § 8). Until that
    switch the file reads exactly as before.
  - The same holds for `NAME.egmap`.
- **C-2** **A stop never changes what a graph file already held.** After a clean or a hard
  stop, every section that the file had before is unchanged and the file is valid. What a
  finished phase committed as a kept result stays in it, and the stop block names it on its
  `written` line. After a hard stop, bytes appended but never referenced may remain at the
  file's end until the next write removes them.
- **C-3** After a clean stop the only things left are the ones that the stop block names
  (§ 5.4): kept results, the job's scratch directory with finished phases and the whole
  plain copy only, and possibly `NAME.eg.partial`. The interrupted phase's files are removed.
- **C-4** A clean stop is prompt. Workers check for cancellation at chunk boundaries, at
  least every 64 MiB of input or 10⁶ items of work (*placeholders*; the entries that a
  node's calculation compares are its work, not the node). The stop block is printed within
  2 s of the signal on an idle machine (*placeholder*). This is the one rule for interrupt
  checks, on every surface.
- **C-5** A second `Ctrl-C` while the first is being handled ends the process at once, with
  no message. It is a hard stop.
- **C-6** In Python the engine installs **no signal handler**. Python's own handler turns
  `Ctrl-C` into `KeyboardInterrupt`. The thread that made the call asks Python every 100 ms
  (*placeholder*) whether a signal has arrived, while the workers calculate. When that
  raises, it stops the workers at their next boundary, cleans up, prints the stop block and
  raises that same exception again, never a wrapped one. An exception from a signal handler
  that the program installed is handled the same way (reason `exception`). SIGTERM is not
  handled by the library: a Python process with no handler of its own ends as a hard stop.
  After a clean stop the process and every graph object in it remain usable.
- **C-7** The command handles SIGINT and SIGTERM itself, and exits with status 130 after
  SIGINT and 143 after SIGTERM. With `--json` its standard output is then the stop document
  of § 5.4 (S-2).
- **C-8** A failure is not a stop. When an operation fails (§ 6), its scratch is removed
  unless finished phases, or the whole plain copy, can still be used by the same command once
  the cause is fixed: the disk filled up during `building`, or a refusal for memory at a
  checkpoint. The error's last line then says what is kept, the plain copy first: `Kept the
  plain copy, reading in DIR: once there is room, run the same command again.`, or in Python
  `… make the same call again.` With nothing kept it stays `Nothing was written.`
- **C-9** On success the scratch directory is removed.

### 5.3 The scratch directory, the manifest and staleness

The scratch directory of a job is `.everygraph-ID` inside the scratch root (§ 1). `ID` is the
first four hexadecimal digits of the job's fingerprint, or more digits if a different job has
that name. The leading dot hides it on Unix; on Windows the directory has the hidden
attribute. The same command finds it again by computing the same fingerprint: there is no
registry.

A job that writes no file (a graph kept in memory) keeps its scratch in a directory of its
user only: `everygraph` in the user's cache directory, else `everygraph-UID` in the system's
temporary directory. A name that is a link or another user's directory is passed over like a
name taken by another job: a run never empties or removes what it does not own. On Unix a
job directory is private (0700). On Windows the owner is not checked, so a scratch root in a
folder that other users can write is the user's choice.

- **R-4** The fingerprint is a hash of the operation; every parameter that changes what a
  phase writes, the input's path included (so not the memory budget, not the thread count,
  not `progress`); and the output path. It does **not** include the identity of the input or
  the versions of the phases' algorithms. Those are recorded in the manifest and checked
  against it (R-7), so a changed input or a newer Everygraph finds the old directory, says
  why it cannot be used, and removes it.
- **R-5** The directory holds `manifest.json`, rewritten atomically at each phase boundary,
  and the kept files that it lists.

| Manifest key | Meaning |
|---|---|
| `schema` | `1` |
| `fingerprint` | the full job fingerprint |
| `operation`, `parameters`, `call` | as in the plan; the R-10 warning and the stop block quote `call` |
| `engine`, `phase_versions` | the Everygraph version that wrote it; the algorithm version of each phase |
| `input` | `path`, `bytes`, `modified` (nanoseconds), `sample_hash` |
| `output` | the destination path and the `.partial` file, if any |
| `phases` | for each phase: `name`, `state` (`done` or absent), `finished`, `elapsed_seconds`, `detail`, `layout` (what of its output depends on the budget, and the memory that the following phases need to read it), and `files`: name, bytes and content hash of each kept file |
| `plain` | the plain copy of a compressed input, as a file of `phases`, from when it is whole until `identifiers` lists it; else null |
| `budget_bytes`, `threads`, `deterministic` | what the run that wrote it used; recorded, never compared except through `layout` |
| `started`, `stopped` | timestamps of the first start and of the last stop |
| `owner` | host name and process id of the run that holds the directory, while it runs |

- **R-6** The identity of an input file is its size, its modification time and the hash of a
  fixed sample of its bytes (the first and last 1 MiB, a *placeholder*). The whole file is not
  hashed again to decide.
- **R-7** A kept phase is used only if all of these hold, checked in this order; otherwise it
  and every later phase run again:

  | Check | If it fails |
  |---|---|
  | A directory whose manifest has this fingerprint exists | A new run. Nothing is said. |
  | No live process owns the directory | Error: `Another run of this job is in progress.` (exit status 1). Nothing is touched. |
  | The input's identity matches the manifest's | The kept work is stale: the directory is removed, a line says so, the run starts from the first phase. |
  | Each phase's algorithm version matches the manifest's | That phase and the later ones run again; a line says so. |
  | Each phase's recorded `layout` can be read by the following phases within the new budget | That phase and the later ones run again; a line says so. |
  | Every kept file exists with the recorded size and hash | That phase and the later ones run again; a line says so. |

- **R-8** A deterministic run that continues produces a result byte for byte equal to an
  uninterrupted one with the same parameters, whatever the budget and thread count of either.
  Ingest is always deterministic. A run with `deterministic=False` that continues produces a
  valid result, not necessarily the same bytes.
- **R-9** Kept scratch is never removed by time. It is removed by a successful run, by a run
  that finds it stale, or by the person, who deletes the directory that the stop block names.
  No command lists or removes it.
- **R-10** Scratch that no run will find again is still reported. A long ingest looks in its
  scratch root for other `.everygraph-*` directories with no live owner, and prints the
  warning `old-scratch` of § 6.2 for each, at most three (*placeholder*), then `and N more`.
  It never removes them: the command that made one may still be run again. The scratch of
  stopped runs of *other* commands is reported too: this is the only reminder that the space
  is held.

### 5.4 The words

**On a clean stop**, after the terminal's own `^C`. Stopping is not an error and gets no
symbol.

```console
  reading      ████████████████  1,830,402,118 rows                 1 min 41 s
  identifiers  ████████████████  212,418,907 identifiers                  38 s
  building     █████████░░░░░░░  61% · 34/s · about 25 s left             36 s
^C
Stopped at your request, during building.

  kept      reading, identifiers · 31.0 GB of scratch in .everygraph-7c1e
  dropped   building at 61% — that phase starts again from its beginning
  written   nothing: there is no transfers.eg yet

  continue:  run the same command again
  discard:   delete the directory .everygraph-7c1e
```

| Line | Rule |
|---|---|
| first | `Stopped at your request, during PHASE.` After SIGTERM to the command `Stopped by a signal, during PHASE.`, and after an exception `Stopped by an exception, during PHASE.` |
| `kept` | The whole plain copy of a compressed input, as `the plain copy`, and the finished phases; then the size and place of the scratch that holds them. `nothing` when there is neither. |
| `dropped` | The interrupted phase, how far it was when that is known, and always the words `that phase starts again from its beginning`. `nothing` when the stop came once the result was kept. |
| `written` | What exists of the output: `nothing: there is no NAME.eg yet`, or for an operation on a graph `nothing: NAME.eg is unchanged`. When the stop came once the result was kept, what the file kept: the same call is then served from it. When finished phases were committed to the graph file, their names: `communities, hierarchy kept in NAME.eg; no NAME.egmap yet`. |
| `continue:` | `run the same command again`; in Python `run the same call again`. After a `map --recompute` that kept a phase, `run the same command without --recompute`: with it, what ended would be made once more. The document then has the option in `resume` as `without`, and its `command` leaves it out. |
| `discard:` | What can be deleted to throw the kept work away: `delete the directory .everygraph-7c1e`, and `and NAME.eg.partial` when there is one. It names what to delete and not a shell command, so it is right on every platform. A path is relative when it is inside the working directory. Left out when no scratch and no `.partial` file was kept. |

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

A `map` that is stopped keeps its finished phases in the graph file.

```console
Stopped at your request, during layout.

  kept      communities, hierarchy
  dropped   layout at 40% — that phase starts again from its beginning
  written   communities, hierarchy kept in transfers.eg; no transfers.egmap yet

  continue:  run the same command again
```

**With `--json`**, the block above is still printed on standard error, and standard output
carries the stop document. For the ingest stopped above (the two strings of `resume` are
shortened here with `…`; the real ones are the whole call and the whole command):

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
      "python": "eg.read(\"transfers.csv\", source=\"from\", …)",
      "command": "everygraph ingest transfers.csv --source from …"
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

A stop is not an error on any surface. In Python the reason decides what is raised after the
clean stop: a plain `KeyboardInterrupt` for `interrupt`, and for `exception` the very
exception that the progress callback or the program's own signal handler raised (G-18, C-6).
In Rust a planned function returns an outcome that is either its result or `Stopped`, with
the reason that the cancellation handle was given: `planned #723`.

**On continuing.** The headline, then one line that says that it is continuing and why it
may; then the phases, with `kept` for the ones not repeated. The summary and plan block are
not printed again. The time on the result line is this run's.

```console
$ everygraph ingest transfers.csv --source from --target to \
      --weight value --time block_time --memory 8GB
transfers.csv · 240 GB · ~1.83 B rows
  Continuing the run stopped 6 min ago: the input has not changed since.

  reading      ████████████████  1,830,402,118 rows                       kept
  identifiers  ████████████████  212,418,907 identifiers                  kept
  building     ████████████████  2,048 parts                              59 s
  checking     ████████████████  34 sections verified                     12 s

✓ transfers.eg · 9.3 GB · 212,418,907 nodes · 1,830,397,917 edges · 1 min 11 s
  dropped: 4,201 self-loops
  next: everygraph map transfers.eg
```

When kept work cannot be used, the line says so instead (one line per case, in the order of
R-7, wrapped at 80 columns), and a full run follows with its summary and plan; phases that
could be kept still show `kept`:

```console
  The input has changed since the run stopped 6 min ago: starting again.
  Everygraph has changed since the run stopped 3 days ago: starting again
  from identifiers.
  The kept reading was laid out for a larger memory budget: starting again
  from reading.
  Part of the scratch from the run stopped 6 min ago is missing: starting
  again from identifiers.
```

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
  `Ways forward:` and, under it, things that can be copied; an empty line; and a last line,
  flush left, that says what state things were left in: `Nothing was changed.` when an
  existing file was involved, `Nothing was written.` when a new one was to be made, or what
  was kept and how to continue (C-8).
- **M-2** Under `Ways forward:` each line is indented four spaces. An option of the same
  command is shown alone (`--memory 6GB`), with its consequence in a second column that
  starts at column 29. A different command is shown in full. A way that is not a command is a
  short phrase. A consequence too long for its line breaks after a `,` or a `;` when each
  part fits, else between words, and goes on under itself. A command, here and in every other
  text, can be pasted: a name is one word of the shell, quoted where it needs it; a path that
  starts with `-` is `./-…`, a value that does is `--weight=-w`; and a name with a control
  character is `$'…'`, which bash, zsh and ksh read. On Windows the quotes are double, which
  PowerShell and `cmd.exe` both read, and a control character is left out.
- **M-3** In Python the same error is an exception. The class name stands where the headline
  stands, the ways forward are calls, and `str()` of the exception is the whole text, so a
  log or a traceback carries everything:

```text
InsufficientBudget: communities() needs at least 372 MB on 16 threads to count
its first quotient graph: 299 MB for per-node state (3,072,441 nodes × 97
bytes), and 73.1 MB for buffers and the graph's indexes; the budget is 300 MB.
Once it is counted, it needs at most 4.3 GB. The edges stay on disk either way.

  Ways forward:
    g.communities(memory="4.3GB")     enough for sure
    g.communities(memory="340MB")     at least this; it may be refused again
                                      once it has counted

Nothing was changed.
```

- **M-4** In a notebook the error prints in its text form. A card, with the explanation
  first, the traceback folded beneath it and a copy button on each way forward, is `planned
  #76` (§ 7).
- **M-5** With `--json` the error is one document on standard output. This is the only
  definition of an error or a refusal: the plan's `refusal` (§ 3.6), the `error` event
  (§ 4.6) and `to_dict()` of every Python exception are this document.

  | Key | What it is |
  |---|---|
  | `error` | One of the classes of the table below. That list is complete. |
  | `budget_bytes`, `needs_bytes` | The memory budget, and all that the step needs: its state, its buffers and what the open graph holds. |
  | `when` | For `InsufficientBudget`: `before` any work, also when the key is absent, or at a `checkpoint` of the run (P-22). |
  | `smallest_budget_bytes` | The exact smallest budget that would work (P-14), also when it is more than this machine has; with what other calls hold, where `cause.elsewhere` is there. Null when it is not known. |
  | `machine_memory_bytes`, `available_bytes` | The machine's memory in all; the free disk (`InsufficientDisk`) or the free memory of the machine. |
  | `holds` | For `OutputExists`, what the file in the way holds: `other graph`; `not ours`; `the input`, the file that the call reads, which no option replaces; or `a file` in the way of a result, whose contents are not looked at. |
  | `path` | For an error about a file, its path as the command had it: the file that is damaged, that has not what was asked for, or that is in the way. |
  | `column` | For an `InvalidInput` or an `Unsupported` about a column, its name. |
  | `problems` | The first rows that are not valid, each with its `file` and, from 1, its `line` in a text or its `row` in a Parquet file. |
  | `ways_forward` | Each way has the same three keys: `command` (what the command line shows: an option, a command or a phrase), `python` (the same for Python) and `note` (its consequence, possibly empty). It may carry `needs_bytes`. In Python `ways_forward` is a list of objects with these fields. |
  | `cause` | For a refusal of the engine, the same refusal as data. `everygraph-host` writes `message`, `why`, `reason` and `ways_forward` from it; the engine writes no words. |

  The `code` of a `cause` says why:

  | `cause.code` | What it carries |
  |---|---|
  | `budget` | The `threads` that need `needs_bytes`; what that is made of as `parts`; what a budget named at a count promises as `named`, what is enough as `at_most_bytes`, for a run with a count ahead and for an ingest that has read its identifiers, those of its last type of node; for the run what it counts there as `checkpoint` (P-22); `on_disk`; `beyond_machine`; `copy`, what the plain copy showed (P-22); `elsewhere`, what the other graphs and calls of a Python process hold and the budget that they share, where that leaves the call its budget (P-13). |
  | `above_machine` | P-16: `asked_bytes`, `free_bytes`, `default_bytes`. |
  | `cannot` | For `Unsupported`, the entry's own `reason` (`declared`) or the engine's reason by name; with `no_property`, the graph's `columns` that the call could read instead, the nearest name first. For `InvalidInput`, what the weight column holds that no weight may be (`docs/spec/graph-semantics.md` § 2.7). |
  | `not_kept` | The kept result that the plan was made for is not in the file. |

  Its `ways` are the ways forward in the order of `ways_forward`: what each `change`s (a
  budget, threads or both, a machine, the default, the scratch on a disk (P-18), nothing but the time of the call
  (`later`, P-13), a parameter's lighter value, other parameters), what it gives (`note`) and what the run may
  still need beyond it (`then`).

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
        "required": ["file", "problem"],
        "oneOf": [{"required": ["line"]}, {"required": ["row"]}],
        "properties": {
          "file": {"type": "string"},
          "line": {"type": "integer", "minimum": 1},
          "row": {"type": "integer", "minimum": 1},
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
          "required": ["phases", "path"],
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
      "then": {
        "required": ["step", "path"],
        "anyOf": [
          {"required": ["needs_bytes", "available_bytes"]},
          {"required": ["when"]}
        ]
      }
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
        "at_most_bytes": {"$ref": "#/$defs/count"},
        "checkpoint": {
          "type": "object",
          "additionalProperties": false,
          "required": ["counts"],
          "properties": {
            "counts": {"type": "string"},
            "then": {"type": "string"}
          }
        },
        "named": {
          "enum": [
            "exact",
            "opening",
            "nodes",
            "input",
            "out_adjacency",
            "identifiers",
            "first_count",
            "this_run"
          ]
        },
        "on_disk": {"type": "boolean"},
        "beyond_machine": {"type": "boolean"},
        "copy": {
          "type": "object",
          "additionalProperties": false,
          "required": [
            "input", "bytes", "guessed_bytes", "rows", "guessed_rows"
          ],
          "properties": {
            "input": {"type": "string"},
            "bytes": {"$ref": "#/$defs/count"},
            "guessed_bytes": {"$ref": "#/$defs/count"},
            "rows": {"$ref": "#/$defs/count"},
            "guessed_rows": {"$ref": "#/$defs/count"}
          }
        },
        "elsewhere": {
          "type": "object",
          "additionalProperties": false,
          "required": ["held_bytes", "process_budget_bytes"],
          "properties": {
            "held_bytes": {"$ref": "#/$defs/count"},
            "process_budget_bytes": {"$ref": "#/$defs/count"}
          }
        },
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
              "enum": [
                "budget", "machine", "default", "scratch_on_disk", "later",
                "lighter", "parameters"
              ]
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
                "smallest", "opens", "holds_nodes", "at_least_to_open",
                "enough", "at_least", "for_all", "gives"
              ]
            },
            "bytes": {"$ref": "#/$defs/count"},
            "threads": {"type": "integer", "minimum": 1},
            "counted": {"type": "boolean"},
            "run_needs": {"enum": ["more", "this", "less"]},
            "then": {"type": ["string", "null"]},
            "words": {"type": "string"}
          }
        },
        "then": {
          "type": "object",
          "additionalProperties": false,
          "required": ["kind"],
          "properties": {
            "kind": {
              "enum": ["unbounded", "per_node", "in_adjacency"]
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

The refusal of § 3.5 with `--json` is the document at the end of § 3.6. The one where no
budget on the machine is enough:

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

An ingest whose `transfers.eg` already holds a graph built from another input, exit status 1:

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
      "python": "eg.read(\"transfers.csv\", out=\"FILE\", …)",
      "note": "write the graph under another name"
    },
    {
      "command": "--overwrite",
      "python": "eg.read(\"transfers.csv\", overwrite=True, …)",
      "note": "replace the other graph"
    }
  ],
  "changed": false
}
```

The headline of each kind of error, and its exception (the classes are in
`docs/api-sketch.md` § 2.7):

| Exception | Headline on the command line |
|---|---|
| `InsufficientBudget` | `Not enough memory for this step.`, or at a checkpoint `Not enough memory to go on.` |
| `InsufficientDisk` | `Not enough disk space for this step.`, or once the work has begun `Not enough disk space to go on.` |
| `InvalidInput` | `Cannot read FILE: N lines are not valid rows.`, or the one thing that is wrong: `it is a zip archive`, `it is not a Parquet file` (of one in a folder), `it is empty: there is no header and no row to read`, `it does not look like a table of edges: 97 of its first 100 lines are not valid rows`, `what separates its columns is inside brackets or quotes`, `its first line names 2 columns, and each row has 3 fields`, `it has 3 columns, so there is no column 7`, `it has more than one column named x`, `when has numbers with a fraction, and no unit`, `a node has at least 2,147,483,647 rows of edges, and a graph holds at most 268,435,456 for one node`. For Parquet also `its pages are compressed with LZ4, which is not read`, `from is DOUBLE, which cannot be a source`, `it has no column named x, as the first file has`, `column 2 is y, and x in the first file`; the FILE is then the one of the folder that is wrong. For a weight column: `Cannot use COLUMN as a weight: it has negative values.` (or `NaN values`, `infinite values`, `a total too large to sum`, `a total too small to sum`, `values too far apart`). For a file of nodes: `ID, on line N of FILE, may be two nodes of GRAPH: ID and ID.`, the two as a pipe writes them. |
| `InvalidExpression`: `planned #1037` | `Cannot understand the filter.` |
| `UnknownNode` | `ID is not in FILE.` |
| `Unsupported` | `OPERATION cannot be done on FILE.`; `A table cannot hold the names of FILE.` (names that are not UTF-8); `A CSV file cannot hold the names of FILE.` (names with a NUL byte) |
| `OutputExists` | `FILE exists and holds another graph.` or `FILE exists and was not written by Everygraph.`; for a result, `FILE exists.`; for an output that is the file that the call reads, by any path or link, `Cannot write FILE: it is the same file as the input, INPUT.`, or `Cannot write FILE: it is first written as FILE.partial, the same file as the input, INPUT.` |
| `CorruptFile` | `FILE is damaged: REASON.`; for an input, `Cannot read FILE: the gzip data is damaged (REASON).` or `it is not a valid Parquet file (REASON)`; for one that was cut, `FILE is damaged: it ends at 1.0 MB, and its contents need 37.0 MB.`; for one that is none, `FILE is not a graph file.`; for one of another format, `Cannot read FILE: an earlier version of Everygraph wrote it.` (or `a later version`); of `compact`, for one that lost its newest commit, `FILE has lost its newest commit, generation 3: the copy would hold nothing of it.` |
| `IoError` (command line only; in Python the operating system's own `OSError` subclass, with its own text) | `Cannot read FILE: REASON.` or `Cannot write FILE: REASON.`, the reason as the operating system gives it, or `it is a directory`, or `it is a pipe, and only a file can be read` |
| `UsageError` (command line only; in Python the same case is a `TypeError` or a `ValueError`) | the one thing that is wrong: `Unknown option --memroy: did you mean --memory?` (the same for an algorithm and a command; without the question when no name is within one edit for each three characters), `Cannot read FILE: x is asked for as the source and as the target.`, `The memory budget is more than this machine has.` (P-16), `EVERYGRAPH_MEMORY=X is not a size, such as 8GB.`, `run bfs takes the GRAPH first, then the NODE.` |
| `EverygraphError` (no more specific class) | one sentence of what, for example `Another run of this job is in progress.` |

**A graph file of another version.** A version reads one format. The message has both numbers and
the way, on every surface and from `verify` too, and never says that the file is damaged. It
cannot name the input, because only the first bytes of a file keep their place in every version.

```text
error: Cannot read t.eg: a later version of Everygraph wrote it.

  The file has format 0.4, and this version reads format 0.3 only.

  Ways forward:
    update                  Everygraph, to the version that wrote the file
    build it again          from your data, with everygraph ingest

Nothing was changed.
```

For a file of an earlier version the only way is to build it again. `info` and the text of a graph
that was opened from a file say it before anybody relies on the file: `format    0.3: a later
version may not open this file; keep your data`.

**A damaged graph file.** Each block of a file is checked at its first read
(`docs/spec/eg-container.md` § 7). A block that is not what was written ends the run that reads
it: nothing is printed as a result, and nothing is kept in the file. `info` says it before
(`checked   each block of 4.1 kB, when a run first reads it`).

```text
✗ transfers.eg is damaged: the bytes of its section adjacency.out.data are
  not those that were written.

  Ways forward:
    everygraph verify transfers.eg    what is damaged
    restore a copy                    of the file, or build it again from your
                                      data, with everygraph ingest

Nothing was changed.
```

The section has the name that `verify` and `info --json` give it. Nothing is repaired: a hash says
that a block is wrong, and not what was in it.

**What `verify` says.** "Intact" is said only of a file whose every byte was read, by the usual
check and by `--deep`, and that lost no commit:

```text
✓ transfers.eg is intact.

  checked   every byte of its 14 sections; --deep also checks that they agree
  read      496 MB
  commit    generation 3
```

After `--deep`, `checked` is `every byte of its 14 sections, and that they agree`. The bytes of
the file that no section holds have a line of their own: `not read  8.2 kB that no section holds,
and nothing reads; everygraph compact transfers.eg reclaims them`. `--quick` reads what each
command reads when it opens a file, and says so:

```text
✓ The header and the table of contents of transfers.eg are right. Its data was
  not read.

  not read  496 MB in 13 of its 14 sections; everygraph verify transfers.eg
            reads them
  commit    generation 3
```

A damaged file has the same words at each depth, one line for each problem:

```text
✗ transfers.eg is damaged: 1 problem.

  adjacency.out.data: its bytes are not those that were written

  Ways forward:
    restore a copy of the file, or build it again from its input

Nothing was changed.
```

A file can be whole and still have lost its newest commit, such as a result that was kept: the
part that leads to it is damaged, or the file was cut short. At each depth that is an error
(status 5), which says what was lost and what is left. `compact` is not a way there: it would
remove what is left of the commit. `info` has the same line `lost`, and `compact` refuses the file
until `--drop-lost` asks for what is left alone.

```text
✗ transfers.eg has lost its newest commit, generation 3: generation 2 is
  whole.

  checked   every byte of its 12 sections; --deep also checks that they agree
  read      464 MB
  not read  32.0 MB that no section holds, where the lost commit may be
  commit    generation 2
  lost      the table of contents of generation 3 cannot be read: it is damaged,
            or the file was cut short

  Ways forward:
    restore a copy of the file, to get the lost commit back

Nothing was changed.
```

While another program writes to the file, nobody knows of its newest commit: what a commit leaves
before its end is what a lost one leaves. That is no error (status 0), no way forward follows, and
`info` has the same line. `compact --out` makes the copy, and says `without what another program
may be writing`.

```text
✓ Generation 2 of transfers.eg is whole.

  checked   every byte of its 12 sections; --deep also checks that they agree
  read      464 MB
  not read  32.0 MB that no section holds
  commit    generation 2
  unchecked the newest commit (another program may be writing to the file)
```

It `may have lost its newest commit` where nothing in the file says if there was one. After
`--quick` the first line ends with `it reads as generation 2`, for its data was not read.

The usual check reads every byte, because who asks if a copy is good wants that answer. Not
`--deep` alone: "intact" would then be said of a file whose data nobody read. And not "intact as
far as it was read" after `--quick`: people read the word and not the rest.

**Worked example: invalid input rows.** Each problem is located as `file:line`, the line
number without separators so it can be pasted into an editor. Lines count from 1 and
include the header. For a format without lines the location is `file: row N`. The excerpt
shortens long fields in the middle (W-4), and the carets follow the shortened text.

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
    --skip-invalid          leave them out: the graph has 2 rows fewer

Nothing was written.
```

- **M-6** Input is strict by default: one invalid row refuses the file. The whole file is
  checked before refusing, so every problem is reported in one run and the count is exact. At
  most 10 problems are shown (*placeholder*), then `and 1,204 more`. The ways follow what is
  wrong:

  | What is wrong | The way |
  |---|---|
  | Any row that is not valid | `--skip-invalid`, which leaves the invalid rows out and counts them (G-12). It is not a way where the call has it, where fewer than 1 row in 10 is valid, nor in a file without a header whose rows differ in length: what is left would be another graph. Where no row is valid the file is refused with it too. |
  | An end that is `NA`, `null` or another word for no value | `--ids string`: `read them as text: NA is then a node`; and `--skip-invalid`, however many they are, where a row is left |
  | A file without a header whose rows differ in length | `or, if each line is a node and its neighbours: write one edge in each row`, also after the option of a table that starts below a first line of figures |
  | A type of node that is missing, or that cannot be a name | `--no-types`: `one set: a name that two types have is then one node` |
  | Every invalid row has an identifier that starts with a zero | `--ids string`: the file is right, and its column is not of integers |
  | Negative integers | `--ids int64` |
  | An identifier that is no integer, or does not fit | `--ids string`, which says so where `10.0` and `10` are then two nodes; not for one longer than 65,536 bytes |
  | A weight or a time that is none | the read without that column, where every row is then valid; before it, where every one shown has another form, the option that reads it: `--decimal ,`, `--time-format %d/%m/%Y` |
  | Almost every row, or a line above the names of the columns | `--skip-lines N`, where a table starts below; else `--separator`, where another mark makes one |
  | A time with a fraction | `--time-unit s` |

  Each way is the read that was asked for with one change, and in Python the whole call,
  `memory=` and `overwrite=` included. It is offered only where that read, tried on the first
  lines, has the same source, target and header, gives a graph, and has fewer rows that are not
  valid. Where some are left, in the first lines or after them, it has `--skip-invalid` too, and its
  words end with what that leaves out: `2 of the 300 rows are not valid, and left out`. Where `--ids
  string` alone would read a first line that is a guess as the other of the two, there is one way with
  `--header yes` and one with `--header no`. `--header`, `--skip-lines` and
  `--separator` make another table: each is offered where the first lines are one by it, by the
  same rule.
- **M-14** What a file leaves open is refused before the read, with an option for each table that it may
  be (`docs/spec/graph-semantics.md` § 2.3) and what is true of the file then. The rules of these ways:
  - **An option was tried.** The file read with it is that table, gives a graph, and leaves nothing open,
    whatever lines it passes over and whatever its types are. Of a file in Parquet it is tried on the first
    rows. What it leaves out it says, as in M-6; what it cannot read, it does not offer.
  - **What is true of the file is the note:** `if column 1 numbers or names the rows`,
    `if line 1 names the columns`, `if line 2 is an edge`, `its table starts on line 4`, `if the lines
    above line 4 are a title`, what the first value is (`1.500 is 1500`), or the columns by a separator
    (`3 columns: name | city | amount`). A note names each column in question that the table counts on,
    as the option calls it, by its name or by its position: `if columns 1 and 2 have no nodes`, `if
    score has no nodes`. Where the names of the columns lie in two ways, it says both: `if the first
    field of each row is its name and column 3 has no nodes`.
  - **Four at most, and how many more there are.** The table with most of the names is the first, and that
    of the first two columns the second. The last way is `name the two columns of an edge with
    --source and --target`, `for one of 3 more tables`. It is alone where more than eight columns are in
    question.
  - **A first line that was taken for the names of the columns by a guess is said:** `Line 1 was taken for
    the names of the columns, and nothing in it says so.`
  - **An arrow between two nodes** has the pair beside it first, `--source 1 --target 3 --directed`. Where
    it is in a text, the first way is a change of the file, with the option that reads it then: `write ','
    for each arrow: --source 1 --target 2 --directed`, `if only the two names are around it`; `write '","'
    for each ' -> '` where the cells have quotes; `write ' ' for each arrow`, `if no name has a blank`;
    `take the ':' off`, `after each value of column 3`.
  - **What no option reads names the program that wrote it,** and what to change there:
    `df.to_csv(path, index=False)`, `in pandas, when it writes the file`. Lines that start with a word and
    a colon, `0: 1`, have the separators after `if each line is a node and its neighbours: write one edge
    in each row`.
  - **A name that two columns have** has an option for each of the first three, where that column gives a
    graph: `--weight 3`, `the first of them`; `--weight 4`, `the second`; and where one is a folder on the
    path, `the column of the file` and `the folder w=2`. Above them is `Columns 3 and 4 have that name.`
    Where none is left, as where two names are those of two columns, the way is `give each of them a name
    of its own, or ask for every column by its position`. A position that is also the name of a column has
    no option: the number asks for that one. Below a title the option of the title and that of the
    position are one way, and its words say which column it is: `--skip-lines 1 --target 2`, `its table
    starts on line 2; column 2 is the first named to`. The search ends with the fourth of these tables, or
    after 32 calls, so no number of more tables is given.
  - **A column that the first file of a folder has twice** and that has another name in a later file,
    `column 2 is branch, and account in the first file`, has an option for each other one of that name
    that reads the folder: `--target 3`, `another column named account, in all the files`. The last way is
    `give that column one name in all the files`.
  - **The headline names only what makes a table:** the separators of the options, and not one that a
    title alone has.

```text
error: Cannot read sales.csv: amount has 1.500, which is 1500 or 1.5.

  Ways forward:
    --decimal ,             1.500 is 1500
    --decimal .             1.500 is 1.5

Nothing was written.
```
- **M-7** A way forward that changes the meaning of the data is offered only with its
  consequence stated (`line 2 is then a valid edge`), and only where nothing else in
  that line is wrong.

### 6.2 Warnings

- **M-8** A warning is: `!` and one sentence of what (bold); an empty line; the consequence,
  with numbers; an empty line; what would avoid it, as commands; an empty line; and what
  happens now. One whose consequence fits its first sentence is that one line. It never stops
  the work and never asks.
  What stands over the ways says what they give: `Ways forward:`, or `Faster:`, `To be sure:`.
  In Python it is a `RuntimeWarning` at the caller's line with the same sentences, without the
  symbol and the empty lines, and a `warning` event for `progress=f`.
- **M-9** A warning about a plan is printed before the plan, and its numbers agree with the
  plan's. One that a run learns at a count is printed there, in place of the running line,
  which goes on under it.

| Code in the `warning` event | When | Where |
|---|---|---|
| `read-only` | A result cannot be kept in the graph file, for its disk or because it cannot be written: said before the work when the plan knows it (P-5), else after it. The result is returned, and computed again next time. In Python it is a `RuntimeWarning`. | both |
| `low-disk` | An output, or the scratch of an ingest, may take more than its disk has free: `rows.csv takes up to 12 GB, and 8.0 GB are free on its disk.` An ingest says what is likely: `ingest writes about 9.2 GB of scratch in /tmp, and 8.0 GB are free there.`, and once its work has begun `ingest still writes about …`. Then `The work starts, and stops if the disk fills.`, or `The work goes on, …` (P-5). | the command line's `run --out`, `query --out`, `export` and `compact`; an ingest on both; `Table.write` |
| `old-scratch` | Another stopped run left scratch in the same place (R-10). | the command line's `ingest` |
| `slow-gzip`: `planned #439` | A gzip input is read on one core of several. | — |
| `read-again` | The edges do not fit in the memory that is free beside a run on the memory map, so it reads the file again and again (P-23). Said before the work, or at a count that makes it so. | both |
| `memory-open` | At a count, a run with another ahead: its budget holds what it needs at least and not what is enough (P-22). | both |
| `begins-again` | At a count, what was counted fits the budget only on fewer threads, or without what the session keeps beside the run, which begins again so (P-22). | both |
| `row-numbers` | The first line of a text has one name fewer than each row has fields, the first column counts from 0 or 1, and nothing says that a program numbered the rows (`docs/spec/graph-semantics.md` § 2.3). Said with the summary; the graph keeps it (`info --json`). | both |

A direction that was guessed is not a warning: the `edges` line of the summary states it
(§ 3.4).

**A result that is not kept:**

```console
! The result will not be kept in web.eg: the file cannot be written.
```

**A file that does not fit beside its run.** It names no budget (P-23). Where the passes are
known, the second line ends with them: `…, and 130 MB are free for them: 12 passes read
7.7 GB.`, or for a bound `…: up to 52 passes read 33 GB.` Where the run leaves no memory,
`…, and nothing is free for them.`

```console
! g.eg does not fit in memory beside this run: it is read many times.

  The run holds 943 MB, the edges take 644 MB, and 130 MB are free for them.

  Faster:
    with 515 MB more free on the machine, or in the container's limit

  The run goes on. Ctrl-C stops it safely.
```

**A run that may still need more than its budget.** When what is enough is more than the
machine has, there is no way, and the second line ends with `The budget is 40 GB, and 51 GB
are more than this machine has.`

```console
! communities may need more than its budget, late in the run.

  It needs at least 31 GB, by what it has counted so far, and at most 51 GB, by
  the size of the next quotient graphs. The budget is 40 GB.

  To be sure:
    --memory 51GB           enough,
                            whatever the size of the next quotient graphs

  The run goes on. Ctrl-C stops it safely.
```

For a call that is not deterministic (P-22) the second line is `What it counts changes from run
to run, and 1.9 GB is enough for any. The budget is 620 MB.`, and the way is `enough for sure`.

**A run that begins again** says it in one line: `communities begins again on 4 threads: what
it counted does not fit its budget on 16.`, or where the threads stay, `communities begins again
in less memory: what it counted does not fit its budget.`

**Rows that may be numbered.** The way reads the other table, `skip_lines=1, header=False, …` in
Python:

```console
! Column 1 was taken for row numbers: the first line has one name fewer.

  Ways forward:
    --skip-lines 1 --header no --source 1 --target 2 --directed
                            if the last column has no name
```

**Scratch left by another run:**

```console
! Another stopped run left 12.0 GB of scratch here, 3 days ago.

  It is .everygraph-31a0, from: everygraph ingest transfers.csv --undirected

  Running that command again continues it; to free the space instead, delete the
  directory .everygraph-31a0

  Continuing with this run.
```

**A gzip input**, `planned #439`, or retired if gzip is decompressed on several cores. It
predicts no time (P-19): it states the count of cores. The faster way is offered only if the
disk has room for it.

```console
$ everygraph ingest transfers.csv.gz --source from --target to
! transfers.csv.gz is gzip, which can only be read on one core.

  Reading it uses 1 of 16 cores; an uncompressed copy is read on all 16.

  Faster, if 240 GB of disk can be spared (1.4 TB are free):
    gunzip -k transfers.csv.gz
    everygraph ingest transfers.csv --source from --target to

  Continuing with the compressed file. Ctrl-C stops it safely.
```

**A result that did not converge.** An iterative calculation that reaches its most
iterations before its values settle returns them as they are. Its phase line says so with
its count, `100 iterations, not converged`, and so do the line of a kept result and
`everygraph info`. The warning is of every operation that declares the fact `converged`. It
comes after the result, also when the result is read from the file, and with `--json` and
`--out`:

```console
$ everygraph run pagerank three.eg --damping 1
node   pagerank   rank
1         0.333      1
2         0.333      2
3         0.333      3

3 of 3 rows shown, the highest pagerank first
full result: three.eg · export with --out pagerank.parquet
! pagerank: 100 iterations, not converged.

  The last iteration still changed the values by --tol (0.000001) or more: they
  are not the final ones.

  Ways forward:
    --damping 0.85          the default: the values always settle
```

The way is one with which this call converges:

| The call | The way |
|---|---|
| A damping of 1: the values may swing for ever | the default damping |
| A damping below 1 | `--max-iter N`, `enough for this tolerance`: the change after an iteration is at most the damping times the change before it, and `N` is the least number that is enough by that, rounded up to two digits |
| The 32-bit state, whose rounding can move the values for ever | `--precision full` too |
| A tolerance within the rounding of 64 bits | none; the warning says `The tolerance is below what 64-bit numbers can reach here.` |
| A tolerance of 0 | nothing warns: it asks for a number of iterations and no more. Every line says `100 iterations, as asked`, and the document keeps `"converged": false`. |

- **M-13** A result that did not converge is a success: exit status 0, `"converged": false`
  in the `meta` of the JSON document. In Python it is `warnings.warn(text,
  eg.ConvergenceWarning)`, a `UserWarning`, attributed to the caller's line, whatever
  `progress` says, for Python's filters to show, silence or raise. The table's footer says it
  too: `3 rows · in node order · not converged`.

```text
>>> ranks = g.pagerank(damping=1)
<stdin>:1: ConvergenceWarning: pagerank: 100 iterations, not converged.
The last iteration still changed the values by tol (0.000001) or more: they
are not the final ones. Ways forward: damping=0.85 (the default: the values
always settle).
```

**A result cut short.** A query on nodes stops at its `limit` (a count of the
nodes or rows that it returns; for `path`, of the nodes that its search visits) or its
`timeout` (seconds), and returns what it has. The result itself is marked, and the warning
says where it stopped and how to go further.

- **M-10** "Cut short" means that the answer is partial. It is never used for a table of
  which only some rows are displayed: that is said as `3 of 10,000 rows shown`, and what puts
  these first is said after it: `3 of 40,000 rows shown, the highest in_weight first`.
- **M-11** A result that is cut short is still a success: exit status 0, and `"truncated"` in
  the JSON document.
- **M-12** In Python the warning is `warnings.warn(text, eg.TruncatedWarning)`, a
  `UserWarning`, attributed to the caller's line. It does not depend on `progress=`, because a
  query has none; so a loop of truncated calls prints it once per calling line, and Python's
  filters silence it or make it raise. Python puts `FILE:LINE: TruncatedWarning: ` before the
  text, which therefore carries no `!`. The result's text form says it too, in its footer:
  `cut short at limit=10,000, in hop 2`. A script that never displays the result still hears
  of it.

```text
>>> near = g.khop("0x28c6…1d60", k=2, limit=10_000)
<stdin>:1: TruncatedWarning: cut short: khop stopped at its limit of 10,000
nodes. It was part of the way through hop 2, so the result is partial. To go
further: limit=100_000.
>>> near.truncated
True
```

On the command line the warning has the structure of M-8, without a last line of what
happens now, for the query has finished. The table is on standard output, the footer and the
warning on standard error:

```console
$ everygraph query khop transfers.eg \
      0x28c6c06298d514db089934071355e5743bf21d60 --k 2 --limit 10000 --top 3
node                                        distance
0x21a31ee1afc51d94c2efccaa2092ad1028285549         1
0xdac17f958d2ee523a2206206994597c13d831ec7         1
0xa0b86991c6218b36c1d19d4a2e9eb0ce3606eb48         1

3 of 10,000 rows shown · direction out
! cut short: khop stopped at its limit of 10,000 nodes.

  It was part of the way through hop 2, so the result is partial.

  To go further:
    --limit 100000
```

### 6.3 Notices

Plain sentences with no symbol, each fixed:

| When | Text |
|---|---|
| Clean stop | `Stopped at your request, during PHASE.` and its block (§ 5.4) |
| Continuing | `Continuing the run stopped AGE ago: the input has not changed since.` |
| Kept work cannot be used | the four lines at the end of § 5.4 |
| Dry run | `Dry run: nothing was written.` |
| A file was up to date | `transfers.eg is up to date with transfers.csv: opened, not rebuilt.` |
| A result came from the file | `full result: transfers.eg (cached) · export with --out pagerank.parquet` (dim, under a table on a terminal) |
| A result is printed that no file keeps | `not kept in transfers.eg: the next call computes it again`, and after `--no-keep` or `keep=False` `not kept in transfers.eg, as asked` (dim, under a table) |
| The columns of a result count things that a person can take for one another | `degree: distinct neighbours · edges: each edge · weight: the sum of amount` (dim, under a table on a terminal): the words that are in the names of its columns, which its help and its docstring say too |
| A table has more columns than fit a terminal | `not shown: out_degree, degree · all with --out degrees.parquet` (dim, under it) |
| Components or communities are printed, a row for each | `each node's component: --out components.parquet` (dim, under a table on a terminal) |
| Nodes given to a call are not in the graph, and their rows are empty (Python) | `2 given not in the graph` (in the footer of the table) |
| A copy without results | `✓ to-share.eg · 7.6 GB · the graph alone: 3 results left out · 38 s` |
| The process peaked above its budget only by pages of the graph file | `the process peaked at 9.4 GB resident: the run held 3.9 GB, within its 4.0 GB budget; the rest are pages of lj.eg that the system can drop` (dim, on standard error, without `--json`). It is said only where it is known to be true: on Linux, not for a graph file held in memory, whose pages the system cannot drop, and not in Python, where the interpreter's memory is outside the ledger |
| Serving the map | `Serving on http://127.0.0.1:7461/9f86d081884c7d659a2feaa0c55ad015/`, `For this computer only, and who has this address. Opening your browser.`, then `Ctrl-C to stop.` (dim). The address has a secret, another one at each start: `design/preview/map.md` M11 |

### 6.4 Exit status

The table is `docs/api-sketch.md` § 5.4. A refusal (4), an invalid input (3) and a missing
node (6) have statuses of their own, because a script must tell them apart from a crash or a
typing error. With `--json`, every outcome also puts exactly one document on standard output
(S-2). The help of `ingest` and of `run` ends with them, one line each:

```text
Exit status
  0                     done, or a plan that fits
  1                     a file cannot be read or written, or is in the way
  2                     the command is wrong, or is not for this graph
  3                     the input is not valid: its rows, columns or weights
  4                     not enough memory or disk, or a plan that does not fit
  5                     a file is damaged, or is no graph file
  6                     no such node
  130                   stopped by Ctrl-C
  143                   stopped by SIGTERM
```

### 6.5 Tone

- **T-1** Plain, exact, unhurried. Say what happened, why, with the arithmetic when there is
  one, and what to do next.
- **T-2** No exclamation marks. (`!` appears only as the warning symbol in the first column.)
- **T-3** No "oops", no "simply", and no marketing adjectives: "blazing", "powerful",
  "seamless", "effortless", "amazing", "awesome", "lightning". A comparison that carries its
  number is not marketing (`1 of 16 cores`).
- **T-4** A sentence ends with a full stop. A label-and-value line and a hint do not.
- **T-5** Every error has its ways forward; an error with none is a defect.
- **T-6** The person is never blamed and never addressed by guesswork: say what the file
  contains, not what the person did.
- **T-7** "Nodes" and "edges" everywhere, and in every name that is typed. The user's own
  nouns (`addresses`), where the data reveals them, are for the summary of a card: `planned
  #76`. What community detection finds is "communities", never "groups".
- **T-8** One word, one meaning: "budget" is memory; "limit" is a count of nodes or rows that
  a query returns, never memory or time; "timeout" is seconds; "scratch" is temporary disk;
  "kept" is finished work that will not be repeated; "cut short" is a partial answer.

### 6.6 The first rows

A person who asks for the first rows of a result asks what it is about. So each operation
declares them, with no default. A terminal, a `--json` document, `--top N` and Python's `.top(N)`
show them, and the limit of a query leaves them (`docs/api-sketch.md` § 5.3):

| Operation | First rows |
|---|---|
| `pagerank` | the highest score |
| `kcore` | the highest core |
| `degrees` | the most that comes in: the highest `in_weight`; without a weight `in_edges`; where no edges repeat `in_degree`. On an undirected graph `weight`, `edges`, `degree`, and `out_` in place of `in_` where the file has no lists of incoming edges |
| `triangles` | the most `triangles`; with `use_direction`, the highest `clustering` |
| `components`, `communities` | a row for each group, with its number and its `nodes`, the largest first |
| `bfs` | the nearest to the source, the source first |
| `query neighbors`, `query edges-between` | the highest weight; without a weight the most `edges` |
| `query khop`, `query common-neighbors` | the first in their own order, which says it all: the nearest, or the earliest in the graph. They have no `rank` |

- A tie keeps the order of the graph, and of groups the order of their numbers. A row without a
  value is not among them.
- The nodes that happen to be first in the graph answer nothing. A pipe and `--out`, which give
  every row, have the order of the graph.
- `components` and `communities` print their groups in a pipe too. The first nodes of the
  largest one all say 0. The group of each node leaves through `--out`, and in Python the table
  has it.
- `--by COLUMN`, and `by=` in Python, take any other column of numbers, the largest first. On a
  terminal it then stands first. A name that is no such column is refused before any work:

```console
✗ degrees has no column amount to rank by.

  Ways forward:
    --by in_weight          or in_edges, in_degree, out_weight, out_edges,
                            out_degree, degree

Nothing was changed.
```

---

## 7. Notebook specifics

A notebook shows the piped text form of every output today. The cards of the notebook page
of the design system are `planned #76`. The notebook is not a fourth design:
each card is the text form, with the same facts in the same order. What this contract asks
of them:

- one card per operation, driven only by the events of § 4.6, updated in place;
- the plan card, the progress card and the error card show exactly the fields of § 3.2,
  § 4.3 and § 6.1; only the progress card may add one fact, the peak memory against the
  budget; the error's traceback is folded, not removed;
- interrupting the kernel is a clean stop (C-6), and the card ends in the stop block;
- a result cut short says so on its own card, and Python's warning is issued as well (M-12);
- cards follow the notebook's theme, never the operating system's;
- a display with no JavaScript (a static page, a log) falls back to the piped text form.

---

## 8. Test hooks

**H-0, the precondition.** All of this text is produced in one place (`everygraph-host`) by a
renderer that is a pure function of the events, the surface, the style and the width, with no
clock and no probe of its own. The planner takes what the operating system reports, and the
clock, as inputs. Every message lives in one catalogue
(`crates/everygraph-host/src/message/`). So the tests below need no real graph.

**No test depends on wall time measured under load.** Tests in the suite use a fake clock or
count work. Figures in seconds are measured only by the benchmark harness on an idle machine
(`CONTRIBUTING.md`, "Numbers").

Paths are under `crates/`, and `cli`, `host`, `engine`, `ingest`, `io`, `py` and `memtest`
stand for `everygraph-cli` and so on.

| Rules | What the test does | Where |
|---|---|---|
| S-1, S-2, G-20 | Runs each command with the two streams captured apart. With `--json`, standard output parses as exactly one document, valid against its schema, in every outcome: a result, a plan, an error, a stop. Without it, standard output is the result in its piped form, and standard error holds no result row. With standard output on `/dev/full`, each command has exit status 1 and says so; on a closed pipe it says nothing. | `cli/tests/all/` (`commands.rs`, `ingest.rs`, `output.rs`) |
| S-3, M-13 | `progress=False` writes nothing to either stream; `progress=f` gives `f` the events and writes nothing. A run that did not converge records one `ConvergenceWarning` at the calling line. | `py/tests/test_progress.py`, `py/tests/test_kernels.py` |
| M-12 | The same for a `khop` stopped at its limit: one `TruncatedWarning`, silent when it is ignored, raised under `"error"`, and the footer that says it. | `py/tests/test_queries.py` |
| S-4, P-4 | Every command runs to completion with standard input closed. | `cli/tests/all/support/mod.rs` |
| S-5 | The same command under two locales prints identical bytes. | `planned #1027` |
| S-6 – S-9, W-1 – W-6, G-14, N-1, N-2 | Recorded events are rendered for each surface, style and width, and compared with the words of the previews and with golden files. The formatters are tested on a table of inputs and strings. | `host/tests/all/render.rs`, `host/tests/all/text.rs`, `cli/tests/golden/` |
| S-10 | A long command in a pseudo-terminal with `TERM=dumb`, and with `--progress=plain`, writes one line per finished phase, with no carriage return and no bar. | `cli/tests/all/commands.rs`, `py/tests/test_progress.py` |
| P-1, P-5, P-16 – P-18 | A refused operation writes nothing. Each check of P-5 fails in turn and gives its refusal. With a fake probe: a budget above the machine is a usage error before any plan; one above the free memory runs, with the second `budget` line. With scratch in `/dev/shm`, an ingest of a compressed input followed through the budgets that its refusals name completes, with the same figures on both surfaces. | `cli/tests/all/ingest.rs`, `cli/tests/all/disk.rs`, `py/tests/test_surfaces.py` |
| P-2 | Planning an ingest reads no more than the sample, counted by the read counters. | `cli/tests/all/ingest.rs` |
| P-3 | One byte of counted work under `B_PLAN`, and at it: no plan block and no progress, then both. An ingest of a small file prints its headline and summary. | `cli/tests/all/commands.rs`, `py/tests/test_progress.py` |
| P-6 – P-8, P-10, P-12 – P-15 | The words of each plan and refusal come from its document: the reason with its ratio, the parts of the need, the smallest budget and the ways, on each surface. | `host/tests/all/render.rs`, `host/tests/all/explain.rs`, `engine/tests/planner/` |
| P-9 | Each result and the `result` event record the estimate and the actual of the same budget, also when the actual is 0. The no-OOM suite asserts that the peak never passes `peak_memory_bytes.high`. | `engine/tests/all/run.rs`, `py/tests/test_read.py`, `memtest/tests/cgroup.rs` |
| P-11 | With stated figures of a system, and with none, the default budget follows the rule. The Linux probe runs on fake cgroup trees; on macOS and Windows the figures are compared with the system's own. Two graphs of one process share the budget. | `core/tests/all/system_memory.rs`, `io/tests/all/memory_query.rs`, `io/tests/commit_limit.rs`, `io/tests/job_memory_limit.rs`, `engine/tests/planner/` |
| P-19, P-20 | The plan's schema has no key in seconds outside `measured`. A run with a fake clock and fake read counters fills `measured` with the rates that the counters give. | `engine/tests/planner/documents.rs`, `engine/tests/measured.rs` |
| P-21 | The no-OOM suite runs each operation in a control group whose hard limit is its budget. The heap beyond the ledger stays within `16 MiB + t × 2 MiB`; kept blocks and bytes not yet on the drive leave room for the whole reserve. The validation matrix runs each cold cell of the planner's choice again under its tight limit. | `memtest/tests/cgroup.rs`, `io/tests/`, `engine/tests/planner/admission.rs`, `tools/matrix.py` |
| P-22 | At budgets between what is held until the checkpoint and the upper bound, a run goes to its checkpoint, then continues or is refused with the exact smallest budget; a run at that budget succeeds, and one byte less is refused. An operation that counts twice, at budgets on each side of its first count, of its exact need and of what is enough: the refusal with both figures, the warning, the run that begins again. The communities of graphs on each side of each figure, and their fast mode many times at what its refusals call enough. With each reservation refused in turn, and with statistics that lie, a run ends with its result or with the refusal, the ledger back at its start and the graph file unchanged. An ingest is refused at most once at each of its two checkpoints, and completes in what the first calls enough. | `engine/tests/planner/checkpoints.rs`, `engine/tests/planner/faults.rs`, `engine/tests/planner/builds.rs`, `host/tests/all/counts.rs`, `cli/tests/all/commands.rs`, `cli/tests/all/ingest.rs`, `py/tests/test_kernels.py`; the fuzz target `stats` |
| M-14 | Tables as spreadsheets, an accounting system and banks save them: each is its graph, or a refusal whose option reads it. Each way of a refusal is followed on both surfaces. | `cli/tests/all/tables.rs`, `py/tests/test_surfaces.py` |
| P-23, G-24 | A graph under a limit below and above what holds its edges beside the run, and a small budget with much free memory: the plan says it, or says nothing. Under a hard limit, a run with the memory that was named reads the edges from the disk once, and with less it reads them again. The recorded events of each. | `host/tests/all/counts.rs`, `host/tests/all/progress.rs`, `memtest/tests/cgroup.rs`, `py/tests/test_progress.py` |
| M-5, G-15 – G-17, G-19 | Every document that a test produces is validated against the schemas of this document and of `docs/api-sketch.md` § 5.3, read from the documents themselves. On recorded streams: `plan` first, exactly one final event, one final `phase` event per phase, one `job` in all. | `py/tests/conftest.py`, `py/tests/test_progress.py`, `everygraph-fixtures/src/schema.rs` |
| G-1, G-2, G-21 | Every phase name of the registry matches `^[a-z]{1,11}$`, and the phases of a run are those of its plan. In every phase `done` never goes down and reaches the total before the final event. | `py/tests/test_progress.py`, `py/tests/test_kernels.py` |
| G-5 – G-10 | The detail of a running line on stated counts. The same properties on every recorded stream, and the redraws under a fake clock, are `planned #1027`. | `host/tests/all/progress.rs` |
| G-3, G-4, G-11 – G-13 | A run that continues, a kept result, and a result block with each of its lines, whose counts add up to the rows read. | `cli/tests/all/commands.rs`, `cli/tests/all/ingest.rs` |
| G-22, G-23, G-25 | A file with one of each: the lines on each surface, and the counts in the documents and in `info`. The weights of the tables that programs save, against their edges. Six graphs, exported: the line, and `left_out` in the document. | `cli/tests/all/ingest.rs`, `cli/tests/all/tables.rs`, `cli/tests/all/export.rs` |
| G-18, C-5, C-6 | A callback that raises: the exception propagates after a `stopped` event, and C-2 and C-3 hold. An interrupt during a call yields the stop block and a plain `KeyboardInterrupt`, after which the graph still answers. | `py/tests/test_read.py`, `ingest/tests/all/resume.rs` |
| R-1 – R-10, C-1 – C-3, C-7 – C-9 | At each phase of an ingest: a stop, then what is on the disk is what the stop block names; the same command again with other threads and another budget gives the same bytes. A crash is put between every write step. Each row of R-7 has its line. A failure in each phase leaves the scratch gone, or exactly what the error's last line says. | `ingest/tests/all/resume.rs`, `ingest/tests/all/crash.rs`, `ingest/tests/all/faults.rs`, `cli/tests/all/ingest.rs` |
| C-4 | The work between two checks stays within the bounds in every kernel, and the 2 s bound is measured on an idle machine: `planned #298`. The build has its test. | `ingest/tests/all/resume.rs` |
| M-1 – M-4, M-6 – M-9 | Each kind of error and warning on each surface. The corpus of malformed inputs gives `file:line` locations that are checked against its own index. | `host/tests/all/render.rs`, `ingest/tests/all/corpus.rs`, `cli/tests/all/words.rs` |
| M-10, M-11 | A query stopped at its limit exits with 0 and has `"truncated"` in its document. | `cli/tests/all/queries.rs` |
| T-2 – T-5, T-7, T-8 | A lint over the catalogue: forbidden words, exclamation marks, full stops, ways forward, one meaning for a word: `planned #1027`. Today every refusal of an operation and every usage error is tested for its ways. | `engine/tests/planner/registry.rs`, `cli/tests/all/commands.rs` |
| T-1, T-6 | Not mechanical: read in review, where each new message shows in a golden file. | — |

Two checks read this document. `docs/tools/check_transcripts.py`: every code block is within
80 columns, also in ASCII, and redrawn lines within 78; the JSON parses; every rule is in the
first column of this table; and each ASCII, piped and narrow block of § 4.5 is the rendering
of the blocks that it is marked as derived from. `docs/tools/check_schemas.py`: the schemas of
this document and of `docs/api-sketch.md` are valid, the references between them resolve,
every example validates, and documents with a mistake are rejected.
