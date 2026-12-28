# Idea: two types of node in one table

A table of users and films has two types of node, and both often count from 1. Everygraph reads
user 1 and film 1 as one node, and the plan says so in its `nodes` line. The option that keeps
the two types apart is not built (#984). This page sketches it. A direction, not an obligation;
the example has 3 users, 2 films and 4 ratings, and the sizes and times are invented.

```text
$ everygraph ingest ratings.csv
…
  ids       integers
  nodes     one set: user 1 and film 1 are the same node
```

The numbers K2 to K5 are those that #984 cites.

## K2. The option

`--node-types user,film` gives a name to the nodes of the source column and one to those of the
target column. The names are needed anyway, to name a node and to show it. In Python:
`eg.read("ratings.csv", node_types=("user", "film"))`.

```text
$ everygraph ingest ratings.csv --node-types user,film
ratings.csv | 40 B | 4 rows

  ids       integers
  nodes     two types: user and film
  edges     undirected (the column names give no direction)
            duplicates kept as events
  columns   user -> source | film -> target | ignored: stars
…
ok ratings.eg | 37.1 kB | 5 nodes | 4 edges | 78 ms
  nodes: 3 user, 2 film
```

- Without the option the plan's `nodes` line gets a second one: `if they are two types of node:
  --node-types user,film`. In a file with no header it reads `--node-types NAME,NAME`.
- A file that declares two types needs no option: the first line `% bip` of KONECT gives
  `two types: left and right (the first line of the file says bip)`. The option gives them
  better names.
- With two types no row is a self-loop, so the `edges` line does not speak of them.
- A type changes no calculation. It is a part of the node's name (ADR 0038). A type with a
  meaning of its own, or with many values, is a column of the nodes.
- The name of a type has letters, digits, `_` and `-`. The same name twice is an error of use:
  one set of nodes is the default.
- The plan document has `detected.nodes`: `{"types": ["user", "film"], "columns": ["user",
  "film"]}`.
- Not `--bipartite`: it says what the graph is, not what the identifiers mean, and it has no
  place for the names. Not `--source-ids` and `--target-ids`: two options where one is enough.
  Not `--kinds`: `kind` is already what a region of a map is.

A table where a column gives the type of each row (`source_type`, `target_type`) needs a sketch
of its own.

## K3. The name of a node

`film:1` on the command line and in a file of identifiers, `("film", 1)` in Python. The type may
be left out where only one type has that identifier. An identifier that two types have is
refused with both, never guessed.

```text
$ everygraph run bfs ratings.eg 1
✗ ratings.eg has a user 1 and a film 1.

  Ways forward:
    everygraph run bfs ratings.eg user:1
    everygraph run bfs ratings.eg film:1

Nothing was changed. Exit status 2.
```

- A type or an identifier that the graph does not have is an unknown node, exit status 6:
  `✗ film:9 is not in ratings.eg.`
- `film:1` is split only in a graph with node types, at the first `:`, and only when the part
  before it is one of the types. Elsewhere it is an identifier like any other.
- **What goes out can come back.** Where a table with a column `node` is taken as a set of
  nodes, its column `node_type` is read too when it is there. So a result written with `--out`
  names the same nodes when it is given back.
- Not the type always: `user:alice` where only `alice` exists adds a word for nothing. Not an
  option `--node-type` for the node of a call: a file of sources needs the form anyway.

## K4. The types in a result

Each column of identifiers `X` has the column of its type, `X_type`, before it: `node_type`
before `node`. Only a graph with node types has them. `node` keeps the values of the user's own
column, so a join with the table of films works.

```text
$ everygraph run bfs ratings.eg film:1
node_type    node    distance    parent_type    parent
film         1       0
user         1       1           film           1
user         3       1           film           1
film         2       2           user           1
user         2       3           film           2
```

- One rule for every table: `parent_type`, `neighbor_type`, and `source_type` and `target_type`
  in a table of edges. A test over the registry and the queries fails for a column of
  identifiers with no type.
- A column of the user's table that would be stored under one of these names is refused before
  the read, with the way: another name for it.
- When one type has integers and the other text, `node` is text.
- `everygraph info` prints `nodes  5 | 3 user, 2 film`. Its document has `node_types`: the name,
  the count and the kind of identifiers of each.
- Not one text column, `film:1`: it joins with nothing. Not a column for each type: the columns
  of a result would change with the graph.

## K5. The first rows of one type

"The ten best films" is the first question about such a graph, and `--top 10` mixes users and
films. `--top 10 --node-type film`, in Python `pr.top(10, node_type="film")`, shows the rows of
one type and changes nothing in the calculation.

```text
$ everygraph run pagerank ratings.eg --top 2 --node-type film
node_type    node    pagerank    rank
film         1       0.2459      1
film         2       0.2459      2
```

- `rank` counts the rows of that type. With `--top`, `--out` writes the rows that are shown.
- It can come after the rest. Until then the help of `--top` says that the rows mix the types.
- Not `--top film:10`: it looks like the name of a node.
