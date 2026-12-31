# Idea: what a plan, a warning and a refusal do not say yet

Cases of memory and disk whose words are not in `docs/ux-contract.md` § 3 to § 5 or came there
last. A direction, not an obligation; the figures of R5 to R14 are invented, those of R15 and
R16 are from runs of today. The numbers are those that the issues cite.

## R5. Free disk when scratch and output are on two drives

The `machine` line gives the free disk of the output's drive only, also when the scratch is on
another one. With two drives it gives two figures, each with its name, and the plan checks its
scratch and its result against their own drive. Issue #1027.

```text
  machine   16 cores · 61 GB RAM (40 GB free) · 1.4 TB free for scratch,
            220 GB free for the output
```

- What the plan then checks, and the words of a disk that is too small, are in the page on the disk
  of #1022: each figure names its place, `ingest writes at least 32.5 GB of scratch in /tmp, and
  20.0 GB are free there.` In the plan document `scratch.free_bytes` and `output.free_bytes` are the
  two figures; on one drive they are equal, and the line has one.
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
  opening needs, with that note too: `--memory 21MB           opens the graph; the run may need
  more`.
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
✗ Cannot read calls.parquet: a node has at least 2,147,483,647 rows of
  edges, and a graph holds at most 268,435,456 for one node.

  Ways forward:
    leave out some of its rows, then run the same command again

Nothing was written.
```

```text
✗ Cannot read calls.parquet: it has at least 4,294,967,296 identifiers, and
  a graph holds at most 4,294,967,295 nodes.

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
of the input and 18.9 MB for the memory outside the ledger; 16.8 MB are left
for it. Other graphs and calls of this process hold 133 MB of its budget of
150 MB.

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

- The budget is for what the opening had read of the input when it stopped. Of a large Parquet
  footer that may be its length alone, so the words do not say that it opens. Of a folder it is for
  all the files.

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

- The way opens the graph again: a table has no budget of its own. Of a graph that is in memory it
  is `eg.read(path, memory="23MB")`.

## R15. In a container

In a container of 100 MB the program says `this machine has 100 MB of memory in all`, on a machine
of 67 GB. Who reads it looks for a fault in the machine. Issue #1027. The plan:

```text
  machine   16 cores · 105 MB for this container (105 MB free) · 410 GB free
            on disk
```

A budget above the limit:

```text
✗ The memory budget is more than this container may use.

  --memory 200MB asks for 200 MB; this container may use 105 MB.

  Ways forward:
    --memory 100MB          what is free now
    leave out --memory      the default: 83.9 MB now

Nothing was changed.
```

A run that no budget there holds:

```text
✗ Not enough memory for this step.

  pagerank needs 186 MB on 16 threads: 121 MB for per-node state (3,774,768
  nodes × 32 bytes), and 65.4 MB for buffers and the graph's indexes. The budget
  is 83.9 MB, and this container may use 105 MB, so no budget in it is enough.

  Ways forward:
    a limit of at least 160 MB for this container; the machine has 67 GB

Nothing was changed.
```

- **`this container`** is said when a control group or a job holds the process to less than the
  machine has. A limit of systemd or of a cluster has the same word: one that is a little wrong
  there is better than `control group` for all. On Windows it is `this job`.
- **`may use`, not `has`:** a limit is given by somebody, and can be changed. So the way is a higher
  limit, not another machine, where the machine has the memory; else
  `a machine with at least 160 MB of memory`.
- The figure has three digits where two would hide the limit: `105 MB`, for a limit of 100 MiB.
- In the documents `memory_limit_bytes`, which the plan has under `machine`, is beside
  `machine_memory_bytes` in an error too. That one is then the machine's own, 66,513,059,840 here,
  and today it is the limit. In Python the words are the same: `The budget asks for 200 MB; this
  container may use 105 MB.`

## R16. A way that changes `EVERYGRAPH_MEMORY`

With the variable set, `run` is refused with `--memory 160MB`, a budget above the machine with
`EVERYGRAPH_MEMORY=40GB`, and `info` with `EVERYGRAPH_MEMORY=31MB`. The last two are not a command,
and typed as they stand they change nothing for the next one, where the variable was not exported.
Issue
#1027. One rule, whatever the budget came from:

**A command that takes `--memory` is offered `--memory`.** It goes before the variable, so it works.

```text
$ EVERYGRAPH_MEMORY=80GB everygraph run pagerank cit-patents.eg
✗ The memory budget is more than this machine has.

  EVERYGRAPH_MEMORY=80GB asks for 80.0 GB; this machine has 67 GB of memory in
  all.

  Ways forward:
    --memory 40GB           what is free now
    leave out EVERYGRAPH_MEMORY  the default: 39.7 GB now

