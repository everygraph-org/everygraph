# Golden transcripts of the command

Written by `tests/all/commands.rs` (`EVERYGRAPH_BLESS=1` writes them again); checked by
`docs/tools/check_transcripts.py`. Times, dates, ages and the sizes of kept
results (the figures of their runs) are masked. The plans count pages of 16 KiB
on every platform.
Piped: standard output, then standard error.

```console
$ everygraph run components g.eg
component	nodes
0	4
1	3
2	1
$ echo $?
0
```

```console
$ everygraph run components g.eg --top 2
component	nodes	rank
0	4	1
1	3	2
  components   3 components                             kept
$ echo $?
0
```

```console
$ everygraph run triangles g.eg --top 4
node	triangles	clustering	rank
a	1	1	1
b	1	1	2
c	1	0.3333333333333333	3
i	0	0	4
$ echo $?
0
```

```console
$ everygraph run pagerank g.eg --top 3
node	pagerank	rank
c	0.2051669186769794	1
e	0.20411998339951568	2
a	0.13758199641304084	3
$ echo $?
0
```

```console
$ everygraph run pagerank g.eg --top 3
node	pagerank	rank
c	0.2051669186769794	1
e	0.20411998339951568	2
a	0.13758199641304084	3
  pagerank     76 iterations                            kept
$ echo $?
0
```

```console
$ everygraph run kcore g.eg --out core.csv
ok core.csv | 42 B | 8 rows | <time> | also kept in g.eg
$ echo $?
0
```

```console
$ everygraph run bfs g.eg a --top 4
node	distance	parent	rank
a	0		1
b	1	a	2
c	1	a	3
i	2	c	4
$ echo $?
0
```

```console
$ everygraph run bfs g.eg zz
error: zz is not in g.eg.

  Ways forward:
    check the identifier: it is matched as the input wrote it

Nothing was changed.
$ echo $?
6
```

```console
$ everygraph info g.eg
g.eg | 172 kB | created <date> UTC from g.txt

  nodes     8
  edges     6 | undirected | duplicates kept as events | self-loops dropped
  header    none: the first row is a, b
            if this names the columns: read it again with --header yes
  ids       text
  dropped   1 self-loop
  file      generation 5 | 30 sections | 16.4 kB reclaimable
  format    0.3: a later version may not open this file; keep your data
  checked   each block of 4.1 kB, when a run first reads it

  computed so far, dates in UTC
    components  <kept> | 3 components | <time> | <date> | <age>
    kcore       <kept> | largest core 2 | <time> | <date> | <age>
    pagerank    <kept> | 76 iterations | <time> | <date> | <age>
    triangles   <kept> | 1 triangle | <time> | <date> | <age>
$ echo $?
0
```

```console
$ everygraph export g.eg --out edges.csv --topology-only
The output is not anonymized: structure alone can identify people.
ok edges.csv | 38 B | 6 edges | <time>
  left out: 1 node without an edge
  next: everygraph ingest edges.csv --undirected
$ echo $?
0
```

```console
$ everygraph compact g.eg
ok g.eg | 156 kB | 16.4 kB reclaimed | <time>
$ echo $?
0
```

```console
$ everygraph run pagerank g.eg --max-hops 3
error: Unknown option --max-hops.

  Ways forward:
    everygraph run pagerank --help

Nothing was written.
$ echo $?
2
```

