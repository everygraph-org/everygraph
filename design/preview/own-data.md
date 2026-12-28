# Idea: a table in memory, a graph file of another version

Two things that a person meets with their own data, and that are not built. A direction, not an
obligation; the figures are invented. The structure of an error is M-1 of
`docs/ux-contract.md`. The numbers D8 and D9 are those that the issues cite.

## D8. Data in memory, in Python

Most people who use Python have a table, not a file. `eg.read` takes a path or a table,
`eg.from_edges` two arrays, `eg.from_networkx` a graph of NetworkX, with the signatures of
`docs/api-sketch.md` § 3.1. Issue #1025. The summary is that of a file, without the size:

```text
>>> g = eg.read(df)
DataFrame · 59,835 rows

  ids       integers
  edges     directed (from the column names)
            duplicates kept as events · self-loops dropped
  columns   from → source · to → target · ignored: seconds

>>> g
Graph in memory · 1,899 nodes · 59,835 edges · directed
```

What a call does not take is an error of ours, with the call that works:

```text
TypeError: read() takes the path of a file or a table (pandas, Polars, Arrow,
DuckDB), not a list.

  Ways forward:
    eg.from_edges(*zip(*pairs))       a list of pairs
```

```text
InsufficientBudget: this table needs 21 GB as a graph in memory; the budget is
8.0 GB.

  Ways forward:
    eg.read(df, out="transfers.eg")   build it on disk
```

```text
AttributeError: Graph has no method page_rank: did you mean pagerank?
AttributeError: Graph has no method connected_components: use components().
TypeError: a Graph comes from eg.open("x.eg"), or from eg.read("x.csv") for a
file of edges.
```

- `eg.from_networkx(G)` keeps the nodes without an edge, and names the attributes that it
  leaves out.
- `table.write("ranks.csv")` and `g.save("x.eg")` print nothing and return the path.
- Five names of NetworkX get "use …": `connected_components`, `core_number`,
  `louvain_communities`, `single_source_shortest_path_length`, `degree`.
- Once `eg.from_networkx` exists, the refusal of a GraphML, GML or GEXF file has one way more:
  in Python, `networkx.read_graphml` and `eg.from_networkx`.

## D9. A graph file of another version

A version reads one format. It refuses a file of another with both numbers and the way: build it
again from the data. It cannot name the input, because only the first bytes of the file keep
their place in every version. Issue #1023.

```text
error: Cannot read t.eg: an earlier version of Everygraph wrote it.

  The file has format 0.3, and this version reads format 0.4 only.

  Ways forward:
    build it again    from your data, with everygraph ingest

Nothing was changed.
```

For a file of a later version the reason is `a later version of Everygraph wrote it`, and there
is one way more, the first: `update  Everygraph, to the version that wrote the file`.

`info` and `eg.open` say it before anybody relies on the file:

```text
  format    0.4: a later version may not open this file; keep your data
```
