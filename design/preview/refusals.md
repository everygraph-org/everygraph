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
piece. The way has what the run needs too, as far as the file tells it before it is open: else the
second try is refused for the run. Issue #874.

```text
✗ Not enough memory for this step.

  pagerank needs at least 20.8 MB to open the graph: 1.7 MB for the adjacency
  index, 154 kB for the identifiers, 18.9 MB for the memory outside the ledger
  and 4.4 kB for the rest. The budget is 17.0 MB.

  Ways forward:
    --memory 48MB           opens the graph; the run needs about this

Nothing was changed.
```

- Not `the smallest budget that works`: a run is planned again once its graph is open.
- Where the identifiers are text, how long the longest one is, no one knows before the graph is
  open. The figure is for ten times the average, and its note says that this may not do:
  `--memory 48MB           opens the graph; the run may need more`.
- Where the file says too little of the graph, such as one without statistics, the way is what the
  opening needs, with that note too: `--memory 21MB           opens the graph; the run may need more`.
- A run that counts what it needs has two ways, as in its own refusal:

```text
  Ways forward:
    --memory 99MB           opens the graph; about enough for the run
    --memory 48MB           opens the graph; the run may need more
```

- A call that no budget runs, such as `components --strong` on an undirected graph, is told that at
  once, in any budget.
- In Python the graph is open already, and the nodes that a call is given come before its plan:

```text
degrees() needs at least 23.0 MB for the nodes that it was given: 4.0 MB for the
nodes given, 74.5 kB for the open graph and 18.9 MB for the memory outside the
ledger; the budget is 20.0 MB.

  Ways forward:
    g.degrees(memory="23MB")          holds the nodes; the run may need more
```

- A command that runs no operation (`info`, `verify`) has nothing more to plan. Its refusal says
  what the whole command needs, and the way is `the smallest budget that works`. So does an
  `export` whose graph is open:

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

## R9. Memory that the system does not give

A budget can be larger than what the system gives: other programs took the memory since the plan,
or a limit of the process is below the budget. The run said that the graph file was damaged. Issue
#874.

```text
✗ Not enough memory to go on.

  pagerank asked for 1.2 GB for scores, within its budget of 8.0 GB, and the
  system did not give it.

  Ways forward:
    free some memory, or give a smaller budget

Nothing was changed.
```

- Not a figure for the smaller budget: what the system would give is not known, and what it says is
  free did not hold a moment ago.
- The same words for an ingest, which asked for a bug report.

## R10. An input above a limit of a graph

A graph has at most 4,294,967,295 nodes, and a node at most 268,435,456 rows of edges, or fewer
with a weight or a time. An ingest of more asked for a bug report. Issue #298.

```text
✗ Cannot read calls.parquet: a node has at least 2,147,483,647 rows of edges, and a graph holds
  at most 268,435,456 for one node.

  Ways forward:
    leave out some of its rows, then run the same command again

Nothing was written.
```

```text
✗ Cannot read calls.parquet: it has at least 4,294,967,296 identifiers, and a graph holds at most
  4,294,967,295 nodes.

  Ways forward:
    read a part of its rows, then run the same command again
```

- Said once the input is read: no part of it shows for certain how many rows a node has in all. A
  refusal on an estimate would stop an input that fits.
- Not a way with `--duplicates`: the rows of a pair are held before they become one.

## R11. What the other calls of a Python process hold

The graphs and calls of a process share its budget. A call that they leave too little was refused
with the budget that it needs alone, which is refused again. Issue #1027.

```text
read() needs at least 19.0 MB to open its input: 65.5 kB for the first rows
of the input and 18.9 MB for the memory outside the ledger; 16.8 MB are left for it.
Other graphs and calls of this process hold 133 MB of its budget of 150 MB.

  Ways forward:
    run it again when another call has ended, or with fewer graphs open
    eg.read("e.csv", memory="160MB")  at least this;
                                      opening the input may need more
```

- The budget of the second way has room for what the others hold too: a budget given to a call goes
  above that of the process.
- Not `the budget is 16.8 MB`: who gave 90 MB reads a figure that was never typed.
- A call whose own budget is too small, whatever the others hold, says nothing of them.
- The same words for an operation on a graph, for the opening of one, and for the nodes of a call.

## R12. An ingest that opens its input in too little

What opens and samples an input is known only while it is read, so its refusal comes before the
first plan. The words had no figure of the whole. Issue #1027.

```text
✗ Not enough memory for this step.

  ingest needs at least 57.4 MB to open its input: 37.5 MB for the Parquet
  footer, 1.0 MB for the input and 18.9 MB for the memory outside the ledger.
  The budget is 40.0 MB.

  Ways forward:
    --memory 58MB           at least this; opening the input may need more

Nothing was written.
```

- The budget is for what the opening had read of the input when it stopped. Of a large Parquet footer
  that may be its length alone, so the words do not say that it opens. Of a folder it is for all the
  files.

## R13. An ingest whose scratch in memory outgrows its budget

Where the scratch directory is held in memory, nothing bounds what the read writes there (R8). When
it does not fit, no budget is known to be enough. Issue #1027.

```text
✗ Not enough memory to go on.

  ingest keeps its scratch in memory, and at this point it needs at least
  31.2 MB. What the rest of the input adds is not known. The budget is 28.0 MB.

  Ways forward:
    --temp-dir DIR          scratch on a disk, not in memory

Nothing was written.
```

## R14. A table that Python writes in too little

`Table.write` works in the budget that its graph was opened with. It takes a batch of rows, and what
the file is written from, for a Parquet file some megabytes. It was refused for one buffer after the
other, each time for at least 100 MB; it now has all of them before the first row, or one refusal,
which names the smallest budget that works. Issue #298.

```text
write() needs 22.9 MB on 1 thread: 2.9 MB for the buffers of the file, 573 kB
for the batch of rows, 18.9 MB for the memory outside the ledger and 508 kB for
the rest; the budget is 19.4 MB.

  Ways forward:
    eg.open("g.eg", memory="23MB")    the smallest budget that works

Nothing was written.
```

- The way opens the graph again: a table has no budget of its own. Of a graph that is in memory it is
  `eg.read(path, memory="23MB")`.
