# Idea: a table in memory, a dataset in Parquet, a table of a spreadsheet

Three things that a person meets with their own data. A direction, not an obligation; the figures
are invented. The structure of an error is M-1 of `docs/ux-contract.md`. The numbers D8, D10
and D11 are those that the issues cite.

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
  the weight, by its name, as any column. It does so on the path that is given too.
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
    give that column one type in all the files
```

The memory that the pages are read in is `Parquet pages in flight`, where a text has
`text blocks in flight`:

```text
  ingest needs 197 MB on 16 threads: 85.3 MB for the Parquet pages in flight, …
```

## D11. A table that a spreadsheet saved

Excel, LibreOffice, Google Sheets, Numbers and the export of a bank save the same table in many
forms: another separator, another decimal mark, a title above it, notes of several lines. The
summary says how the file was read, and gives the option for the opposite wherever the file does
not decide. Issue #1142.

```text
$ everygraph ingest payments.csv
payments.csv · 1.2 MB · ~21,000 rows

  header    payer, payee, amount, note
  ids       text
  edges     directed (from the column names; to change: --undirected)
            duplicates kept as events · self-loops dropped
  columns   payer → source · payee → target · ignored: amount, note
```

The first line, when it is words and so are the others:

```text
  header    station, line
            if this is a row: --header no
```

```text
  header    none: the first row is anna, bruno
            if this names the columns: --header yes
```

What the numbers of a weight are written like, when they are not plain:

```text
  numbers   1.234,56 € is 1234.56 · € is left out
```

Identifiers that were integers until a program wrote a column with a missing value:

```text
  ids       integers (10.0 is read as 10)
```

The result has the weight in figures, so that a mark read wrongly is seen:

```text
✓ payments.eg · 1.1 MB · 4,120 nodes · 21,034 edges · 0.4 s
  weight amount: sum 12,840,113.2, from 0.01 to 98,000
```

The graph says the same later, in `everygraph info` and where Python shows it, with
`progress=False` too:

```text
>>> g
Graph in memory · 3 nodes · 2 edges
  header    none: the first row is anna, bruno
            if this names the columns: read it again with header=True
  edges     undirected (nothing says a direction)
            to change: read it again with directed=True
```

What the file does not say is refused, with both answers:

```text
error: Cannot read sales.csv: amount has 1.500, which is 1500 or 1.5.

  Ways forward:
    --decimal ,             1.500 is 1500
    --decimal .             1.500 is 1.5

Nothing was written.
```

```text
error: Cannot read calls.csv: day has 03/04/2026, which is no date of ISO 8601.

  Ways forward:
    --time-format %d/%m/%Y  03/04/2026 is 2026-04-03
    --time-format %m/%d/%Y  03/04/2026 is 2026-03-04
    leave out --time day

Nothing was written.
```

```text
error: Cannot read report.csv: its first line names 1 of 4 columns, and line 4 all of them.

  Ways forward:
    --skip-lines 3          its table starts on line 4

Nothing was written.
```

Two marks of which each makes a table, where no name says which one it is:

```text
error: Cannot read clienti.csv: , or ; may separate its columns.

  Ways forward:
    --separator ,           3 columns: Cognome | Nome;Cliente | Nome;Importo
    --separator ';'         3 columns: Cognome, Nome | Cliente, Nome | Importo

Nothing was written.
```

- The options, on the command line and in Python: `--header yes|no` (`header=True`),
  `--skip-lines N` (`skip_lines=N`), `--separator ;` (`separator=";"`), `--decimal ,`
  (`decimal=","`), `--time-format %d/%m/%Y` (`time_format="%d/%m/%Y"`).
- Names not taken: `--no-header`, which leaves no name for the opposite; `--skip-rows`, since a
  title is no row; `--sep` and `--delimiter`, which are two words for what a person calls the
  separator; `--thousands`, which the decimal mark decides; `--date-format`, since the column has
  the role `time`.
