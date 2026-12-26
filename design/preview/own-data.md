# Preview — the data of a new user

**Decided on 2026-12-26** (#282, #632, #512, #1025, #1023): the ★ form of each choice;
the rows are in [`../DECISIONS.md`](../DECISIONS.md). Who tries the engine has a file that
nobody prepared for it, or a table that is already in memory. **Today** some of these files
become a wrong graph with exit status 0. This page draws what is said instead.

The blocks marked **Today** were printed by a build of e82b23dbc; the others are drawn, with
invented figures. Every line fits 80 columns. The structure of an error is M-1 of
`docs/ux-contract.md`.

---

## D1. A column of a file without a header

A file without a header has no names to give to `--weight` and `--time`, so SNAP's
`CollegeMsg.txt` (`source target seconds`) is read without its time.

> **D1 — how such a column is named.**
> ★ **A.** By its position, from 1, as the messages count: `--time 3`, `eg.read(time=3)`.
> A header name that is itself a number wins over a position. *It is what the messages say
> already, and how `cut` and `awk` count.*
>
> **B.** By a made name, `column3`. *One more form to learn, and a header can hold it.*

```text
$ everygraph ingest CollegeMsg.txt --time 3 --time-unit s
CollegeMsg.txt | 1.2 MB | 59,835 rows

  ids       integers
  edges     undirected (the column names give no direction)
            duplicates kept as events | self-loops dropped
  columns   column 1 -> source | column 2 -> target
            column 3 -> time (seconds)
```

- The stored column is `column 3`. `--time 3` on a file with a header is the third column,
  and the line `columns` shows its name.
- A position that the file does not have: `Cannot read h.txt: it has 3 columns, so there
  is no column 7.`
- **What is not read is said,** as with a header: `ignored: column 3, column 4`.

## D2. Rows that are not valid

**Today** one broken row stops a file of any size, and the user must correct the file.

> **D2 — a third way forward.**
> ★ **A.** `--skip-invalid`, `skip_invalid=True`: the rows are left out, counted and shown.
> The refusal stays the default. *Nothing is lost in silence, and who has a file of a
> billion rows with two bad ones can go on.*
>
> **B.** A largest number of bad rows. *A second choice that nobody can make before the
> read; it can be added later.*

```text
error: Cannot read transfers.csv: 2 lines are not valid rows.
…
  Ways forward:
    correct those 2 lines, then run the same command again
    --skip-invalid          leave them out: the graph has 2 rows fewer
```

```text
ok transfers.eg | 9.3 GB | 212,417,905 nodes | 1,830,402,117 edges | 9 min 14 s
  dropped: 2 invalid rows | 41 self-loops
```

- `info` and the `--json` document keep the count (`dropped.rejected`, the name that
  `docs/spec/graph-semantics.md` § 2.8 gives it).
- It is not offered where almost no row is valid: that file is no table of edges (D6).

## D3. A time that is a number

**Today** `--time when` reads a number as microseconds: `1764547200123`, which is
milliseconds, becomes the year 57886, and block numbers become days of 1970.

> **D3 — the unit of such a column.**
> ★ **A.** Whole numbers stay as they are written, in their own unit, and the plan says so;
> `--time-unit s|ms|us|ns` makes them times. *Block numbers and message counts are good
> times: later calculations need only their order. A unit is never guessed from the size of
> the number.*
>
> **B.** The unit is guessed from the size. *It is right until it is not, and nobody sees
> it.*

```text
  columns   from -> source | to -> target
            when -> time (whole numbers, as written; a unit: --time-unit ms)
```

```text
  columns   from -> source | to -> target | when -> time (milliseconds)
```

```text
error: Cannot read m.csv: when has numbers with a fraction, and no unit.

  m.csv:2 is 1764547200.123.

  Ways forward:
    --time-unit s           read them as seconds
    leave out --time when

Nothing was written.
```

- Dates of ISO 8601 stay as today. Numbers and dates in one column are refused.
- Python: `eg.read("m.csv", time="when", time_unit="ms")`. A Parquet or Arrow column of a
  time type has its own unit; `--time-unit` on it is an error of use.

## D4. Lines that start with `#` or `%`

**Today** such a line is a comment everywhere in the file:

```text
$ everygraph ingest tags.csv
tags.csv | 56 B | 1 rows
…
ok t.eg | 69.6 kB | 2 nodes | 1 edge | 5.9 ms
```

The file has four rows; three of them start with `#ai`, `#ml` and `#data`.

> **D4 — which lines are comments.**
> ★ **A.** Those at the head of the file, before the header or the first row; after it every
> line is a row. The plan says what it passed over. *SNAP, KONECT and Matrix Market put
> their comments there, and a hashtag is a name.*
>
> **B.** None, unless asked. *Every file of SNAP then fails at its first line.*

```text
  comments  4 lines at the head, the first: # Directed graph (each unordered…
```

- One case stays open to doubt: no header, and `#ai,#ml` as the first line. It is passed
  over and said, and `--no-comments` (`comments=False`) reads every line as a row. The line
  then says so: `if they are rows: --no-comments`. This half is there only when a line
  passed over has as many fields as the first row and no blank after its `#`, so SNAP's
  `# FromNodeId ToNodeId` does not bring it.
- `# Directed graph` at the head sets the direction that the user did not give:
  `directed (from the comment # Directed graph)`. So do `# Undirected graph` and KONECT's
  `% asym` and `% sym`. The option comes first, then the comment, then the names of the
  columns.

## D5. Rows of different lengths

**Today** an adjacency list, `0 1 2 3`, is read as its first two columns: 4 edges of 7.

> **D5 — a file without a header whose rows differ.**
> ★ **A.** The first row gives the number of fields, and another number is an invalid row.
> The message names the adjacency list.
>
> **B.** It is read as an adjacency list. *A list of edges with a broken row would become
> another graph.*

```text
error: Cannot read adj.txt: 3 lines are not valid rows.

  adj.txt:2    2 fields where the first row has 4
    1 2
…
  Ways forward:
    correct those 3 lines, then run the same command again
    or, if each line is a node and its neighbours: write one edge in each row

Nothing was written.
```

- In a file separated by blanks, those at the end of a line are no field. With another
  separator an empty last field is a value.
- Such a file does not get `--skip-invalid` as a way: what is left would be another graph.

## D6. Files that are not a table of edges

**Today** a zip file gives 2 nodes and 1 edge, and an empty file a graph of 0 nodes.

> **D6 — what such a file gets.**
> ★ **A.** A refusal before the read that names what the file is and what to do. *The first
> bytes say it; a wrong graph with exit status 0 is the worst answer.*

```text
error: Cannot read ratings.zip: it is a zip archive.

  Ways forward:
    unzip it, then read the file that it holds

Nothing was written.
```

| The file | The sentence after `Cannot read FILE:` | The way forward |
|---|---|---|
| zip, 7z, tar (also inside gzip or zstd) | `it is a zip archive.` | `unzip it, then read the file that it holds` |
| bz2, xz | `it is compressed with bzip2, which is not read.` | `bunzip2 FILE`, `unxz FILE`; or gzip or zstd, which are read |
| xlsx, SQLite, Arrow | `it is an Excel workbook.` | `write the table as CSV or Parquet, one edge in each row` |
| UTF-16 | `it is text in UTF-16.` | `iconv -f UTF-16 -t UTF-8 FILE > NEW` |
| GML, GraphML, GEXF, JSON | `it is a GraphML file, which is not read yet.` | in Python, `networkx.read_graphml` and `eg.from_networkx`; or one edge in each row as CSV |
| another binary file | `it is not a text file.` | `write the table as CSV or Parquet, one edge in each row` |
| no bytes | `it is empty: there is no header and no row to read.` | `check the step that wrote it` |
| lines that end with `\r` only | `its lines end with \r, which is not read.` | `tr '\r' '\n' < FILE > NEW` |
| fewer than 1 in 10 of its first rows, of at least 10, is valid | `it does not look like a table of edges: 97 of its first 100 lines are not valid rows.` | the first of them, as M-6 shows a row; when the number of fields is what is wrong, the way of D5 |

The only line of a file is a header when it holds a name that the reader knows
(`source,target`) or one that an option names; then the graph is empty, as § 2.13 of
`docs/api-sketch.md` says. Any other only line is a row: `a,b` is one edge.

Until `eg.from_networkx` exists (#1025), the way of a GraphML file is the CSV alone.

## D7. What the read changed or could not show

Lines under the result, each only when its count is not 0. Nothing is refused.

```text
ok transfers.eg | 9.3 GB | 212,417,905 nodes | 1,830,402,117 edges | 9 min 14 s
  dropped: 41 self-loops
  weights: 1,204 of value are above 2^53 and were rounded to the nearest number
  names: 12 are not UTF-8, the first at line 48; to convert: iconv -f LATIN1 …
```

## D8. Data in memory, in Python

> **D8 — the first call.**
> ★ **A.** `eg.read` takes a path or a table; `eg.from_edges` takes two arrays;
> `eg.from_networkx` takes a graph of NetworkX. The summary is that of a file, without the
> size. *The forms of `docs/api-sketch.md` § 3.1.*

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

What it does not take is an error of ours, with the call that works:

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

- `eg.from_networkx(G)` says what a graph of edges cannot hold: `3 nodes without an edge
  were left out`.
- `table.write("ranks.csv")` and `g.save("x.eg")` print nothing and return the path.
- The names that NetworkX has and we call otherwise: `connected_components`,
  `core_number`, `louvain_communities`, `single_source_shortest_path_length`, `degree`.

## D9. A graph file of another version

> **D9 — what a version says of a file that it does not read.** (Amended on 2026-12-26: no
> release freezes the format, so this holds for every version, not for the pre-releases
> alone.)
> ★ **A.** It is refused with the reason and the way. It cannot name the input: only the
> first bytes of the file keep their place in every version. *A guess could give another
> graph.*

```text
error: Cannot read t.eg: an earlier version of Everygraph wrote it.

  The file has format 0.3, and this version reads format 0.4 only.

  Ways forward:
    build it again    from your data, with everygraph ingest

Nothing was changed.
```

A file of a later version says `a later version of Everygraph wrote it`, and has one more
way, the first:

```text
  Ways forward:
    update            Everygraph, to the version that wrote the file
    build it again    from your data, with everygraph ingest
```

`info` and `eg.open` say it before anyone relies on the file:

```text
  format    0.4: a later version may not open this file; keep your data
```

---

### The choices, in short

| Choice | ★ Built |
|---|---|
| D1 a column of a file without a header | `--time 3`, a position from 1; what is not read is said |
| D2 rows that are not valid | `--skip-invalid`, counted; the refusal stays the default |
| D3 a time that is a number | as written; `--time-unit s\|ms\|us\|ns` makes it a time |
| D4 lines that start with `#` or `%` | comments at the head only, and said; `--no-comments` |
| D5 rows of different lengths | invalid rows; the message names the adjacency list |
| D6 files that are not a table of edges | refused before the read, by name |
| D7 what the read changed | one line under the result for each |
| D8 data in memory | `eg.read(table)`, `eg.from_edges`, `eg.from_networkx`; "did you mean" |
| D9 a graph file of another version | refused with both formats and the way; `info` says it before |
