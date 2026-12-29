# Idea: the first rows of one type of node, and the type of each row

A graph can have two types of node (`--node-types user,film`, `docs/api-sketch.md` § 2.2). "The ten
best films" is the first question about such a graph, and `--top 10` mixes users and films. This
page sketches the option for one type (#984). A direction, not an obligation; the numbers are of
3 users, 2 films and 4 ratings.

## K5. The option

`--top 10 --node-type film`, in Python `pr.top(10, node_type="film")`, shows the rows of one type
and changes nothing in the calculation.

```text
$ everygraph run pagerank ratings.eg --top 2 --node-type film
node_type    node    pagerank    rank
film         1       0.2459      1
film         2       0.2459      2
```

- `rank` counts the rows of that type. With `--top`, `--out` writes the rows that are shown.
- Until then the help of `--top` says that the rows mix the types.
- Not `--top film:10`: it looks like the name of a node.

## A column that gives the type of each row

`everygraph export` writes such a table, and so do programs with many types of node.

```text
$ everygraph ingest edges.csv --source-type source_type --target-type target_type
edges.csv | 1.2 kB | 40 rows

  ids       user: integers; film: integers; tag: text
  nodes     three types, from source_type and target_type: user, film and tag
  columns   source -> source | target -> target | source_type -> type of the source
            target_type -> type of the target
...
```

- The two options name columns, as `--source` and `--weight` do. With the header of an export they
  are not needed: `source_type` before `source` is a type.
- The types are the values of the two columns, in the order of their names, and one value in both
  columns is one type. More than 64 of them are refused: such a column is a column of the nodes.
- A value that cannot name a type (`Film noir`) is refused, with the first line that has it.
- Beside `--node-types` it is an error of use: the names come from one place.

The files of `neo4j-admin` name a type in the header of an end, `:START_ID(User)`. They need no
option: the plan says `three types (from the headers)`.
