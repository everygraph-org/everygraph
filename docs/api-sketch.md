# The surface: Python, the command line and Rust

What a person types and what comes back: names, signatures, defaults, tables, errors and
exit statuses. The words and the behaviour of plans, progress, stops and messages are in
`docs/ux-contract.md`. What an operation computes is in `docs/spec/graph-semantics.md`.
How things look is in `design/system/SPEC.md`, and how the map behaves in `design/DECISIONS.md`.

A person works as in NetworkX or Polars: `eg.read` or `eg.open`, then `g.pagerank()`,
`g.communities()`, `g.map().show()`. Nothing needs configuring. The memory budget is the
one setting that a person may want: `memory="8GB"`.

**What exists.** Everything in this document exists today, except what has the mark
`planned #N`. That part is designed and not built, and #N is the open issue that builds
it. The mark is a comment in a stub, a cell or a word in a table, and a phrase in the
text. When a heading or a class has it, all that is inside is planned. § 6 lists every
public name with it.

**Three constraints shape everything:**

1. A call from Python into the engine has a fixed cost, so per-node calls are too slow
   at scale. **Nothing takes or returns one node at a time in a loop**: inputs are
   identifiers or columns of identifiers, and outputs are columnar tables.
2. Results reach Polars, pandas, pyarrow and DuckDB through the Arrow PyCapsule
   interface, the numeric columns **without a copy**. No call returns a Python list or
   dict whose size grows with the graph.
3. Converting an existing `nx.Graph` costs more than the analysis that it would speed up.
   So **reading a file through Everygraph is the easy path**, and conversion goes the
   other way: a small piece of a graph goes to the small-graph tool.

The core also stays able to run in a browser (ADR 0002, ADR 0022): the object model
assumes no file system, no memory map and no threads of the operating system.

**Every figure in an example is invented** to show a shape. None is a measurement or a
target.

---

## 1. Ten user stories

The stories are the acceptance test of version 0.1: #467 runs each one as it is written,
from Python and from the command line. The example files are `friends.csv` (a header
`user,friend` and one friendship per line) and `transfers.csv` (transfers between
addresses, with the columns `from`, `to`, `value`, `block_time`). Identifiers like
`0x28c6…1d60` are shortened here; calls and commands take them whole.

### Story 1: from a file to a table of communities

A person has a file of friendships and wants to know which groups it holds.

```python
import everygraph as eg

g = eg.read("friends.csv")
c = g.communities()
c                                        # the summary
c.table().head(3)                        # the three largest communities
c.nodes().write("communities.parquet")   # node, community
```

```console
$ everygraph ingest friends.csv
$ everygraph run communities friends.eg --out communities.parquet
```

`eg.read` says what it understood of the file (columns, direction, identifiers, what it
dropped) and what it made. The communities are the same on every run and on any machine.
The summary gives their number, the modularity, the sizes and the weight that was used.

Issues: #281, #1025, #467. Today `g.communities()` returns the table `node`, `community`.

### Story 2: a graph larger than memory

A person has a year of transfers, 240 GB of text, and a laptop.

```python
g = eg.read("transfers.csv", weight="value", time="block_time")
pr = g.pagerank()
pr.top(5)
```

```console
$ everygraph ingest transfers.csv --weight value --time block_time
$ everygraph run pagerank transfers.eg --top 5
```

Each long step prints its plan first, with its peak memory, its scratch and the size of
its result, and asks nothing. It never takes more than the budget. The second
`pagerank` reads the result that the graph file keeps.

Issues: #53, #1132, #467.

### Story 3: neighbours, and a path that avoids the hubs

A person follows one address.

```python
g = eg.open("transfers.eg")
a = "0x28c6…1d60"

g.neighbors(a, direction="out", limit=5)
near = g.khop(a, k=2, limit=10_000)
near.truncated                               # True: it stopped at the limit

hubs = g.top("degree", 100)
p = g.path("0x4f3a…91bc", "0x9e12…07aa", max_hops=5, avoid=hubs)
p
```

```console
$ everygraph query neighbors transfers.eg 0x28c6…1d60 --direction out --limit 5
$ everygraph query khop transfers.eg 0x28c6…1d60 --k 2 --limit 10000
$ everygraph query path transfers.eg 0x4f3a…91bc 0x9e12…07aa --max-hops 5 \
      --avoid-hubs 100
```

Each answer comes at once. A result that a limit cut short says so, says how many rows
there are when that is known, and gives the call that goes further. The path is the same
on every run, and says how many hubs it avoided and how many other shortest paths exist.

Issues: #1043, #91, #467.

### Story 4: the graph between two dates

A person studies the large transfers of one month.

```python
march = g.window("2024-03-01", "2024-03-31")
big   = g.filter(edges="value > 10")
both  = march & big       # nothing is read yet: a view is its definition

both.num_edges            # one pass over the edges, then known
c = both.communities()    # what works on a graph works on a view
```

```console
$ everygraph run communities transfers.eg \
      --window 2024-03-01 2024-03-31 --edges "value > 10"
```

A window holds both its ends, and a date is its whole day. Making a view and printing it
read nothing. Every result says that it is of a view.

Issues: #1037, #281, #467.

### Story 5: a map, and sharing it

A person wants to see the graph, and to show it to others without its identifiers.

```python
m = g.map()            # builds what is missing, after printing the plan
m.show()               # opens it in the browser
m.highlight(g.pagerank().top(100))
m.selection.nodes()    # what was clicked, back in Python
m.export("shared.egmap", reveal="summary")
```

```console
$ everygraph map transfers.eg
$ everygraph open transfers.eg
$ everygraph map transfers.eg --out shared.egmap --reveal summary
```

The working map `transfers.egmap` is full, for this computer. The shared one holds
regions and counts and no identifier, and it has `viewer.html` beside it. `reveal` has no
default: a map that somebody shares always says what it reveals.

Issues: #1033, #1039, #75, #76, #467.

### Story 6: a result joined with my own table

A person has labels for some addresses.

```python
import duckdb
import polars as pl

labels = pl.read_csv("labels.csv").with_columns(     # address, label
    pl.col("address").str.to_lowercase())            # as Everygraph gives it
pr = g.pagerank()
top = pl.DataFrame(pr.top(1000)).join(
    labels, left_on="node", right_on="address", how="left")

members = pl.DataFrame(g.communities())              # node, community
duckdb.sql("select m.community, count(*) from members m "
           "join labels l on m.node = l.address group by all")
```

```console
$ everygraph run pagerank transfers.eg --out pagerank.parquet
$ duckdb -c "select l.label, p.pagerank from 'pagerank.parquet' p
             join 'labels.csv' l on p.node = lower(l.address)
             order by p.pagerank desc limit 10"
```

Both tools read the result as an Arrow table, with no conversion. Addresses come back in
lowercase (§ 2.2), so the labels are put in lowercase first: a join would otherwise miss
rows and say nothing.

Issues: #83, #467.

### Story 7: a piece of the graph for NetworkX

A person has NetworkX code and keeps it. Everygraph finds the piece that is worth it.

```python
import networkx as nx

ball = g.khop("0x28c6…1d60", k=2, limit=5_000)     # node, distance
ego  = g.subgraph(ball)
G    = ego.to_networkx()                           # nx.DiGraph, original identifiers
nx.betweenness_centrality(G)

g.subgraph(g.communities()[4]).to_networkx()       # 98 million edges: refused
```

```console
$ everygraph export transfers.eg --window 2024-03-01 2024-03-02 \
      --edges "value > 1000" --out big-transfers.graphml
$ python -c "import networkx as nx; nx.read_graphml('big-transfers.graphml')"
```

The refusal comes before any edge is read, says the count and the guard, and offers a
larger `max_edges=` and a file: `g.subgraph(c[4]).save("community-4.parquet")`. The
command line chooses the piece by a filter or a window only.

Issues: #1037, #85, #467.

### Story 8: an operation that does not fit the budget

A person gives too little memory and wants to know what is enough.

```python
g = eg.open("com-orkut.eg")
g.explain("communities", memory="300MB")    # look before running: a Plan
g.communities(memory="300MB")               # or try: it is refused first
```

```console
$ everygraph explain communities com-orkut.eg --memory 300MB
$ everygraph run communities com-orkut.eg --memory 300MB
$ echo $?
4
```

The refusal comes before any work, or at a checkpoint once a count is exact. It says what
takes the memory, with the arithmetic, and names a budget that works: the smallest one, or for
communities, which learn their size on the way, the one that is enough for sure and the least
that is worth a try. A person who gives the first gets the result. It offers only ways forward
that exist.

Issues: #1027, #53, #60, #467.

### Story 9: an interrupted job, resumed

A person stops a long read and starts it again after lunch.

```python
g = eg.read("transfers.csv", weight="value", time="block_time")
# Ctrl-C during the third phase, then the same call again
```

```console
$ everygraph ingest transfers.csv --weight value --time block_time
^C
$ echo $?
130
$ everygraph ingest transfers.csv --weight value --time block_time
```

The stop says what is kept, what is lost, that no output was written, and how to continue
or discard. The same call continues from the last finished phase, and shows the earlier
ones as `kept`. In Python the stop raises a plain `KeyboardInterrupt`.

Issues: #467.

### Story 10: a small graph built from arrays

A person has two NumPy arrays and no file.

```python
import numpy as np

source = np.array([0, 0, 1, 2, 2, 3])
target = np.array([1, 2, 2, 3, 4, 4])

g = eg.from_edges(source, target)       # undirected, in memory, nothing written
g.triangles()
g.save("tiny.eg")                       # only if it should outlive the session
```

```console
$ printf 'a,b\n0,1\n0,2\n1,2\n2,3\n2,4\n3,4\n' > tiny.csv
$ everygraph ingest tiny.csv
$ everygraph run triangles tiny.eg
```

The arrays are read without a copy. A graph in memory lives in the process, so the
command line has no `from_edges`: it starts from a file, however small.

Issues: #1025, #83, #467.

---
## 2. Conventions

Each is written once and holds everywhere. § 3 says only what is particular to a method.

### 2.1 Names

| Rule | Examples |
|---|---|
| The package, the import and the command are `everygraph`. The alias `eg` exists in Python code only. | `import everygraph as eg`, `everygraph ingest …` |
| Algorithms and queries are methods of the graph, with short names. | `g.pagerank()`, `g.kcore()` |
| A method is named for what you get. How it is computed is a parameter. | `g.communities(method="leiden")` |
| "nodes" and "edges" are in every name. The user's own nouns (`addresses`) appear in no name: they are for the summary of a card (planned #76). | `num_nodes`, `c.nodes()` |
| In code, in the terminal and in Python, "communities" are what the algorithm finds, "regions" are the areas of a map, and "groups" is used for neither. The page of a map has one word for its reader, "group" (`design/DECISIONS.md`). | `g.communities()`, `m.hierarchy` |
| A part of a graph is a "view". | `g.filter()`, `g.window()`, `g.subgraph()` |
| "budget" means memory and nothing else. A cap on a query is `limit` (a count of nodes or rows) or `timeout` (seconds). | `memory="8GB"`, `limit=10_000`, `timeout=10` |
| The degrees of a node are `in_degree`, `out_degree` and `degree`: in tables, in `top()` and in filters. (`in` is a word of the filters and of Python.) | `g.top("degree", 100)` |
| At a node, `degree` is its distinct neighbours, `edges` each edge, and `weight` the sum of the weight column; `in_` before one is what comes to the node, `out_` what leaves it. | `in_edges`, `out_weight` |
| A repeatable result is "deterministic", in every name and every printed line. | `deterministic=True` |
| `directed` says what the input is. `use_direction` asks an algorithm to use the direction. | `eg.read(…, directed=True)`, `g.triangles(use_direction=True)` |
| Files: `.eg` is a graph, `.egmap` is a map. | `transfers.eg`, `transfers.egmap` |
| What a call is about comes first and is positional, two of them at most: the data, a file, one or two nodes or node sets, a region, a measure, a text, a name, a number of rows, a level, the bounds of a window, an operation. Every other parameter is keyword-only. | `g.khop(a, k=2)`, `g.top("degree", 100)`, `g.window(start, end)` |
| A command-line option is the parameter's name with dashes. | `max_hops=5`, `--max-hops 5` |
| Column names of result tables are lowercase words with underscores. They are part of the surface, and the command prints them as headers. | `node`, `internal_edges` |
| An operation's name, parameters and result columns are declared once, in its registry entry (ADR 0032). The Python method, the command-line options, the help and `everygraph --json-usage` derive from it, so no surface has an operation that another lacks. | `g.pagerank(damping=0.85)`, `everygraph run pagerank --damping 0.85` |
| A wrong name of an operation, a column or an option is an error that gives the nearest one. | `Unknown option --tpo: did you mean --top?` |

### 2.2 Identifiers in and out

- **In.** A node is named by its identifier as the input has it: a `str`, an `int`, or
  `bytes`. An `int` and the text of its digits name the same node, also where a graph has two
  types of node. The short form (`0x28c6…1d60`) is for display and is never accepted.
- **Out.** Every result has the original identifiers, in a column `node` (or `neighbor`,
  `parent`, `source`, `target`, where a row is about another node or an edge). Its Arrow
  type is the type of the input column: integers of the same type, text, or binary. A
  text file has no types: decimal integers give `uint64`, or `int64` when some are
  negative. A column that mixes negative integers with integers above 2^63 − 1, or that
  has one that starts with a zero (`00100`), gives text, and the summary says why
  (`docs/spec/graph-semantics.md` § 2.3).
- **Hexadecimal and UUIDs.** When every identifier of a column is hexadecimal with one number of
  digits, and has a prefix or 16 digits or more, or every one is a UUID, one in two cases is one
  node, whatever the other column has (`wallet,exchange`).
  It comes back in lowercase, with `0x` when the input used a prefix, a UUID with hyphens. Both
  are looked up in any case, and the summary says when some had uppercase letters. A UUID column
  of Parquet, of 16 bytes, is the same as its text. One identifier of another form leaves those of
  its column as they are written, unless the other column has their form alone, and so does
  `ids="string"` with all. A table of the user's with the same
  addresses in mixed case (EIP-55) must be put in lowercase before a join.
- **Two types of node in one table** (ADR 0038), such as users and films that both count
  from 1. `node_types=("user", "film")`, `--node-types user,film`: each column has its own
  identifiers. A name is any text of 1 to 255 bytes, such as `Film noir` or `Città`, without a
  control character, `:`, `,` or a blank at its ends. Where both are names of columns, these are the
  ends. Without the option the two columns are one
  set, and the summary says so, with the option. A header of `neo4j-admin` with two groups of
  identifiers, `:START_ID(User)` and `:END_ID(Film)`, needs no option.
- **A column that gives the type of each row.** `source_type="k"` and `target_type="l"`,
  `--source-type k --target-type l`, are the columns with the type of the source and that of the
  target. The types are their values, up to 64, in the order of their names. A type in both
  columns is one type, with one set of nodes. In the header that `export` writes, and in any where `X_type`
  is right before the column `X` of each end, they are found without the options. A value that cannot
  be the name of a type makes its row an invalid one.
- **The types left out.** `types=False`, `--no-types`: the nodes are one set, whatever the file says of
  their types. A name that two types have is then one node.
- **In a graph with types of node:**
  - a node is `("film", 1)`, or `film:1` on the command line and in a file of nodes. The type
    may be left out where only one type has the identifier. Where two have it, the call is
    refused with both (exit status 2). `film:1` is split at the first `:`, and only where the
    part before it is one of the types;
  - each column of identifiers `X` of a table comes after a column `X_type`: `node_type`,
    `parent_type`, `source_type`. `node` has the values of the user's own column. Where one
    type has integers and the other text, it is text. A table with a column `node` that is
    given as a set of nodes is read with its column `node_type`, where it has one: so what
    `--out` or a pipe wrote names the same nodes;
  - a weight or a time that would be stored under the name of a column of types is refused
    before the read.
