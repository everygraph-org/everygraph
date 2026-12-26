# Preview — refusals and ways forward the contract does not draw yet

**For the owner's eye** (#833), R8 decided 2026-12-26 (#1021). Eight cases where the
command line or Python prints words that no approved page gives, so the code prints the
nearest approved form today, which is wrong or misleading in each. Each choice draws two
or three forms; the recommended one is first, marked ★, with its reason. Nothing here is
built until the owner approves it.

**The figures are invented** to show the shape, on a machine of 16 cores and 61 GB with
40 GB free, so the default budget is 8.0 GB. A block marked **Today** is what `dev`
prints now, with the same invented figures. Every other line fits 80 columns. The text
is the same on both surfaces where § 6.1 of `docs/ux-contract.md` says so; Python's
form is drawn only where it differs.

---

## R1. A reservation refused in the middle of a run

A run holds its plan's reservations. When a reservation past the plan happens anyway
(statistics in the file that do not match the data, an operation with no bound), the
ledger refuses it, and P-22 says the run ends with the plan's refusal document, `when`
set to `checkpoint`. **Today** it ends with the error of one reservation, whose figures
say little to a user (what one buffer needed and how much was left):

```text
$ everygraph run kcore web.eg --memory 300MB
  kcore         ████████░░░░░░░░  2 of 4 passes                         21 s

✗ Not enough memory for this step.

  kcore needs 19.2 kB for spare. The budget is 300 MB, and 1.3 kB of it was
  left.

  Ways forward:
    --memory 310MB          at least this; the whole run may need more

Nothing was changed.
```

> **R1 — a run that needs more than its plan counted.**
> ★ **A.** The headline of a refusal at a checkpoint, and a sentence that says what
> went past the plan, in the figures of the whole run: what it held when it was
> refused, and what its plan counted. *The document is the plan's refusal (P-22), and
> the user learns the one fact that matters: the plan was wrong for this graph, by how
> much.*

```text
✗ Not enough memory to go on.

  kcore needs at least 300 MB, more than its plan counted (271 MB): the graph's
  statistics do not match its data. The budget is 300 MB.

  Ways forward:
    --memory 310MB          at least this; the whole run may need more
    everygraph verify web.eg --deep
                            checks the statistics against the data

Nothing was changed.
```

> **B.** Today's sentence under the headline of a refusal at a checkpoint, and the keys
> of the plan's refusal in the document.

```text
✗ Not enough memory to go on.

  kcore needs 19.2 kB more for spare. The budget is 300 MB, and 1.3 kB of it
  was left.
```

- The document is `InsufficientBudget` with `when: "checkpoint"`, `step` the operation,
  `needs_bytes` what the run held plus what it asked for, and `smallest_budget_bytes`
  `null`: the run does not know the least that would work.

## R2. A read refused after its plan

A compressed input is planned on a guess of its plain text; once the plain copy is
written, the build is planned again on a sample of the copy, and can be refused there
(G-16, P-22). **Today** that refusal has the words of a refusal before any work, after
the progress line of the copy, and its figure can equal its budget:

```text
>>> g = eg.read("edges.csv.gz", memory="28MB")
  reading       ████████████████  1.2 GB · 48,211,907 rows                 9 s
Traceback (most recent call last):
  …
InsufficientBudget: read() needs 27.7 MB on 1 thread: 8.2 MB for the text blocks
in flight, 14.1 MB for the memory outside the ledger and 5.4 MB for the rest;
the budget is 27.7 MB.
```

> **R2 — the words of a read refused once its plain copy is written.**
> ★ **A.** The headline of a refusal at a checkpoint, and a lead that says what the copy
> showed, then the approved P-13 sentence. *It says why a plan that fit is refused now,
> and the figures are those of the plan made on the copy.*

```text
✗ Not enough memory to go on.

  The plain copy of edges.csv.gz holds 1.2 GB, more than the 400 MB its plan
  guessed. ingest needs 31.8 MB on 1 thread: 8.2 MB for the text blocks in
  flight, 14.1 MB for the memory outside the ledger and 9.5 MB for the rest. The
  budget is 28.0 MB.

  Ways forward:
    --memory 32MB           the least it needs (1 thread); the per-node state
                            needs more, by the input

Nothing was written.
```

```text
InsufficientBudget: read() cannot go on: the plain copy of edges.csv.gz holds
1.2 GB, more than the 400 MB its plan guessed, so it needs 31.8 MB on 1 thread:
8.2 MB for the text blocks in flight, 14.1 MB for the memory outside the ledger
and 9.5 MB for the rest; the budget is 28.0 MB.
```

> **B.** Today's words, with the headline `Not enough memory to go on.` only.

- The plain copy is kept in the job's scratch directory (§ 5.2), so the way forward
  does not write it again.

## R3. The ways forward of a budget from `EVERYGRAPH_MEMORY`

