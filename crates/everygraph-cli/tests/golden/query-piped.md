# Golden transcripts of `everygraph query`

Written by `tests/all/queries.rs` (`EVERYGRAPH_BLESS=1` writes them again); checked by
`docs/tools/check_transcripts.py`.
Piped: standard output, then standard error.

```console
$ everygraph query neighbors pay.eg anna
neighbor	edges	amount	first	last
bruno	3	120	2024-03-01	2024-03-09
carla	1	40	2024-03-02	2024-03-02
dora	2	15	2024-03-05	2024-03-07
$ echo $?
0
```

```console
$ everygraph query neighbors pay.eg anna --direction both
neighbor	edges	amount	first	last
bruno	3	120	2024-03-01	2024-03-09
carla	2	50	2024-03-02	2024-03-06
dora	2	15	2024-03-05	2024-03-07
$ echo $?
0
```

```console
$ everygraph query neighbors pay.eg elio --direction in
neighbor	edges	amount	first	last
$ echo $?
0
```

```console
$ everygraph query neighbors pay.eg zoe dora
node	neighbor	edges	amount	first	last
					
dora	carla	1	5	2024-03-08	2024-03-08
warning: 1 of the 2 nodes given is not in pay.eg: zoe.
$ echo $?
0
```

```console
$ everygraph query neighbors pay.eg zoe
error: zoe is not in pay.eg.

  Ways forward:
    check the identifier: it is matched as the input wrote it

Nothing was changed.
$ echo $?
6
```

```console
$ everygraph query neighbors pay.eg --nodes-from b.txt
node	neighbor	edges	amount	first	last
carla	anna	1	10	2024-03-06	2024-03-06
dora	carla	1	5	2024-03-08	2024-03-08
$ echo $?
0
```

```console
$ everygraph query neighbors pay.eg anna --limit 2
neighbor	edges	amount	first	last
bruno	3	120	2024-03-01	2024-03-09
carla	1	40	2024-03-02	2024-03-02
warning: cut short: neighbors stopped at its limit of 2 rows.

  There are 3. These are the highest by amount, a tie in the order of the graph.

  To go further:
    --limit 3
$ echo $?
0
```

```console
$ everygraph query neighbors pay.eg anna --by last --top 2
neighbor	edges	amount	first	last	rank
bruno	3	120	2024-03-01	2024-03-09	1
dora	2	15	2024-03-05	2024-03-07	2
$ echo $?
0
```

```console
$ everygraph query khop pay.eg anna --k 2
node	distance
anna	0
bruno	1
carla	1
dora	1
$ echo $?
0
```

```console
$ everygraph query khop pay.eg anna --k 2 --limit 3
node	distance
anna	0
bruno	1
carla	1
warning: cut short: khop stopped at its limit of 3 nodes.

  It was part of the way through hop 1, so the result is partial.

  To go further:
    --limit 30
$ echo $?
0
```

```console
$ everygraph query khop pay.eg anna
error: query khop needs --k N.

  Ways forward:
    everygraph query khop --help

Nothing was written.
$ echo $?
2
```

```console
$ everygraph query has-edge pay.eg anna bruno
true
$ echo $?
0
```

```console
$ everygraph query has-edge pay.eg bruno anna
false
$ echo $?
0
```

```console
$ everygraph query has_edge pay.eg bruno anna
error: Unknown query has_edge: did you mean has-edge?

  query takes neighbors, khop, has-edge, common-neighbors, edges-between.

  Ways forward:
    everygraph query --help

Nothing was written.
$ echo $?
2
```

```console
$ everygraph query common-neighbors pay.eg anna bruno
neighbor	edges_a	edges_b
carla	2	1
$ echo $?
0
```

```console
$ everygraph query edges-between pay.eg anna carla
source	target	edges	amount	first	last
anna	carla	1	40	2024-03-02	2024-03-02
carla	anna	1	10	2024-03-06	2024-03-06
$ echo $?
0
```

```console
$ everygraph query edges-between pay.eg --nodes-from a.txt --nodes-from b.txt
source	target	edges	amount	first	last
anna	carla	1	40	2024-03-02	2024-03-02
anna	dora	2	15	2024-03-05	2024-03-07
carla	anna	1	10	2024-03-06	2024-03-06
elio	dora	1	25	2024-03-10	2024-03-10
$ echo $?
0
```

```console
$ everygraph query edges-between pay.eg anna
error: This takes two nodes, or --nodes-from FILE in the place of one or of
  both.

  Ways forward:
    everygraph query edges-between --help

Nothing was written.
$ echo $?
2
```

```console
$ everygraph query neighbors ratings.eg film:1
neighbor_type	neighbor	edges
$ echo $?
0
```

```console
$ everygraph query edges-between ratings.eg user:1 film:2
source_type	source	target_type	target	edges
user	1	film	2	1
$ echo $?
0
```

```console
$ everygraph query has-edge ratings.eg 1 2
error: ratings.eg has a user 1 and a film 1.

  Ways forward:
    everygraph query has-edge ratings.eg user:1 2
    everygraph query has-edge ratings.eg film:1 2

Nothing was changed.
$ echo $?
2
```
