# Golden transcripts of the map

Written by `tests/all/map.rs` (`EVERYGRAPH_BLESS=1` writes them again); checked by
`docs/tools/check_transcripts.py`. Times are masked.

Piped: standard output, then standard error.

```console
$ everygraph open pay.eg
error: pay.eg has no map yet.

  Ways forward:
    everygraph map pay.eg   builds it: communities, layout, tiles

Nothing was changed.
$ echo $?
1
```

```console
$ everygraph map pay.eg --memory 1GB --dry-run
pay.eg | 160 kB | 360 nodes | 2,160 edges

  groups    by amount: each pair counts the sum of amount

  budget    1.0 GB memory (--memory)
  plan      in memory - the graph fits the memory budget
  needs     peak 19 MB for communities | no scratch
            pay.eg grows by up to about 540 kB
            each later phase is checked when it starts, and may need scratch

  phases    communities -> hierarchy -> layout -> tiles
  result    pay.egmap; communities, hierarchy, layout kept in pay.eg

Dry run: nothing was written.
  to run it: the same command without --dry-run
$ echo $?
0
```

```console
$ everygraph map pay.eg --memory 1GB
pay.eg | 160 kB | 360 nodes | 2,160 edges

  groups    by amount: each pair counts the sum of amount

  budget    1.0 GB memory (--memory)
  plan      in memory - the graph fits the memory budget
  needs     peak 19 MB for communities | no scratch
            pay.eg grows by up to about 540 kB
            each later phase is checked when it starts, and may need scratch

  communities  12 | modularity 0.869                <time>
  hierarchy    1 level | 12 groups                  <time>
  layout                                            <time>
  tiles        1 tile                               <time>

ok pay.egmap | 35.8 kB | <time>
  open it:   everygraph open pay.eg
$ echo $?
0
```

```console
$ everygraph map pay.eg
pay.egmap is up to date with pay.eg: nothing was built.
  open it:   everygraph open pay.eg
$ echo $?
0
```

```console
$ everygraph map pay.eg --name 'Who pays whom'
pay.eg | 496 kB | 360 nodes | 2,160 edges

  groups    by amount: each pair counts the sum of amount

  communities  12 | modularity 0.869                    kept
  hierarchy    1 level | 12 groups                      kept
  layout                                                kept
  tiles        1 tile                               <time>

ok pay.egmap | 35.8 kB | <time>
  open it:   everygraph open pay.eg
$ echo $?
0
```

```console
$ everygraph map pay.eg --no-weight --memory 1MB
error: Not enough memory to go on.

  The opening of the graph needs at least 16.8 MB. The budget is 1.0 MB.

  Ways forward:
    --memory 100MB          at least this; the whole run may need more

Nothing was changed.
$ echo $?
4
```

```console
$ everygraph info pay.eg
pay.eg | 836 kB | created <date> UTC from pay.csv

  nodes       360
  edges     2,160 between 1,800 pairs | undirected
            duplicates kept as events | self-loops dropped
  header    payer, payee, amount
  ids       text
  columns   amount (weight)
  file      generation 9 | 149 sections | 111 kB reclaimable
  format    0.3: a later version may not open this file; keep your data
  checked   each block of 4.1 kB, when a run first reads it

  computed so far, dates in UTC
    map (weight pairs)  <kept> | 1 level | 10 groups | <time> | <date> | <age>
    map                 <kept> | 1 level | 12 groups | <time> | <date> | <age>
$ echo $?
0
```

```console
$ everygraph map links.eg
error: links.egmap exists and is no map.

  Ways forward:
    --overwrite             replace the file

Nothing was changed.
$ echo $?
1
```

```console
$ everygraph map links.eg --memory 1GB --overwrite
links.eg | 61.4 kB | 3 nodes | 3 edges

  groups    by the links: each pair counts its edges (no weight column)

  budget    1.0 GB memory (--memory)
  plan      in memory - the graph fits the memory budget
  needs     peak 19 MB for communities | no scratch
            links.eg grows by up to about 390 kB
            each later phase is checked when it starts, and may need scratch

  communities  1 | modularity 0.000                 <time>
  hierarchy    1 level | 1 group                    <time>
  layout                                            <time>
  tiles        1 tile                               <time>

ok links.egmap | 18.0 kB | <time>
  open it:   everygraph open links.eg
$ echo $?
0
```

```console
$ everygraph map empty.eg --memory 1GB
empty.eg | 36.9 kB | 0 nodes | 0 edges

  groups    by the links: each pair counts 1 (no weight column)

  budget    1.0 GB memory (--memory)
  plan      in memory - the graph fits the memory budget
  needs     peak 19 MB for communities | no scratch
            empty.eg grows by up to about 390 kB
            each later phase is checked when it starts, and may need scratch

  communities  0                                    <time>
  hierarchy    0 levels                             <time>
  layout                                            <time>
  tiles        1 tile                               <time>

ok empty.egmap | 17.2 kB | <time>
  it has no node to show: it says "This graph has no nodes."
  open it:   everygraph open empty.eg
$ echo $?
0
```

```console
$ everygraph map pay.eg --name $'one\x0atwo'
error: --name has more than one line.

  Ways forward:
    --description TEXT      for a longer text; it is one line too

Nothing was changed.
$ echo $?
2
```

```console
$ everygraph map pay.csv
error: pay.csv is not a graph file.

  Ways forward:
    everygraph ingest pay.csv  read it as a file of edges

Nothing was changed.
$ echo $?
5
```

```console
$ everygraph open pay.csv
error: pay.csv is not a graph file or a map.

  Ways forward:
    everygraph ingest pay.csv  reads it as a table of edges

Nothing was changed.
$ echo $?
5
```

```console
$ everygraph open none.eg
error: Cannot read none.eg: No such file or directory.

  Ways forward:
    check the path, and that the file can be read

Nothing was changed.
$ echo $?
1
```
