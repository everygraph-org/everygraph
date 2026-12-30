# Idea: a table in memory, a dataset in Parquet, a table of a spreadsheet, every column

What a person meets with their own data. A direction, not an obligation; the figures of D8, D10 and
D11 are invented, those of D12 to D16 are from runs of today on small tables, but for the sizes and
times of what is not built, which are examples. The structure of an error is M-1 of
`docs/ux-contract.md`. The numbers D8 and D10 to D16 are those that the issues cite. (D1 to D7 are
in the page on the disk of #1022.)

## D8. Data in memory, in Python

Most people who use Python have a table, not a file. `eg.read` takes a path or a table,
`eg.from_edges` two arrays, `eg.from_networkx` a graph of NetworkX, `eg.from_scipy` a sparse matrix,
with the signatures of `docs/api-sketch.md` § 3.1. Issue #1025.

**The block of a read** is that of a file. The name of the class stands where the name of the file
stands, and there is no size, for nobody knows it by that:

```text
>>> g = eg.read(df, weight="value")
DataFrame · 4 rows

  ids       text
  edges     directed (from the column names; to change: directed=False)
            duplicates kept as events · self-loops dropped
  columns   from → source · to → target · value → weight · ignored: kind, day

✓ DataFrame · in memory · 3 nodes · 4 edges · 183 ms
  weight value: sum 40.75, from 3 to 20

>>> g
Graph in memory · 3 nodes · 4 edges
  header    from, to, kind, value, day
  edges     directed (from the column names)
```

- The first line of each call: `Table · 4 rows` (pyarrow), `DuckDBPyRelation` with no count, since a
  query says its rows only at its end, `two arrays · 6 rows`, `NetworkX DiGraph · 6 edges`,
  `csr_matrix · 6 entries`.
- `eg.from_edges` says `edges     undirected (to change: directed=True)`, for arrays have no names.
- A long read has the plan and the phases of a file. The plan document has `input.path` null and
  `input.format` `memory`.
- The bytes of the table are the caller's, so no budget counts them, and no line says them.

**A graph that the budget cannot hold in memory** is built on disk, in the scratch directory, and
the end says where it is and how to keep it:

```text
✓ DataFrame · 9.3 GB in /data/tmp · 212,418,907 nodes · 1,830,397,917 edges
  it goes with the graph object; to keep it: g.save("transfers.eg")

>>> g
Graph in a temporary file · 212,418,907 nodes · 1,830,397,917 edges
```

- Not a refusal with `out="transfers.eg"` as its way, as this page had: the call works, and who
  wants the file says so once. `explain()` says `on disk, in a temporary file` in its first line.
- A disk with no room is refused in the words of a file: `read() writes at least 9.3 GB of scratch
  in /data/tmp, and 4.0 GB are free there.`, with the way `eg.read(df, temp_dir="DIR")`.

**What `eg.read` does not take** is an error of ours, with the call that works. Today each is
`argument should be a str or an os.PathLike object where __fspath__ returns a str, not 'list'`. The
first sentence is one for all, the way follows what was given:

```text
TypeError: read() takes the path of a file, a list of paths, or a table (pandas,
Polars, Arrow, DuckDB), not a list of pairs.

  Ways forward:
    eg.from_edges(*zip(*pairs))       the pairs as two columns
```

| Given | It ends with | The way |
|---|---|---|
| a list or a tuple of pairs | `not a list of pairs.` | `eg.from_edges(*zip(*pairs))` |
| another list, a number | `not a list.`, `not an int.` | none: the sentence says what is taken |
| a dictionary | `not a dict.` | `eg.read(pandas.DataFrame(d))`, `a dictionary of columns` |
| an array of two columns | `not an array of 2 columns.` | `eg.from_edges(a[:, 0], a[:, 1])` |
| any other array | `not an array.` | `eg.from_scipy(scipy.sparse.csr_matrix(a))`, `if it is an adjacency matrix` |
| a matrix of SciPy | `not a sparse matrix.` | `eg.from_scipy(matrix)` |
| a graph of NetworkX | `not a graph of NetworkX.` | `eg.from_networkx(G)` |
| a `.eg` file | `Cannot read g.eg: it is a graph file already.` (an `InvalidInput`) | `eg.open("g.eg")`; on the command line `everygraph info g.eg` |

- `TypeError`, as Python has it for a wrong argument: no class of ours (`docs/api-sketch.md` § 2.7).
- The names in the ways (`pairs`, `a`, `G`) are ours: a call does not know those of its caller.
- Two arrays of different lengths: `ValueError: from_edges() takes two arrays of one length: source
  has 6 values, target 5.`

**A name that is not there** gives the nearest one, over the methods, the parameters and the
columns. Today `'Graph' object has no attribute 'page_rank'` and
`got an unexpected keyword argument 'wieght'`:

```text
AttributeError: Graph has no method page_rank: did you mean pagerank?
AttributeError: Graph has no method connected_components: use components().
AttributeError: everygraph has no function read_csv: use read().
TypeError: pagerank() has no parameter wieght: did you mean weight?
TypeError: pagerank() has no parameter alpha: use damping.
ValueError: this table has no column pagernk: did you mean pagerank? It has
node, pagerank.
TypeError: a Graph comes from eg.open("x.eg"), or from eg.read("x.csv") for a
file of edges.
```

- `use …` is for a name that another library has, `did you mean …?` for a slip. The names of
  NetworkX with `use`: `connected_components`, `core_number` (`kcore()`), `louvain_communities`
  (`communities()`), `single_source_shortest_path_length` (`bfs()`), `degree` (`degrees()`).
- With no near name the sentence ends after what is wrong: `Graph has no method foo.` Not the list
  of all methods: `dir(g)` and the help have it.

**A weight that the graph was read without.** Today: `The graph has no column that can be a weight.`
The graph knows the names of the columns that it passed over, so it says which call reads one:

```text
Unsupported: pagerank() cannot be done on this graph.
It was read without a weight: value is a column of pay.csv that was ignored.

  Ways forward:
    eg.read("pay.csv", weight="value")  reads it again, with that weight
    g.pagerank(weight=False)          each pair weighs 1

Nothing was changed.
```

- On the command line `everygraph ingest pay.csv --weight value --overwrite`, and `--no-weight`.
- A name that was no column of the input either: `It was read without a weight, and pay.csv has no
  column valu.`, with `did you mean value?` where one is near.

**Two more, and what was left out:**

```text
TypeError: directed takes True, False or None, not 'yes'.
ValueError: sizes() is for a table with groups: those of components(), kcore()
and communities(), not of pagerank().
```

- The graph says how many rows were left out: D13.

**The rest:**

- `eg.from_networkx(G)` keeps the nodes without an edge, and names the attributes that it
  leaves out.
- `g.save("x.eg")` prints nothing and returns the path, as `table.write("ranks.csv")` does.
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
error: Cannot read t.parquet: its pages are compressed with LZ4, which is not
  read.

  Ways forward:
    duckdb -c "COPY (FROM 't.parquet') TO 't-zstd.parquet' (CODEC zstd)"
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
  ingest needs 197 MB on 16 threads: 85.3 MB for the Parquet pages in flight …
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
error: Cannot read report.csv: its first line names 1 of 4 columns, and line 4
  all of them.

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

## D12. The type of an edge

A row often says what it is: a card payment, a transfer, a follow, a citation. Today the column is
ignored. Issue #839. `--edge-type COLUMN`, in Python `edge_type="COLUMN"`, reads it.

```console
$ everygraph ingest pay.csv --weight value --time day --edge-type kind
pay.csv · 151 B · 4 rows

  header    from, to, kind, value, day
  ids       text
  edges     directed (from the column names; to change: --undirected)
            duplicates kept as events · self-loops dropped
  columns   from → source · to → target · value → weight · day → time
            kind → type of edge

✓ pay.eg · 168 kB · 3 nodes · 4 edges · 288 ms
  types of edge: 2 card, 1 cash, 1 transfer
  weight value: sum 40.75, from 3 to 20
  next: everygraph info pay.eg
```

- **`types of edge`** has the three with the most edges, then `and 14 more`. It shows a column that
  was taken wrongly: `4 types: 1 card, 1 Card, …`.
- `everygraph info` has `edges     4: 2 card, 1 cash, 1 transfer · directed …` and `kind (type)` on
  its line `columns`. The file document has `"edge_types": {"name": "kind", "types": 3, "largest":
  {"card": 2, "cash": 1, "transfer": 1}}`, and the list has at most ten.
- **The column keeps its name.** A filter reads it by that: `g.filter(edges="kind == 'card'")`
  (#1037).
- **Its values are text.** In a text file each is as it is written. In Parquet it may be text, an
  enum, a boolean or an integer, which is then its digits. A fraction or a date is refused in the
  words of any column: `value is DOUBLE, which cannot be a type of edge.`
- An empty field is an edge without a type: `1 without one` ends the line.
- **It is never guessed** from a name such as `type` or `kind`, as a weight is not. The one
  exception is a header of `neo4j-admin`: `:TYPE` is the type, as `:START_ID` is the source.
- No algorithm treats it specially: each type is one more edge of the pair.

With one edge for each pair there is no one type, so the two are refused together:

```text
✗ --duplicates sum makes one edge of a pair, which can have several types.

  Ways forward:
    --duplicates events     keeps each edge, with its type
    leave out --edge-type kind

Nothing was written. Exit status 2.
```

`--duplicates collapse` keeps the first edge of a pair, with the type of that one.

- **The name.** `--source-type` and `--target-type` are the columns with the type of a node, so
  `--edge-type` is that with the type of an edge. Not `--type`: of what? Not `--kind`: a map has
  kinds of groups. Not `--layer` (Raphtory): the map has layers. Not `--relationship-type` (Neo4j):
  the product says edge.

## D13. The rows that were left out

`--skip-invalid` leaves out the rows that are not valid. The command says how many. Python says it
only while it prints, and nobody can see more than ten. Issues #839 and #1025.

**How many** is part of the graph, also with `progress=False`, and after it was opened again:

```text
>>> g = eg.read("bad2.csv", weight="value", skip_invalid=True, progress=False)
>>> g
Graph in memory · 123 nodes · 62 edges
  header    from, to, value
  edges     directed (from the column names)
  dropped   17 invalid rows
>>> g.dropped
{'rejected': 17, 'self_loops': 0, 'duplicates': 0}
```

- The line `dropped` is the one of `everygraph info`, and the keys are those of the file document
  (`docs/ux-contract.md` G-12), which leaves out a zero; `g.dropped` has the three always.
- Not a warning: who typed `skip_invalid=True` asked for it.

**Which** they are is a file. `--invalid-rows FILE`, in Python `invalid_rows="FILE"`, leaves them
out and writes every one of them:

```console
$ everygraph ingest bad2.csv --weight value --invalid-rows left-out.csv
…
✓ bad2.eg · 135 kB · 123 nodes · 62 edges · 276 ms
  dropped: 17 invalid rows, in left-out.csv
  weight value: sum 1,847.75, from 1 to 60
  next: everygraph info bad2.eg
```

```text
file,line,column,problem,text
bad2.csv,3,value,value is not a number,"bruno,carla,n/a"
bad2.csv,4,,2 fields where the header has 3,"carla,anna"
bad2.csv,66,value,value is not a number,"x1,y1,oops"
…
```

- **One option does both.** `--skip-invalid` beside it changes nothing.
- The format is that of the extension, as for every `--out`: `.csv`, `.parquet`, `.arrow`, `.json`.
- `line` and `problem` are the words of the refusal, `text` the whole line as it stands in the
  input, not shortened. Of a Parquet input the column is `row`, and there is no `text`: the number
  finds it.
- With no invalid row the file has its header alone: a script finds the file that it asked for.
- It is written when the input is read, so it is there too when the ingest is refused later. A file
  in the way is refused before the work, as any output; `--overwrite` replaces it.
- A graph that is up to date is opened and not built. Its input is then read once more for the file.
- In `--json`: `"invalid_rows": {"path": "left-out.csv", "rows": 17}`.

**The refusal without the option** has it as its last way, which is where a person meets it:

```text
  and 7 more

  The whole file was checked: 80 lines, 17 of them invalid.

  Ways forward:
    correct those 17 lines, then run the same command again
                            a number is read as 1.5
    or leave out --weight value: those rows are then valid edges
    --invalid-rows FILE     leave them out, and write them to a file:
                            the graph has 17 rows fewer
```

- It takes the place of `--skip-invalid` there: three ways are the most, and the one that shows what
  was lost is the better one. `--skip-invalid` stays, for who does not want a file.
- Names not taken: `--rejects` (DuckDB) and `--bad-rows`: the product says "invalid" on the screen.
  Not `--skip-invalid FILE`: an option with a value that may be missing takes the next word for it.

## D14. More than one FILE

A shell opens a pattern that is not in quotes. Today the command then says
`ingest takes one FILE, and d/day=2026-03-09 is one more`. Issue #839.

```console
$ everygraph ingest d/day=2026-03-0[89]
d · 2 Parquet files · 946 B · 4 rows

  ids       text
  edges     directed (from the column names; to change: --undirected)
            duplicates kept as events · self-loops dropped
  columns   from → source · to → target · ignored: value, day

✓ d.eg · 77.8 kB · 3 nodes · 4 edges · 358 ms
  next: everygraph info d.eg
```

- **It is the graph of the pattern in quotes:** the same rows, the same name beside the same folder,
  the one that holds all that was given. So nobody has to know who opened the pattern.
- **Python takes a list of paths:** `eg.read(["d/day=2026-03-08", "d/day=2026-03-09"])`. Each is a
  file, a folder or a pattern.
- The files are read in the order of their paths, not in that of the words: the order gives text
  identifiers their numbers, and a shell has its own.
- A file that is given twice, by itself and in its folder, is read once.
- **`{08,09}` in a pattern in quotes** gives both, as a shell reads it. Today no file matches.
- **They are Parquet files.** Several texts are refused, for each has a header of its own:

```text
✗ Cannot read jan.csv and feb.csv as one table.

  Several files are read as one only in Parquet.

  Ways forward:
    duckdb -c "COPY (FROM read_csv(['jan.csv', 'feb.csv'])) TO 'all.parquet'"
                            one file of both, then everygraph ingest all.parquet

Nothing was written.
```

- Files that share no folder but the root of the disk have no name to take: the way is `--out FILE`,
  `the name of the graph`.
- A word that looks like a second FILE after `run`, `info` or `verify` stays an error: they take
  one.

**One name for two columns, and a column with the name of its folder.** A text is refused as a
Parquet file is today, and the way is the option with the position:

```text
✗ Cannot read two.csv: it has more than one column named x.

  Columns 1 and 2 have that name.

  Ways forward:
    --source 1              the first of them
    --source 2              the second

Nothing was written.
```

A column of the file goes before one that a folder's name gives (`w=2/e.parquet` with a column `w`),
and the summary says it: `columns   … · w → weight (of the files, not of the folder w=2)`.

## D15. The columns of the nodes

A table of nodes has more than names. Today its other columns are ignored. Issue #839.

```console
$ everygraph ingest edges.parquet --nodes people.parquet
edges.parquet · 473 B · 2 rows

  ids       text
  nodes     3 rows of people.parquet · id → identifier · kept: country, born
  edges     directed (from the column names; to change: --undirected)
            duplicates kept as events · self-loops dropped
  columns   from → source · to → target · kept: value
```

- `kept:` is in the place of `ignored:`, for the nodes and for the edges alike. A column whose type
  no graph file holds is still `ignored:`, with its type: `ignored: tags (LIST)`.

```text
>>> g.nodes()
┌───────┬─────────┬──────┐
│ node  │ country │ born │
├───────┼─────────┼──────┤
│ anna  │ IT      │ 1990 │
│ bruno │ FR      │ 1985 │
│ zoe   │ DE      │ 2001 │
│ carla │         │      │
└───────┴─────────┴──────┘
4 rows · in graph order · 1 not in people.parquet
```

- **A node that only an edge names has nulls,** and the footer counts them: `carla` is in no row of
  the table. The command says the same at its end: `nodes: 1 of 4 is not in people.parquet`.
- **A node of the table without an edge is there** (`zoe`).
- The column of the identifiers is `node`, as in every result, so the two join: `g.pagerank()` has
  the same column. A column of the table that is called `node` too, and is not the identifiers, is
  refused with `node_id=` as the way.
- **Two rows of one identifier** that say the same are one. With other values the second is an
  invalid row, `people.parquet: row 2      anna has other values in row 1`: which one is right, the
  table does not say.

**On the command line** the table comes out beside the edges, and the two files read again give the
same graph, with the nodes that have no edge:

```console
$ everygraph export people.eg --out edges.parquet --nodes-out nodes.parquet
✓ edges.parquet · 473 B · 2 edges · 22 ms
✓ nodes.parquet · 612 B · 4 nodes · 3 ms
  columns: value · of the nodes: country, born
  next: everygraph ingest edges.parquet --nodes nodes.parquet
```

- Without `--nodes-out` the export says what it leaves out, as today: `left out: node columns
  country, born · 1 node without an edge`, and `next:` has the option.
- Not `--nodes FILE` as in `ingest`: on `export` that will be a filter of the nodes (#1037).
- In Python `g.nodes().write("nodes.parquet")`.
- `everygraph info` has `columns   value (weight) · of the nodes: country, born`.

## D16. A DECIMAL as a weight

DuckDB, Postgres and every bank write amounts as DECIMAL. Today: `amount is INT64 (with a logical
type), which cannot be a weight.` Issue #839.

```console
$ everygraph ingest dec.parquet --weight amount
dec.parquet · 495 B · 2 rows

  ids       text
  edges     directed (from the column names; to change: --undirected)
            duplicates kept as events · self-loops dropped
  columns   payer → source · payee → target · amount → weight (DECIMAL(18,2))

✓ dec.eg · 69.6 kB · 3 nodes · 2 edges · 290 ms
  weight amount: sum 15.60, from 3.10 to 12.50
  next: everygraph info dec.eg
```

- **The sum and the range have the decimals of the column,** every digit exact: `15.60`, not `15.6`.
  A whole number is exact too, so the line `weights: 1,204 of value are above 2^53 in size and were
  rounded` goes.
- The summary has the type only where it is not a plain number: `(DECIMAL(18,2))`.
- `degrees()` gives `in_weight` as a DECIMAL with the same decimals. `pagerank()` and
  `communities()` calculate with 64-bit numbers, as they do for every weight.
- In `--json` a number loses digits in most readers, so the exact ones are text beside it:

```json
{
  "weight": {
    "name": "amount", "sum": 15.6, "min": 3.1, "max": 12.5,
    "type": "decimal(18,2)",
    "exact": {"sum": "15.60", "min": "3.10", "max": "12.50"}
  }
}
```

- A column that still cannot be one says its type as the person wrote it:
  `day is DATE, which cannot be a weight.`, not `INT32 (with a logical type)`.

## D17. A table whose types are left out

`source_type` before `source` gives the type of each node, and a row without a type is not valid. The
one who has such a table may not want the types at all. Issue #1216. `--no-types`, in Python
`types=False`, reads it as one set of nodes. The refusal has it, after the correction:

```console
$ everygraph ingest links.csv
✗ Cannot read links.csv: 2 lines are not valid rows.

  links.csv:3    source_type is empty
    ,7,film,2
  links.csv:9    target_type is empty
    user,4,,1

  The whole file was checked: 120 lines, 2 of them invalid.

  Ways forward:
    correct those 2 lines, then run the same command again
    --no-types              one set: a name that two types have is then one node
    --skip-invalid          leave them out: the graph has 2 rows fewer
```

- **It is for every way that a file says two types:** the columns of the types, two groups of
  identifiers in a header of `neo4j-admin`, and the line `% bip`. The two ends are one set of nodes.
- The columns of the types are then on the line `ignored:`. There is no line `nodes`: it says what the
  file leaves open, and the caller has said it.
- With `--node-types`, or `--source-type` and `--target-type`, it says two things that disagree, and
  the command is refused before the read.
- More than 64 types are refused with this way alone.
