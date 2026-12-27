# Preview — the command line

**Approved by the owner on 2026-11-25. Not working software.** All figures are invented
to show shape and tone. In each **Choice** the option marked ★ is the decision. Later rows
of `design/DECISIONS.md` change some details of this page. `docs/ux-contract.md` and
`docs/api-sketch.md` are the current reference for commands and messages.

The command is `everygraph` (the short `eg` is already another program on PyPI).

> **Choice 1 — a short alias?**
> ★ **A.** `everygraph` only; people add their own shell alias.
> **B.** Also install a short alias. Candidates that looked free: `evg`, `egr`.

---

## 1. From a file to a map, three commands

```console
$ everygraph ingest transfers.parquet --source from --target to --weight value --time block_time
transfers.parquet · 38.2 GB · 1,830,402,118 rows

  ids       hex addresses (20 bytes) · ~212 M distinct
  edges     directed · duplicates kept as events · self-loops dropped
  columns   value → weight · block_time → time · ignored: gas, nonce, input

  machine   16 cores · 61 GB RAM (16 GB free) · 1.4 TB free on disk
  budget    8.0 GB memory (default)
  plan      build on disk — the graph is 4.6× the memory budget
  needs     peak 5.9 GB · 61 GB scratch · result 9.3 GB

  reading       ████████████████  1,830,402,118 rows          1 min 41 s
  identifiers   ████████████████  212,418,907 addresses            38 s
  building      ████████████████  2,048 parts                      59 s
  checking      ████████████████  sorted · symmetric counts        12 s

✓ transfers.eg · 9.3 GB · 212,418,907 nodes · 1,830,397,917 edges · 3 min 30 s
  dropped: 4,201 self-loops
  next: everygraph map transfers.eg
```

```console
$ everygraph map transfers.eg
  communities   ████████████████  31,960 · modularity 0.603            2 min 11 s
  hierarchy     ████████████████  6 zoom levels                              18 s
  layout        ████████████████                                             41 s
  tiles         ████████████████  1,204,118 tiles                         1 min 2 s

✓ transfers.egmap · 4.1 GB · 4 min 12 s
  open it:   everygraph open transfers.eg
  share it:  everygraph map transfers.eg --out shared.egmap --reveal summary
```

```console
$ everygraph open transfers.eg
Serving on http://127.0.0.1:7461 (this computer only) — opening your browser.
Ctrl-C to stop.
```

> **Choice 2 — how much does it say?**
> ★ **A.** As above: a summary of what it understood, the plan with the memory, scratch
> and output it needs, one line per phase, a result line and a suggested next command.
> The plan never predicts a time; time appears only as measured, while and after it runs.
> **B.** Quiet by default (one progress line, one result line); the detail with `-v`.

> **Choice 3 — does it wait for a yes?**
> ★ **A.** It starts immediately; `--dry-run` shows the plan without running.
> **B.** It asks "Proceed? [Y/n]" when the job needs more than 20 GB of scratch;
> `--yes` skips the question.

> **Choice 4 — default memory budget**
> **A.** A fifth of free RAM: polite on a shared machine, slower.
> ★ **B.** The smaller of a share of the memory the process may use (the container's
> limit when there is one, otherwise the physical memory) and the memory available when
> the run starts, less a reserve for memory outside the engine's ledger. Close to
> DuckDB's default memory limit; the share is set when the planner is built.
> **C.** Everything that is free.

---

## 2. When it does not fit

```console
$ everygraph run communities transfers.eg --memory 4GB
✗ Not enough memory for this step.

  communities needs 5.6 GB: 5.1 GB for per-node state (212,418,907 nodes × 24
  bytes), and 500 MB for buffers and the graph's indexes. The budget is 4.0 GB.
  The edges stay on disk either way.

  Ways forward:
    --memory 6GB            the smallest budget that works

Nothing was changed.
```

### What the plan holds, and a refusal found during the run

`explain` lists what the peak holds, one row each, with the count behind it. A row whose
figure is an upper bound starts with `≤`; a row that can move to disk ends with `· spills`.

```console
$ everygraph explain pagerank twitter.eg
pagerank on twitter.eg · 41.6 M nodes · 1.47 B edges

  machine   16 cores · 61 GB RAM (40 GB free)
  budget    8.0 GB memory (default)
  plan      streamed · direct reads — the edges (6.2 GB)
            do not fit beside the budget

  at its peak
    ranks, twice        41.6 M × 16 bytes     666 MB
    out-degrees         41.6 M × 4 bytes      166 MB
    graph index                               333 MB
    read windows        16 × 4 MiB             67 MB
    outside the ledger  reserve                48 MB
  needs     peak 1.28 GB · no scratch · result 333 MB
```

A refusal names two budgets when they differ: the smallest that works, on one thread,
and the one for all threads.

```console
  Ways forward:
    --memory 6GB    the smallest budget that works (1 thread)
    --memory 9GB    the budget for all 16 threads
```