Nothing was changed.
```

**One that takes no `--memory`** (`info`, `verify`) is offered the whole command, with the variable
before it:

```text
$ EVERYGRAPH_MEMORY=5MB everygraph info cit-patents.eg
✗ Not enough memory for this step.

  info needs 30.7 MB on 1 thread: 11.6 MB for the adjacency index, 3.8 kB for
  the values of the blocks and 19.2 MB for the memory outside the ledger.
  The budget is 5.0 MB.

  Ways forward:
    EVERYGRAPH_MEMORY=31MB everygraph info cit-patents.eg
                            the smallest budget that works

Nothing was changed.
```

- **It can be pasted,** in every shell but those of Windows, where the line is that of PowerShell:
  `$env:EVERYGRAPH_MEMORY="31MB"; everygraph info cit-patents.eg`.
- In Python a call is offered `memory=`, as today. Only where the variable is less than what the
  process itself takes does no call help: today `EVERYGRAPH_MEMORY=20MB`, in the place of a call.
  Then:

```text
InsufficientBudget: Everygraph needs 16.8 MB for the process itself, and
EVERYGRAPH_MEMORY gives it 5.0 MB.

  Ways forward:
    start Python again with EVERYGRAPH_MEMORY=20MB, or without it

Nothing was changed.
```

- Not `--memory` for `info` and `verify`: an option of two commands for a case that nearly nobody
  meets, since both take some tens of megabytes.
- `--json`: `command` of a way has the whole line; `change` stays `{"kind": "budget"}` with its
  bytes.

## R17. A file that another program is reading

A `run` that opens the file while a reader asks for its lock is told
`process 4711 is writing this file`, of a process that only reads, and its result is not kept. Issue
#1027. The run asks again for a short while first, so that a reader is not met at all. Where the
lock is still held:

```text
! The result will not be kept in web.eg: process 4711 is using the file.
```

- `using`, for both: the lock does not say which it is, and a word that guesses is wrong half the
  time.
- `compact`, which cannot go on, is refused:
  `✗ Cannot write web.eg: process 4711 is using the file.`, with the way
  `run it again when that process has ended`.

**`verify` that waited for a commit** checks the file again from its newest one when that changed
while it waited. So no words are needed for an older generation that is called intact.

## R18. Two columns that would have one name

`two stored columns would be named column 3. Two columns of the header have this name` is not true
where one of them has that name in the header, and the other has none and is called by its position.
Issue
#1027:

```text
✗ Cannot read t.csv: two stored columns would be named column 3.

  Column 1 has this name in the header, and column 3 has no name, so it is
  called by its position.

  Ways forward:
    leave out --time 3
    give column 3 a name in the header

Nothing was written.
```

- Where both have it in the header the sentence is `Columns 1 and 4 have this name in the header.`

## R19. A column that a wide table does not have

A name of a column may have thousands of characters, and today a refusal prints 20 of them whole:
81,940 characters for a table whose names have 4,097 each. Issue #1022:

```text
✗ Cannot read features.parquet: it has no column named user.

  Its columns are: payer, payee,
  mean_of_the_amounts_of_the_last_thirty_…,
  mean_of_the_amounts_of_the_last_ninety_….

  Ways forward:
    name one of them, or give its position, from 1

Nothing was written.
```

- Each is cut at 40 characters, as in the lines of an `ingest`. Still the first 20, in their order.
- A name of more than 512 bytes names no column of a graph, which then has `column 2` for it. So has
  a refusal, and a way asks for it by its position: `--source 1 --target 2`.

## R20. An ingest whose identifiers are read

An ingest has read its input once and knows its nodes. The lists come after, and nobody has counted
them. It was refused here for both, with the lists as its sample shows them, and one figure for each
number of threads that was neither the least nor enough: a table of 700,000 names was refused in
33.5 MB, where it completes. It is now refused for what it has counted alone, and names two figures,
as a run does. Issue #1226.

```text
✗ Not enough memory to go on.

  ingest needs at least 42.5 MB, now its identifiers are read. The size of the
  largest lists is known only after them. The budget is 34.0 MB.

  Ways forward:
    --memory 84MB           enough, whatever the size of the largest lists
    --memory 43MB           at least this;
                            it may be refused again at the largest lists

