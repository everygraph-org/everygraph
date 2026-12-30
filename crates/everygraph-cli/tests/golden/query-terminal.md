# Golden transcripts of `everygraph query`

Written by `tests/all/queries.rs` (`EVERYGRAPH_BLESS=1` writes them again); checked by
`docs/tools/check_transcripts.py`.
Those with an answer, on a terminal under `TERM=dumb`: no colour.

```console
$ everygraph query neighbors pay.eg anna
neighbor   amount   edges        first         last   rank
bruno       120.0       3   2024-03-01   2024-03-09      1
carla        40.0       1   2024-03-02   2024-03-02      2
dora         15.0       2   2024-03-05   2024-03-07      3

3 of 3 rows shown, the highest amount first · direction out
```

```console
$ everygraph query neighbors pay.eg anna --direction both
neighbor   amount   edges        first         last   rank
bruno       120.0       3   2024-03-01   2024-03-09      1
carla        50.0       2   2024-03-02   2024-03-06      2
dora         15.0       2   2024-03-05   2024-03-07      3

3 of 3 rows shown, the highest amount first · direction both
```

```console
$ everygraph query neighbors pay.eg elio --direction in
neighbor   amount   edges   first   last   rank

0 rows · direction in
  1 neighbour in the other direction: --direction out
```

```console
$ everygraph query neighbors pay.eg zoe dora
node   neighbor   amount   edges        first         last   rank
dora   carla        5.00       1   2024-03-08   2024-03-08      1

1 of 2 rows shown, the highest amount first · direction out
! 1 of the 2 nodes given is not in pay.eg: zoe.
```

```console
$ everygraph query neighbors pay.eg --nodes-from b.txt
node    neighbor   amount   edges        first         last   rank
carla   anna        10.00       1   2024-03-06   2024-03-06      1
dora    carla        5.00       1   2024-03-08   2024-03-08      2

2 of 2 rows shown, the highest amount first · direction out
```

```console
$ everygraph query neighbors pay.eg anna --limit 2
neighbor   amount   edges        first         last   rank
bruno       120.0       3   2024-03-01   2024-03-09      1
carla        40.0       1   2024-03-02   2024-03-02      2

2 of 2 rows shown, the highest amount first · direction out
! cut short: neighbors stopped at its limit of 2 rows.

  There are 3. These are the first in the order of the graph, so a higher amount
  may be among the others.

  To go further:
    --limit 3
```

```console
$ everygraph query neighbors pay.eg anna --by last --top 2
neighbor         last   edges   amount        first   rank
bruno      2024-03-09       3    120.0   2024-03-01      1
dora       2024-03-07       2     15.0   2024-03-05      2

2 of 3 rows shown, the highest last first · direction out
```

```console
$ everygraph query khop pay.eg anna --k 2
4 nodes · within 2 hops

node    distance
anna           0
bruno          1
carla          1
dora           1

4 of 4 rows shown · direction out
```

```console
$ everygraph query khop pay.eg anna --k 2 --limit 3
3 nodes · within 2 hops

node    distance
anna           0
bruno          1
carla          1

3 of 3 rows shown · direction out
! cut short: khop stopped at its limit of 3 nodes.

  It was part of the way through hop 1, so the result is partial.

  To go further:
    --limit 30
```

```console
$ everygraph query has-edge pay.eg anna bruno
true
```

```console
$ everygraph query has-edge pay.eg bruno anna
false
```

```console
$ everygraph query common-neighbors pay.eg anna bruno
neighbor   edges_a   edges_b
carla            2         1

1 of 1 row shown · either direction
```

```console
$ everygraph query edges-between pay.eg anna carla
source   target   amount   edges        first         last   rank
anna     carla      40.0       1   2024-03-02   2024-03-02      1
carla    anna       10.0       1   2024-03-06   2024-03-06      2

2 of 2 rows shown, the highest amount first
```

```console
$ everygraph query edges-between pay.eg --nodes-from a.txt --nodes-from b.txt
source   target   amount   edges        first         last   rank
anna     carla      40.0       1   2024-03-02   2024-03-02      1
elio     dora       25.0       1   2024-03-10   2024-03-10      2
anna     dora       15.0       2   2024-03-05   2024-03-07      3
carla    anna       10.0       1   2024-03-06   2024-03-06      4

4 of 4 rows shown, the highest amount first
```

```console
$ everygraph query neighbors ratings.eg film:1
neighbor_type   neighbor   edges   rank

0 rows · direction out
  2 neighbours in the other direction: --direction in
```

```console
$ everygraph query edges-between ratings.eg user:1 film:2
source_type   source   target_type   target   edges   rank
user          1        film          2            1      1

1 of 1 row shown, the highest edges first
```