Some sizes are known only during the run (the levels of community detection). The run
then stops at its checkpoint, after the progress lines, with the figure now counted
exactly; the file is not changed.

```console
$ everygraph run communities transfers.eg --memory 6GB
  communities   ████████░░░░░░░░  level 2               2 min 4 s

✗ Not enough memory to go on.

  Level 2 has 9,402,117 communities and 1.1 B links:
  it needs 7.2 GB, now counted exactly. The budget is 6.0 GB.

  Ways forward:
    --memory 8GB    the smallest budget that works for this graph

Nothing was changed.
```

## 3. Questions from the terminal

```console
$ everygraph run pagerank transfers.eg --top 5
node                                         pagerank    rank
0x28c6c06298d514db089934071355e5743bf21d60   0.00412907     1
0xdac17f958d2ee523a2206206994597c13d831ec7   0.00388114     2
0xa0b86991c6218b36c1d19d4a2e9eb0ce3606eb48   0.00301775     3
0x21a31ee1afc51d94c2efccaa2092ad1028285549   0.00214466     4
0x7a250d5630b4cf539739df2c5dacb4c659f2488d   0.00198203     5

5 of 212,418,907 rows shown
full result: transfers.eg · export with --out pagerank.parquet

$ everygraph run pagerank transfers.eg --out pagerank.parquet
✓ pagerank.parquet · 6.1 GB · 212,418,907 rows · 48 s · also kept in transfers.eg

$ everygraph run pagerank transfers.eg --out pagerank.parquet --no-keep
✓ pagerank.parquet · 6.1 GB · 212,418,907 rows · 2 min 11 s

$ everygraph query path transfers.eg 0x4f3a8c…91bc 0x9e12d0…07aa --max-hops 5
# (addresses shortened here; the command takes them in full)
4 hops · 1.3 ms
0x4f3a…91bc → 0x77e0…c1d4 → 0xb81c…5520 → 0x02fd…a9e3 → 0x9e12…07aa
```

The file of the graph keeps the result, and the same call reads it from there. The last
line says so whenever the file holds it, and `run --help` says it before the options:

```console
$ everygraph run pagerank --help
…
The result is kept in GRAPH, and the same call reads it from there.

Options:
      --no-keep    Calculate the result, and leave GRAPH as it is
…
```

With `--no-keep` the result is neither read from the file nor written there: `transfers.eg`
stays the same byte for byte.

> **Choice 5 — command shape**
> ★ **A.** Verb then thing: `everygraph run pagerank FILE`, `everygraph query path FILE A B`.
> **B.** Flat: `everygraph pagerank FILE`, `everygraph path FILE A B` — shorter, but the
> list of top-level commands grows with every algorithm.

> **Choice 6 — numbers for people or for programs?**
> ★ **A.** Readable on a terminal (thousands separators, aligned columns) and plain
> machine-readable output when piped or with `--json` / `--out file.parquet`.
> **B.** Always plain; readability is the job of other tools.

---

## 4. Looking at what you have

```console
$ everygraph info transfers.eg
transfers.eg · 9.3 GB · created 2026-11-24 from transfers.parquet

  nodes   212,418,907      edges   1,830,397,917 (directed, with duplicates as events)
  ids     hex addresses    time    2024-01-01 … 2024-12-31
  columns value (weight), block_time (time)

  computed so far
    degrees                           at ingest
    communities (Leiden, repeatable)  31,960 · 2 min 11 s · 2026-11-24
    pagerank                          41 s · 2026-11-24
    map                               transfers.egmap · 4.1 GB

$ everygraph compact transfers.eg --drop-results --out to-share.eg
✓ to-share.eg · 7.6 GB · the graph alone: 3 results left out · 38 s

$ everygraph doctor
  cores        16 physical (32 threads)         ✓
  memory       61 GB · 44 GB free               ✓
  scratch      /tmp on the same disk · 1.4 TB   ✓
  limits       no container memory limit        ✓
  graphics     discrete GPU found               ✓  the map will be smooth

  Default budget: 8.0 GB, the smaller of a share of the 61 GB this process may
  use and the 44 GB free now, less a reserve.
  Read rates are measured during each run; explain shows them after it.
```

---

## 5. Details of style

> **Choice 7 — colour and symbols**
> ★ **A.** Restrained colour (green ✓, red ✗, dim secondary text), Unicode bars; plain
> ASCII automatically when the terminal cannot show them or output is piped.
> **B.** No colour, ASCII only, always.

> **Choice 8 — large numbers**
> ★ **A.** Exact with separators in results (`1,830,397,917`), rounded in running text
> (`~212 M distinct`).
> **B.** Always exact. **C.** Always abbreviated (`1.83 B`).

> **Choice 9 — sizes**
> ★ **A.** `GB` meaning 10⁹ bytes, as disks and most tools show. **B.** `GiB` (2³⁰),
> technically unambiguous, unfamiliar to many.

> **Choice 10 — language**
> ★ **A.** English only for 0.1. **B.** Messages translatable from the start (Italian
> first) — more work in every message, forever.
