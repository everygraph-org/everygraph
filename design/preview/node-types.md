# Idea: the type of each row of a table

A graph can have two types of node (`--node-types user,film`, `docs/api-sketch.md` § 2.2). This page
sketches a table with more of them, where a column says the type of each end (#984). A direction, not
an obligation.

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
  columns is one type. A column with too many of them is refused: it is a column of the nodes.
- A value that cannot name a type (`film:noir`) is refused, with the first line that has it.
- Beside `--node-types` it is an error of use: the names come from one place.

The files of `neo4j-admin` name a type in the header of an end, `:START_ID(User)`. They need no
option: the plan says `three types (from the headers)`.