- **Node sets** (`Nodes` in the signatures), wherever a set of nodes is expected:
  - one identifier, a Python sequence or set of identifiers, or an array of NumPy, Arrow,
    Polars or pandas;
  - any table with a column `node`: an Everygraph table, a Polars or pandas DataFrame, a
    pyarrow table, a DuckDB relation;
  - a `Community`, `c[0]` (planned #281), or a `Selection`, `m.selection` (planned #1039);
  - on the command line a file: one identifier on each line, or a table whose header has a
    column `node`: a CSV file, such as `--out` writes, or a TSV file, such as a pipe gets.
    An empty line is skipped. The fields of a table are read as those of an edge list:
    a row with another number of fields than the header stops the call, with its
    line. Where `node` is the only column, a row is one identifier, whole, also with a comma
    in it, unless it is in quotes. In a table whose columns tabs separate, `\t`, `\n`,
    `\r`, `\\` and `\xff` are turned back into what a pipe wrote them for: every node that `run`
    prints is the same node again. In a graph with two nodes for one row, `c\d` and `c\\d`,
    a table that no pipe wrote (`\\srv\d` in any of its rows: a pipe writes no `\d`), and one
    whose only column may be the first of a piped one, `c\\d`, stop the call.
- **Unknown identifiers.** A call about one node raises `UnknownNode`. A call about many
  returns a row of nulls for each unknown one and counts them in `meta["unknown"]`; a null
  among the nodes is an unknown one. A set
  that is the input of a calculation (`personalize=`, and the sources of `reach`, planned
  #440) raises `UnknownNode` before any work: the result for other nodes than the ones asked for would be
  another result.
- **Graph order** is the order of the rows of `g.nodes()`. It is fixed when the graph is
  built, and is the same whenever the same input is read with the same parameters, at any
  number of threads and any budget. The order of a view is the order of its graph, for
  the nodes it keeps. Ties are broken by graph order (§ 2.12). The engine's own node
  numbers appear nowhere.

### 2.3 Units and numbers

| Quantity | In arguments | In results and JSON | Printed |
|---|---|---|---|
| Memory, sizes | `"8GB"`, `"1.5GB"`, in any case: `kB MB GB TB` are powers of 10 and `KiB MiB GiB TiB` powers of 2. An `int` is bytes (Python). | bytes (`*_bytes`) | `8.0 GB` |
| Durations | seconds | seconds (`*_seconds`) | `38 s`, `1 min 41 s`, `1.3 ms` |
| Times | below | Arrow timestamp in UTC, or the integer type of the time column | `2024-03-02` |
| Counts | `int` | unsigned integers | exact, with separators: `1,830,397,917` |
| Scores | | `float64` (`float32` with `precision="low"`) | the decimals that tell the shown rows apart |

**Integers in results** are unsigned: 32 bits where they count or name nodes (`component`,
`community`, `region`, `core`, `distance`, `level`, `rank`, the degrees), 64 bits where
they count edges or triangles. The 32-bit width follows the width of a node id and grows
with it (planned #114).

Printed numbers follow `docs/ux-contract.md` § 2.6. Numbers in a table that another tool
reads have no format.

**Times in a window or a filter** (planned #1037) are one of:

- **a date without a time** (`"2024-03-31"`, a `datetime.date`, a `numpy.datetime64` with
  the unit `D`): the whole day;
- **anything with a time** (`"2024-03-31T12:00"`, a `datetime.datetime`, a finer
  `numpy.datetime64`): that instant, also when it is midnight;
- **an `int`**: a value in the unit of the time column, compared without conversion, such
  as a block number.

A time without a zone is UTC, and a zone is honoured. Text or a date on an integer time
column is a `TypeError`. A window is closed at both ends, so
`g.window("2024-03-01", "2024-03-31")` is all of March, and a `datetime` of the 31st at
midnight stops there. In a filter a date is its whole day too: `t >= '2024-03-01'` starts
at its first instant, `t <= '2024-03-31'` ends at its last, and `t == d` is inside it.

### 2.4 Parameters that mean the same everywhere

| Parameter | Command line | Default | Taken by | Meaning |
|---|---|---|---|---|
| `memory` | `--memory SIZE` | the smallest of four fifths of the memory that the process may use (its cgroup or job limit, else the machine's), what the machine has free less 1 GiB for the other programs, and what the limit leaves (`docs/ux-contract.md` P-11) | everything that is planned | The most memory that the engine may own. One call's value limits that call. It does not count what the program around the engine allocates, nor the pages of the graph file that the system maps from disk and can drop at any moment. An operation that cannot fit is refused before it starts, and one that starts stays inside. The nodes that a call is given are held in its budget, and an open graph in that of the process. A budget above all the memory of the machine is an error; one above what is free is honoured, and the plan says so (P-16, P-17). It changes how an operation runs, never its result. |
| `threads` | `--threads N` | the physical cores that the process may use | everything that is planned | The most threads. The planner may use fewer: a small graph, or a budget that does not hold them all. It never uses the second hardware thread of a core by itself (ADR 0013). It never changes a deterministic result. |
| `temp_dir` | `--temp-dir DIR` | the directory of the output file; for an operation that writes no file, the directory of the graph; for a graph in memory, the temporary directory of the system | `eg.read`, `eg.open`, `ingest`; `run` and `export` (planned #247) | The scratch root: where a job makes its hidden directory `.everygraph-ID`. In Python a graph keeps the one that it was read or opened with. Scratch on a file system in memory counts against the budget (P-18). |
| `dry_run` | `--dry-run` | `False` | the whole-graph algorithms, `ingest`; `eg.read` (planned #464) | Return the `Plan` (§ 3.9), or print it. Run nothing, write nothing. |
| `progress` | `--progress plain` | `True` | everything that is planned | `True` prints the plan and the progress. `False` prints nothing. A function receives the events of `docs/ux-contract.md` § 4.6 instead, on the calling thread. |
| `keep` | `--no-keep` | `True` | the operations whose result the graph's file keeps (§ 2.8) | `False`: neither read a kept result nor keep this one. The file does not change. |
| `recompute` | `--recompute` | `False` | the same | `True`: compute the result although the file has it, and keep it in place of that one. Not with `keep=False`, which computes it anyway. |
| `overwrite` | `--overwrite` | `False` | everything that writes a file | Replace a file that is in the way (§ 2.7). |
| `deterministic` | `--deterministic`, `--fast` | `True` | `communities`; `map` (planned #1033) | `True`: repeatable, as § 2.11 promises. `False` is faster, as good on average, and not repeatable. Its result is labelled `fast`, and is never given in place of a deterministic one. Every other operation is always deterministic. |
| `seed` | `--seed N` | `0` | `communities`; `map` (planned #1033) | Selects one of the equally valid answers. The same seed gives the same answer. |
| `precision` | `--precision full\|low` | `"full"` | `pagerank` | `"low"` keeps 32 bits per value and not 64: half the state, a little less accurate. The result says `precision low` and has its own key. The planner never chooses it: a refusal offers it. |
| `weight` | `--weight NAME`, `--no-weight` | `True` | `pagerank`, `communities`, `degrees` | How much each pair of connected nodes counts. `True`: the sum of the weight column that the graph was read with, or without one the number of edges of the pair. A name: the sum of that numeric column. `False`: 1. `meta["weight"]` says which: the column's name, `"edges"` or `None`. `pagerank` and `communities` need weights that are finite and not negative (§ 2.13); `degrees` needs finite ones whose total fits in a `float64`, and sums the negative. |
| `limit` | `--limit N` | § 3.2 | the queries on nodes | The most rows, or for a path the most nodes that the search visits. The result is then partial and says so (§ 2.5). |
| `timeout` | `--timeout SECONDS` | § 3.2 | `khop`; `path` (planned #1043) | The most time a traversal may take. A result cut by time is not repeatable. |

"Everything that is planned" is `eg.read`, `eg.from_edges`, every whole-graph algorithm,
the first count of a view, `g.map()`, `g.save()` and `m.export()`.
`memory`, `threads`, `dry_run` and `progress` are `**run` in the signatures of § 3.

**Where a default comes from**, first match wins: the argument of the call; the value
given to `eg.read` or `eg.open`; `eg.config()` (planned #464); the environment; the
built-in default. The plan says which. Python reads `EVERYGRAPH_MEMORY`,
`EVERYGRAPH_THREADS` and `EVERYGRAPH_TEMP_DIR`. The command reads `EVERYGRAPH_MEMORY`
only.

### 2.5 Results that are partial

The queries on nodes can stop at a `limit` or a `timeout`. A result
cut short says so in itself, not in the documentation only:

| Where | How |
|---|---|
| Attribute | `.truncated` is `True` |
| Detail | `meta["truncated"]`: `by` (`"limit"` or `"timeout"`), `limit`, `rows` returned, `where` it stopped (`"hop 2"`), `timeout_seconds` for a cut by time, and `total` when it is known without more work |
| Footer | `cut short at limit=10,000, in hop 2` |
| When it happens | Python: a warning of the category `eg.TruncatedWarning`, that a script can silence or turn into an error. The command: the warning M-12 of `docs/ux-contract.md` on standard error |
| `--json`, Arrow | `"truncated": {…}` in the document and in the metadata of the Arrow schema, so it reaches a Parquet file |
| Exit status | 0 |

**Partial means exact as far as it goes.** Every row is a row of the full answer, with
its values. Cut by `limit`, the rows are the first ones by the order that the operation
declares (§ 5.3), the same on every run. Cut by `timeout`, how many there are depends on the machine.

A table of which only some rows are *shown* is not cut short: its footer says
`6 of 31,960 rows shown`, and the object holds them all.

### 2.6 What things print

- Every public object has a text form. Its notebook card shows the same facts in the same
  order, as the notebook page of the design system draws it (planned #76): today a notebook
  shows the text form.
- Text obeys `docs/ux-contract.md` § 2: at most 80 columns, one format of numbers, ASCII
  where the terminal has no more.
- **A table** prints as a grid with its column names, text on the left and numbers on the
  right. Of more than 10 rows it shows five, a row of `…` and the last. A footer always
  follows: how many rows are shown of how many, in what order, and which weight column
  was read (`· weighted by value`), then what § 2.5 adds. When the graph's file does not
  keep the result, one more line says `not kept in g.eg: the next call computes it
  again`. If the grid passes 80 columns, identifiers are shortened in the middle, on
  display only.
- **Nothing that is printed starts work.** A total that needs a pass over the graph, such
  as the counts of a view, is left out until it is known.
- On the command line the same table has no borders (§ 5.3).
- An object prints when the prompt displays it. Nothing else prints but the progress and
  the warnings.

### 2.7 Errors

Every error of the engine derives from `eg.EverygraphError`. Its text is the whole
message of `docs/ux-contract.md` § 6.1: what happened, why with the arithmetic, the ways
forward as code to copy, and what state things are in. Its attributes hold the same.

| Exception | Also a | Raised when | Particular attributes | Exit status |
|---|---|---|---|---|
| `InsufficientBudget` | | An operation does not fit the memory budget: before any work, or at a checkpoint of the run (`when` is then `"checkpoint"`, `docs/ux-contract.md` P-22). | `step`, `needs_bytes`, `budget_bytes`, `smallest_budget_bytes` (`None` when it is not known, as before the last count of `communities`), `when` | 4 |
| `InsufficientDisk` | | The scratch or output directory lacks room for the plan or, once an ingest has counted, for the rest of its files; or the disk fills during a run (`when` is `"checkpoint"` for the last two, and the two figures are absent for the last). | `step`, `needs_bytes`, `available_bytes`, `path`, `when` | 4 |
| `InvalidInput` | | The input cannot be read as described: a row with the wrong number of fields, a value that is not of its column's type, a missing column, a file with no bytes. A damaged input is a `CorruptFile`. Or a weight is negative, NaN or infinite where an operation needs weights (§ 2.13). | `problems` (each with `file`, `line`, `problem`, `column`, `excerpt`), `invalid_rows`, `rows_checked`; for a column, `column`; `path` | 3 |
| `InvalidExpression` | `ValueError` | A filter does not parse, or names a column that the graph lacks. `g.filter()` itself raises it (planned #1037). | `expression`, `position` | 2 |
| `UnknownNode` | `LookupError` | A call about one node names an identifier that is not in the graph or the view. | `node` | 6 |
| `Unsupported` | | The operation is not defined for this graph (`strong=True` or `use_direction=True` on an undirected graph, a weight column that it lacks, a window without a time column), the file is of a kind that is not read, or a size guard stops a conversion. | `operation`, `reason` | 2 |
| `OutputExists` | `FileExistsError` | The output path holds a file that is not to be replaced (below). Before any work. | `path`, `holds` (`"other graph"`, `"not ours"` or `"the input"`) | 1 |
| `CorruptFile` | | An input is damaged: compressed data that ends early, a Parquet file that is not valid. Or a graph file is damaged where a call reads it, is no graph file, or has a format that this version does not read. Each block of the file is checked at its first read, so the error comes at any point of a call, and no number of a damaged block is given. | `path`, `section` | 5 |

A second writer on a graph file, or a second run of the same job, is refused with an
`EverygraphError` of no more specific class, exit status 1. It becomes `ResourceBusy`,
which names the file and the other process (planned #464).

`UnknownNode` is a `LookupError` and not a `KeyError`, because `KeyError` prints its
message as one quoted string. Its status 6 lets a script that loops over identifiers tell
"not in the graph" from a mistake in the command.

**Attributes of every error**, with the names of the error document
(`docs/ux-contract.md` § 6.1), which `to_dict()` returns: `message` (the first sentence);
`why`; `arithmetic` (`count`, `unit`, `bytes_each`, or `None`); `ways_forward`, a list of
`eg.Way` with `command`, `python`, `note` and `needs_bytes`; `changed` (`False` when
nothing was written); `kept` (the phases that a failure keeps, with `path` and `bytes`, or
`None`); and `machine_memory_bytes`. `smallest_budget_bytes` is the smallest budget that
works, also when this machine has less, or `None` where it is not known: `ways_forward` then
has a budget that is enough and the least to try.

**An error about a file has its `path`:** `CorruptFile`, `InvalidInput`, `OutputExists` and
`InsufficientDisk`, an `Unsupported` or an `UnknownNode` about a graph in a file, and an error of
the operating system. The class says whose fault it is: a file that is damaged is a `CorruptFile`;
one that can be read, and has not the rows, the columns or the weights that the call needs, is an
`InvalidInput`; and what no file could satisfy, such as one column as the source and as the target,
is a wrong argument, a `ValueError`.

**Files that exist.** No file is replaced without `overwrite=True` or `--overwrite`:

- `eg.read(path)` that writes a file, and `everygraph ingest FILE`, make `NAME.eg`, where
  `NAME` is the input's name without its extensions (`transfers.csv.gz` gives
  `transfers.eg`). If that file was built from the same input, unchanged, with the same
  parameters, it is the cache: it is opened, and a notice says so. A stopped run of the
  same call is continued. If it holds anything else, the call raises `OutputExists`. Its
  ways forward are another name and `overwrite`.
- The parameters are the same when each one that the build records is. The input is
  unchanged when its path, size, modification time and the digest of its first and last
  MiB are: a file with a new time (`touch`) is another input.
- Any other output that exists is refused in the same way, also when Everygraph wrote it.
- The file that a call reads is never its output, by any path or link, and no option
  changes that. `everygraph compact FILE` replaces `FILE` by a copy of the same contents.

A file is written beside its place and renamed over it at the end, so it is never half
written (C-1).

**Not under `EverygraphError`, on purpose:**

- A wrong argument is Python's own `TypeError` or `ValueError`: an unknown keyword, a
  negative count, a budget larger than the machine. On the command line it is a
  `UsageError`, exit status 2.
- An error of the operating system stays `FileNotFoundError`, `PermissionError` and so
  on. On the command line it is an `IoError`, exit status 1. `UsageError` and `IoError`
  exist only in the error document of `--json`.
- `KeyboardInterrupt` is never wrapped (`docs/ux-contract.md` § 5.2). The library installs
  no signal handler; the command installs its own for SIGINT and SIGTERM.
- Reaching a `limit` or a `timeout` is not an error (§ 2.5).

### 2.8 What is kept, and where

| What | Where | For how long |
|---|---|---|
| The graph | `NAME.eg`: always from `ingest`; from `eg.read`, when the input has 100 MB or more (a compressed one counts as 4 times its size) or `out=` is given. Otherwise in memory; above 100 MB in a hidden `.eg` in scratch (planned #1025) | until it is deleted |
| PageRank, components, core numbers and triangles, all of the whole graph of a file, with the parameters asked for | inside the graph file, with a record of what produced them (ADR 0027, `docs/spec/eg-container.md` § 8) | until the result is replaced (`compact` then reclaims its bytes) or the file is deleted |
| Communities with their levels (planned #281); the hierarchy and the layout of the map (planned #1033) | inside the graph file | the same |
| `bfs()`, `pagerank(personalize=…)`, `degrees()`, and today `communities()` | nowhere: the next call computes them again. For the session in the process (planned #464) | |
| Results on a view | nowhere; for the session (planned #464) | |
| Results of a graph in memory | in memory | while the graph lives |
| The working map | `NAME.egmap` beside the graph; for a view or a graph in memory, in scratch until exported (planned #1033) | until it is deleted |
| Scratch of a running or stopped job | `.everygraph-ID` in the scratch root | removed on success (`docs/ux-contract.md` § 5) |

- A result on a view is not written into the graph file, so that views made on the fly do
  not make it grow. `bfs()` is not either: it is one table for each source.
- A result is looked up before it is computed. Its key is the content of the graph, the
  definition of the view, the algorithm and its version, and every parameter that can
  change the result. `memory`, `threads`, `temp_dir`, `progress`, `keep` and `recompute` are
  not in the key.
- A hit is not silent: the phase says `kept`, `meta["cached"]` is `True`, and the command
  prints `full result: transfers.eg (cached)`.
- To keep a result is the default. `keep=False` and `--no-keep` neither read nor write one, so
  the file stays the same byte for byte: for a file under a checksum, or shared by many.
  `recompute=True` and `--recompute` compute a kept result again and put it in the place of
  the one there. `run --help` says which operations have them.
- `everygraph compact FILE --drop-results` leaves the results out: the graph alone, to give
  away. What the graph was built with stays, such as its lists of incoming edges.
- There is no hidden cache directory in a home folder.
- If the graph file cannot be written or its disk has no room, the result is returned and
  not kept, and a warning says so, before the work when the plan knows it.

**Approximate results** (planned #52). No operation is approximate today. One that is will
say it in the result: `.approximate` is `True`, and `meta["approximate"]` holds `method`,
`seed`, `samples`, the kind of guarantee, `epsilon` and `delta` or the relative standard
deviation, and `runs`. The provenance records the same, and the footer says it. The
parameters of precision are parameters of the call, in the key of the result, and are
never taken from `memory` or `threads`: two budgets would give two results under one key.
Where no bound is proven, the result says "no proven bound".

### 2.9 Threads and processes

- `Graph`, `View`, every table, `Communities`, `Path` and `Plan` do not change once made.
  Several threads can use them at once.
- A call that computes releases the interpreter lock while the engine works. It takes the
  lock again to call a `progress` function, every 100 ms to ask Python whether a signal
  has arrived (`docs/ux-contract.md` C-6), and to build the object that it returns.
  Python gives signals to the main thread only: `Ctrl-C` stops a call made there, and a
  call on another thread runs to its end.
- A `progress` function is called on the thread that made the call, never twice at once.
  An exception that it raises stops the operation cleanly.
- A `Map` in a notebook has state, and belongs to the thread that displays it
  (planned #76).
- Several processes may read one graph file at once. One writer at a time adds a result,
  under a lock on the file. A second one is refused and does not wait. A reader never sees
  a half-written result, and stays safe during a commit, because it maps only the
  committed range (`docs/spec/eg-container.md` § 11).
- Two threads of one process that add results to one file do it one after the other. If
  both computed the same result, it is stored once and both get it.

### 2.10 What is stable

Nothing is frozen, and no release freezes it, 0.1 included. A better name, default or
document takes the place of the one before, which leaves the code; this document changes
with it, and the release notes name it. The names freeze by a decision of its
own (planned #465). A graph file has the number of its format, and a version of Everygraph
opens one number: a file of another is refused with both, and is built again from its data
(`docs/spec/eg-container.md` § 10).

From the freeze on, these do not change without a deprecation: the Python names,
parameters and defaults of § 3; the names and types of the columns, but the 32-bit width
(§ 2.3); the exceptions, the warnings and their attributes; the commands, options and exit
statuses of § 5; the JSON documents, under their `schema` number; and the promise of
§ 2.11, within one version.

Not promised, after the freeze either: the words and the layout of printed text; the
default values of `limit`, `timeout`, `max_edges`, `tol` and `max_iter`, how many
iterations of Leiden each `quality` has, and the 100 MB of § 2.8; the same results from two versions of Everygraph (the version of an
algorithm is in the key, so an upgrade computes again); the Rust API of § 4, which follows
Rust's rules for 0.x crates; the `.eg` and `.egmap` formats before their specifications
say so.

### 2.11 What "deterministic" promises

> A deterministic run, the default, returns the same result for any number of threads, on
> any platform the release supports, for any memory budget, and whichever way the planner
> executes it: in memory or out of core, a view held as a mask or materialized, a result
> computed now or read back from the file.

- "The same result" is the same rows, in the same order, with the same values to the bit.
  "The same input" is the same bytes, read with the same parameters.
- The planner never takes a variant of lower precision by itself. When the full state does
  not fit, it refuses and offers the variant (`pagerank(precision="low")`).
- Not covered: a result cut by `timeout`; `deterministic=False`; two versions of
  Everygraph (§ 2.10).
- The platforms are the list of ADR 0014.
- A map built again over an earlier one depends on it: its top level keeps the earlier
  choice while that choice still serves (ADR 0016).
- If a kernel cannot meet the promise, an ADR narrows it. ADR 0014 lists the tests that
  hold it.

### 2.12 Order of rows, and ties

Every result has a defined order, so a deterministic result is the same table and not only
the same set of rows. Ties are broken by graph order (§ 2.2).

| Result | Order |
|---|---|
| One row per node: `pagerank()`, `components()`, `kcore()`, `triangles()`, `degrees()`, `bfs()`, `communities()`, `g.nodes()` | graph order |
| The numbers of components | from 0 by decreasing size; of two of equal size, the one with the earlier node first |
| The numbers of communities | today from 0 by the earliest node of each; by decreasing size at every level, as components (planned #281) |
| Levels of `Communities` (planned #281) | from 1 at the coarsest, so level 1 is the partition. The printed `levels` line runs the other way: `68,304 nodes → 5,120 → 412` is the nodes, level 2, level 1 |
| `.sizes()`, `c.table()` | by number of nodes, largest first; equal sizes by the first column |
| `g.top()`, `t.top()` | the largest value first, and of `bfs()` the smallest distance; ties in graph order. `rank` is 1, 2, 3 …, with no shared rank. Rows with a null value are left out |
| `bfs()`, the column `parent` | the earliest node in graph order among those one hop closer to the source that have an edge to the node, in the direction searched |
| `neighbors()`, `edges_between()`, `common_neighbors()` | graph order. With several nodes, one block for each in the order given (a node given twice appears once), and `limit` is for each |
| `khop()` | by distance, then in the order of discovery: the parents in the order of the hop before, and the neighbours of a parent in graph order. It stops when `limit` rows exist: the same nodes on every run, at a cost bounded by what it returns |
| `common_neighbors()`, `edges_between()` | graph order of `neighbor`; of `source`, then `target` |
| `path()` (planned #1043) | the path that the column `parent` of `bfs()` gives from the target back to the source. By cost: at each node, the earliest among those with the smallest cost and the fewest hops. A step shows the earliest edge of its pair in the view, by cost the cheapest, and how many edges join the pair when there are several. The order of `p.alternatives()` is planned #91 |
| `c.of()` (planned #281), `Hierarchy.of()` (planned #1033) | from the top down to the finest |
| `Hierarchy.table()` (planned #1033) | by level, then `region` |
| `Selection.nodes()` (planned #1039) | by `degree`, largest first |

### 2.13 Edge cases

| Case | What happens |
|---|---|
| An input file with no bytes | `InvalidInput` |
| A header and no rows | A graph with 0 nodes and 0 edges, summarized and written like any other |
| A graph with no nodes | Every whole-graph result is a table with its columns and no rows. `communities()` finds 0, with modularity 0, never NaN |
| Nodes but no edges | `pagerank()`: every node `1/n`. `components()` and `communities()`: one per node, in graph order, modularity 0. Core number 0, triangles 0 |
| `clustering` of a node with fewer than two neighbours | 0.0, as in NetworkX |
| A weight that is negative, NaN or infinite, where `pagerank`, `communities` or the cost of a path reads it | `InvalidInput`, naming the column. The statistics that the build records answer for the whole graph before any work. On a view, the edges that it uses are checked during the pass (planned #1037), so a view without the bad edges runs. Zero is allowed |
| A null weight | Left out of the sums; a pair with only null weights weighs 0. A path does not use an edge whose cost is null |
| `direction=` on an undirected graph | All neighbours, whatever the value. Not an error |
| `kcore()` or `triangles()` on a directed graph | Direction is ignored, and `meta["direction"]` is `"ignored"` |
| `triangles(use_direction=True)`, `components(strong=True)`, `communities(use_direction=True)` (planned #1036) on an undirected graph | `Unsupported` |
| `g.window()` (planned #1037) without a time column, or on a graph read with `duplicates="sum"` | `Unsupported`; a start after the end is a `ValueError` |
| `path(a, a)` (planned #1043); `khop(a, k=0)` | Found, 0 hops, one node; the node itself at distance 0 |
| `degrees()` of some nodes | One row for each node given, in that order, repeats too |
| `neighbors(direction="both")` on a directed graph | One row for each neighbour, with both directions summed. A kept loop counts once |
| `edges_between()` on an undirected graph | Each pair once, `source ≤ target` |
| `khop()` whose nodes are exactly `limit` | Whole, not `truncated`: a node beyond its rows must exist |
| An empty node set | `personalize=`: `ValueError`. `subgraph()`: an empty view (planned #1037). `avoid=`: no effect (planned #1043). `highlight()`: clears (planned #76) |
| `top(n)` with `n` above the number of rows; `n=0` | All the rows; no rows |
| A self-loop kept with `self_loops="keep"` | The node is its own neighbour once. It adds 1 to `in_degree` and `out_degree` and 2 to `degree`, and so do its edges and their weight to theirs. What each algorithm does with it: `docs/spec/graph-semantics.md` § 6 |
| `a & b` with views of two graphs (planned #1037) | `ValueError` |

---
## 3. The object model (Python)

The signatures are Python stubs. They fix names, order, types and defaults. In them:

```python
Node      = str | int | bytes                # one identifier (§ 2.2)
Nodes     = ...                              # any node set of § 2.2
Size      = str | int                        # "8GB", or bytes (§ 2.3)
Time      = str | int | datetime.date | datetime.datetime | numpy.datetime64
Direction = Literal["out", "in", "both"]
Measure   = Literal["degree", "edges", "weight",                # of an undirected graph
                    "in_degree", "in_edges", "in_weight",       # of a directed one, and degree
                    "out_degree", "out_edges", "out_weight",
                    "pagerank", "core", "triangles", "clustering"]
TableLike = ...   # anything with the Arrow PyCapsule stream interface:
                  # pyarrow, Polars, pandas, a DuckDB relation, an eg.Table

class Run(TypedDict, total=False):           # written **run below (§ 2.4)
    memory: Size
    threads: int
    dry_run: bool
    progress: bool | Callable[[dict], None]
    keep: bool                               # these two: the operations whose result
    recompute: bool                          # the graph's file keeps (§ 2.8)
```

A call that takes `**run` returns a `Plan` and not its usual result when `dry_run=True`.

| Object | What it is | Obtained from | Built |
|---|---|---|---|
| `Graph` | An immutable graph, in a `.eg` file or in memory. | `eg.read`, `eg.open`, `eg.from_edges` | yes |
| `View` | Part of a graph: a filter, a time window or a node set. It behaves as a graph. | `g.filter`, `g.window`, `g.subgraph`, `view & view` | planned #1037 |
| `Table` | A result: a table that is an Arrow table, with a few helpers. | every algorithm and query | yes |
| `Communities`, `Community` | The communities with their levels; one of them, as a set of nodes. | `g.communities()`, `c[i]` | planned #281 |
| `Path` | A shortest path between two nodes, or the fact that there is none. | `g.path()` | planned #1043 |
| `Map` | The zoomable map of a graph, a `.egmap` file. | `g.map()` | planned #1033 |
| `Hierarchy` | The tree of regions that a map is drawn from. | `m.hierarchy` | planned #1033 |
| `Selection`, `Clause` | What is selected on a map; one part of it. | `m.selection`, `m.select()` | planned #1039 |
| `Plan` | What an operation would do and take, or its refusal. | `g.explain()`, `dry_run=True` | yes |

### 3.1 Module functions

```python
def read(
    data: str | os.PathLike | TableLike,             # a table: planned #1025
    *,
    source: str | int | None = None,
    target: str | int | None = None,
    weight: str | int | None = None,
    time: str | int | None = None,
    time_unit: Literal["s", "ms", "us", "ns"] | None = None,
    time_format: str | None = None,
    node_types: tuple[str, str] | None = None,
    source_type: str | int | None = None,
    target_type: str | int | None = None,
    types: bool = True,
    header: bool | None = None,
    skip_lines: int = 0,
    separator: str | None = None,
    decimal: Literal[".", ","] | None = None,
    missing: str | Sequence[str] | None = None,
    directed: bool | None = None,
    self_loops: Literal["drop", "keep"] = "drop",
    duplicates: Literal["events", "collapse", "sum"] = "events",
    ids: Literal["auto", "uint64", "int64", "string"] = "auto",
    comments: bool = True,
    skip_invalid: bool = False,
    out: str | os.PathLike | None = None,
    overwrite: bool = False,
    temp_dir: str | os.PathLike | None = None,
    **run: Unpack[Run],                              # dry_run: planned #464
) -> Graph: ...

def open(
    path: str | os.PathLike,
    *,
    memory: Size | None = None,
    threads: int | None = None,
    temp_dir: str | os.PathLike | None = None,
) -> Graph: ...

def from_edges(                                      # planned #1025
    source: ArrayLike,
    target: ArrayLike,
    *,
    weight: ArrayLike | None = None,
    time: ArrayLike | None = None,
    directed: bool = False,
    self_loops: Literal["drop", "keep"] = "drop",
    duplicates: Literal["events", "collapse", "sum"] = "events",
    **run: Unpack[Run],
) -> Graph: ...

def from_networkx(graph, *, weight: str | None = None) -> Graph: ...   # planned #1025
def from_scipy(matrix, *, directed: bool | None = None) -> Graph: ...  # planned #1025

def config(                                          # planned #464
    *,
    memory: Size | None = None,
    threads: int | None = None,
    temp_dir: str | os.PathLike | None = None,
) -> None: ...

__version__: str
```

**`eg.read`** reads a file of edges and returns a graph. It always prints what it
understood, and the plan and the progress when the read is long.

| Parameter | Meaning |
|---|---|
| `data` | The path of a text: CSV, TSV or fields separated by spaces, plain, `.gz` or `.zst`. Or Parquet: a file, a folder of files, or a pattern of their names (§ 3.1.1). GraphML, GEXF, GML, Pajek, Matrix Market (planned #85); JSON, Arrow and Excel (planned #1201); WebGraph (planned #720); a table in memory (planned #1025). A `.eg` file is refused here: `eg.open` opens it. |
| `nodes`, `node_id` | A table of nodes in Parquet, named in the same way, and the column of its identifiers, by name or position. Each identifier is a node, also with no edge. Left out, `node_id` is `id`, else `node`, else `:ID`, else the first column. The other columns are ignored, and listed (their values: planned #839). |
| `source`, `target` | The columns of the two ends, by the name in the header or the position from 1 (a header name that is a number comes first). Left out: a pair of names that says a direction (`from`/`to`, `payer`/`payee`, `:START_ID`/`:END_ID`; the list is in `docs/spec/graph-semantics.md` § 2.2), else the first two that have a name; a table where one of these seldom is a node, as `score` or a column of dates, is refused with an option for each answer (§ 2.3 there). |
| `weight`, `time` | Optional columns, named in the same way. They become the weight and the time of the graph. The other columns are ignored, and listed (all of them: planned #839). |
| `time_unit` | What the numbers of the time column count since 1970. Without it whole numbers stay as they are written, and a number with a fraction is refused. ISO 8601 dates take no unit. |
| `time_format` | How dates that are not ISO 8601 are written: `"%d/%m/%Y"`, with `%d %m %b %B %Y %y %H %I %p %M %S %f %z` of `strptime`, the months in English. Without it such a column is refused, with each format that reads it. |
| `node_types`, `source_type`, `target_type`, `types` | The types of node: the names of the two, or the columns that give the type of each end (§ 2.2). `types=False` reads the nodes as one set, whatever the file says of their types. |
| `header` | Whether the first line has the names of the columns. `None`: by its words, and the summary says which, with the option for the opposite where they do not decide. |
| `skip_lines` | The lines above the table that are passed over: a title. |
| `separator` | The character between the columns, or `"tab"` or `"space"`. `None`: tab, comma, semicolon or `\|`, whichever makes a table, else blanks; where two may, the file is refused with each of them. |
| `decimal` | The mark before the decimals of the weight, `"."` or `","`. `None`: as its numbers say; where they do not, `1.500`, the file is refused with both readings. |
| `missing` | The word of a cell that has no value, `"NA"`, or a list of such words in any order, `["NA", "-"]`, of 1,024 bytes in all at the most, since the graph keeps them: such a cell is an empty one in every column that is read, so its row is invalid; the summary says how many there were of each, also 0. A column of numbers or of times in Parquet has the number or the time that the word is: `"999"`, `"9999-12-31"`. `None`: at an end `NA` or `null` is no value, but among codes of its form (`ZA`, `BW`), where it is a node and the summary counts it (`docs/spec/graph-semantics.md` § 2.3). |
| `directed` | `None`: what a comment at the head says (`# Directed graph`, KONECT's `% asym`), else directed when the columns are named like a direction (the names above), else undirected. The summary and the graph say which, why, and the option for the opposite. |
| `self_loops` | `"drop"` leaves out the edges from a node to itself and counts them. `"keep"` keeps them. |
| `duplicates` | What to do with several edges between one pair (on an undirected graph `a,b` and `b,a` are one pair). `"events"` keeps each one, and the algorithms read the pair once with its weight. `"collapse"` keeps the first in input order, with its columns, and counts the others as dropped. `"sum"` keeps one edge with the sum of the weights, the number of edges (`edges`) and the first and last time. |
| `ids` | How identifiers are read. `"auto"` chooses from the first rows (§ 2.2); a value that does not fit is an invalid row, reported with its line. `"uint64"` and `"int64"` read decimal integers, and count those that lose a zero at the start. `"string"` keeps each one as it is written. |
| `comments` | `True` passes over the lines at the head that start with `#` or `%`, and says so. `False` reads them as rows. Parquet has no such lines, so it changes nothing there. |
| `skip_invalid` | `False` refuses a file with an invalid row and shows the rows. `True` leaves them out and counts them; a file with no valid row is refused all the same. |
| `out` | Where the `.eg` goes. Left out: beside the input when it has 100 MB or more, else the graph stays in memory (§ 2.8). An existing file: § 2.7. |

`memory`, `threads` and `temp_dir` given here, or to `eg.open`, become the defaults of
the graph.

#### 3.1.1 Data in Parquet

```python
g = eg.read("transfers", time="day", nodes="accounts.parquet", node_id="address")
g = eg.read("transfers/day=2024-03-*/*.parquet")
```

- **A folder** is read with the folders in it: each file whose name ends in `.parquet`, in the
  order of the paths. A name that starts with `_` or `.` is passed over. The graph goes beside
  the folder, as `transfers.eg`. A link to a folder is followed, unless it leads to files that are
  read without it. A link to a file is one more file: its rows are read again.
- **A folder `day=2024-03-01`** gives the column `day` to its files, as programs in the style
  of Hive write it, also when it is on the path that is given. It can be the time or the weight.
- **A pattern** has `*`, `?` and `[a-z]` in a name, and `**` for folders at any depth. The
  graph goes beside the last folder before the first of them. In a shell it is in quotes.
- A column is looked for once, in the first file, and each other file has it by that name, wherever
  it is there, also where it was given by its position. A name that two columns have, or a column and a
  folder, is refused with the position of each. A column that is read has one type in all.
- The types say what the identifiers are, so `ids` of another type is refused.
- A table of nodes and its edges are both in Parquet, with identifiers of one type.

**`eg.open`** opens a `.eg` file. It reads the header and the table of contents only,
whatever the size of the file, and raises `CorruptFile` when they are damaged. What it does not
read is checked when a call reads it.

**`eg.from_edges`** (planned #1025) makes a graph from two arrays of identifiers of equal
length, NumPy or Arrow. It stays in memory while it is small, and is else a hidden `.eg`
in scratch, removed with the graph object unless `g.save()` keeps it. **`eg.from_networkx`**
(planned #1025) does so from a graph of NetworkX. It keeps the direction, the repeated edges
and the nodes without an edge, and names the attributes that it leaves out; `weight` names the
attribute that is the weight. An attribute `edges`, which `g.to_networkx()` writes, is read as
the number of edges of the pair. **`eg.from_scipy`** (planned #1025) does so from a sparse
matrix; `directed=None` means directed unless the matrix is symmetric.

**`eg.config`** (planned #464) sets the defaults of the process. `memory` is then the
budget of everything that the process does. A value given to a call still wins, and
`None` restores the built-in default.

### 3.2 `Graph`

A graph is immutable: to change it, change the input and read it again. It is backed by a
`.eg` file, which opens at once and may be larger than memory, or held in memory.

```python
class Graph:
    num_nodes: int
    num_edges: int                    # stored edges: every event counts
    directed: bool
    file: pathlib.Path | None         # None for a graph in memory
    columns: Table                    # planned #464: name, on, type, role

    def nodes(self) -> Table: ...
    def info(self) -> Info: ...       # planned #464
    def edges(self) -> Table: ...     # planned #464
    def save(self, path: str | os.PathLike, *, overwrite: bool = False,
             **run: Unpack[Run]) -> pathlib.Path: ...              # planned #1025

    # --- questions about the whole graph ---------------------------------
    def pagerank(self, *, damping: float = 0.85, tol: float = 1e-6,
                 max_iter: int = 100, weight: bool | str = True,
                 personalize: Nodes | None = None,
                 precision: Literal["full", "low"] = "full",
                 **run: Unpack[Run]) -> Table: ...
    def components(self, *, strong: bool = False,
                   **run: Unpack[Run]) -> Table: ...
    def kcore(self, **run: Unpack[Run]) -> Table: ...
    def triangles(self, *, use_direction: bool = False,
                  **run: Unpack[Run]) -> Table: ...
    def degrees(self, nodes: Nodes | None = None, *,
                weight: bool | str = True,
                **run: Unpack[Run]) -> Table: ...
    def bfs(self, source: Node, *, direction: Direction = "out",
            max_hops: int | None = None, **run: Unpack[Run]) -> Table: ...
    def top(self, by: Measure, n: int = 10, *, node_type: str | None = None,
            **run: Unpack[Run]) -> Table: ...
    def communities(self, *, method: Literal["leiden"] = "leiden",
                    resolution: float = 1.0,
                    objective: Literal["modularity", "cpm"] = "modularity",
                    quality: Literal["low", "normal", "high"] = "normal",
                    weight: bool | str = True,
                    use_direction: bool = False,             # planned #1036
                    deterministic: bool = True, seed: int = 0,
                    **run: Unpack[Run]) -> Table: ...        # Communities: planned #281
    def explain(self, operation: str, /, **parameters) -> Plan: ...
    def map(self, *, communities: Communities | None = None,
            layers: Sequence[str] = (), label: str | None = None,
            deterministic: bool = True, seed: int = 0,
            **run: Unpack[Run]) -> Map: ...                  # planned #1033

    # --- questions about particular nodes --------------------------------
    def neighbors(self, nodes: Nodes, *, direction: Direction = "out",
                  limit: int = 100_000) -> Table: ...
    def khop(self, node: Node, *, k: int, direction: Direction = "out",
             limit: int = 100_000,
             timeout: float = 10.0) -> Table: ...
    def has_edge(self, source: Node, target: Node) -> bool: ...
    def common_neighbors(self, a: Node, b: Node, *,
                         limit: int = 100_000) -> Table: ...
    def edges_between(self, a: Nodes, b: Nodes, *,
                      limit: int = 100_000) -> Table: ...
    def path(self, source: Node, target: Node, *,
             max_hops: int | None = None, avoid: Nodes | None = None,
             weight: str | None = None, limit: int = 1_000_000,
             timeout: float = 10.0) -> Path: ...   # planned #1043

    # --- part of the graph ------------------------------------------------
    def filter(self, *, edges: str | None = None,
               nodes: str | None = None) -> View: ...        # planned #1037
    def subgraph(self, nodes: Nodes) -> View: ...            # planned #1037
    def window(self, start: Time | None = None,
               end: Time | None = None) -> View: ...         # planned #1037

    # --- to small-graph tools: planned #85 --------------------------------
    def to_networkx(self, *, max_edges: int = 1_000_000): ...
    def to_igraph(self, *, max_edges: int = 1_000_000): ...
    def to_scipy(self, *, weight: bool | str = True): ...
```

**The whole graph.** Each of these is planned, prints its plan and its progress when it is
long, is deterministic, and returns one row per node in graph order. On the graph of a
file most results are kept in the file (§ 2.8).

| Method | Columns | Notes |
|---|---|---|
| `pagerank()` | `node`, `pagerank` | The scores sum to 1. It stops when the sum of the absolute changes of an iteration is below `tol` (not scaled by the number of nodes, unlike NetworkX), or after `max_iter`. `meta` has `iterations` and `converged`. A result that did not converge gives a `ConvergenceWarning`; `tol=0` asks for `max_iter` iterations and gives none. `personalize`: restart at these nodes only. |
| `components()` | `node`, `component` | Weakly connected components; `strong=True` for the strong ones of a directed graph. `meta` has `components` and `largest`. |
| `kcore()` | `node`, `core` | The core number, direction ignored. `meta["largest_core"]`. |
| `triangles()` | `node`, `triangles`, `clustering` | The triangles through each node and its clustering coefficient, direction ignored. `meta` has `triangles_total` and `transitivity`. `use_direction=True` gives `node`, `clustering` only: the coefficient of LDBC Graphalytics, by the arcs among the neighbours in either direction. |
| `degrees(nodes=None)` | `node`, `in_weight`, `in_edges`, `in_degree`, `out_weight`, `out_edges`, `out_degree`, `degree`; of an undirected graph `node`, `weight`, `edges`, `degree` | Of every node, or of those given. A degree counts **distinct neighbours**, however many edges join a pair, so `degree`, of both directions, can be less than `in_degree + out_degree`. The columns of edges count each edge, and are there when the edges of some pair repeat: without them they would be the degrees again. Those of the weight are its sum, and are there when the graph has a weight or `weight=` names one. |
| `bfs(source)` | `node`, `distance`, `parent` | The hops from `source`; null where it does not reach. `max_hops` stops early. `meta` has `reached` and `hops`, the largest distance. |
| `distances(source)` (planned #440) | `node`, `distance` | The smallest summed cost from `source`, by the graph's weight column or by `weight=`; `direction` as in `bfs`. A graph with no weight is refused, for a distance without costs is what `bfs` gives. The column `parent` is planned #91. |
| `reach(sources)` (planned #440) | `node`, `reached_by`, `distance_sum` | How many of the `sources` reach each node, and the sum of its hops from them; `direction` and `max_hops` as in `bfs`. On the command line `--sources FILE`. |
| `eigenvector()` (planned #440) | `node`, `eigenvector` | `tol` is compared with an estimate of the error, not with the last change, which can be much smaller. The summary prints `estimated error X`, or that the values are not settled. |
| `communities()` | `node`, `community` | By Leiden, the only `method`. A larger `resolution` gives more and smaller communities. `objective`: `"modularity"`, or `"cpm"`, the Constant Potts Model. `quality`: `"low"` is sooner and a little less good, `"high"` takes about three times as long as the default and is a little better; the iterations behind each word may change with what is measured (ADR 0015). The result is never worse for the objective than each node alone. `meta` has `communities`, `modularity`, `iterations` and `levels`. Direction is ignored, and the result says so; `use_direction=True` uses it (planned #1036). It returns a `Communities` (planned #281, § 3.5). |
| `top(by, n)` | the columns of the measure, `rank` | The `n` nodes with the highest `by`, as `g.pagerank().top(n)` gives them. It computes the measure with its defaults when it is not kept. |
| `explain(operation, …)` | a `Plan` (§ 3.9) | `g.explain("communities", memory="4GB")` is `g.communities(memory="4GB", dry_run=True)`. It never raises a refusal: the plan says that it does not fit. |
| `map()` (planned #1033) | a `Map` (§ 3.8) | Does what is missing (communities, hierarchy, layout, tiles) after printing the plan, and writes `NAME.egmap` beside the graph. `communities=`: draw these. `layers=`: the results or columns to colour by. `label=`: the column whose values name the groups. |

**Particular nodes** (the path planned #1043). These answer at
once: no plan, no progress, nothing kept. A `limit` or a `timeout` that is reached gives
what was found, marked (§ 2.5).

| Method | Columns | Notes |
|---|---|---|
| `neighbors(nodes)` | `neighbor`, `edges`, the weight under its own name, `first`, `last` | One row per distinct neighbour: how many edges join the pair, the sum of their weight, their first and last time. The weight and the times are there when the graph has them. With several nodes a column `node` comes first. |
| `khop(node, k=…)` | `node`, `distance` | Every node within `k` hops, nearest first. |
| `path(source, target)` | a `Path` (§ 3.7) | A shortest path by hops, or with `weight="column"` by the smallest sum of that column, a cost (it is not the `weight` of § 2.4). `avoid`: nodes that it may not pass through. |
| `has_edge(source, target)` | `bool` | |
| `common_neighbors(a, b)` | `neighbor`, `edges_a`, `edges_b` | |
| `edges_between(a, b)` | `source`, `target`, `edges`, the weight, `first`, `last` | The pairs with one end in each set. |

**Out of the graph.**

| Member | Gives | Notes |
|---|---|---|
| `num_nodes`, `num_edges`, `directed`, `file` | | On a view, the counts are a planned pass at the first access (§ 3.3). |
| `nodes()` | `node`, then the node columns | One row per node, in graph order. |
| `info()` (planned #464) | an `Info` | A mapping whose text form is what `everygraph info` prints. |
| `columns` (planned #464) | `name`, `on`, `type`, `role` | `on` is `nodes` or `edges`; `role` is `source`, `target`, `weight`, `time` or empty. With the degree names, these are the names that a filter may use. |
| `edges()` (planned #464) | `source`, `target`, then the edge columns | One row per stored edge, streamed: it is as large as the graph. |
| `save(path)` (planned #1025) | the path | Writes the graph or the view as a new file, by the extension: `.eg`, `.parquet`, `.csv`; `.graphml`, `.gexf`, `.mtx` (planned #85). |
| `to_networkx()` (planned #85) | a `Graph` or `DiGraph` of NetworkX | One edge for each connected pair, with `edges` (how many) and the summed weight; `from_networkx` reads `edges`, so the graph comes back equal. The nodes are the original identifiers, with `community`, `x` and `y` when those are computed (planned #466). Above `max_edges` it raises `Unsupported` with the ways forward (story 7). |
| `to_igraph()`, `to_scipy()` (planned #85) | an igraph graph; a sparse matrix | The same guard and the same pairs. |

A graph prints its headline and its kind:

```text
>>> eg.open("transfers.eg")
transfers.eg · 9.3 GB · 212,418,907 nodes · 1,830,397,917 edges
  header    from, to, value, block_time, gas, nonce, input
  edges     directed (from the column names)
            to change: read it again with directed=False
  format    0.3: a later version may not open this file; keep your data
>>> eg.read("friends.csv")
Graph in memory · 68,304 nodes · 999,962 edges
  header    user, friend
  edges     undirected (nothing says a direction)
            to change: read it again with directed=True
```

**What it prints.** `everygraph info` prints the text below, and `g.info()` will print the
same (planned #464).

```text
transfers.eg · 9.3 GB · created 2026-12-28 UTC from transfers.csv

  nodes       212,418,907
  edges     1,830,397,917 between 964,120,338 pairs · directed
            duplicates kept as events · self-loops dropped
  ids       text
  columns   value (weight), block_time (time)
  dropped   7 self-loops
  file      generation 2 · 38 sections · 850 MB reclaimable
  format    0.3: a later version may not open this file; keep your data
  checked   each block of 4.1 kB, when a run first reads it

  computed so far, dates in UTC
    pagerank  850 MB · 15 iterations · 41 s · 2026-12-28 · 3 min ago
```

- A kept result that is no longer served says why: `stale: of an earlier graph`,
  `stale: COLUMN changed since`, `stale: of another version`, or, where its record cannot be
  read, `damaged: everygraph verify says more`.
- The nodes of a graph with types of node are counted by type: `5 | 3 user, 2 film`.
- When at least a fifth of the file would be freed, `next: everygraph compact FILE`
  follows.
- Of a file that lost its newest commit, a line says what `verify` says, `lost  it has lost its
  newest commit, generation 3: …`, in the place of the bytes that are reclaimable, and `next:
  everygraph verify FILE` follows. While another program may be writing to the file, that line is
  `unchecked  the newest commit (another program may be writing to the file)`, and none follows.
- The sections are listed only in the document of `--json` (§ 5.3).

### 3.3 `View`

Planned #1037.

A view is part of a graph. It is a `Graph`: every method of § 3.2 works on it. It is
defined by text, so making one reads nothing. The planner chooses whether to evaluate it
through a mask or as a smaller graph (ADR 0010), and the result is the same.

```python
class View(Graph):
    base: Graph                       # the graph it is part of
    definition: dict                  # window, edges, nodes: what is printed

    def __and__(self, other: View) -> View: ...
```

| Made by | Keeps |
|---|---|
| `g.filter(edges="value > 10")` | The edges for which it is true, and the nodes that still have an edge. |
| `g.filter(nodes="in_degree > 100")` | The nodes for which it is true, and the edges with both ends among them. The names are the node columns and `in_degree`, `out_degree`, `degree`, of the graph or view that the filter is applied to. |
| `g.window(start, end)` | The edges with a time from `start` to `end`, both included (§ 2.3), and the nodes that still have an edge. Either bound may be `None`. |
| `g.subgraph(nodes)` | The given nodes, any node set of § 2.2, and the edges with both ends among them. |
| `a & b` | The edges that both keep, and the nodes that both keep; when one of them filters edges, only the nodes that still have an edge. Both are views of one graph, and each part keeps its meaning on that graph. It is the chain with the node filters first: `g.filter(nodes=…).filter(edges=…)`. In a chain, each part applies to the view before it. |

**Which nodes a view has.** A view is one conjunction of its filters. It keeps an edge when every
edge filter keeps it and both its ends pass every node filter. It keeps a node when the node
passes every node filter and, if the view filters edges, still has a kept edge. So a view that
filters edges never has a node without one.

**Words.** A *view* is defined by text and computes new results. A *subgraph* is the view
of a node set. A *selection* (§ 3.8) is what a person picked on the map; it is a node set,
so `g.subgraph(m.selection)` is the view of the nodes that it holds at that moment.

**Counts.** The first access to `num_nodes` or `num_edges` counts both in one planned
pass, the phase `counting`, and the view keeps them. `degrees()` on a view is a planned
pass too. What needs the counts, such as the guard of `to_networkx`, gets them in this
way, or from a result that has them: `g.subgraph(c[4])` has those of `c.table()`.

**A filter** is a short text, checked when `filter()` is called:

```text
expression := term { ("and" | "or") term }        "and" binds tighter
term       := ["not"] ( comparison | "(" expression ")" )
comparison := column op value
            | column ["not"] "in" "(" value { "," value } ")"
            | column "is" ["not"] "null"
op         := "==" | "!=" | "<" | "<=" | ">" | ">="
column     := a name from g.columns or a degree name,
              or `any name in backquotes`
value      := a number | 'text' | "text" | true | false
```

A column with the name of a reserved word (`and`, `or`, `not`, `in`, `is`, `null`,
`true`, `false`) is written in backquotes. A time column is compared with ISO 8601 text,
or with a number when it holds integers. There is no arithmetic, no function and no bound
parameter: a program writes the value into the text. A mistake raises
`InvalidExpression`, which shows the text with a caret under the place.

```text
>>> both
View of transfers.eg · not counted yet
  window   2024-03-01 … 2024-03-31
  edges    value > 10
>>> both.num_edges
4118306
>>> both
View of transfers.eg · 1,204,551 nodes · 4,118,306 edges
  window   2024-03-01 … 2024-03-31
  edges    value > 10
```

### 3.4 `Table`

Every algorithm and query returns a table. It **is** an Arrow table: `pl.DataFrame(t)`,
`pa.table(t)`, `t.to_pandas()` and `duckdb.sql("select … from t")` read it directly. It is
a handle on a result: a table with a row for each node of a large graph takes no memory
until it is handed over, and is then streamed in batches. The identifiers are made as the
table is handed over, and take what they weigh.

```python
class Table:
    columns: list[str]
    num_rows: int
    truncated: bool
    meta: Mapping[str, object]

    def head(self, n: int = 5) -> Table: ...
    def top(self, n: int = 10, *, by: str | None = None,
            node_type: str | None = None) -> Table: ...
    def sizes(self) -> Table: ...
    def to_arrow(self) -> "pyarrow.Table": ...
    def to_pandas(self) -> "pandas.DataFrame": ...
    def write(self, path: str | os.PathLike, *, overwrite: bool = False
              ) -> pathlib.Path: ...
    def on_map(self) -> Map: ...                             # planned #76

    def __len__(self) -> int: ...
    def __arrow_c_schema__(self) -> object: ...
    def __arrow_c_stream__(self, requested_schema: object | None = None
                           ) -> object: ...
```

| Member | Notes |
|---|---|
| `meta` | A read-only mapping. Always: `operation`, `parameters`, `graph`, `view`, `engine`, `deterministic`, `seed`, `precision`, `weight`, `direction`, `took_seconds`, `peak_memory_bytes`, `cached`, `plan`, `truncated`; `run`, what the run measured; and what the operation adds (`iterations`, `modularity`, …). It is the metadata of the Arrow schema, under the key `everygraph`. |
| `top(n, by=…)` | The `n` rows with the largest `by`, with a column `rank`. `by` left out: the first rows that the operation declares (`docs/ux-contract.md` § 6.6), which for components and communities are a row for each group. |
| `sizes()` | For components, core numbers and communities: one row per value with its number of nodes, largest first. |
| `to_arrow()`, `to_pandas()` | They need `pyarrow` or `pandas`; neither is a dependency of `everygraph`. |
| `write(path)` | The Python form of `--out`: `.parquet`, `.arrow`, `.csv` or `.json`, by the extension, with no other package. It writes the rows of this table, prints nothing and returns the path. It holds a batch of rows and the buffers of the file, in the budget that the graph was opened with, so it has no plan: a budget without room for them is refused once, before the first row. |
| `on_map()` (planned #76) | `g.map().highlight(t)`, and returns the map. |

**The columns of every table.** `node`, `neighbor`, `source`, `target` and the `parent` of
`bfs()` have the type of the input's identifiers. A `[column]` is there when the graph has
what it needs.

| From | Columns and types | Built |
|---|---|---|
| `pagerank()` | `node` · `pagerank` float64 (float32 with `precision="low"`) | yes |
| `components()` | `node` · `component` uint32 | yes |
| `kcore()` | `node` · `core` uint32 | yes |
| `triangles()` | `node` · `triangles` uint64 · `clustering` float64 | yes |
| `degrees()` of a directed graph | `node` · [`in_weight` float64 or decimal] · [`in_edges` uint64] · `in_degree` uint32 · [`out_weight` as `in_weight`] · [`out_edges` uint64] · `out_degree` uint32 · `degree` uint32 | yes |
| `degrees()` of an undirected graph | `node` · [`weight` float64 or decimal] · [`edges` uint64] · `degree` uint32 | yes |
| `bfs()` | `node` · `distance` uint32, nullable · `parent`, nullable | yes |
| `communities()`, `c.nodes()` | `node` · `community` uint32 | yes |
| `g.top()`, `t.top()` | the columns of the source table · `rank` uint32 | yes |
| `t.sizes()` | the column that it groups by · `nodes` uint32 | yes |
| `g.nodes()` | `node` · the node columns | yes |
| `g.edges()` | `source` · `target` · the edge columns | planned #464 |
| `g.columns` | `name` · `on` · `type` · `role`, all text | planned #464 |
| `neighbors()` | [`node`] · `neighbor` · `edges` uint64 · [the weight] · [`first`, `last` timestamp] | yes |
| `khop()` | `node` · `distance` uint32 | yes |
| `common_neighbors()` | `neighbor` · `edges_a` uint64 · `edges_b` uint64 | yes |
| `edges_between()` | `source` · `target` · `edges` uint64 · [the weight] · [`first`, `last` timestamp] | yes |
| `p.nodes()` | `step` uint32 · `node` | planned #1043 |
| `p.edges()` | `step` uint32 · `source` · `target` · `edges` uint64 · [the weight] · [`time` timestamp] | planned #1043 |
| `c.table()` | `community` uint32 · `nodes` uint32 · `internal_edges` uint64 · `external_edges` uint64 · `share` float64 · [`parent` uint32] | planned #281 |
| `c.of()` | [`node`] · `level` uint32 · `community` uint32 · `nodes` uint32 | planned #281 |
| `Hierarchy.table()` | `region` uint32 · `parent` uint32, nullable · `depth` uint32 · `kind` text · `partition` bool · `name` text, nullable · `nodes` uint32 · `internal_edges` uint64 · `external_edges` uint64 | planned #1033 |
| `Hierarchy.siblings()` | `parent` uint32 · `a` uint32 · `b` uint32 · `edges` uint64 | planned #1033 |
| `Selection.nodes()` | `node` · `community` uint32 · `in_degree` uint32 · `out_degree` uint32 · `degree` uint32 | planned #1039 |

`internal_edges` counts the stored edges with both ends in the community or region, and
`external_edges` those with exactly one end in it, in either direction. `share` is a
fraction of all the nodes, printed as a percentage. A weight that was a decimal or an integer
in the input stays exact.

### 3.5 `Communities` and `Community`

Planned #281. Today `g.communities()` returns the table `node`, `community`, with the
facts in its `meta`.

The partition of the nodes into communities, the finer levels that the method went
through, and exact counts for each community at each level.

```python
class Communities:
    modularity: float                 # 0 when there are no edges
    levels: int
    meta: Mapping[str, object]

    def table(self, level: int = 1) -> Table: ...
    def nodes(self, level: int = 1) -> Table: ...
    def of(self, nodes: Nodes) -> Table: ...
    def __getitem__(self, community: int) -> Community: ...
    def __len__(self) -> int: ...                 # number of communities
    def __arrow_c_schema__(self) -> object: ...   # the same table as nodes()
    def __arrow_c_stream__(self, requested_schema: object | None = None
                           ) -> object: ...

class Community:
    id: int
    def nodes(self) -> Table: ...                 # node
    def __len__(self) -> int: ...                 # number of nodes
```

| Member | Notes |
|---|---|
| `c.table(level=1)` | One row per community. Level 1 is the partition, the answer. Level 2 and beyond are the finer levels, each row with its `parent` in the level above. Community 0 is the largest. |
| `c.nodes(level=1)` | The community of every node. Polars and DuckDB read `c` itself as this table. |
| `c.of(nodes)` | The community of a node at every level, and its size. |
| `c[i]` | Community `i` of the partition, usable wherever a node set is: `g.subgraph(c[0])`. |

It prints what was run and how; the number of communities, the modularity and the number
of disconnected ones (always 0 for Leiden: it is printed because it is the guarantee); the
levels; the largest, the median and the singletons; the weight that was used; a `note`
when the direction of a directed graph was ignored; and the time.

```text
Communities of transfers.eg (view) — Leiden, resolution 1.0, deterministic
  4,118 communities · modularity 0.7120 · 0 disconnected
  levels   1,204,551 nodes → 96,410 → 4,118
  largest  88,204 nodes (7.32%) · median 41 · 902 singletons
  weight   value, summed per pair
  note     direction was ignored (use_direction=False)
  took     9 s
```

The `weight` line says `edges per pair (no weight column was declared)` without a weight,
and `none` with `weight=False`.

### 3.6 `Hierarchy`

Planned #1033.

The tree that a map is drawn from (ADR 0016), as the graph file keeps it
(`docs/spec/eg-communities.md` § 6). It is not the levels of `Communities`: it is shaped
for reading, so that no region has too many children, and it has three kinds of region.

| `kind` | What it is | On the map |
|---|---|---|
| `community` | A community of the partition (`partition` true), or a group of them found at a lower resolution. | solid outline |
| `subdivision` | A split of one community, made only so that the map stays readable. | dashed outline |
| `aggregate` | Many small communities shown as one; also the nodes without edges. | hatched |

```python
class Hierarchy:
    depth: int                        # regions on the longest path below the top
    def table(self) -> Table: ...
    def siblings(self) -> Table: ...
    def of(self, nodes: Nodes) -> Table: ...
```

| Member | Notes |
|---|---|
| `table()` | One row per region. Region 0 is the whole graph. Regions are numbered from the top down, the children of a region together. `depth` is 1 at the top level. `partition` marks the communities of the partition, exactly one on every path. `name` is the label on the map, or null: the automatic name, or the user's column. |
| `siblings()` | The edges between two children of one region, which the map lays them out by. |
| `of(nodes)` | `depth`, `region`, `kind`, `name`, `nodes`: the regions that hold a node, from the top down. |

### 3.7 `Path`

Planned #1043; the alternatives, planned #91.

```python
class Path:
    found: bool
    hops: int | None                  # None when not found
    truncated: bool                   # the search stopped at limit or timeout
    meta: Mapping[str, object]

    def nodes(self) -> Table: ...     # step, node
    def edges(self) -> Table: ...     # step, source, target, edges, weight, time
    def alternatives(self, *, limit: int = 10) -> list[Path]: ...   # planned #91
    def on_map(self) -> Map: ...                                    # planned #74
```

| Member | Notes |
|---|---|
| `found`, `hops` | No path within the constraints is a result, not an error. If the search was cut short, a path may still exist, and the text says so. |
| `edges()` | One row per step: the pair, how many edges join it, and the weight and time of the edge that the step shows (§ 2.12). |
| `alternatives(limit=…)` | The other shortest paths of the same length. The only call that returns a Python list: it is short by construction. |
| `on_map()` | Draws the path on the graph's map and dims the rest. |
| `meta` | `avoided`, `alternatives` (how many, counted up to a bound), `visited`, `took_seconds`. |

It prints one line for each step, with the weight under its column's name:

```text
>>> p
Path · 2 hops · found in 1.3 ms
  0x4f3a…91bc ── value 12.400 · 2024-03-02 ──▶ 0x77e0…c1d4
  0x77e0…c1d4 ── value  3.150 · 2024-03-02 · 3 events ──▶ 0x9e12…07aa
  avoided 100 hub nodes · 2 other shortest paths exist: p.alternatives()
>>> g.path("0x4f3a…91bc", "0x9e12…07aa", max_hops=1)
Path · none within 1 hop · searched in 0.4 ms
  from 0x4f3a…91bc to 0x9e12…07aa
  to look further: g.path("0x4f3a…91bc", "0x9e12…07aa", max_hops=2)
```

### 3.8 `Map` and `Selection`

`Map` is planned #1033 and `Selection` planned #1039. What needs the map shown in a
notebook (`highlight`, `selection`, the widget) is planned #76, the export planned #75.
Of the clauses, the viewer has the `point` ones, with every join.

```python
class Map:
    file: pathlib.Path                # the working .egmap
    levels: int                       # zoom levels
    hierarchy: Hierarchy
    selection: Selection                                            # planned #76

    def show(self) -> None: ...
    def export(self, path: str | os.PathLike, *,
               reveal: Literal["full", "summary"],
               overwrite: bool = False,
               **run: Unpack[Run]) -> pathlib.Path: ...             # planned #75
    def highlight(self, nodes: Nodes | None) -> None: ...           # planned #76
    def select(self, *clauses: Clause | Nodes) -> Selection: ...
    # one constructor for each kind of clause but `list` (a node set is a list clause)
    def region(self, region: str) -> Clause: ...                    # point
    def interval(self, by: str, *, start: float | Time | None = None,
                 end: float | Time | None = None) -> Clause: ...    # interval
    def match(self, text: str) -> Clause: ...                       # match
    def where(self, nodes: str) -> Clause: ...                      # predicate
    def saved(self, name: str) -> Clause: ...                       # set

class Clause:                         # immutable; made by the methods above
    source: str                       # "map", "search", "time", "brush:<layer>", "python"
    kind: Literal["point", "list", "interval", "match", "predicate", "set"]
    value: object
    views: tuple[str, ...]            # the views it came from
    join: Literal["or", "and", "and not"]   # how it joins the clauses before it

class Selection:
    clauses: tuple[Clause, ...]       # empty: nothing selected
    # a | b, a & b, a - b on clauses and selections: "or", "and", "and not"
    def nodes(self) -> Table: ...
    def save(self, name: str) -> None: ...                          # planned #76
```

| Member | Notes |
|---|---|
| `g.map()` | The working map is full: every identifier, for this computer. A second call returns it and builds nothing. |
| `m.show()` | Opens the map in the browser, from this computer only, as `everygraph open` does. It returns once the page is served. |
| displaying `m` | At a prompt and in a notebook, the text form below; in a notebook, the interactive map (planned #76). |
| `m.export(path, reveal=…)` | Writes a map to share, with `viewer.html` beside it: files for any static host. **`reveal` is required and has no default**: `"full"` holds every identifier and the links shown, `"summary"` regions and counts only. Without it, a `TypeError` gives the two ways forward: a silent default would publish identifiers. A map never holds more than it shows. |
| `m.highlight(nodes)` | Marks these nodes on the displayed map. `None` or an empty set clears. It reads only the column `node` of a table: a result is shown as a layer, not as a highlight. |
| `m.selection` | What is selected on the displayed map now. |
| `m.select(*clauses)` | A `Selection` made in Python, with the same meaning as one made on the map. An identifier is a `point`, a node set a `list`. The arguments join by "or". It reads the map file only, so it works without the widget. It is what the viewer's "copy as code" writes. |
| `Selection.nodes()` | Every node that the clauses resolve to, with its community of the partition and its degrees. An empty selection gives the same columns and no rows, and its footer says how to select. |
| `Selection.save(name)` | Keeps the clauses under a name beside the working map, for `m.saved(name)` and for the viewer. |
| `str(selection)` | The sentence of the viewer's panel (below). |

```text
>>> m
Map of transfers.eg · 6 zoom levels · 83 regions at the top level
  the 74 largest communities and 9 aggregates holding the other 31,886
  selection  none
  see it     m.show(), or: everygraph open transfers.eg
  share it   m.export("shared.egmap", reveal="summary")
```

**The selection model.** The viewer, the URL and Python share one model and one set of
words. A selection is a list of clauses, each with a join, as in Mosaic and Vega-Lite.

| Word | What it is | Changes the numbers | Changes the layout | Lives in |
|---|---|---|---|---|
| hover | What is under the pointer or the keyboard focus. | no | no | the viewer |
| highlight | A node set marked from outside the map. A click never changes it. | no | no | the viewer |
| selection | The node set that the person works on, made of clauses. | the panel's | no | the viewer, the URL, Python |
| display filter | A selection that dims what fails it, and whose counts follow it. The viewer's time window is one. | yes | no | the viewer, the URL |
| layer | The values of a result, drawn as colour. | no | no | the map file |
| view | Part of a graph defined by text (§ 3.3). Results on it are new results. | yes | no: drawn on the same map | the engine |
| subgraph | A view kept by a node set. Saved, it is a graph of its own with its own map. | yes | yes, once saved and mapped | the engine, a file |

*Clauses.* The source is the control that made the clause: the pointer (`map`), the search
box (`search`), the time strip (`time`), a brush on a histogram (`brush:<layer>`) or
Python (`python`).

| Kind | Value | Made by | On a static map |
|---|---|---|---|
| `point` | One node or region. | a click; Enter in search; `m.region("5")`; an identifier | exact |
| `list` | A set of nodes or regions. | `m.select(table)`; a path; a lasso | exact |
| `interval` | A range of one layer's values, or a time window. Either end may be open. | a brush; the time strip; `m.interval(layer, start=…, end=…)` | from the bins of each region: exact unless an end falls inside a bin |
| `match` | Text searched in the names of regions, and in the identifiers of a full map. | `m.match(text)` | exact |
| `predicate` | A node filter of § 3.3. | `m.where(expr)` | refused: it needs the engine |
| `set` | The name of a saved selection. | `m.saved(name)` | exact, from its clauses |

With the engine behind the map every kind is exact. A control that changes its clause
while it is used, such as a brush being dragged, replaces its own clause and never adds a
second one; the browser's history gets one entry when the gesture ends.

*Resolution.* A gesture with no modifier replaces the selection. A clause that joins by
"or" adds its nodes, by "and" keeps only the common ones, by "and not" takes its nodes
away. Clauses resolve in order: `select=5&also=10&not=5.2` is (5 or 10) and not 5.2. The
first one starts from nothing, so it joins by "or", and an "and not" there is left out. The same
clause again is left out where it changes nothing: where no clause between the two did the
opposite, added or took away.

*Crossfilter.* A view beside the map, such as a histogram, shows the selection without the
clauses that it made itself, so it keeps all its bars while its brush moves. The map shows
every clause.

*Empty.* With no clause the map marks and dims nothing, the panel shows the overview of
the graph, a histogram shows the whole graph, `nodes()` has no rows and
`g.subgraph(selection)` is an empty view. Clauses that match no node are not an empty
selection: the panel says "no node matches" and keeps them, so that one can be removed.

*Gestures.*

| Gesture | What it does |
|---|---|
| Click on a region or node; Enter on a search result; a brush or a lasso | The selection becomes this clause |
| Click on empty space | The selection becomes empty |
| Shift+click | Removes the clause that selects exactly this, else adds a `point` by "or" |
| Shift+Enter on a search result; Shift with a brush or a lasso | Adds its clause by "or" |
| Shift+click on empty space | Nothing |
| A brush or a lasso in the visible mode "Subtract" | Its clause joins by "and not" |
| Any gesture in the visible mode "Intersect" | Its clause joins by "and" |

A brush never toggles: what it covers would flicker while it moves. Toggle removes a
clause and not a node: Shift+click on a node inside a selected region adds nothing, and
the panel says so. The viewer has the clicks and the search; the brush, the lasso and the
visible modes come after a preview.

*"Select the group around it."* From a selected node, each step widens the selection to the
region that holds it, then to its parent, up to the top: the `point` clause is replaced by
one on the larger region. The panel always says the region in words, "The group of Lending
hub, 2 levels above node 0x28c6…1d60: 41,207 nodes", because a relaxed range without words
is often read wrongly. Neighbours, components and paths need the engine; a static map offers
the neighbours that it holds.

*The sentence.* The panel says the selection in one sentence, which is `str(selection)`
and the accessible description of the map (planned #197): a region or node by its name; a
`list` by its count and origin ("100 nodes from Python"); an `interval` by its layer and
ends ("pagerank from 0.001 to 0.01"); a `match` by its text; a `predicate` by its
expression; a `set` by its name. For a person a region is a "group", and the joins are not the
words of the model: what "or" adds is joined by "and", since the person picked one and the
other; "and" reads "of these, only those in …", and "and not" reads "without …". So "The group
of A and the group of B; of these, only those in the group of C; without node D" is
`select=A&also=B&and=C&not=D`. An approximate count says why ("about: 0.001 falls inside a bin").

*In the files.* A resolved selection is a sorted list of half-open intervals of map
positions (`docs/spec/egmap.md` § 5.5): a region is one interval, a node one position.
Counts of regions and nodes are exact, from the region table. An `interval` on a layer is
counted from `layers.<name>.hist`, and refined from `layers.<name>.node` when a full map
reads those chunks. A union of value ranges does not merge from bins: a static map counts
whole regions, and the sentence says so. A summary map has no nodes: it refuses a clause
on a node with a message.

*Where it travels.* The URL holds clauses only, in the order that they resolve, and at most
256 of them: with more it has no selection, and the panel says so, as the map does of a link
that has more. `select=` is the first `point`, `also=` those joined by "or", `and=`, `not=`.
A value is the key of a region, its place among its siblings from the outermost region in
(`5.2` is the second one in the fifth), or a node of the graph, `n` and its number in the
graph (`n17`); values that join in the same way and follow one another share one name
(`also=10,7`). `layer:start..end` an interval; `~text` a match; `where:expression` a
predicate; `win=` the time window. A saved selection is written as its clauses, so a link
needs no name that its reader lacks. A highlight is not in the URL.
`g.filter(nodes=clause.value)` is the view of a `predicate` clause, and `m.where(text)` goes
the other way.

Beside the clauses the URL has `view=X,Y,ZOOM`, the place on the map and the zoom, where the
view is not the whole map; `links=selection` or `links=none`; `level=N` where the groups of a
deeper level have the hues, or `layer=TITLE` where a layer has them (its name in the file, if two have
one title or the title is the name of another); and `of=`, eight digits of the
map that the link was made on. They come from the graph and from what its tree was made with, so
a map that was written again with other names keeps its links. A link of another map shows the
whole map and says why. With several clauses the view is widened until each is in it.

The module that `viewer/` builds shows a map in any page: as an element, whose attributes have
the names of the URL, with `src` and `theme`; or from a script.

```html
<script type="module" src="viewer.js"></script>
<everygraph-map src="shared.egmap" select="5" style="height: 520px"></everygraph-map>
```
```js
import { show } from "./viewer.js";
const { map, stop } = await show(document.querySelector("#here"), "shared.egmap");
```

### 3.9 `Plan`

What `g.explain(…)` and `dry_run=True` return, and what is printed before a long
operation. `docs/ux-contract.md` § 3 fixes its fields, its text and its JSON schema.

```python
class Plan:
    operation: str
    fits: bool
    estimate: Mapping[str, object]    # peak_memory_bytes, scratch_bytes,
                                      # output_bytes; never a time
    measured: Mapping[str, object] | None   # after a run: passes, bytes read,
                                            # rates, elapsed, changes
    refusal: Mapping[str, object] | None

    def to_dict(self) -> dict: ...    # the document of ux-contract § 3.6
```

A plan is a value: making one runs and writes nothing. A plan that does not fit is still
returned: `fits` is `False`, and `refusal` holds what the exception would have said.

### 3.10 Exceptions and warnings

```python
class Way:                                   # one way forward
    command: str                             # as the command line shows it
    python: str                              # the same, as a call
    note: str                                # its consequence, or ""
    needs_bytes: int | None

class EverygraphError(Exception):
    message: str
    why: str | None
    arithmetic: Mapping[str, object] | None  # count, unit, bytes_each
    ways_forward: list[Way]
    changed: bool
    kept: Mapping[str, object] | None        # phases, path, bytes (C-8)
    machine_memory_bytes: int | None
    def to_dict(self) -> dict: ...

class InsufficientBudget(EverygraphError): ...
class InsufficientDisk(EverygraphError): ...
class InvalidInput(EverygraphError): ...
class InvalidExpression(EverygraphError, ValueError): ...
class UnknownNode(EverygraphError, LookupError): ...
class Unsupported(EverygraphError): ...
class OutputExists(EverygraphError, FileExistsError): ...
class CorruptFile(EverygraphError): ...

class TruncatedWarning(UserWarning): ...     # a result was cut short (§ 2.5)
class ConvergenceWarning(UserWarning): ...   # an iteration stopped before it settled
```

§ 2.7 says when each is raised. The classes exist all; nothing raises `InvalidExpression`
(planned #1037) yet. `ConvergenceWarning` comes
with a result whose `meta["converged"]` is false (`docs/ux-contract.md` M-13). A result
that the file cannot keep gives a `RuntimeWarning`, and so do a read and a file that their
disk may have no room for (P-5 there). All go through Python's `warnings`, so its filters
apply. In a notebook an exception is a card, with the explanation first and the traceback
folded (planned #76).

---

## 4. The Rust embedding API

Planned #723. Today the registry, the plan and the admission are in `everygraph-engine`
and `everygraph-host`, which Python and the command call, and the queries on nodes are in
`everygraph-query`. No public crate has the shape below, and no crate is published.

It is for the developer who embeds a graph or a map in an application. It is § 3 name for
name: one generic call by name over the registry, `run(g, "pagerank", params, &run)`, and
one typed wrapper for each operation, made from its registry entry, with a struct of
parameters for the keywords and `Result` for the exceptions. Parameter structs are
`#[non_exhaustive]` with builders. No arrow-rs type is in a published signature, so its
major releases do not break this one.

```rust
// ---- everygraph-core: shared types, no file-system concepts ---------------

pub struct NodeId(pub u32);              // dense: 0..num_nodes; not in Python
pub enum Direction { Out, In, Both }
pub enum Precision { Full, Low }
pub enum Weight<'a> { Declared, Column(&'a str), None }   // True, "name", False

/// What every planned operation takes: the `**run` of Python.
/// `Run::default()` has the documented defaults and discards the events.
pub struct Run<'a> {
    pub memory: Option<u64>,             // bytes; None: the default
    pub threads: Option<NonZeroUsize>,   // None: the planner chooses
    pub scratch: Option<&'a dyn Scratch>,// None: the caller's default
    pub events: &'a dyn Events,          // plan, progress, warnings
    pub cancel: &'a Cancel,              // checked at chunk boundaries (C-4)
}

/// The scratch of one job: a directory `.everygraph-ID`, or memory in a browser.
/// Finding a job's directory and continuing it are done above this trait.
pub trait Scratch: Sync {
    type Source: ByteSource + Send + Sync;       // what a sealed writer reads as
    type Writer: Write + Send;                   // append-only
    fn create(&self, purpose: &'static str) -> io::Result<Self::Writer>;
    fn seal(&self, writer: Self::Writer) -> io::Result<Self::Source>;
}

pub trait Events: Sync {
    fn event(&self, event: &Event);      // never called concurrently
}
pub enum Event {                         // ux-contract § 4.6, one to one
    Plan(Plan), Phase(Phase), Warning(Warning),
    Result(Report), Stopped(Stopped), Error(ErrorDoc),
}

pub enum StopReason { Interrupt, Terminate, Exception }
pub struct Cancel { /* an atomic flag and the first reason given */ }
impl Cancel {
    pub fn new() -> Cancel;
    pub fn cancel(&self, reason: StopReason);
    pub fn reason(&self) -> Option<StopReason>;
}

/// A clean stop is not an error (ux-contract § 5.4).
pub enum Outcome<T> { Done(T), Stopped(Stopped) }
pub type Planned<T> = Result<Outcome<T>>;
impl Stopped {
    pub fn reason(&self) -> StopReason;
    pub fn to_json(&self) -> String;     // the stop document
}

impl Plan {
    pub fn fits(&self) -> bool;
    pub fn refusal(&self) -> Option<&Refusal>;
    pub fn to_json(&self) -> String;     // the schema of ux-contract § 3.6
}

pub enum Error {                         // § 2.7
    InsufficientBudget(Refusal), InsufficientDisk(Refusal),
    InvalidInput(InvalidInput),
    InvalidExpression { expression: String, position: usize, why: String },
    UnknownNode { node: String },
    Unsupported { operation: String, reason: String },
    Storage(Box<dyn core::error::Error + Send + Sync>),  // files: OutputExists, …
}
impl Error {
    pub fn ways_forward(&self) -> &[Way];
    pub fn changed(&self) -> bool;
    pub fn to_json(&self) -> String;     // the schema of ux-contract § 6.1
}

/// What an algorithm runs on: `Graph` and `View` implement it.
pub trait GraphRef {
    fn num_nodes(&self, run: &Run) -> Planned<u64>;  // a pass on a view
    fn num_edges(&self, run: &Run) -> Planned<u64>;
    fn is_directed(&self) -> bool;
    fn columns(&self) -> &[ColumnInfo];
    fn resolve(&self, ids: &Ids) -> Vec<Option<NodeId>>;   // in bulk
    fn id_of(&self, node: NodeId) -> Id<'_>;
}

// ---- the operations, over the registry ------------------------------------

pub fn run(g: &impl GraphRef, name: &str, params: Params, run: &Run) -> Planned<Table>;
pub fn explain(g: &impl GraphRef, name: &str, params: Params, run: &Run) -> Result<Plan>;

pub struct PageRank<'a> {                // one struct for each operation
    pub damping: f64, pub tol: f64, pub max_iter: u32,
    pub weight: Weight<'a>, pub personalize: Option<&'a [NodeId]>,
    pub precision: Precision,
}
pub fn pagerank(g: &impl GraphRef, p: &PageRank, run: &Run) -> Planned<Table>;
```

The other names follow § 3: `Graph::open`, `read` and `plan_read`, `from_edges`, `save`,
`verify`; `Partition` for `Communities`; `Hierarchy`, `FoundPath`, `View`, `MapFile`, with
`Reveal` that has no `Default`.

How it differs from Python, on purpose:

| Python | Rust | Why |
|---|---|---|
| Identifiers in and out | `NodeId`; `resolve` and `id_of` convert in bulk | An application often has dense numbers already. |
| Exceptions | `Result<T, Error>` | The same kinds and fields. Those that name a file are boxed in `Error::Storage`: the core has no file-system types. |
| A stop raises | `Outcome::Stopped`, with the reason | A stop is not an error. Python raises after it: `KeyboardInterrupt`, or the exception that the progress function raised. |
| `temp_dir=` | `Run::scratch` | The core sees one job's scratch; its place is the caller's business. |
| `dry_run=True` | `explain`, `plan_read` | A function that returns a `Plan` is clearer than a flag that changes the return type. |
| `g.neighbors(…)`, `g.khop(…)` | methods of a `Reader`, one per thread, with typed results and `_into` forms that reuse memory. `timeout` is a trait `Deadline`: the crate reads no clock | A query takes a microsecond, and must not reserve memory each time. `everygraph-query` has this shape today. |
| `num_nodes` on a view | `num_nodes(run)`, a `Planned` | Counting is a pass that can fail or stop. |
| `Selection`, `highlight`, the widget, `to_networkx` | none | They belong to the viewer and to Python. |

Rules of the signatures: nothing in `everygraph-core` names a file, a path or a thread of
the operating system; every long function takes a `Cancel` and can be run again; every
function that reads the graph returns a `Result`; and none returns a structure that needs
one allocation as large as the graph.

---
## 5. The command line

The command is `everygraph`, then a verb, then a thing. `docs/ux-contract.md` says how it
prints and on which stream. This section says what can be typed and what a result looks
like.

### 5.1 Commands

```text
everygraph ingest FILE   [--nodes FILE [--node-id COLUMN]]
                         [--source COLUMN] [--target COLUMN]
                         [--weight COLUMN]
                         [--time COLUMN [--time-unit s|ms|us|ns]]
                         [--node-types NAME,NAME | --source-type COLUMN --target-type COLUMN | --no-types]
                         [--directed | --undirected]
                         [--self-loops drop|keep]
                         [--duplicates events|collapse|sum]
                         [--ids auto|uint64|int64|string]
                         [--no-comments] [--skip-invalid] [--out FILE]
everygraph info GRAPH
everygraph run NAME GRAPH [NODE]      [options of NAME] [--top N] [--by COLUMN] [--out FILE]
everygraph explain NAME GRAPH [NODE]  [options of NAME] [--top N] [--by COLUMN] [--out FILE]
everygraph export GRAPH  [--topology-only] --out FILE
everygraph verify FILE   [--quick | --deep]
everygraph compact FILE  [--drop-results] [--drop-lost] [--out NEW]

everygraph query NAME GRAPH NODE...   [options of NAME] [--top N] [--by COLUMN] [--out FILE]
everygraph map GRAPH     [--name TEXT] [--description TEXT] [--credit TEXT]
                         [--no-weight] [--recompute]
                         [--out FILE --reveal full|summary]
everygraph open GRAPH
everygraph doctor
everygraph completions SHELL
```

| Command | Does | Python | Built |
|---|---|---|---|
| `ingest FILE` | Reads a table of edges, a text or Parquet (§ 3.1.1), and builds `NAME.eg` beside it. It always writes a file. An existing one is opened, continued or refused (§ 2.7). | `eg.read(…)` | yes |
| `info GRAPH` | What the file holds and what was computed so far. | `g.info()` (planned #464) | yes |
| `run NAME GRAPH` | A whole-graph algorithm: `pagerank`, `communities`, `bfs` (it takes one `NODE`), `components`, `kcore`, `degrees`, `triangles`. Its options are the parameters of the method. | `g.NAME(…)` | yes |
| `explain NAME GRAPH` | The plan of `run NAME GRAPH` with the same options, as `run … --dry-run` prints it. It runs and writes nothing. | `g.explain("NAME", …)` | yes |
| `export GRAPH --out FILE` | Writes one row for each stored edge, in the format of the extension: `.parquet`, `.arrow`, `.csv` or `.json`. It says what it leaves out: today the property columns (planned #839) and the nodes without an edge. `--topology-only` writes each connected pair once and no column, to share a failing case. That output is **not anonymized**, and the command says so: the structure alone can identify people. | `g.save(path)` (planned #1025) | yes |
| `verify FILE` | Reads every byte of a `.eg` and says whether it is what was written. With `--deep`, also whether its parts agree with each other. With `--quick`, only the header and the table of contents, and it does not say that the file is intact. A `.egmap`: planned #247. | | yes |
| `compact FILE` | Writes a copy that holds only what the newest commit uses, and so reclaims the bytes of replaced results. Without `--out` the copy replaces `FILE` once it is complete, so a stop leaves `FILE` as it was. `info` says how much it would reclaim. With `--drop-results` it leaves out every kept result too. It refuses a file that lost its newest commit (`CorruptFile`), because it would remove what is left of that commit; `--drop-lost` goes on. | | yes |
| `query NAME GRAPH NODE …` | A question about particular nodes: `neighbors` (one or more), `khop`, `has-edge`, `common-neighbors`, `edges-between` and `path` (two nodes). `--nodes-from FILE` stands in place of a NODE where Python takes a set. | `g.NAME(…)` | yes; `path`, planned #1043 |
| `map GRAPH` | Builds what is missing and writes the working map beside the graph. With `--out FILE`, a map to share, and `--reveal` is required. A map of a view needs `--out`. | `g.map()`, `m.export(…)` | yes; `--out`, planned #75 |
| `open GRAPH` | Serves the map to a browser on this computer only (`127.0.0.1`), at an address with a secret that is another one at each start, until `Ctrl-C`. Who has the address can read the map. The browser is started with another address, which leads to the page once, and no other user of the computer there: they can list the arguments of a program. `BROWSER` names another browser, as `xdg-open` reads it (not on macOS). With `--json` no browser is started. | `m.show()` | yes |
| `doctor` | What this machine offers (cores, memory, limits, read modes, graphics) and the default memory budget. | | planned #247 |
| `completions SHELL` | The completion script of `bash`, `zsh`, `fish` or `powershell`. | | planned #247 |

`everygraph --json-usage` prints every operation and its options as JSON.

**The words of a query** are those of Python with a dash: `g.has_edge(a, b)` is `query has-edge`. A
question is not a word of `run`, which is about the whole graph, nor a command of its own: that
would be five more words beside `ingest`. `--nodes-from` is not `--nodes`, the name of a filter,
nor `@FILE`, for `@anna` is an identifier in many graphs.

### 5.2 Options

An option means on every command what § 2.4 says of its parameter.

| Option | Python | On |
|---|---|---|
| `--memory SIZE`, `-m` | `memory=` | `ingest`, `run`, `explain`, `query`, `export`, `map` |
| `--threads N`, `-t` | `threads=` | `ingest`, `run`, `explain`, `map` |
| `--out FILE`, `-o` | `out=`, `t.write()`, `g.save()`, `m.export()` | `ingest`, `run`, `explain` (which plans it), `query`, `export`, `compact` |
| `--overwrite` | `overwrite=True` | `ingest`, `run`, `query`, `export`, `compact`; `map`, for a file that is no map |
| `--dry-run` | `dry_run=True`, `g.explain()` | `ingest`, `run`, `map` |
| `--json` | `.to_dict()`, Arrow | every command |
| `--progress plain` | none; `TERM=dumb` in the environment | `ingest`, `run`, `export`, `compact`, `map` |
| `--events` | `progress=f` | the commands that show progress (planned #247): each event as one JSON line on standard error |
| `--top N` | `.top(n)` | `run`, `explain`, `query` |
| `--by COLUMN` | `by=` of `.top()` | `run`, `explain`, `query`: what ranks the rows printed |
| `--node-type TYPE` | `node_type=` of `.top()` | `run`, `explain`: the type of node whose rows are printed |
| `--weight NAME`, `--no-weight` | `weight=` | `run` and `explain` of `pagerank`, `communities`, `degrees`; on `ingest`, `--weight` names the weight column; on `map`, `--no-weight` |
| `--deterministic`, `--fast`, `--seed N` | `deterministic=`, `seed=` | `run communities` |
| `--temp-dir DIR` | `temp_dir=` | `ingest`; `run`, `export` (planned #247) |
| `--no-keep`, `--recompute` | `keep=False`, `recompute=True` | `run` and `explain` of the operations whose result the graph's file keeps; `map`, `--recompute` |
| `--edges EXPRESSION`, `--nodes EXPRESSION` | `g.filter(…)` | `run`, `query`, `map`, `export` (planned #1037) |
| `--window START END` | `g.window(…)` | the same (planned #1037) |
| `--limit N`, `--timeout SECONDS` | `limit=`, `timeout=` | `query`. What a limit leaves: § 5.3 |
| `-h`, `--help`; `--version` | | everywhere |

`-o`, `-m`, `-t` and `-h` are the only short forms.

| Command | Its own options |
|---|---|
| `ingest` | `--nodes FILE`, `--node-id COLUMN`: a table of nodes. `--source`, `--target`, `--weight`, `--time COLUMN`: each a name in the header or a position from 1. `--time-unit s\|ms\|us\|ns`, `--time-format FORMAT`, `--node-types NAME,NAME`, `--source-type COLUMN`, `--target-type COLUMN`, `--no-types`, `--header yes\|no`, `--skip-lines N`, `--separator C`, `--decimal .\|,`, `--missing VALUE` (again for each other value), `--directed`, `--undirected`, `--self-loops drop\|keep`, `--duplicates events\|collapse\|sum`, `--ids auto\|uint64\|int64\|string`, `--no-comments`, `--skip-invalid` |
| `run pagerank` | `--damping X`, `--tol X`, `--max-iter N`, `--precision full\|low`; `--personalize FILE`, a set of nodes (§ 2.2) |
| `run components` | `--strong` |
| `run bfs` | `--direction out\|in\|both`, `--max-hops N` |
| `run communities` | `--method leiden`, `--resolution X`, `--objective modularity\|cpm`, `--quality low\|normal\|high`; `--use-direction` (planned #1036) |
| `run triangles` | `--use-direction` |
| `export` | `--topology-only` |
| `compact` | `--drop-results`: the graph alone, for who gives it away |
| `compact` | `--drop-lost`: a file that lost its newest commit is refused without it |
| `verify` | `--quick` or `--deep` |
| `query neighbors`, `query khop` | `--direction out\|in\|both`; `--k N` for `khop` |
| `query neighbors`, `query edges-between` | `--nodes-from FILE`: a set of nodes (§ 2.2), in place of a NODE; `-` is the standard input |
| `query path` | `--weight NAME`, `--max-hops N` (planned #1043); `--avoid-hubs N`, which is `avoid=g.top("degree", N)` (planned #91) |
| `map` | `--name TEXT`, `--description TEXT`, `--credit TEXT`: what the map says of itself, each one line; `--reveal full\|summary`, required with `--out` (planned #75); `--layer NAME`, a result or a column to colour by, and `--label COLUMN` (planned #1033) |

`map --out` without `--reveal` is a usage error that gives the two ways forward.

**The file that `--out` writes** has the format of its extension, the one choice that a person
always makes: `.csv` (a header, RFC 4180 quotes, an empty field for a null), `.json` (one array
of objects, one for each row; `null` also for a number that is not finite), `.parquet`, and
`.arrow`, also `.feather` and `.ipc`. Another extension is a usage error, before any work.
Identifiers are integers when the graph has integers, else text. A CSV field is quoted also when
it is empty, or starts or ends with a blank: else ` x` and `x` would come back as one node. So is one
that has neither a letter nor a digit: a line of such fields would come back as a rule (§ 2.3 of
`docs/spec/graph-semantics.md`).

Only in Python, because they need a session: the node sets that are not a node or the top
hubs (`c[i]`, a selection, the result of `khop`), `c.of`, `m.highlight`, `m.selection`,
`p.alternatives`, the converters to NetworkX, igraph and SciPy, and a `progress` function.

Not provided, by decision: a prompt to confirm and `--yes` (nothing ever asks); a quiet or
verbose switch; a short alias of the command.

### 5.3 What a result looks like

One result has three forms, chosen as `docs/ux-contract.md` § 2.2 says:

- **On a terminal**: a table aligned with spaces, numbers with separators, and a footer.
  It has the first rows, and says `10 of 212,418,907 rows shown`. The table never passes 80
  columns: identifiers are shortened, and the last columns that still have no room are named
  in the footer. The column that ranks the rows always has room.
- **Piped**: every row, separated by tabs, with a header row, plain numbers, full identifiers
  and no footer. A tab, a newline, a carriage return or a backslash inside a value is written
  `\t`, `\n`, `\r` or `\\`, as PostgreSQL's `COPY` does, so that each row is one line. A byte
  that is not UTF-8 is written `\xff`, so that two names are never one. A terminal and the table
  that Python shows write it so too, and there a backslash is `\\` only where a name has `\xff`
  as four characters. A known limit: `run` and `query` write it so with
  `--out` and with `--json` too, where a backslash is itself: it cannot be told from a name
  that has those four characters (#837). A value that starts or ends with a blank, or starts
  with a `"`, is in quotes, with `""` for each quote in it, so that the file gives the same
  nodes back (§ 2.2).
- **`--json`**: exactly one JSON document in every outcome (S-2). `run` and `query` give
  the result document below. `ingest`, `export`, `compact` and `map`, which make a file,
  give the file document of `docs/ux-contract.md` § 4.7. `--dry-run` and `explain` give
  the plan, a failure the error document, and a stop the stop document. Standard error
  keeps the plan, the progress and the warnings, and does not repeat the final message.

`--out FILE` writes the whole result, and `--top` does not shorten it. The result line on
standard error says what was written.

**The summary.** The facts that an operation marks as its summary are printed above the
table: `2 components · the largest has 3 nodes`. The summary of `run communities` is that of
§ 3.5 (planned #281).

**Which rows leave, and in which order.** Each operation declares what its result is about:
`docs/ux-contract.md` § 6.6. That is its order, unless `--by COLUMN` names another one. Then one
rule holds for a run and for a query:

| What leaves | Where | Rows | Order |
|---|---|---|---|
| The first rows | a terminal and `--json`, ten; anywhere they are printed `--top N`; in Python `.top(N)` | the first of all by the order | ranked, with a column `rank` |
| The whole result | a pipe, `--out`, the table of Python | all; of a query those that its limit leaves | the graph's (§ 2.12); a pipe with `--by` is ranked |

**The limit of a query** leaves the first rows by that same order: of `neighbors` and
`edges-between` the highest weight, without a weight the most `edges`, of all that there are, or
of all that each node has. So the first rows of what it leaves of a node are the first of all that
the node has. The limit that nobody gave
cuts only a whole result, never the first rows that a person sees; and `--top N` above it raises
it to `N`, also for `--out`: what is asked for is written. A `--limit` that is given holds
everywhere. The order of `khop` and of `common-neighbors` is that of their rows, with no `rank`,
so their limit ends the search: with `--by`, a higher value may be among the rows left out, and
the warning says so.

A row without a value is not among the first. `components`
and `communities` print a row for each group, the largest first, with and without `--top`:
the group of each node leaves through `--out`. In a graph with types of node, `--node-type TYPE`
shows the rows of one type, and `rank` counts these; without it the types are together. The
calculation is of the whole graph, and `--out` writes every row. A result whose rows are groups
has no type.

**What a query prints.** It has no plan block, no progress and no `--threads`, and `explain` does not
take it. The footer of a directed graph has the direction that was followed, and an answer with no
row says how many neighbours the other direction has: an empty table alone would read as "nobody".
An answer that is one value (`has-edge`) is that value alone, with no header and no footer, on a
terminal and in a pipe. The exit status is 0 also for `false`: 1 is a failure (§ 5.4). A node that a
question is about, typed alone, stops the call when the graph does not have it; one of many is a row
with no value, or no row of `edges-between`, and a warning names the first.

**The result document** holds the summary and the first rows, never the whole table. Its
schema is closed, under the rules of compatibility of `docs/ux-contract.md` § 3.6. The
open places are `summary` and `meta`, whose keys depend on the operation, and the rows.

```json
{
  "schema": 1,
  "result": "pagerank",
  "graph": "transfers.eg",
  "view": null,
  "summary": null,
  "columns": ["node", "pagerank", "rank"],
  "rows": [
    ["0x28c6c06298d514db089934071355e5743bf21d60", 0.00412907, 1],
    ["0xdac17f958d2ee523a2206206994597c13d831ec7", 0.00388114, 2],
    ["0xa0b86991c6218b36c1d19d4a2e9eb0ce3606eb48", 0.00301775, 3],
    ["0x21a31ee1afc51d94c2efccaa2092ad1028285549", 0.00214466, 4],
    ["0x7a250d5630b4cf539739df2c5dacb4c659f2488d", 0.00198203, 5]
  ],
  "rows_returned": 5,
  "rows_total": 212418907,
  "stored_in": "transfers.eg",
  "whole": {
    "rows": 212418907,
    "command": "everygraph run pagerank transfers.eg --out pagerank.parquet"
  },
  "cached": true,
  "truncated": null,
  "meta": {
    "operation": "pagerank",
    "parameters": {"damping": 0.85, "tol": 1e-06, "max_iter": 100,
                   "weight": true, "precision": "full"},
    "deterministic": true,
    "weight": "value",
    "iterations": 38,
    "converged": true,
    "cached": true
  }
}
```

```json
{
  "$schema": "https://json-schema.org/draft/2020-12/schema",
  "$id": "urn:everygraph:schema:result:1",
  "title": "Everygraph result, version 1",
  "type": "object",
  "additionalProperties": false,
  "required": [
    "schema", "result", "graph", "view", "summary", "columns", "rows",
    "rows_returned", "rows_total", "stored_in", "cached", "truncated", "meta"
  ],
  "properties": {
    "schema": {"const": 1},
    "result": {"type": "string"},
    "graph": {"type": "string"},
    "view": {
      "oneOf": [
        {"type": "null"},
        {
          "type": "object",
          "additionalProperties": false,
          "properties": {
            "window": {
              "type": "array",
              "items": {"type": ["string", "integer", "null"]},
              "minItems": 2,
              "maxItems": 2
            },
            "edges": {"type": "string"},
            "nodes": {"type": "string"}
          }
        }
      ]
    },
    "summary": {"type": ["object", "null"]},
    "columns": {"type": "array", "items": {"type": "string"}},
    "rows": {"type": "array", "items": {"type": "array"}},
    "rows_returned": {"type": "integer", "minimum": 0},
    "rows_total": {"type": "integer", "minimum": 0},
    "stored_in": {"type": ["string", "null"]},
    "whole": {
      "oneOf": [
        {"type": "null"},
        {
          "type": "object",
          "additionalProperties": false,
          "required": ["rows", "command"],
          "properties": {
            "rows": {"type": "integer", "minimum": 0},
            "command": {"type": "string"}
          }
        }
      ]
    },
    "cached": {"type": "boolean"},
    "truncated": {
      "oneOf": [
        {"type": "null"},
        {
          "type": "object",
          "additionalProperties": false,
          "required": ["by", "limit", "rows", "where"],
          "properties": {
            "by": {"enum": ["limit", "timeout"]},
            "limit": {"type": "integer", "minimum": 1},
            "timeout_seconds": {"type": "number", "minimum": 0},
            "rows": {"type": "integer", "minimum": 0},
            "where": {"type": ["string", "null"]},
            "total": {"type": ["integer", "null"], "minimum": 0}
          }
        }
      ]
    },
    "meta": {"type": "object"}
  }
}
```

| Key | Holds |
|---|---|
| `result`, `graph`, `view` | The operation, the graph file, and the definition of the view or `null`. |
| `summary` | The facts printed above the table, or `null`: `components` and `largest`; `largest_core`; `reached` and `hops`; `triangles_total`; `communities` and `modularity`; of `khop`, `nodes` and `within`. |
| `columns`, `rows` | The first rows: `--top N` of them, or ten. A row without a value in the column that ranks them is not among them. |
| `rows_returned`, `rows_total` | How many rows are in `rows`, and how many there are of them in all: a row for each node, for each group, or of a query for each row that was ranked. A row without a value is counted here, so `rows` can have fewer with `truncated` null. |
| `stored_in` | Where the whole result is: the graph file, the `--out` file, or `null` when it is kept nowhere. |
| `whole` | How many rows the result has, one for each node, or of a query the rows that were ranked or that its limit let through, and the `command` that writes them all, with a `--limit` that has room for them; `null` when `--out` wrote them. |
| `cached`, `truncated` | § 2.8 and § 2.5. |
| `meta` | The `meta` of the table (§ 3.4), without its plan. |

`meta.run` holds what was measured of the run that made the result: `regime`,
`read_mode`, `threads`, `peak_memory_bytes`, `estimate_bytes` (what the plan counted for
the memory that the peak measures), `estimate_error` (`relative` and `absolute`,
`docs/ux-contract.md` P-9), `untracked_peak_bytes` (the most that the allocator held
beyond the ledger, P-21), `passes`, `wall_ns` and `cpu_ns`. A key that was not measured is
absent. The command adds the peak of its own process, `process_peak_bytes` and
`process_peak_kind` (`peak resident`, or `peak commit` on Windows), and where it ran
(ADR 0035): `system` (`kernel`, `page_bytes`, `data_fs` and `scratch_fs`, `cgroup`,
`limit_bytes`, and `alone`, whether the process is alone in its control group) and
`kernel_start` (what the kernel held for the group at the start). A result read from the
graph file has the `meta` of the run that made it, without these.

**The verify document** is the same whether the check found no damage (status 0) or some
(status 5). A file that cannot be read gives the error document.

```json
{
  "$schema": "https://json-schema.org/draft/2020-12/schema",
  "$id": "urn:everygraph:schema:verify:1",
  "title": "Everygraph verify report, version 1",
  "type": "object",
  "additionalProperties": false,
  "required": [
    "schema", "verify", "depth", "intact", "generation", "lost_generation",
    "sections", "sections_read", "bytes_read", "bytes_unread", "reclaimable_bytes",
    "problems", "notes", "unchecked"
  ],
  "properties": {
    "schema": {"const": 1},
    "verify": {"type": "string"},
    "depth": {"enum": ["quick", "bytes", "deep"]},
    "intact": {"type": ["boolean", "null"]},
    "generation": {"type": ["integer", "null"], "minimum": 1},
    "lost_generation": {"type": ["integer", "null"], "minimum": 2},
    "sections": {"type": "integer", "minimum": 0},
    "sections_read": {"type": "integer", "minimum": 0},
    "bytes_read": {"type": "integer", "minimum": 0},
    "bytes_unread": {"type": "integer", "minimum": 0},
    "reclaimable_bytes": {"type": "integer", "minimum": 0},
    "problems": {"type": "array", "items": {"$ref": "#/$defs/finding"}},
    "notes": {"type": "array", "items": {"$ref": "#/$defs/finding"}},
    "unchecked": {"type": "array", "items": {"type": "string"}}
  },
  "$defs": {
    "finding": {
      "type": "object",
      "additionalProperties": false,
      "required": ["section", "problem"],
      "properties": {
        "section": {"type": ["string", "null"]},
        "problem": {"type": "string"}
      }
    }
  }
}
```

`generation` is the commit that the file reads as. `lost_generation` is a newer commit that it
holds and cannot read. `intact` is `false` when there is a problem or a note (status 5), `true` when
there is none and every byte of the sections was read, and `null` when nobody knows, as after
`--quick`, or while another program may be writing to the file (`unchecked` then says so). `bytes_read` and `bytes_unread` are the bytes of the sections that were read and of the
others. `reclaimable_bytes` are those that no section holds, such as those of a result that was
replaced: nothing reads them, this check included. The `section` of a problem is `null` for the
header and the table of contents. `notes` say why the newest commit is lost, or may be: what the
file reads as can be whole beside it. `unchecked` says which checks could not be made. A file with
one damaged section:

```json
{
  "schema": 1,
  "verify": "transfers.eg",
  "depth": "bytes",
  "intact": false,
  "generation": 1,
  "lost_generation": null,
  "sections": 12,
  "sections_read": 12,
  "bytes_read": 160432128,
  "bytes_unread": 0,
  "reclaimable_bytes": 0,
  "problems": [
    {"section": "adjacency.out.data", "problem": "its bytes are not those that were written"}
  ],
  "notes": [],
  "unchecked": []
}
```

**The info document** is what `everygraph info` prints, as data: the file, its graph, the record
of its build, the newest commit where the file lost it (`lost_generation` and `notes`, as in the
verify document), the bytes that `compact` would reclaim, those of the blocks that a run checks at
their first read, every section, and every stored result with its record. `format` has the number
of the file's format and what to expect of it. The `parameters` of a result are its key, `facts`
are what its operation measured, and `run` is as in `meta.run`. `stale` is `null` for a result
that is served, `"graph"` for one of an earlier graph, `"input"` for one whose inputs changed,
`"version"` for one of another version of its algorithm, and `"damaged"` for one whose record
cannot be read. `self_loops`, `duplicates`, `weight` and `time` are those of the ingest, `null`
when there is none. Times are ISO 8601 in UTC.

```json
{
  "$schema": "https://json-schema.org/draft/2020-12/schema",
  "$id": "urn:everygraph:schema:info:1",
  "title": "Everygraph info document, version 1",
  "type": "object",
  "additionalProperties": false,
  "required": [
    "schema", "info", "bytes", "generation", "lost_generation", "notes",
    "format", "graph", "build",
    "reclaimable_bytes", "block_bytes", "sections", "results"
  ],
  "properties": {
    "schema": {"const": 1},
    "info": {"type": "string"},
    "bytes": {"$ref": "#/$defs/count"},
    "generation": {"type": "integer", "minimum": 1},
    "lost_generation": {"type": ["integer", "null"], "minimum": 2},
    "notes": {
      "type": "array",
      "items": {"$ref": "urn:everygraph:schema:verify:1#/$defs/finding"}
    },
    "format": {
      "type": "object",
      "additionalProperties": false,
      "required": ["number", "note"],
      "properties": {
        "number": {"type": "string", "pattern": "^[0-9]+\\.[0-9]+$"},
        "note": {"type": "string"}
      }
    },
    "graph": {
      "type": "object",
      "additionalProperties": false,
      "required": [
        "nodes", "edges", "directed", "self_loops", "duplicates", "ids",
        "weight", "time"
      ],
      "properties": {
        "nodes": {"$ref": "#/$defs/count"},
        "edges": {"$ref": "#/$defs/count"},
        "directed": {"type": "boolean"},
        "self_loops": {"enum": ["drop", "keep", null]},
        "duplicates": {"enum": ["events", "collapse", "sum", null]},
        "ids": {"type": "string"},
        "node_types": {
          "type": "array",
          "minItems": 1,
          "items": {
            "type": "object",
            "additionalProperties": false,
            "required": ["name", "nodes", "ids"],
            "properties": {
              "name": {"type": "string", "pattern": "^[^\\u0000-\\u001f\\u007f-\\u009f:,]{1,255}$"},
              "nodes": {"$ref": "#/$defs/count"},
              "ids": {"type": "string"}
            }
          }
        },
        "weight": {"type": ["string", "null"]},
        "time": {"type": ["string", "null"]}
      }
    },
    "build": {
      "type": "object",
      "additionalProperties": false,
      "required": [
        "engine", "finished", "seconds", "inputs", "read", "counts",
        "dropped"
      ],
      "properties": {
        "engine": {"type": "string"},
        "finished": {"type": ["string", "null"]},
        "seconds": {"type": ["number", "null"], "minimum": 0},
        "inputs": {
          "type": "array",
          "items": {
            "type": "object",
            "additionalProperties": false,
            "required": ["name", "bytes"],
            "properties": {
              "name": {"type": "string"},
              "bytes": {"$ref": "#/$defs/count"}
            }
          }
        },
        "read": {
          "oneOf": [
            {"type": "null"},
            {"$ref": "urn:everygraph:schema:file:1#/properties/read"}
          ]
        },
        "counts": {"$ref": "#/$defs/counts"},
        "dropped": {"$ref": "#/$defs/counts"}
      }
    },
    "reclaimable_bytes": {"$ref": "#/$defs/count"},
    "block_bytes": {"$ref": "#/$defs/count"},
    "sections": {
      "type": "array",
      "items": {
        "type": "object",
        "additionalProperties": false,
        "required": ["name", "kind", "bytes"],
        "properties": {
          "name": {"type": "string"},
          "kind": {"type": "string"},
          "bytes": {"$ref": "#/$defs/count"}
        }
      }
    },
    "results": {
      "type": "array",
      "items": {
        "type": "object",
        "additionalProperties": false,
        "required": [
          "operation", "section", "bytes", "engine", "finished", "seconds",
          "parameters", "stale"
        ],
        "properties": {
          "operation": {"type": "string"},
          "section": {"type": "string"},
          "bytes": {"$ref": "#/$defs/count"},
          "engine": {"type": "string"},
          "finished": {"type": ["string", "null"]},
          "seconds": {"type": ["number", "null"], "minimum": 0},
          "parameters": {
            "type": "object",
            "additionalProperties": {"type": "string"}
          },
          "facts": {
            "type": "object",
            "additionalProperties": {"type": ["integer", "number", "boolean", "null"]}
          },
          "run": {"type": "object"},
          "stale": {"enum": ["graph", "input", "version", "damaged", null]}
        }
      }
    }
  },
  "$defs": {
    "count": {"type": "integer", "minimum": 0},
    "counts": {
      "type": "object",
      "additionalProperties": {"$ref": "#/$defs/count"}
    }
  }
}
```

After `run pagerank`, with the sections of the dictionary left out:

```json
{
  "schema": 1,
  "info": "lj.eg",
  "bytes": 236478464,
  "generation": 2,
  "lost_generation": null,
  "notes": [],
  "format": {
    "number": "0.3",
    "note": "a later version may not open this file; keep your data"
  },
  "graph": {
    "nodes": 3997962, "edges": 34681189, "directed": false,
    "self_loops": "drop", "duplicates": "events", "ids": "integers",
    "weight": null, "time": null
  },
  "build": {
    "engine": "everygraph 0.1.0",
    "finished": "2026-11-26T06:57:04Z",
    "seconds": 4.2,
    "inputs": [{"name": "com-lj.ungraph.txt.gz", "bytes": 123969047}],
    "read": {"header": null, "first_row": "0, 1", "header_from": "words",
             "directed": false, "directed_from": "comment", "note": null},
    "counts": {"nodes": 3997962, "edges": 34681189, "rows": 34681189},
    "dropped": {"self_loops": 0}
  },
  "reclaimable_bytes": 4096,
  "block_bytes": 4096,
  "sections": [
    {"name": "adjacency.out.data", "kind": "adjacency data",
     "bytes": 138724756},
    {"name": "adjacency.out.index", "kind": "adjacency index",
     "bytes": 1999024}
  ],
  "results": [
    {
      "operation": "pagerank",
      "section": "results/pagerank/3c1b44f2d1a0b7e95f60c2a7d9e81f03",
      "bytes": 31983712,
      "engine": "everygraph 0.1.0",
      "finished": "2026-11-26T06:57:15Z",
      "seconds": 10.1,
      "parameters": {
        "damping": "0.85", "deterministic": "true", "max_iter": "100",
        "precision": "full", "tol": "0.000001", "version": "1"
      },
      "stale": null
    }
  ]
}
```

`doctor --json` gives one document with a `schema` key too (planned #247).

**Which stream.** A result and its summary go to standard output, and so do `info`,
`verify` and the plan of a dry run, with its last line `Dry run: nothing was written.`
The summary of the input that `ingest` prints goes to standard error, with the plan and
the progress.

### 5.4 Exit status

In Python the same cases are the exceptions of § 2.7. With `--json`, each outcome also
puts its document on standard output.

| Status | Meaning |
|---|---|
| 0 | Done. Also a result cut short, one that did not converge, and a dry run whose plan fits. |
| 1 | Failed for a reason not listed below: an error of the operating system on a file or on standard output (`IoError`), an output file that is not to be replaced (`OutputExists`), another run of the same job in progress, or an internal error (`EverygraphError`). |
| 2 | Usage: the command could not be understood or cannot be honoured. An unknown command or option, a missing argument (`UsageError`), a budget larger than the machine's memory, a filter that does not parse (`InvalidExpression`), or what the graph or the file does not support (`Unsupported`). |
| 3 | The input is not valid (`InvalidInput`): rows that cannot be read, a column that it lacks, or a weight that is negative, NaN or infinite where an operation needs weights. |
| 4 | Refused for lack of memory or disk (`InsufficientBudget`, `InsufficientDisk`), or the disk fills during a run. Also a dry run whose plan does not fit. |
| 5 | A file is damaged, an input or a graph file, or a graph file is not one or has the format of another version (`CorruptFile`), or `everygraph verify` found a problem or a lost commit. |
| 6 | No such node: an identifier that is not in the graph or the view (`UnknownNode`). |
| 130 | Stopped by `Ctrl-C` (SIGINT). |
| 143 | Stopped by SIGTERM. |

---

## 6. Every public name

"Story" is the story of § 1 that uses the name; a dash means that no story does. Names are
qualified, so that each row names one thing. A test reads these tables against the
stubs of § 3 and against `everygraph --json-usage`.

**Python: functions and `Graph`**

| Name | Built | Story |
|---|---|---|
| `eg.read` of a text | yes | 1, 2, 9 |
| `eg.read` of a table in memory | planned #1025 | |
| `eg.open` | yes | 3, 8 |
| `eg.from_edges` | planned #1025 | 10 |
| `eg.from_networkx` | planned #1025 | — |
| `eg.from_scipy` | planned #1025 | — |
| `eg.config` | planned #464 | — |
| `eg.__version__` | yes | — |
| `Graph`: `g.num_nodes`, `g.num_edges`, `g.directed`, `g.file` | yes | 4 |
| `g.nodes()` | yes | — |
| `g.columns`, `g.info()`, `g.edges()` | planned #464 | — |
| `g.save()` | planned #1025 | 7, 10 |
| `g.pagerank()` | yes | 2, 5, 6 |
| `g.components()`, `g.kcore()`, `g.bfs()` | yes | — |
| `distances()`, `reach()`, `eigenvector()` of a graph | planned #440 | — |
| `g.triangles()` | yes | 10 |
| `g.degrees()` | yes | — |
| `g.top()` | yes | 3 |
| `g.communities()` | yes, as a table; `Communities`, planned #281 | 1, 4, 6, 7, 8 |
| `g.explain()` | yes | 8 |
| `g.map()` | planned #1033 | 5 |
| `g.neighbors()`, `g.khop()` | yes | 3, 7 |
| `g.has_edge()`, `g.common_neighbors()`, `g.edges_between()` | yes | — |
| `g.path()` | planned #1043 | 3 |
| `g.filter()`, `g.subgraph()` | planned #1037 | 4, 7 |
| `g.window()` | planned #1037 | 4 |
| `g.to_networkx()` | planned #85 | 7 |
| `g.to_igraph()`, `g.to_scipy()` | planned #85 | — |

**Python: the other objects**

| Name | Built | Story |
|---|---|---|
| `View`, `view & view`, `view.base`, `view.definition` | planned #1037 | 4 |
| `Table.columns`, `Table.num_rows`, `len(t)`, `Table.truncated`, `Table.meta` | yes | 3 |
| `Table.head()`, `Table.top()`, `Table.sizes()` | yes | 1, 2, 5, 6 |
| `Table.to_arrow()`, `Table.to_pandas()` | yes | — |
| `Table.write()` | yes | 1 |
| `Table.on_map()` | planned #76 | — |
| the Arrow interface of `Table` | yes | 6 |
| the Arrow interface of `Communities` | planned #281 | 6 |
| `len(c)`, `c.modularity`, `c.levels`, `c.meta`, `c.table()`, `c.nodes()`, `c.of()` | planned #281 | 1, 6 |
| `c[i]`, `Community.id`, `Community.nodes()`, `len(Community)` | planned #281 | 7 |
| `Hierarchy.depth`, `Hierarchy.table()`, `Hierarchy.siblings()`, `Hierarchy.of()` | planned #1033 | — |
| `Path`: `p.found`, `p.hops`, `p.truncated`, `p.meta`, `p.nodes()`, `p.edges()` | planned #1043 | 3 |
| `p.alternatives()` | planned #91 | 3 |
| `p.on_map()` | planned #74 | — |
| `Map`: `m.show()`, `m.hierarchy`, `m.file`, `m.levels` | planned #1033 | 5 |
| `m.export()` | planned #75 | 5 |
| `m.highlight()`, `m.selection`, `Selection.save()` | planned #76 | 5 |
| `m.select()`, `m.region()`, `m.interval()`, `m.match()`, `m.where()`, `m.saved()`, `Clause`, `Selection.clauses`, `Selection.nodes()` | planned #1039 | 5 |
| `Plan.operation`, `Plan.fits`, `Plan.estimate`, `Plan.measured`, `Plan.refusal`, `Plan.to_dict()` | yes | 8 |
| `EverygraphError.message`, `EverygraphError.why`, `EverygraphError.arithmetic`, `EverygraphError.ways_forward`, `EverygraphError.changed`, `EverygraphError.kept`, `EverygraphError.machine_memory_bytes`, `EverygraphError.to_dict()` | yes | 8 |
| `Way`, with `command`, `python`, `note`, `needs_bytes` | yes | 8 |
| `InsufficientBudget`, `InsufficientDisk`, `InvalidInput`, `UnknownNode`, `Unsupported`, `OutputExists`, `CorruptFile`, `ConvergenceWarning`, `TruncatedWarning` | yes | 3, 7, 8 |
| `InvalidExpression` | the class, yes; raised, planned #1037 | — |
| `ResourceBusy` | planned #464 | — |

**Parameters and environment**

| Name | Built | Story |
|---|---|---|
| `memory=`, `--memory`, `EVERYGRAPH_MEMORY` | yes | 8 |
| `threads=`, `--threads`, `EVERYGRAPH_THREADS` | yes; the variable in Python only | — |
| `temp_dir=`, `--temp-dir`, `EVERYGRAPH_TEMP_DIR` | `eg.read`, `eg.open`, `ingest`: yes; `run`, `export`: planned #247; the variable in Python only | — |
| `dry_run=`, `--dry-run` | yes; on `eg.read`, planned #464 | 8 |
| `progress=`, `--progress` | yes | — |
| `overwrite=`, `--overwrite` | yes | — |
| `out=`, `--out` | yes | 1, 6 |
| `source=`, `target=`, `time=`, `time_unit=`, `directed=`, `comments=`, `skip_invalid=`; `--source`, `--target`, `--time`, `--time-unit`, `--directed`, `--undirected`, `--no-comments`, `--skip-invalid` | yes | 2 |
| `time_format=`, `header=`, `skip_lines=`, `separator=`, `decimal=`, `missing=`; `--time-format`, `--header`, `--skip-lines`, `--separator`, `--decimal`, `--missing` | yes | — |
| `self_loops=`, `duplicates=`, `ids=`; `--self-loops`, `--duplicates`, `--ids` | yes | — |
| `weight=`, `--weight`, `--no-weight` | yes | 2 |
| `node_types=`, `source_type=`, `target_type=`, `types=`; `--node-types`, `--source-type`, `--target-type`, `--no-types` | yes | — |
| `sources=`, `--sources` of `reach` | planned #440 | — |
| `damping=`, `tol=`, `max_iter=`, `precision=`; `--damping`, `--tol`, `--max-iter`, `--precision` | yes | — |
| `personalize=`; `--personalize` | yes | — |
| `strong=`, `--strong` | yes | — |
| `direction=`, `max_hops=` of `bfs`; `--direction`, `--max-hops` | yes | — |
| `method=`, `resolution=`, `objective=`, `quality=`; `--method`, `--resolution`, `--objective`, `--quality` | yes | — |
| `deterministic=`, `seed=`; `--deterministic`, `--fast`, `--seed` | yes | — |
| `use_direction=`, `--use-direction` | on `triangles`, yes; on `communities`, planned #1036 | — |
| `by=` of `Table.top()`; `--by` | yes | — |
| `--nodes-from` | yes | — |
| `node_type=` of `top()`; `--node-type` | yes | — |
| `keep=`, `--no-keep`; `recompute=`, `--recompute`; `--drop-results`, `--drop-lost` | yes | — |
| `k=`, `limit=`, `timeout=`; `--k`, `--limit`, `--timeout` | yes | 3, 7 |
| `avoid=`; `--avoid-hubs` | planned #1043; planned #91 | 3 |
| `edges=`, `nodes=` of `g.filter()`; `--edges`, `--nodes` | planned #1037 | 4, 7 |
| `--window` | planned #1037 | 4, 7 |
| `max_edges=` | planned #85 | 7 |
| `communities=`, `layers=`, `label=` of `g.map()`; `--layer`, `--label` | planned #1033 | — |
| `reveal=`, `--reveal` | planned #75 | 5 |
| `start=`, `end=` of `m.interval()` | planned #1039 | — |

**Command line**

| Name | Built | Story |
|---|---|---|
| `everygraph ingest` | yes | 1, 2, 9, 10 |
| `everygraph run` with `pagerank`, `communities`, `components`, `kcore`, `triangles`, `degrees`, `bfs` | yes | 1, 2, 4, 6, 8, 10 |
| `run distances`, `run reach`, `run eigenvector` | planned #440 | — |
| `everygraph explain`; `everygraph info`; `everygraph verify`; `everygraph compact`; `everygraph export` | yes | 7, 8 |
| `--json`, `--top`, `--topology-only`, `--deep`, `--json-usage` | yes | 2 |
| the exit statuses | yes | 8, 9 |
| `everygraph query` with `neighbors`, `khop`, `has-edge`, `common-neighbors`, `edges-between` | yes | 3 |
| `query path` | planned #1043 | 3 |
| `everygraph map`, `everygraph open` | yes | 5 |
| `everygraph doctor`, `everygraph completions` | planned #247 | — |

**What each story still waits for**, by milestone:

| Story | Data | Memory | Questions | Groups | Map | Product | Insight |
|---|---|---|---|---|---|---|---|
| 1 A file to communities | #1025 | | | #281 | | #467 | |
| 2 Larger than memory | | #53, #1132 | | | | #467 | |
| 3 Neighbours and a path | | | #1043 | | | #467 | #91 |
| 4 Between two dates | | | #1037 | #281 | | #467 | |
| 5 Map and share | | | | | #1033, #1039, #75, #76 | #467 | |
| 6 Joined with my table | #83 | | | | | #467 | |
| 7 A piece to NetworkX | #85 | | #1037 | #281 | | #467 | |
| 8 Does not fit | | #53, #1027 | | #60 | | #467 | |
| 9 Interrupted, resumed | | | | | | #467 | |
| 10 From arrays | #83, #1025 | | | | | #467 | |

---

## 7. Gaps: what Everygraph does not have

**Asked for, with no name yet**, and what to do meanwhile:

| What | Meanwhile |
|---|---|
| Overrides of the planner (regime, read mode) | `memory`, `threads`, `temp_dir`, `precision` and `deterministic` are public. The engine has expert overrides, off by default and always shown by `explain`. They get a public name when a measured case shows that the default is wrong. |
| A variant of community detection with less memory | None: Leiden needs 64-bit weights. A refusal offers a larger budget. |
| The minimum and the maximum of a weight over repeated edges | `duplicates="sum"` gives the sum, the count and the first and last time. |
| The properties of the nodes, from their table | Planned #839. Until then `nodes=` of a filter reads the degrees only. |
| The type of an edge as a filter | Planned #839. |
| Eigenvector centrality | Planned #440, as `g.eigenvector()` (§ 3.2). |
| Betweenness, closeness and harmonic centrality | Planned #52, by the names `g.betweenness()`, `g.closeness()`, `g.harmonic()`. |
| Label propagation | Planned #65. |
| How alike two nodes are; the most similar nodes of a node | Planned #1143. `g.common_neighbors()` gives the neighbours that two nodes share. |
| Distances by cost from one node; hops from many nodes at once | Planned #440, as `g.distances()` and `g.reach()` (§ 3.2). `bfs()` gives hops from one. |
| k shortest paths; many pairs | Planned #91. |
| Histograms and quantiles of the degrees, counts of loops and repeated edges | Planned #183, as `g.profile()`. Until then the table of `degrees()`, in a table library. |
| Comparing partitions; metrics of each community | Planned #64. |
| Activity by time bucket | Planned #94. |
| A path where each step comes after the one before | Planned #1198. `path` looks at the pairs, not at the order of the times. |
| What changed between two dates, or between two files | Planned #1199. |
| What the members of a group have in common | Planned #1197. |
| A page that says what a graph is | Planned #1200. |
| A row of numbers for each node, for a model made elsewhere | Planned #1202. |
| A filter on a computed column (`nodes="component == 0"`) | `g.subgraph(t)` with a table that was filtered in Polars (planned #1037). |
| A result attached to a graph as a property | None: a graph does not change. The join is made in the table library (story 6). |
| Values bound to a filter (`"value > $v"`) | A program writes the value into the text. A `params=` can come later without a break. |
| `t["pagerank"]` | `pl.DataFrame(t)["pagerank"].to_numpy()`, without a copy. |
| A unit on a weight (`12.400 ETH`) | The weight has its column's name: Everygraph knows no unit. |
| A `MultiGraph` with one edge per event from `to_networkx` | One edge per pair, with the count and the summed weight. |

**Not in 0.1, by decision:**

| What | Why |
|---|---|
| Changing a graph: adding or removing nodes and edges, editing a column | It is not a transactional database (`docs/DESIGN.md`, "What it is not"). A changed input is read again. Appending is planned #111, and the format has room for it (ADR 0028). |
| A query language (GQL, Cypher) | Calls with limits come first, and no engine of others goes inside (ADR 0021). A small read-only part of GQL comes if a trial says so: planned #110. |
| A NetworkX backend (`nx.pagerank(G)` that runs in Everygraph) | Planned #86, for the operations that both have, with a table of what differs (ADR 0020). The hand-over both ways comes first (story 7, `eg.from_networkx`). |
| Expression objects for filters (`eg.col("value") > 10`); functions for methods (`eg.pagerank(g)`); groups of methods (`g.centrality.…`); long names | One way to write each thing, and the shortest. |
| Asking before a long job; translated messages; telemetry of any kind; a hidden cache directory | Nothing waits for an answer, and nothing happens that is not said. |
| A server, remote graphs, more than one machine | One machine is the product (`docs/DESIGN.md`, "What it is not"). `everygraph open` listens on this computer only. |
| A browser build, an MCP server, a desktop application, more than 2³² nodes | Planned #108, #109, #113, #114. |
| A layout on the GPU | The layout is not what a person waits for (ADR 0017). |
| Graph neural networks, a figure editor, styles for small graphs | It hands the piece to the tools that do these (planned #85). |
| The same speed on Windows for work out of core | It builds and is tested there, without that work on performance. |
