# Idea: a table in memory, a graph file of another version, a dataset in Parquet

Three things that a person meets with their own data. A direction, not an
obligation; the figures are invented. The structure of an error is M-1 of
`docs/ux-contract.md`. The numbers D8 to D10 are those that the issues cite.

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

## D10. Data in Parquet, and a table of nodes

A `.parquet` file is read as a text is, by the same command and with the same summary. The
types of its columns say what a text has to guess. Issue #33.

A dataset is often a folder of many files. The folder is the input, or a pattern between quotes,
which the shell must not open:

```text
$ everygraph ingest transfers --time day --nodes accounts.parquet
transfers · 366 Parquet files · 41 GB · 1,204,113,920 rows

  ids       text
  nodes     68,310,442 rows of accounts.parquet · address → identifier
  edges     directed (from the column names)
            duplicates kept as events · self-loops dropped
  columns   from → source · to → target · day → time · ignored: value, hash
```

- **The files** are those of the folder and of the folders in it whose name ends in `.parquet`,
  in the order of their paths. A name that starts with `_` or `.` is passed over, as the
  programs that write such folders do for their own notes.
- **A folder `day=2024-03-01`** gives the column `day` to the files in it. It can be the time or
  the weight, by its name, as any column.
- **A pattern** has `*`, `?` and `[a-z]` in a name, and `**` for folders at any depth:
  `"transfers/day=2024-03-*/*.parquet"`.
- **The graph goes beside the folder,** as `transfers.eg`; for a pattern, the folder is the last
  one before the first `*`.
- **`--nodes FILE`** (`nodes=`) gives a table of nodes: a file, a folder or a pattern, in
  Parquet. Each of its identifiers is a node, also with no edge. **`--node-id COLUMN`**
  (`node_id=`) is the column that has them; left out, `id`, else `node`, else the first. Its
  other columns are listed as ignored until they are read (#839).
- Names not taken: `--vertices` (the product says node everywhere), `--node-table`,
  `--isolated` (it says one use only), `--id` (of what?).

What is refused says what works:

```text
error: Cannot read t.parquet: its pages are compressed with LZ4, which is not read.

  Ways forward:
    duckdb -c 'COPY (FROM '\''t.parquet'\'') TO '\''t-zstd.parquet'\'' (CODEC zstd)'
                            write it again with zstd, which is read

Nothing was written.
```

```text
error: Cannot read transfers/day=2024-03-02/part-0.parquet: value is DOUBLE, and
  INT64 in the first file.

  Ways forward:
    write the files again with one type for that column
```

The memory that the pages are read in is `Parquet pages in flight`, where a text has
`text blocks in flight`:

```text
  ingest needs 197 MB on 16 threads: 85.3 MB for the Parquet pages in flight, …
```