A budget above the machine is a usage error (P-16). When the budget came from the
variable, **today** its ways name `--memory`, which works (a flag wins over the
variable), and `leave out --memory`, which is false: there is no `--memory` to leave
out.

```text
$ EVERYGRAPH_MEMORY=80GB everygraph run pagerank web.eg
✗ The memory budget is more than this machine has.

  EVERYGRAPH_MEMORY=80GB asks for 80.0 GB; this machine has 61 GB of memory in
  all.

  Ways forward:
    --memory 40GB           what is free now
    leave out --memory      the default: 8.0 GB now

Nothing was changed.
```

> **R3 — the ways of a usage error of the variable.**
> ★ **A.** The ways change the variable, where the budget was set, in the words of the
> option's ways; on the command line and in Python alike. *The user fixes the setting
> that is wrong, once, for every later call; `leave out` reads the same for a flag and
> a variable and does not depend on the shell.*

```text
  Ways forward:
    EVERYGRAPH_MEMORY=40GB       what is free now
    leave out EVERYGRAPH_MEMORY  the default: 8.0 GB now
```

> **B.** The flag first, which wins over the variable, then leaving the variable out.

```text
  Ways forward:
    --memory 40GB                what is free now
    leave out EVERYGRAPH_MEMORY  the default: 8.0 GB now
```

- `info` and `verify`, which take no `--memory`, already offer the variable
  (`EVERYGRAPH_MEMORY=19MB  at least this; …`, P-11): A gives every command one form.
- In Python the variable is read once, when the package first needs the process's
  budget, so `EVERYGRAPH_MEMORY=40GB` is a setting for the next session; A writes it
  as it is set in a shell.

## R4. A refusal for memory whose budget came from `EVERYGRAPH_MEMORY`

A call refused for memory (P-13) offers the smallest budget that works. **Today** it
types `--memory`, which wins over the variable, so it works, but the variable stays too
small for every later call.

```text
$ EVERYGRAPH_MEMORY=4GB everygraph run communities transfers.eg
✗ Not enough memory for this step.

  communities needs 5.6 GB: 5.1 GB for per-node state (212,418,907 nodes × 24
  bytes), and 500 MB for buffers and the graph's indexes. The budget is 4.0 GB.
  The edges stay on disk either way.

  Ways forward:
    --memory 5.6GB          the smallest budget that works
```

> **R4 — the ways of a call whose budget came from the variable.**
> ★ **A.** As today: `--memory`. *A refusal is about one call; the flag changes that
> call only and works on every shell. R3 is different: there the variable itself is
> wrong for any call.*

> **B.** The variable, as R3 A.

```text
  Ways forward:
    EVERYGRAPH_MEMORY=5.6GB  the smallest budget that works
```

## R5. Free disk when scratch and output are on two drives

The `machine` line gives the free disk "where scratch and output go" (§ 3.4). **Today**
it gives the output's drive only, also when the scratch is on another one:

```text
  machine   16 cores · 61 GB RAM (40 GB free) · 1.4 TB free on disk
```

> **R5 — two drives.**
> ★ **A.** One figure when both are on one drive, as today; two when they differ, each
> named, the line broken after the comma and continued under the value (E16). *The
> plan's scratch and result figures are then each checked against their own drive.*

```text
  machine   16 cores · 61 GB RAM (40 GB free) · 1.4 TB free for scratch,
            220 GB free for the output
```

> **B.** A `disk` line of its own under `machine`, always.

```text
  machine   16 cores · 61 GB RAM (40 GB free)
  disk      1.4 TB free for scratch (/data/tmp) · 220 GB for the output
```

## R6. `info` when the identifier dictionary does not fit its budget

`info` opens the identifier dictionary to say what kind the identifiers are. **Today**,
when the budget does not hold the dictionary, it prints `unknown` and does not say why:

```text
$ EVERYGRAPH_MEMORY=500MB everygraph info transfers.eg
transfers.eg · 9.3 GB · created 2026-11-24 from transfers.parquet

  nodes       212,418,907
  edges     1,830,397,917 · directed · duplicates kept as events
  ids       unknown
```

> **R6 — the kind of the identifiers.**
> ★ **A.** `info` reads the kind from the dictionary's header, which needs no budget, so
> the line is always the kind (`hexadecimal (40 digits)`), and nothing new is printed.
> *The kind is a fact of the file; a budget should not hide it.* It needs a reader of
> the header in `everygraph-ingest`.

> **B.** The line says why, with the way of P-11.

```text
  ids       not read: the identifier dictionary needs 1.2 GB, more than the
            budget of 500 MB (EVERYGRAPH_MEMORY=1.3GB)
```

## R7. A way forward after a long call

E18 (`explain.md` § 10.11) breaks a long note at a clause and continues it under itself.
It does not draw a way whose call passes the note's column, as a read with `out=` does.
**Before** this choice, the note started after the call and went on under itself, one
word a line:

