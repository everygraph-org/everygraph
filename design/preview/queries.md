# Idea: questions about a node

`everygraph query` is not built (#840). This page sketches its five questions, what each prints,
and what it says when an answer is cut short, when a node is unknown, when the nodes come from a
file or a pipe, and in a graph with two types of node. A direction, not an obligation. The names,
the columns and the order of the rows are those of `docs/api-sketch.md` (§ 2.12, § 3.2). The
figures are invented.

`pay.eg` has the payments between five people, with an amount and a day: directed, 10 edges.

## Q1. What a person types

```text
everygraph query neighbors GRAPH NODE...             who is joined to it, and how much
everygraph query khop GRAPH NODE --k N               who is within N hops
everygraph query has-edge GRAPH NODE NODE            whether the first has an edge to the second
everygraph query common-neighbors GRAPH NODE NODE    what two nodes share
everygraph query edges-between GRAPH NODE NODE       by which edges two nodes are joined

  --direction out|in|both   neighbors, khop: the edges that are followed (default: out)
  --limit N                 the most rows (default: 100000, after a ranking); has-edge has none
  --timeout SECONDS         khop: the most time (default: 10)
  --nodes-from FILE         neighbors, edges-between: a set of nodes, in place of a NODE
  --top N, --by COLUMN, --out FILE, --overwrite, --memory SIZE, --json   as in run
```

- The words are those of Python with a dash: `g.has_edge(a, b)` is `query has-edge`. Who types
  `has_edge` is told `did you mean has-edge?`.
- A query prints no plan and no progress, and nothing of it is kept in the graph's file. So it
  has no `--dry-run`, `--threads`, `--progress` or `--no-keep`, and `explain` does not take it.
- Not `everygraph neighbors GRAPH NODE`: five more words beside `ingest` and `run`. Not `run
  neighbors`: `run` is about the whole graph, and its help says so.

## Q2. `neighbors`

```text
$ everygraph query neighbors pay.eg anna
neighbor   edges   amount        first         last   rank
bruno          3   120.00   2024-03-01   2024-03-09      1
carla          1    40.00   2024-03-02   2024-03-02      2
dora           2    15.00   2024-03-05   2024-03-07      3

3 of 3 rows shown, the highest amount first · direction out
```

```text
$ everygraph query neighbors pay.eg anna --direction both | head -3
neighbor	edges	amount	first	last
bruno	3	120	2024-03-01	2024-03-09
carla	2	50	2024-03-02	2024-03-06
```

- A terminal shows ten rows, those with the highest weight first; without a weight, with the most
  `edges`. This is the rule of `run` (`docs/ux-contract.md` § 6.6). A pipe, `--out` and Python
  have every row, in the order of the graph.
- **The rows shown are the highest of all the neighbours, also of a hub.** Who types this on a
  terminal asks who counts the most. So without `--limit` the ranking reads every neighbour and
  holds the rows shown only, and the footer has the whole count. The default limit cuts what is
  written whole: a pipe, `--out`, and the table of Python. `edges-between` does the same.

```text
$ everygraph query neighbors transfers.eg 0x28c6…1d60 --top 2
neighbor        edges          value        first         last   rank
0x7a25…488d     4,031   1,204,118.02   2024-01-01   2024-12-31      1
0x21a3…5549     3,877     990,204.11   2024-01-02   2024-12-30      2

2 of 1,203,771 rows shown, the highest value first · direction out
```

- With `--by COLUMN` in a pipe and no `--top`, the ranking comes first too, and the default limit
  then keeps the 100,000 highest rows.
- **The footer of a directed graph has the direction.** Elio pays and receives nothing. An empty
  table alone would read as "nobody":

```text
$ everygraph query neighbors pay.eg elio --direction in
0 rows · direction in
  1 neighbour in the other direction: --direction out
```

- Several nodes, or a file of them, give a column `node` first, and `--limit` is for each. One
  node in a file is a set too: the columns follow from what is typed, not from what is in the file.

## Q3. `khop`

```text
$ everygraph query khop pay.eg anna --k 2
4 nodes within 2 hops

node    distance
anna           0
bruno          1
carla          1
dora           1

4 of 4 rows shown · direction out
```

- The rows stay in their own order, the nearest first, so there is no `rank`: it would count the
  lines. The same holds for `common-neighbors`. `--by COLUMN` still ranks.
- The limit of `khop` holds on a terminal too. It bounds the search, and it cuts in the order of the
  rows, so the ten that are shown are the nearest with it and without it.
- `--k` has no default. In a social network two hops can be a million people.

## Q4. `has-edge`

```text
$ everygraph query has-edge pay.eg anna bruno
true
$ everygraph query has-edge pay.eg bruno anna
false
```

- An answer that is one value is that value alone, with no header and no footer, on a terminal and
  in a pipe: `if [ "$(everygraph query has-edge …)" = true ]`. The entry of the registry says that
  it is one value, so a later question with one number for an answer (#1143) prints in the same way,
  and in Python returns the value.
- The exit status is 0 for both. 1 is a failure (`docs/api-sketch.md` § 5.4), and a script must tell
  "no" from "the file cannot be read". Not `grep`'s rule, for that reason.
- With `--json` it is the document of a table with one column, `has_edge`, and one row.

## Q5. `common-neighbors` and `edges-between`

```text
$ everygraph query common-neighbors pay.eg anna bruno
neighbor   edges_a   edges_b
carla            2         1

1 of 1 row shown · either direction
```

```text
$ everygraph query edges-between pay.eg anna carla
source   target   edges   amount        first         last   rank
anna     carla        1    40.00   2024-03-02   2024-03-02      1
carla    anna         1    10.00   2024-03-06   2024-03-06      2

2 of 2 rows shown, the highest amount first
```

- `edges-between` answers for both directions, whatever the order of its nodes, so it has no
  `--direction`: `source` and `target` say who pays.

## Q6. Nodes from a file or a pipe

`--nodes-from FILE` stands where a set may stand: once in `neighbors`, once or twice in
`edges-between`. FILE has the forms that `--personalize` takes: one identifier on each line, or a
table with a column `node`. `-` is the standard input.

```text
$ everygraph run pagerank pay.eg --top 2 | everygraph query neighbors pay.eg --nodes-from -
node	neighbor	edges	amount	first	last
carla	anna	1	10	2024-03-06	2024-03-06
bruno	carla	1	60	2024-03-03	2024-03-03

$ everygraph query edges-between pay.eg --nodes-from north.txt --nodes-from south.txt
$ everygraph query edges-between pay.eg anna --nodes-from south.txt
```

- Not `--nodes FILE`: on `query` that name is planned for a filter, `--nodes "degree > 10"`
  (#1037). Not `@FILE`, as in curl: `@anna` is an identifier in many graphs. Not `--a` and `--b`:
  they say nothing.

## Q7. A node that is not in the graph

A node that is typed as the one that the question is about stops the call. One of many does not: it
has a row with no value, so that the rows of a pipe still follow the nodes given, and a warning names
it. A set in `edges-between` gives rows of pairs, so there the warning is all.

```text
$ everygraph query neighbors pay.eg zoe
✗ zoe is not in pay.eg.

  Ways forward:
    check the identifier: it is matched as the input wrote it

Nothing was changed. Exit status 6.
```

```text
$ everygraph query neighbors pay.eg zoe dora
node   neighbor   edges   amount        first         last   rank
dora   carla          1     5.00   2024-03-08   2024-03-08      1

1 of 2 rows shown, the highest amount first · direction out
! 1 of the 2 nodes given is not in pay.eg: zoe.
```

- The exit status of the second is 0. In Python the first is an `UnknownNode`, and the second has
  `meta["unknown"] == 1`.

## Q8. An answer cut short

A `--limit` that a person gives cuts first, in the order of the graph, and the ranking is of what is
left. It bounds the work, and the warning says what it costs:

```text
$ everygraph query neighbors transfers.eg 0x28c6…1d60 --limit 1000 --top 2
neighbor        edges         value        first         last   rank
0x21a3…5549       212      9,204.11   2024-01-02   2024-12-30      1
0xdac1…1ec7       198      8,117.50   2024-01-01   2024-12-31      2

2 of 1,000 rows shown, the highest value first · direction out
! cut short: neighbors stopped at its limit of 1,000 rows.

  There are 31,960. These are the first in the order of the graph, so a
  higher value may be among the others.

  To go further:
    --limit 31960
```

```text
$ everygraph query khop transfers.eg 0x28c6…1d60 --k 3 --timeout 2 --out near.parquet
✓ near.parquet · 1.9 MB · 48,211 rows · 2.0 s
! cut short: khop stopped at its timeout of 2 s, with 48,211 nodes.

  It was part of the way through hop 3, so the result is partial. Another run
  may stop at another row.

  To go further:
    --timeout 20
```

- The exit status is 0. The document of `--json` and the metadata of `near.parquet` say it too:
  `"truncated": {"by": "timeout", "limit": 100000, "rows": 48211, "where": "hop 3", "total": null,
  "timeout_seconds": 2.0}`.
- Without that warning the first row would read as the largest counterparty.
- The number to go further is exact where the graph knows it, else ten times the one before.
- With several nodes `where` is `3 of 40 nodes`: those with more rows than the limit.

## Q9. Two types of node

The types of [`node-types.md`](node-types.md): `film:1` names a node, and each column of
identifiers has the column of its type before it.

```text
$ everygraph query neighbors ratings.eg film:1
neighbor_type   neighbor   edges   rank
user            1              1      1
user            3              1      2

2 of 2 rows shown, the highest edges first

$ everygraph query edges-between ratings.eg user:1 film:2
source_type   source   target_type   target   edges   rank
user          1        film          2            1      1
```

`everygraph query has-edge ratings.eg 1 2` is refused with the names that it may mean, as `run bfs`
is: 1 is a user and a film.
