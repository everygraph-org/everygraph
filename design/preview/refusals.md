# Idea: what a plan, a warning and a refusal do not say yet

Cases of memory and disk whose words are not in `docs/ux-contract.md` § 3 to § 5 or came there
last. A direction, not an obligation; the figures are invented. The numbers are those that the
issues cite.

## R5. Free disk when scratch and output are on two drives

The `machine` line gives the free disk of the output's drive only, also when the scratch is on
another one. With two drives it gives two figures, each with its name, and the plan checks its
scratch and its result against their own drive. Issue #1027.

```text
  machine   16 cores · 61 GB RAM (40 GB free) · 1.4 TB free for scratch,
            220 GB free for the output
```

- Not a `disk` line of its own, always: with one drive, the usual case, it adds a line that says
  nothing new.

## R6. A budget that does not open the graph

A run is planned once its graph is open. A budget that does not hold the pieces of the opening
is refused for their sum, not for the first that does not fit: else each try names the next
piece. Issue #874.

```text
✗ Not enough memory for this step.

  pagerank needs at least 20.8 MB to open the graph: 1.7 MB for the adjacency
  index, 154 kB for the identifiers, 18.9 MB for the memory outside the ledger
  and 4.4 kB for the rest. The budget is 17.0 MB.

  Ways forward:
    --memory 21MB           opens the graph; the run may need more

Nothing was changed.
```

- Not `the smallest budget that works`: the run has its own needs, which this step does not know.
- A command that runs no operation (`info`, `export`, `verify`) has nothing more to plan. Its
  refusal says what the whole command needs, and the way is `the smallest budget that works`:

```text
  export needs 36.3 MB on 1 thread: 10.4 MB for the output's writer, 5.0 MB for
  the export batch, 19.0 MB for the memory outside the ledger and 1.9 MB for the
  rest. The budget is 22.0 MB.

  Ways forward:
    --memory 37MB           the smallest budget that works
```

- When less is free than the process takes, the default budget is 0, and the last sentence says
  why: `The default budget is 0 B: the 17 MB free now is less than the process's reserve.`

## R7. An ingest on a system that reports no memory figure

The default budget of an ingest is there what it is found to need. It took 8 GB, a figure that
says nothing of the machine or of the input. Issue #298.

```text
  budget   29.7 MB memory (default)
           what it is found to need: the system reports no memory figure
```

- Not `the smallest that fits`, the words of a run: an ingest finds what it needs in steps, and
  its plan does not know the last one.

## R8. An ingest whose scratch is in memory

Where the scratch directory is held in memory, no sample bounds what the read writes there. A
disk is then the first way of every refusal, and of the plan of a dry run that does not fit.
Issue #1022.

```text
  Ways forward:
    --temp-dir DIR          scratch on a disk, not in memory
    --memory 29MB           the least it needs (1 thread);
                            the per-node state needs more, by the input
    --memory 68MB           the least for all 16 threads
```
