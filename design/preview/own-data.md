# Idea: a table in memory

What a person meets with their own data, and that is not built. A direction, not an obligation;
the figures are invented. The structure of an error is M-1 of `docs/ux-contract.md`. The number
D8 is the one that the issue cites.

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
- `g.save("x.eg")` prints nothing and returns the path, as `table.write("ranks.csv")` does.
- Five names of NetworkX get "use …": `connected_components`, `core_number`,
  `louvain_communities`, `single_source_shortest_path_length`, `degree`.
- Once `eg.from_networkx` exists, the refusal of a GraphML, GML or GEXF file has one way more:
  in Python, `networkx.read_graphml` and `eg.from_networkx`.
