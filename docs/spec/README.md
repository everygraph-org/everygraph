# The specifications

What a graph file and a map file hold, byte by byte, and what the numbers in them mean. Each
document says what is true now. The Python readers of `tools/` were made from these texts alone,
and the checks compare them with the Rust code.

| Document | What it specifies | Version |
|---|---|---|
| [`eg-container.md`](eg-container.md) | The `.eg` graph file: header, sections, table of contents, provenance, the identity of a graph, stored results, how a file is updated | 0.2, the number of the whole format of a graph file |
| [`eg-adjacency.md`](eg-adjacency.md) | The lists of neighbours: data, index, events, statistics | index 2, events 1, statistics 3 |
| [`eg-columns.md`](eg-columns.md) | The columns of edges, nodes and results, as Arrow files | 1 |
| [`eg-communities.md`](eg-communities.md) | Community hierarchies, map trees, and their measures and summaries | hierarchy 1, map tree 2, measures 1, summaries 1 |
| [`eg-layout.md`](eg-layout.md) | The disc of every region and node of a map tree | 1 |
| [`egmap.md`](egmap.md) | The `.egmap` map file: tiles, arrays, labels, and which lines a view shows | 0.2 |
| [`graph-semantics.md`](graph-semantics.md) | What an edge file means: direction, self-loops, repeated edges, weights, time, and what each operation computes | none |
| [`numerics.md`](numerics.md) | The rules that give the same bits on every machine, R1 to R15 | 1 |

To read a graph file start with `eg-container.md`, then `eg-adjacency.md`. To read a map file
`egmap.md` is enough. To read a result, start with `eg-container.md` § 6.

**Nothing is frozen** (#273). The code reads and writes the last state of each format only. A
file of another state is built again from its input.

**One part has no document yet:** the identifier dictionary of a graph file (kind 4, `ids.*`). Its
layout is in the documentation of `crates/everygraph-ingest/src/ids/mod.rs` (#984).

**The independent readers:** `tools/eg_container.py`, `tools/check_adjacency_python.py`,
`tools/check_columns_python.py` and `tools/egmap.py`.

These documents are under [CC BY 4.0](../../LICENSE-DOCS): anyone may write a reader or a writer
from them.
