# Everygraph

Everygraph analyses graphs of any size on the computer that you have. A file of links becomes a
graph. You ask a question and say how much memory it may take; it never takes more, and tells you
at once when that is too little and how much would do. The same question has the same answer, on
every run and with any number of threads.

This package has the Python module and the `everygraph` command. It needs Python 3.10 or
newer and no other package.

> **Pre-release: formats and names are not frozen.** A later version may not open the graph
> files that this one writes; build them again from your data.

```sh
pip install --pre everygraph
```

## Quick start

Save these lines as `messages.csv`. Each one says who wrote to whom:

```csv
from,to
Ada,Bo
Ada,Cleo
Bo,Cleo
Bo,Dan
Cleo,Dan
Dan,Eva
Eva,Finn
Eva,Gus
Finn,Gus
Finn,Hana
Gus,Hana
```

On the command line:

```sh
everygraph ingest messages.csv
everygraph run pagerank messages.eg --top 3
everygraph run communities messages.eg --out communities.csv
everygraph query neighbors messages.eg Eva
everygraph map messages.eg
everygraph info messages.eg
```

`ingest` writes the graph file `messages.eg` beside the input and says how it read each
column. `run` prints a table, or writes the whole result to the file that `--out` names:
Parquet, Arrow, CSV or JSON. The result stays in the graph file too, and the same call
reads it from there. `query` asks about nodes: who Eva writes to, who is within some steps, what
two nodes share. `map` draws the graph into `messages.egmap`, and `everygraph open messages.eg`
shows that in your browser, from your computer only. `info` lists what the file holds.

`run degrees` says who receives most, and how much. It counts three things, each with its
word: `degree` is the distinct neighbours of a node, `edges` is each edge, and `weight` is the
sum of the weight column. On a directed graph `in_` is what comes to the node and `out_` what
leaves it.

In Python:

```python
import everygraph as eg

g = eg.read("messages.csv")
print(g.pagerank().top(3))
print(g.communities())
```

```text
┌──────┬──────────┬──────┐
│ node │ pagerank │ rank │
├──────┼──────────┼──────┤
│ Hana │   0.2276 │    1 │
│ Eva  │   0.1645 │    2 │
│ Gus  │   0.1608 │    3 │
└──────┴──────────┴──────┘
top 3 of 8 rows by pagerank
┌──────┬───────────┐
│ node │ community │
├──────┼───────────┤
│ Ada  │         0 │
│ Bo   │         0 │
│ Cleo │         0 │
│ Dan  │         0 │
│ Eva  │         1 │
│ Finn │         1 │
│ Gus  │         1 │
│ Hana │         1 │
└──────┴───────────┘
8 rows · in graph order
```

`.write("ranks.parquet")` writes a result to a file, and `.to_pandas()` and `.to_arrow()`
give it to other tools. `eg.open("messages.eg")` opens the graph file that the command line
wrote.

Your own file goes in the place of `messages.csv`: text with a row for each edge (CSV, TSV
or separated by spaces), plain or as `.gz` or `.zst`, or Parquet. `everygraph run --help` lists the
calculations, and `everygraph explain pagerank messages.eg` shows how much memory one
takes before it runs. The budget is `--memory 8GB` on the command line and `memory="8GB"`
in Python; without one the engine takes a default from the memory that the process may use.

## More

- [The source, the design and the plan](https://github.com/everygraph-org/everygraph)
- [Report a problem](https://github.com/everygraph-org/everygraph/issues)

The code is licensed under Apache-2.0 or MIT, at your option; the fonts in the page of a map are
under the SIL Open Font License 1.1. Everygraph sends nothing anywhere unless you ask it to.