```text
  Ways forward:
    eg.read("transfers.csv", out="t.eg", memory="2.5GB", threads=1)  the
                                                                      smallest
                                                                      budget
                                                                      that
                                                                      works
```

> **R7 — the note of a way after a long call.**
> ★ **A.** When the first line would hold less than the note's first clause, the note
> starts the next line at its column (38 in Python, 28 on the command line) and goes on
> under itself; otherwise it stays beside the call. *The note keeps the column of every
> other note, and the rule of E18 is unchanged below it.* This is what the code prints.

```text
  Ways forward:
    eg.read("transfers.csv", out="t.eg", memory="2.5GB", threads=1)
                                      the smallest budget that works for this
                                      graph (1 thread)
    eg.read("transfers-2024.csv", memory="2GB")  what is free now
```

> Where the first clause fits beside a long call, the note stays there and the rest of
> it goes on under itself, in a narrow strip:

```text
  Ways forward:
    eg.read("pppppppppppppp.txt", out="w.eg", memory="100MB")  at least this;
                                                               the whole run may
                                                               need more
```

> **B.** The note starts beside the call and goes on from the middle of the line.

```text
  Ways forward:
    eg.read("transfers.csv", out="t.eg", memory="2.5GB", threads=1)  the
                                        smallest budget that works for this
                                        graph (1 thread)
```

> **C.** As A, but the whole note moves to the next line whenever it does not fit
> beside the call, not only its first clause: no narrow strip.

```text
  Ways forward:
    eg.read("pppppppppppppp.txt", out="w.eg", memory="100MB")
                                      at least this; the whole run may need more
```

## R8. A run that counts twice

**Decided 2026-12-26** (#1021). Most operations know their memory before they start. The
communities learn it in two steps: the run counts its first quotient graph (the graph
whose nodes are the communities) after about half of its time, and the second one late:
at 86 to 95 % of the run on Friendster. After the first count one size is still open. It
is at most the first; on five graphs it was a tenth to a half of it (#316). An ingest has
the same case at its identifiers (P-22).

> **R8 — what is said at the first count.**
> ★ **A.** A refusal only when what is counted does not fit, with the safe budget first.
> When it fits and the safe budget does not, the run goes on and a warning says it at
> that moment. *Who copies the first line comes to the end, and a late refusal surprises
> nobody.*

The first count does not fit:

```text
✗ Not enough memory to go on.

  communities needs at least 31 GB, now its first quotient graph is counted. The
  size of the second is known only late in the run. The budget is 24 GB.

  Ways forward:
    --memory 51GB           enough, whatever the size of the second
    --memory 31GB           at least this; it may be refused again at the second

Nothing was changed.
```

It fits, and the run may still need more:

```text
! communities may need more than its budget, late in the run.

  It needs at least 31 GB, now its first quotient graph is counted, and at most
  51 GB, by the size of the second. The budget is 40 GB.

  To be sure:
    --memory 51GB           enough, whatever the size of the second

  The run goes on. Ctrl-C stops it safely.
```

The second count does not fit, in the words of today:

```text
✗ Not enough memory to go on.

  communities needs 41 GB, now counted exactly. The budget is 40 GB.

  Ways forward:
    --memory 41GB           the smallest budget that works for this graph

Nothing was changed.
```

The plan says it before the run:

```text
  fits     8.1 GB of 40.0 GB budget (--memory) to count the first quotient
           graph, then up to 104 GB: decided once it is counted, and again at
           the second
```

- A run with the first way comes to its end on the threads that it takes with it.
- When the safe budget is more than the machine has, the other way stands alone, and the
  warning has no way: its second line ends with `more than this machine has`.
- In the document of the refusal `when` is `checkpoint`, `cause.named` is `first_count`,
  and `smallest_budget_bytes` is `null`: no run knows it yet. The warning is an event
  with the code `memory-open`, and in Python a warning with the same text.

> **B.** A refusal at the first count whenever the safe budget does not fit. *It never
> refuses late, and it refuses most runs that would come to their end.*

---

### The choices, in short

| Choice | ★ Recommended |
|---|---|
| R1 a reservation refused during a run | `Not enough memory to go on.`; what the run held against what its plan counted; `verify --deep` as a way |
| R2 a read refused after its plan | what the plain copy showed, then the P-13 sentence of the plan on the copy |
| R3 the ways of P-16 for the variable | `EVERYGRAPH_MEMORY=…` and `leave out EVERYGRAPH_MEMORY` |
| R4 a refusal whose budget came from the variable | `--memory`, as today |
| R5 free disk on two drives | two figures on the `machine` line when the drives differ |
| R6 `info` and a dictionary that does not fit | the kind read from the header, always |
| R7 a way after a long call | the note on the next line at its column when the call leaves its first clause no room |
| R8 a run that counts twice | at the first count the safe budget first, then the least; a warning when only the least fits |