```console
$ everygraph explain components g.eg --memory 1GB
Plan for components() on g.eg
  fits     peak 18.9 MB of 1.0 GB budget (--memory)
  plan     in memory - the graph fits the memory budget
  known    largest component 4 nodes (50.00%), from components()

  1  read the kept result  memory  32.8 kB

  stages
    opening                                                    18.9 MB
    components                                                 18.9 MB
      graph indexes                                             5.1 kB
      kept result                                           <= 32.8 kB
      outside the ledger         reserve                       18.9 MB
    result, at its peak                                        18.9 MB
      graph indexes                                             5.1 kB
      result                                                <= 32.8 kB
      rows                                                      2.2 kB
      outside the ledger         reserve                       18.9 MB

  why      8 nodes x 29 bytes = 232 B of state
           the edges (12 B) fit the memory budget
  reads    mapped | in place, through the graph file's memory map
  threads  1 | reads: components read-ahead asked
  measured 1 pass
  elapsed  <time>
Dry run: nothing was written.
  to run it: the same command with run in place of explain
$ echo $?
0
```

```console
$ everygraph explain communities g.eg --memory 1GB
Plan for communities() on g.eg
  fits     peak 18.9 MB of 1.0 GB budget (--memory)
  plan     in memory - the graph fits the memory budget
  known    largest component 4 nodes (50.00%), from components()

  1  keep per-node state  memory   2.4 kB
  2  find communities     memory  14.6 kB  at most 79 passes

  stages
    opening                                                    18.9 MB
    communities                                    18.9 MB ... 18.9 MB
      graph indexes                                             5.1 kB
      strengths                  8 x 8 bytes                      64 B
      communities                8 x 4 bytes                      32 B
      level state                                                976 B
      community tables                                           320 B
      quotient graphs                                         <= 592 B
      partial values                                          <= 416 B
      read buffers               2 x 7.3 kB                 <= 14.6 kB
      outside the ledger         reserve                       18.9 MB
    result, at its peak                                        18.9 MB
      graph indexes                                             5.1 kB
      result                                                <= 32.8 kB
      rows                                                      2.2 kB
      outside the ledger         reserve                       18.9 MB

  why      2.4 kB of state, counted per holder above
           the edges (12 B) fit the memory budget
  reads    mapped | in place, through the graph file's memory map
  threads  1 | reads: communities read-ahead asked
Dry run: nothing was written.
  to run it: the same command with run in place of explain
$ echo $?
0
```

```console
$ everygraph run pagerank w.eg --top 3 --no-weight
node	pagerank	rank
c	0.28340315998505605	1
d	0.21259871995065382	2
a	0.1918217569474943	3
$ echo $?
0
```

```console
$ everygraph info w.eg
w.eg | 115 kB | created <date> UTC from w.csv

  nodes     5
  edges     5 | undirected | duplicates kept as events | self-loops dropped
  header    from, to, amount
  ids       text
  columns   amount (weight)
  file      generation 2 | 21 sections | 4.1 kB reclaimable
  format    0.3: a later version may not open this file; keep your data
  checked   each block of 4.1 kB, when a run first reads it

  computed so far, dates in UTC
    pagerank (weight pairs)  <kept> | 38 iterations | <time> | <date> | <age>
$ echo $?
0
```

```console
$ everygraph run pagerank w.eg --top 3
node	pagerank	rank
d	0.3114171639344779	1
c	0.26182386931946255	2
e	0.20016744519444862	3
$ echo $?
0
```

```console
$ everygraph info w.eg
w.eg | 139 kB | created <date> UTC from w.csv

  nodes     5
  edges     5 | undirected | duplicates kept as events | self-loops dropped
  header    from, to, amount
  ids       text
  columns   amount (weight)
  file      generation 3 | 25 sections | 8.2 kB reclaimable
  format    0.3: a later version may not open this file; keep your data
  checked   each block of 4.1 kB, when a run first reads it

  computed so far, dates in UTC
    pagerank                 <kept> | 47 iterations | <time> | <date> | <age>
    pagerank (weight pairs)  <kept> | 38 iterations | <time> | <date> | <age>
$ echo $?
0
```

```console
$ everygraph run pagerank w.eg --weight amunt
error: pagerank cannot be done on w.eg.

  The graph has no column amunt that can be a weight; it has amount.

  Ways forward:
    --weight amount

Nothing was changed.
$ echo $?
2
```
