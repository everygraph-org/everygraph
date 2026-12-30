# Golden transcripts of the command

Written by `tests/all/commands.rs` (`EVERYGRAPH_BLESS=1` writes them again); checked by
`docs/tools/check_transcripts.py`. Times, dates, ages and the sizes of kept
results (the figures of their runs) are masked. The plans count pages of 16 KiB
on every platform.
On a terminal under `TERM=dumb`: no colour.

```console
$ everygraph run pagerank g.eg --top 3
  pagerank     76 iterations                            kept
node   pagerank   rank
c         0.205      1
e         0.204      2
a         0.138      3

3 of 8 rows shown, the highest pagerank first
full result: g.eg (cached) · export with --out pagerank.parquet
```

```console
$ everygraph run components g.eg --top 2
  components   3 components                             kept
3 components · the largest has 4 nodes

component   nodes   rank
0               4      1
1               3      2

2 of 3 rows shown
full result: g.eg (cached) · each node's component: --out components.parquet
```

```console
$ everygraph run bfs g.eg a --top 4
4 nodes reached · the farthest 2 hops away

node   distance   parent   rank
a             0        -      1
b             1        a      2
c             1        a      3
i             2        c      4

4 of 8 rows shown, the lowest distance first
not kept in g.eg: the next call computes it again
export with --out bfs.parquet
```

```console
$ everygraph run bfs g.eg a
4 nodes reached · the farthest 2 hops away

node   distance   parent   rank
a             0        -      1
b             1        a      2
c             1        a      3
i             2        c      4

4 of 8 rows shown, the lowest distance first
not kept in g.eg: the next call computes it again
export with --out bfs.parquet
```

```console
$ everygraph run communities w.eg --top 3
2 communities · modularity 0.239

community   nodes   rank
0               3      1
1               2      2

2 of 2 rows shown · weighted by amount
not kept in w.eg: the next call computes it again
each node's community: --out communities.parquet
```

```console
$ everygraph info g.eg
g.eg · 156 kB · created <date> UTC from g.txt

  nodes     8
  edges     6 · undirected · duplicates kept as events · self-loops dropped
  header    none: the first row is a, b
            if this names the columns: read it again with --header yes
  ids       text
  dropped   1 self-loop
  file      generation 1 · 30 sections
  format    0.3: a later version may not open this file; keep your data
  checked   each block of 4.1 kB, when a run first reads it

  computed so far, dates in UTC
    components  <kept> · 3 components · <time> · <date> · <age>
    kcore       <kept> · largest core 2 · <time> · <date> · <age>
    pagerank    <kept> · 76 iterations · <time> · <date> · <age>
    triangles   <kept> · 1 triangle · <time> · <date> · <age>
```

```console
$ everygraph explain components g.eg --memory 1GB
Plan for components() on g.eg
  fits     peak 18.9 MB of 1.0 GB budget (--memory)
  plan     in memory — the graph fits the memory budget
  known    largest component 4 nodes (50.00%), from components()

  1  read the kept result  memory  32.8 kB

  stages
    opening                                                    18.9 MB
    components                                                 18.9 MB
      graph indexes                                             5.1 kB
      kept result                                            ≤ 32.8 kB
      outside the ledger         reserve                       18.9 MB
    result, at its peak                                        18.9 MB
      graph indexes                                             5.1 kB
      result                                                 ≤ 32.8 kB
      rows                                                      2.2 kB
      outside the ledger         reserve                       18.9 MB

  why      8 nodes × 29 bytes = 232 B of state
           the edges (12 B) fit the memory budget
  reads    mapped · in place, through the graph file's memory map
  threads  1 · reads: components read-ahead asked
  measured 1 pass
  elapsed  <time>
Dry run: nothing was written.
  to run it: the same command with run in place of explain
```

```console
$ everygraph run degrees w.eg --top 3
node   weight   degree   rank
d       14.00        2      1
c       10.00        3      2
e        9.00        1      3

3 of 5 rows shown, the highest weight first · weighted by amount
not kept in w.eg: the next call computes it again
degree: distinct neighbours · weight: the sum of amount
export with --out degrees.parquet
```

```console
$ everygraph run pagerank w.eg --top 3 --no-weight
  pagerank     38 iterations                            kept
node   pagerank   rank
c         0.283      1
d         0.213      2
a         0.192      3

3 of 5 rows shown, the highest pagerank first
full result: w.eg (cached) · export with --out pagerank.parquet
```

```console
$ everygraph run pagerank w.eg --memory 1GB --dry-run
Plan for pagerank() on w.eg — weighted by amount
  fits     peak 18.9 MB of 1.0 GB budget (--memory)
  plan     in memory — the graph fits the memory budget

  1  read the kept result  memory  32.8 kB

  stages
    opening                                                    18.9 MB
    pagerank                                                   18.9 MB
      graph indexes                                             5.4 kB
      kept result                                            ≤ 32.8 kB
      outside the ledger         reserve                       18.9 MB
    result, at its peak                                        18.9 MB
      graph indexes                                             5.4 kB
      result                                                 ≤ 32.8 kB
      rows                                                      1.4 kB
      outside the ledger         reserve                       18.9 MB

  why      5 nodes × 26230 bytes = 131 kB of state
           the edges (10 B) fit the memory budget
  reads    mapped · in place, through the graph file's memory map
  threads  1 · reads: pagerank read-ahead asked
  measured 49 passes
  elapsed  <time>
Dry run: nothing was written.
  to run it: the same command without --dry-run
```
