# Preview — what a new user met

**Decided 2026-12-25** (#632, #837, #281, #1021, #833). A trial of `dev` as a new user
found lines that are false, late or missing. Each choice draws its forms; the one marked
★ is built, with its reason. The figures are invented to show the shape. Python has the
same words where § 6.1 of `docs/ux-contract.md` says so.

---

## U1. Identifiers that start with a zero

A text file whose first lines hold `00100` is read as integers **today**, so `00100` and
`100` are one node and nothing says so.

> **U1 — the kind of such a column.**
> ★ **A.** It is text, and the `ids` line says why with the first such identifier. *Two
> codes that differ are two nodes; who sees the line knows it.*

```text
  ids       text (00100 starts with a zero: as an integer it would be 100)
```

> **B.** Integers, with a warning. *It keeps a wrong graph as the default.*

One that comes after the lines that decide the kind is an invalid identifier, in the
approved form of `some identifiers do not fit their column`:

```text
error: Cannot read zips.csv: some identifiers do not fit their column.

  zips.csv:1204 00100 starts with a zero: as an integer it would be 100
  1 identifier in all.

  Ways forward:
    --ids string            read every identifier as text

Nothing was written.
```

## U2. Two formats that look like an edge list

A Matrix Market file, and a KONECT file of two kinds of node, are read as edge lists
**today**, and the graph is wrong: the line of sizes becomes an edge, and node 1 of one
kind is node 1 of the other.

> **U2 — such a file, until it is read.**
> ★ **A.** It is refused from its first line, before the read, as an invalid input (exit
> status 3), with what to change in it. *A wrong graph in silence is the worst answer.*

```text
error: Cannot read rect.mtx: it is a Matrix Market file, which is not read yet.

  Its line of sizes would be read as an edge.

  Ways forward:
    remove the lines that start with % and the line of sizes after them

Nothing was written.
```

```text
error: Cannot read out.films: its first line, % bip, declares two kinds of node.

  Both count from 1, so node 1 of one kind would be node 1 of the other.

  Ways forward:
    put a prefix on the identifiers of one column

Nothing was written.
```

> **B.** The lines that are not edges are skipped. *Then the direction, the weights and
> the two kinds are lost with no word.*

## U3. An output that cannot be written

**Today** a run computes its result, then finds that the directory of `--out` is not
there, and the result is lost.

> **U3 — when it is said.**
> ★ **A.** Before the work, with the approved words of a failed write. When the output
> fails after the work (the disk filled up) and the result was kept in the graph file,
> the last line says so instead of `Nothing was written.`

```text
error: Cannot write results/pr.csv: No such file or directory.

  Ways forward:
    check that the directory exists, can be written and has room

Nothing was written.
```

```text
error: Cannot write pr.csv: No space left on device.

  Ways forward:
    check that the directory exists, can be written and has room

The result is kept in g.eg: once there is room, run the same command again.
```

## U4. A result that cannot be kept in the graph file

The disk has no room for the result, or the graph file cannot be written. **Today** the
plan says `result 32 MB in g.eg` beside `800 kB free on disk`, and the end of the run says
that the result was not kept.

> **U4 — when only keeping it is not possible.**
> ★ **A.** The run starts, and one line says it before the work; the plan's `result` says
> it too. *The result is still printed or written to `--out`; a refusal would forbid a
> run that works, and a warning of five lines says no more than this one.*

```text
! The result will not be kept in g.eg: it needs 32 MB, and 800 kB are free.
```

```text
! The result will not be kept in g.eg: the file cannot be written.
```

```text
  needs     peak 158 MB · no scratch · result 32 MB, not kept
```

> **B.** The run is refused.

With no room for `--out` the run is refused before the work, as § 3.5 of
`docs/ux-contract.md` draws `Not enough disk space for this step.`

## U5. A result that is never kept

`communities` keeps nothing in the graph file **today**, and nothing says so.

> **U5 — until it is kept (#281).**
> ★ **A.** The grey line under the table says it.

```text
10 of 3,155 rows shown · not kept in g.eg: the next call computes it again
```

## U6. A run whose file does not fit beside it

**Drawn again on 2026-12-26** (#1021): the first form named a budget, `--memory 1.7GB`.
The memory for the pages of the graph file is not in the budget. It is what the machine
has free, or what a container's limit leaves, beside the run. So a small budget on a
machine with free memory reads the file once, and a larger one would change nothing.

A run whose graph file does not fit in that memory reads it many times: seconds become
many minutes. **Today** nothing says so.

> **U6 — how it is said.**
> ★ **A.** A warning before the work, in the form of M-8, with what is missing; the
> running line says how much was read. *The run is right and only slow: what it costs is
> said, and the user decides.*

```text
! g.eg does not fit in memory beside this run: it is read many times.

  The run holds 943 MB, the edges take 644 MB, and 130 MB are free for them.

  Faster:
    with 514 MB more free on the machine, or in the container's limit

  The run goes on. Ctrl-C stops it safely.
```

```text
  kcore     round 12 · 38 GB read, 59 times the edges
```

- Only a run that reads the edges through the graph file's map says it. The plan of a
  stream says already that it reads in passes.
- Where the number of passes is known, the second line ends with it: `…, and 130 MB are
  free for them: 12 passes read 7.7 GB.`
- The bytes read are the process's reads from the disk, on Linux; elsewhere the running
  line has the round alone.

> **B.** The least budget is raised to the one that holds both. *A run that ends slowly
> would be refused.*

## U7. The other lines

> **U7 — the words, one by one** (★ all).

- **A result file that is there already.** It is not a graph, and the way is about a
  result:

```text
error: pr.parquet exists.

  Ways forward:
    --out FILE              write the result under another name
    --overwrite             replace it

Nothing was written.
```

- **A graph file that was cut.** `info`, `run` and `verify` say the same, and Python
  raises `CorruptFile` with it:

```text
error: t.eg is damaged: it ends at 1.0 MB, and its contents need 37.0 MB.

  Ways forward:
    read the input again

Nothing was changed.
```

- **A text file given as a graph,** `run pagerank edges.txt` or `eg.open("edges.txt")`:

```text
error: edges.txt is not a graph file.

  Ways forward:
    everygraph ingest edges.txt
                            read it as a file of edges

Nothing was changed.
```

- **JSON lines:** the sentence is that of D6 of [`own-data.md`](own-data.md).

- **A name that is almost right,** of an operation, an option or a command, has the words
  that `docs/api-sketch.md` approves for Python; the rest of the message stays. An
  operation given as a command names the whole command:

```text
error: Unknown algorithm pagernk: did you mean pagerank?
error: Unknown option --tpo: did you mean --top?
error: Unknown command pagerank: did you mean everygraph run pagerank?
```

- **The least budget** that a refusal offers is one that works on that machine (`20MB`),
  the same on both surfaces, and its reason does not name the allocator: `what the
  process itself takes, whatever it does`.
- **`next: everygraph compact`** is offered when what it frees is a fifth of the file or
  more.
- **Data in memory given to `eg.read`:** `TypeError: read() takes the path of a file, not
  a DataFrame. Write it to a file first: df.to_parquet("edges.parquet")`.

---

### The choices, in short

| Choice | ★ Built |
|---|---|
| U1 identifiers that start with a zero | text, and the `ids` line says why |
| U2 Matrix Market, two kinds of node | refused from the first line |
| U3 an output that cannot be written | said before the work; after it, what was kept |
| U4 a result that cannot be kept | the run starts, one line says it before the work |
| U5 a result that is never kept | the line under the table says it |
| U6 a run whose file does not fit beside it | a warning with what is missing; the run goes on |
| U7 the other lines | the words above |
