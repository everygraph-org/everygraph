# Idea: the first rows of one type of node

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

A table where a column gives the type of each row (`source_type`, `target_type`), and the files of
`neo4j-admin`, which declare any number of types, need a sketch of their own.