Nothing was written.
```

- The first is with one list as long as the rows can make it, so it can be well above what the graph
  takes: this table completes in both.
- With types of node it comes here once for each. While one is still to be read, nothing is known to
  be enough, and the least alone is named: `at least this; it may be refused again at the next type
  of node`. The sentence before says the same: `Those of the next type of node are read after them.`
- Not the least for all the threads as a third way, as before the read: what more threads take is for
  the lists that nobody has counted. The cut names it, and so does the last line of the ingest:
  `ran on 1 of 4 threads: all 4 need 67.2 MB`.
- Not a warning when it goes on between the two figures, as a run has: an ingest counts its lists
  soon after, before it writes the graph, and a refusal there has their size.

## R21. Names that a table cannot hold

A name that is not UTF-8 is a node of its own. `export` refuses such a graph, and every other table
writes `al�` for it: two nodes, `al\xff` and `al\xfe`, come out as one, and nothing says it. That is
so in the files of `--out`, with `--json`, in a pipe, and in Python with Arrow and pandas. Issue #837:

```text
$ everygraph run degrees names.eg --out degrees.csv
✗ A table cannot hold the names of names.eg.

  2 nodes have a name that is not UTF-8, the first al\xff. A table holds text in
  UTF-8, and two such names could become one.

  Ways forward:
    everygraph run degrees names.eg > FILE
                            every row, between tabs, with al\xff for that name
    iconv -f CP1252 -t UTF-8 names.csv > NEW
                            if they are in CP1252, as most are; then read NEW

Nothing was changed.
```

- **Before the work,** for each table that has a column of nodes and leaves as data: a file, `--json`,
  and in Python `write`, Arrow, pandas and each other library that takes the table. `export` says it in
  the same words, without the first way. The groups of `communities` have no node in them, so they are
  printed and written as today; its file has one row for each node, so it is refused, without the
  first way.
- **A terminal, a pipe and the table that Python shows** write each byte that is no text as `\xff`. In a
  pipe a backslash of a name is `\\`, so no two names are one there, and `--nodes-from` reads both back:

```text
$ everygraph run degrees names.eg | cut -f 1,4
node	degree
al\xff	1
bob	3
al\xfe	1
carl	1
```

- **CP1252 is the usual case and not a fact:** the bytes do not say it. The line of the ingest that
  counts such names says so too: `to convert, if they are in CP1252: iconv …`. A compressed file is
  unpacked first, as there.
- **Windows has no `iconv`,** and no program converts a Parquet file: the way is then `convert
  names.csv to UTF-8, then read it again`, or `write the names in names.parquet as text, then read it
  again`.
- In Python the first way is the same command, for a shell: `everygraph run degrees names.eg > FILE`,
  `in a shell, with the options of the call: every row, …`. A graph that is in no file, and
  `g.nodes()`, which is no command, have the other way alone.
- Not refused in a pipe: it is what a person looks at first, and no name is lost there.
- **A CSV file with a NUL byte in a name** is refused by `export` as today, with the same first line:
  `A table cannot hold …` becomes `A CSV file cannot hold the names of names.eg.`
- **The first column alone** of what a pipe got is a list, read as it is written, so `al\xff` is no node
  there. Of two columns the escapes are turned back, and the refusal says so:

```text
$ everygraph run degrees names.eg | cut -f 1 > some.txt
$ everygraph run pagerank names.eg --personalize some.txt
✗ al\xff, on line 2 of some.txt, is not in names.eg.

  With its escapes turned back it is al\xff.

  A table that a pipe gets has \\ for a backslash, \t, \n and \r for a tab and
  the ends of a line, and \xff for a byte that is not UTF-8.

  Ways forward:
    check the identifiers: they are matched as the input wrote them
    keep two columns of a piped table (cut -f 1,2): its escapes are turned back
    give a CSV table, as --out FILE.csv writes it: a name is there as it is

Nothing was changed.
```

## R22. A weight that the graph does not keep whole

An ingest says how many whole numbers above 2^53 it rounded. Of `9007199254740993.0` and
`0.1234567890123456789` it says nothing, and `1e-400` becomes 0. The graph keeps each weight as a
64-bit number until its columns have types of their own (#839). Until then each number that is not
kept whole is counted, whatever its form:

```text
✓ big.eg · 115 kB · 3 nodes · 2 edges · 106 ms
  weight w: sum 9.007199254740992e15, from 0.123 to 9.007199254740992e15
  weights: 2 of w have more digits than the graph keeps and were rounded to the
    nearest number
  next: everygraph info big.eg
```

- **What counts:** the number that is kept, written with as many digits as the table has, is another
  number. So `0.1` and `0.10000000000000001` do not count, though no 64-bit number is 0.1: they come
  back as they were.
- **`info` says it for as long as the graph exists,** and so does the graph that Python shows, which
  says nothing today after a read with `progress=False`:

```text
  columns   w (weight)
            2 of w have more digits than the graph keeps and were rounded
```
